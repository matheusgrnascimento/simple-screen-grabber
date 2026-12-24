//! A running recording as the app sees it: the process that records, the
//! line around the area, and the bar while it is paused.

use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Child, Command as Process};
use std::time::Instant;

use windows::core::{Error, Result, HRESULT};
use windows::Win32::Foundation::{
    ERROR_MOD_NOT_FOUND, HANDLE, HWND, LPARAM, LRESULT, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WNDPROC};

use super::bar::{Bar, Choice};
use super::border::Border;
use super::control::{clock, Control, Stop};
use super::{partial_file, publish, Command, Ending, Job, Phase, Target};
use crate::capture::Timestamp;
use crate::export::io_error;
use crate::fluent::{Color, Theme};
use crate::log;
use crate::paths;

/// How long the process may take to finish the file, in milliseconds.
pub const FINISH_MS: u32 = 10_000;

/// What became of a recording.
pub enum Outcome {
    Saved {
        path: PathBuf,
        /// It ended by itself: the monitor changed, or an error.
        early: bool,
    },
    /// Discarded, or nothing was recorded yet.
    Nothing,
    Failed(String),
}

pub struct Recording {
    process: Child,
    /// The window of the process that takes the commands.
    recorder: Option<HWND>,
    control: Control,
    target: Target,
    file: PathBuf,
    border: Option<Border>,
    bar: Option<Bar>,
}

impl Recording {
    /// Starts recording into `folder`. `host` gets [`super::STARTED`].
    pub fn start(
        host: HWND,
        target: Target,
        folder: &Path,
        time: Timestamp,
        theme: &Theme,
    ) -> Result<Recording> {
        std::fs::create_dir_all(folder).map_err(|e| io_error(&e))?;
        let job = Job {
            app: std::process::id(),
            window: host.0 as isize,
            area: target.area,
            file: partial_file(folder, &paths::base_name(time)),
        };
        let process = std::env::current_exe()
            .and_then(|exe| Process::new(exe).args(job.to_args()).spawn())
            .map_err(|e| io_error(&e))?;
        let mut recording = Recording {
            process,
            recorder: None,
            control: Control::default(),
            target,
            file: job.file,
            border: None,
            bar: None,
        };
        let color = recording.color(theme);
        let monitor = target.monitor;
        match Border::show(target.area, monitor.rect, monitor.scale, color) {
            Ok(border) => recording.border = border,
            Err(err) => log!("no line around the recording: {err}"),
        }
        Ok(recording)
    }

    pub fn phase(&self) -> Phase {
        self.control.phase()
    }

    /// Signaled when the process has ended: call [`Recording::ended`].
    pub fn handle(&self) -> HANDLE {
        HANDLE(self.process.as_raw_handle())
    }

    /// The color that shows the state, for the line and the tray icon.
    pub fn color(&self, theme: &Theme) -> Color {
        match self.phase() {
            Phase::Recording => theme.palette.recording,
            _ => theme.palette.text_disabled,
        }
    }

    /// The first frame was written; `recorder` takes the commands.
    pub fn started(&mut self, recorder: HWND, theme: &Theme) {
        self.recorder = Some(recorder);
        if let Some(command) = self.control.start(Instant::now()) {
            self.send(command);
        }
        self.show_state(theme);
    }

    /// Pauses and shows the bar, or goes on and closes it.
    pub fn toggle(&mut self, bar_proc: WNDPROC, theme: &Theme) {
        // First the command: the pause is wanted now.
        if let Some(command) = self.control.toggle(Instant::now()) {
            self.send(command);
        }
        self.bar = None;
        if self.phase() == Phase::Paused {
            let status = format!("Paused  {}", clock(self.control.length(Instant::now())));
            let scale = self.target.monitor.scale;
            match Bar::open(bar_proc, self.target.area, scale, status, theme) {
                Ok(bar) => self.bar = Some(bar),
                Err(err) => log!("recording bar not opened: {err}"),
            }
        }
        self.show_state(theme);
    }

    /// Ends the recording; its process exits soon after.
    pub fn stop(&mut self, ending: Ending) {
        self.bar = None;
        self.border = None;
        match self.control.stop(ending) {
            Some(Stop::Finish) => self.send(Command::Stop),
            Some(Stop::Kill) => self.give_up(),
            None => {}
        }
    }

    /// Ends the process at once. What is in the file stays usable.
    pub fn give_up(&mut self) {
        if let Err(err) = self.process.kill() {
            log!("recording process not ended: {err}");
        }
    }

    /// Saves the recording now, before the app exits.
    pub fn finish(mut self) -> Outcome {
        self.stop(Ending::Save);
        // SAFETY: waits for the process owned by this value.
        if unsafe { WaitForSingleObject(self.handle(), FINISH_MS) } != WAIT_OBJECT_0 {
            self.give_up();
        }
        self.ended()
    }

    /// The process has ended: gives the file its name, or deletes it.
    pub fn ended(mut self) -> Outcome {
        let code = self.process.wait().ok().and_then(|s| s.code());
        let code = code.unwrap_or_default();
        let phase = self.phase();
        let started = self.control.has_started();
        let discarded = phase == Phase::Ending(Ending::Discard);
        if discarded || !started || !has_video(&self.file) {
            let _ = std::fs::remove_file(&self.file);
            // Ended by the user before the first frame: not an error.
            let ended = !started && matches!(phase, Phase::Ending(_));
            return if discarded || ended {
                Outcome::Nothing
            } else {
                Outcome::Failed(describe(code))
            };
        }
        if code != 0 {
            log!("the recording ended with an error: {}", describe(code));
        }
        match publish(&self.file) {
            Ok(path) => Outcome::Saved {
                path,
                early: phase != Phase::Ending(Ending::Save),
            },
            Err(err) => Outcome::Failed(err.message()),
        }
    }

    pub fn set_theme(&mut self, theme: &Theme) {
        if let Some(bar) = &mut self.bar {
            bar.set_theme(theme);
        }
        self.show_state(theme);
    }

    /// Handles a message of the bar. `None` when `hwnd` is not the bar.
    pub fn bar_message(
        &mut self,
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> (Option<LRESULT>, Option<Choice>) {
        match self.bar.as_mut().filter(|bar| bar.hwnd() == hwnd) {
            Some(bar) => {
                let reply = bar.message(msg, wparam, lparam);
                (reply.result, reply.choice)
            }
            None => (None, None),
        }
    }

    fn show_state(&self, theme: &Theme) {
        if let Some(border) = &self.border {
            border.set_color(self.color(theme));
        }
    }

    fn send(&self, command: Command) {
        // SAFETY: posts to a window of the recording process; if that is
        // gone, posting fails.
        let sent = unsafe { PostMessageW(self.recorder, command.message(), WPARAM(0), LPARAM(0)) };
        if let Err(err) = sent {
            log!("recording process not reached: {err}");
        }
    }
}

/// Whether anything can be played: a file has only a header of 84 bytes until
/// its first piece is written.
fn has_video(file: &Path) -> bool {
    std::fs::metadata(file).is_ok_and(|m| m.len() > 1024)
}

/// The error in an exit code; Windows does not have a text for every one.
fn describe(code: i32) -> String {
    let code = HRESULT(code);
    if code == HRESULT::from_win32(ERROR_MOD_NOT_FOUND.0) {
        return "Windows needs the Media Feature Pack, one of its optional features.".into();
    }
    let message = Error::from_hresult(code).message();
    if message.is_empty() {
        format!("Error 0x{:08X}", code.0)
    } else {
        message
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_with_only_a_header_is_no_video() {
        let name = format!("simple-screen-grabber-{}.mp4", std::process::id());
        let file = std::env::temp_dir().join(name);
        assert!(!has_video(&file), "missing");
        std::fs::write(&file, [0; 84]).unwrap();
        assert!(!has_video(&file));
        std::fs::write(&file, [0; 9000]).unwrap();
        assert!(has_video(&file));
        std::fs::remove_file(&file).unwrap();
    }

    #[test]
    fn errors_have_a_text() {
        assert_eq!(describe(0xE0FF_1234_u32 as i32), "Error 0xE0FF1234");
        assert!(!describe(0x8007_0005_u32 as i32).is_empty());
        assert!(describe(0x8007_007E_u32 as i32).contains("Media Feature Pack"));
    }
}
