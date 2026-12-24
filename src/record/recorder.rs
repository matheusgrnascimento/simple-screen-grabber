//! The process that records: it captures the screen and the sound, writes
//! the file and exits. It has no window to see; the app tells it what to do
//! with messages. If the app is gone, it saves what it has.

use windows::core::{w, Interface, Result, PCWSTR};
use windows::Win32::Foundation::{
    E_FAIL, HANDLE, HMODULE, HWND, LPARAM, LRESULT, POINT, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplaySettingsW, GetMonitorInfoW, MonitorFromPoint, DEVMODEW, ENUM_CURRENT_SETTINGS,
    MONITORINFOEXW, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::Media::MediaFoundation::{MFStartup, MFSTARTUP_LITE, MF_VERSION};
use windows::Win32::System::LibraryLoader::{LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Power::{
    SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
};
use windows::Win32::System::Threading::{
    CreateWaitableTimerExW, OpenProcess, SetWaitableTimer, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
    INFINITE, PROCESS_SYNCHRONIZE, TIMER_ALL_ACCESS,
};
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, MsgWaitForMultipleObjectsEx, PeekMessageW,
    PostMessageW, RegisterClassExW, HWND_MESSAGE, MSG, MWMO_INPUTAVAILABLE, PM_REMOVE, QS_ALLINPUT,
    WINDOW_EX_STYLE, WINDOW_STYLE, WNDCLASSEXW,
};

use super::encoder::{self, Encoder, Source};
use super::screen::{Frame, Screen};
use super::sound::{Sound, FRAME_BYTES};
use super::timeline::{duration, Pacer, SoundClock, Timeline, SECOND};
use super::{Command, Job, STARTED};
use crate::geometry::Rect;
use crate::log;
use crate::win::{self, Handle};

const CLASS: PCWSTR = w!("SimpleScreenGrabber.Recorder");
/// A still screen repeats its frame this often. A piece of the file closes
/// when a frame arrives and takes at most 0.32 s of sound: with fewer frames
/// the sound falls behind, and is lost if the process is killed.
const STILL: i64 = SECOND / 4;
/// The loop turns at least once in [`STILL`]: after this long without a turn,
/// the computer slept.
const SLEPT: i64 = 5 * SECOND;
/// How often to look for a new output device.
const DEVICE_CHECK: i64 = SECOND;
/// How long to wait for sound before writing silence in its place.
const SOUND_DELAY: i64 = SECOND / 5;

/// The time of the computer, on the clock of frames and sound.
fn now() -> i64 {
    let (mut count, mut frequency) = (0, 1);
    // SAFETY: plain queries, which do not fail since Windows XP.
    unsafe {
        let _ = QueryPerformanceCounter(&mut count);
        let _ = QueryPerformanceFrequency(&mut frequency);
    }
    (i128::from(count) * i128::from(SECOND) / i128::from(frequency.max(1))) as i64
}

/// Keeps Windows from sleeping and from turning the screen off, which would
/// end what is recorded. It lasts until the process exits.
fn keep_awake(on: bool) {
    let state = if on {
        ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED
    } else {
        ES_CONTINUOUS
    };
    // SAFETY: changes a setting of this thread.
    if unsafe { SetThreadExecutionState(state) }.0 == 0 {
        log!("the computer may sleep while recording");
    }
}

extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: default handling; the commands are read in the loop.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// A window only for the messages of the app.
fn command_window() -> Result<HWND> {
    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(window_proc),
        hInstance: win::instance(),
        lpszClassName: CLASS,
        ..Default::default()
    };
    // SAFETY: registers the class and creates a message-only window of this
    // thread, which lives until the process exits.
    unsafe {
        RegisterClassExW(&class);
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            w!(""),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(win::instance()),
            None,
        )
    }
}

fn create_device(driver: D3D_DRIVER_TYPE) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let (mut device, mut context) = (None, None);
    // SAFETY: the results are written to the locals.
    unsafe {
        D3D11CreateDevice(
            None,
            driver,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
    }
    let (device, context) = (device.ok_or(E_FAIL)?, context.ok_or(E_FAIL)?);
    // The encoder uses the device from its own threads.
    // SAFETY: a plain setter.
    unsafe {
        let _ = context
            .cast::<ID3D11Multithread>()?
            .SetMultithreadProtected(true);
    }
    Ok((device, context))
}

/// Why the recording ended.
#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    /// The app asked for it, or the monitor is gone.
    Stop,
    /// The app is gone: nobody else gives the file its name.
    Orphan,
}

/// Loads the libraries that `build.rs` links on demand: a call into a missing
/// one would end the process. The error is `ERROR_MOD_NOT_FOUND`.
fn load_media_foundation() -> Result<()> {
    for library in [w!("mfplat.dll"), w!("mfreadwrite.dll")] {
        // SAFETY: loads a library of Windows, for as long as the process runs.
        unsafe { LoadLibraryExW(library, None, LOAD_LIBRARY_SEARCH_SYSTEM32)? };
    }
    Ok(())
}

/// Records until the app says stop. The file is complete when this returns.
pub fn run(job: &Job) -> Result<()> {
    load_media_foundation()?;
    // SAFETY: initializes COM and Media Foundation for this process, which
    // exits after this function.
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED)?;
        MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
    }
    // SAFETY: a handle owned by the wrapper, only to wait for the exit.
    let app = Handle(unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, job.app)? });
    let commands = command_window()?;
    let mut recorder = Recorder::new(job)?;
    let ended = recorder.run(app.0, || {
        // SAFETY: posts to the app's window; the handle is only a value.
        unsafe {
            let _ = PostMessageW(
                Some(HWND(job.window as *mut _)),
                STARTED,
                WPARAM(0),
                LPARAM(commands.0 as isize),
            );
        }
    });
    // Close the file also after an error: what was recorded counts.
    let has_begun = recorder.timeline.has_begun();
    let finished = recorder.finish();
    if matches!(ended, Ok(End::Orphan)) {
        if has_begun {
            super::publish(&job.file)?;
        } else {
            let _ = std::fs::remove_file(&job.file);
        }
    }
    ended.and(finished)
}

struct Recorder {
    screen: Screen,
    sound: Sound,
    encoder: Encoder,
    timeline: Timeline,
    pacer: Pacer,
    clock: SoundClock,
    timer: Handle,
    /// A frame to write, and when it is due.
    held: Option<(Frame, i64)>,
    /// When the last frame was captured.
    captured: i64,
    /// Where the last frame went, and when it was written.
    last: (i64, i64),
    /// When the output device was last checked.
    device_checked: i64,
    /// When the loop last turned.
    turned: i64,
}

impl Recorder {
    fn new(job: &Job) -> Result<Recorder> {
        let (device, context) = create_device(D3D_DRIVER_TYPE_HARDWARE).or_else(|err| {
            log!("no graphics card: {err}");
            create_device(D3D_DRIVER_TYPE_WARP)
        })?;
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        let mut mode = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        // SAFETY: queries the monitor that shows the recorded part.
        let monitor = unsafe {
            let corner = POINT {
                x: job.area.left,
                y: job.area.top,
            };
            let monitor = MonitorFromPoint(corner, MONITOR_DEFAULTTONEAREST);
            GetMonitorInfoW(monitor, (&raw mut info).cast()).ok()?;
            let name = PCWSTR(info.szDevice.as_ptr());
            // Without an answer, the rate stays 0: unknown.
            let _ = EnumDisplaySettingsW(name, ENUM_CURRENT_SETTINGS, &mut mode);
            monitor
        };
        let wanted = encoder::wanted_frames_per_second();
        let pacer = Pacer::new(mode.dmDisplayFrequency, wanted);
        let corner = info.monitorInfo.rcMonitor;
        let area = job.area.offset(-corner.left, -corner.top);
        let screen = Screen::start(&device, monitor, area, pacer.least())?;
        let (width, height) = screen.size();
        // The monitors changed since the selection was made.
        if area != area.intersect(Rect::new(0, 0, width as i32, height as i32)) {
            return Err(E_FAIL.into());
        }
        let source = Source {
            monitor: (width, height),
            area,
            frames_per_second: pacer.frames_per_second(),
        };
        // SAFETY: a timer owned by the wrapper. The high resolution kind
        // exists since Windows 10 1803.
        let timer = unsafe {
            CreateWaitableTimerExW(
                None,
                None,
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )?
        };
        Ok(Recorder {
            screen,
            sound: Sound::new()?,
            encoder: Encoder::create(&job.file, &device, &context, source)?,
            timeline: Timeline::default(),
            pacer,
            clock: SoundClock::default(),
            timer: Handle(timer),
            held: None,
            captured: 0,
            last: (-1, 0),
            device_checked: now(),
            turned: now(),
        })
    }

    /// The loop: it sleeps until there is a frame, sound, a command or
    /// something due. `started` runs once the first frame is written.
    fn run(&mut self, app: HANDLE, started: impl FnOnce()) -> Result<End> {
        let mut started = Some(started);
        keep_awake(true);
        loop {
            self.skip_sleep();
            if self.commands() == Some(End::Stop) || self.screen.has_ended() {
                return Ok(End::Stop);
            }
            self.follow_device();
            self.write_sound()?;
            self.write_frame()?;
            if self.timeline.has_begun() {
                if let Some(started) = started.take() {
                    started();
                }
            }
            if self.wait(app)? {
                return Ok(End::Orphan);
            }
        }
    }

    /// Leaves out the time in which the computer slept, instead of filling
    /// it with hours of silence.
    fn skip_sleep(&mut self) {
        let last = std::mem::replace(&mut self.turned, now());
        if self.turned - last > SLEPT {
            self.timeline.skip(last, self.turned);
        }
    }

    /// Handles the messages of the app.
    fn commands(&mut self) -> Option<End> {
        let mut msg = MSG::default();
        // SAFETY: the message pump of this thread.
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            match Command::from_message(msg.message) {
                Some(Command::Pause) => {
                    self.timeline.pause(now());
                    keep_awake(false);
                }
                Some(Command::Resume) => {
                    self.timeline.resume(now());
                    keep_awake(true);
                }
                Some(Command::Stop) => return Some(End::Stop),
                // SAFETY: as above.
                None => unsafe {
                    DispatchMessageW(&msg);
                },
            }
        }
        None
    }

    /// Looks for a new output device now and then: there is no event for it
    /// without implementing a COM interface.
    fn follow_device(&mut self) {
        let now = now();
        if now - self.device_checked >= DEVICE_CHECK {
            self.device_checked = now;
            self.sound.refresh();
        }
    }

    fn write_frame(&mut self) -> Result<()> {
        if let Some(frame) = self.screen.newest()? {
            let due = self.pacer.due(self.captured, frame.time);
            self.held = Some((frame, due));
        }
        let now = now();
        if let Some((frame, due)) = &mut self.held {
            if self.timeline.is_paused() || now < *due {
                return Ok(());
            }
            self.timeline.begin(now);
            let Some(at) = self.timeline.frame_at(frame.time) else {
                return Ok(());
            };
            let at = at.max(self.last.0 + 1);
            if self.encoder.frame(&frame.texture, at)? {
                self.last = (at, now);
                self.captured = frame.time;
                self.held = None;
            } else {
                *due = now + self.pacer.least();
            }
        } else if self.is_still(now) {
            let at = self.timeline.length(now).max(self.last.0 + 1);
            self.encoder.repeat(at)?;
            self.last = (at, now);
        }
        Ok(())
    }

    fn is_still(&self, now: i64) -> bool {
        self.timeline.has_begun() && !self.timeline.is_paused() && now - self.last.1 >= STILL
    }

    fn write_sound(&mut self) -> Result<()> {
        let (timeline, clock, encoder) = (&self.timeline, &mut self.clock, &self.encoder);
        self.sound.read(|time, frames, bytes| {
            let Some(at) = timeline.at(time.unwrap_or_else(now)) else {
                return Ok(());
            };
            let before = clock.position();
            let place = clock.place(at, frames);
            encoder.silence(place.silence, before)?;
            let end = clock.position();
            let kept = frames - place.skip;
            let at = end - duration(kept);
            match bytes {
                Some(bytes) => encoder.sound(&bytes[place.skip as usize * FRAME_BYTES..], at),
                None => encoder.silence(kept, at),
            }
        })?;
        self.fill_sound(self.timeline.length(now()) - SOUND_DELAY)
    }

    /// Writes silence where there was no sound until `until`.
    fn fill_sound(&mut self, until: i64) -> Result<()> {
        let before = self.clock.position();
        let silence = self.clock.fill(until);
        self.encoder.silence(silence, before)
    }

    /// Sleeps until there is something to do. `true` when the app is gone.
    fn wait(&self, app: HANDLE) -> Result<bool> {
        let due = match (&self.held, self.timeline.is_paused()) {
            (_, true) => None,
            (Some((_, due)), false) => Some(*due),
            (None, false) if self.timeline.has_begun() => Some(self.last.1 + STILL),
            (None, false) => None,
        };
        let handles = [app, self.screen.event(), self.sound.event(), self.timer.0];
        // SAFETY: waits on handles that live longer than the wait. A
        // negative time is relative; without one the timer is far away.
        let result = unsafe {
            let relative = due.map_or(-3600 * SECOND, |due| -(due - now()).max(1));
            SetWaitableTimer(self.timer.0, &relative, 0, None, None, false)?;
            MsgWaitForMultipleObjectsEx(Some(&handles), INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
        };
        Ok(result == WAIT_OBJECT_0)
    }

    /// Extends the last frame and the sound to the end, and closes the file.
    fn finish(mut self) -> Result<()> {
        let end = self.timeline.length(now());
        let sound = self.write_sound().and_then(|()| self.fill_sound(end));
        self.encoder.finish(end).and(sound)
    }
}
