//! What the computer plays (never the microphone), from the default output
//! device through WASAPI loopback.

use windows::core::Result;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX, WAVE_FORMAT_PCM,
};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};
use windows::Win32::System::Threading::CreateEventW;

use super::timeline::{SAMPLE_RATE, SECOND};
use crate::log;
use crate::win::Handle;

pub const CHANNELS: u32 = 2;
/// Bytes of a frame: 16 bits per channel.
pub const FRAME_BYTES: usize = 2 * CHANNELS as usize;

/// The sound of the default output device, which may change or be missing.
pub struct Sound {
    devices: IMMDeviceEnumerator,
    event: Handle,
    stream: Option<Stream>,
}

/// An open device. Stops on drop.
struct Stream {
    /// The id of the device, to notice when the default changes.
    device: String,
    client: IAudioClient,
    capture: IAudioCaptureClient,
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: stops the stream owned by this value.
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

impl Sound {
    pub fn new() -> Result<Sound> {
        // SAFETY: creates COM objects and an event owned by the result.
        let mut sound = unsafe {
            Sound {
                devices: CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?,
                event: Handle(CreateEventW(None, false, false, None)?),
                stream: None,
            }
        };
        sound.refresh();
        Ok(sound)
    }

    /// Signaled when there is sound to read.
    pub fn event(&self) -> HANDLE {
        self.event.0
    }

    /// Follows the default device: headphones plugged in, a speaker gone.
    pub fn refresh(&mut self) {
        // SAFETY: a plain query.
        let device = unsafe { self.devices.GetDefaultAudioEndpoint(eRender, eConsole) };
        let Ok(device) = device else {
            self.stream = None;
            return;
        };
        let id = device_id(&device);
        if self.stream.as_ref().is_some_and(|s| s.device == id) {
            return;
        }
        self.stream = None;
        match Stream::open(&device, id, self.event.0) {
            Ok(stream) => self.stream = Some(stream),
            Err(err) => log!("no sound from the output device: {err}"),
        }
    }

    /// Reads the sound that is ready. `packet` gets the time of its first
    /// frame, the number of frames and their bytes, or `None` for silence.
    pub fn read(
        &mut self,
        mut packet: impl FnMut(Option<i64>, i64, Option<&[u8]>) -> Result<()>,
    ) -> Result<()> {
        let Some(stream) = &self.stream else {
            return Ok(());
        };
        loop {
            let (mut data, mut frames, mut flags, mut time) = (std::ptr::null_mut(), 0, 0, 0);
            // SAFETY: the out parameters are valid for the call.
            let read = unsafe {
                stream.capture.GetNextPacketSize().and_then(|size| {
                    if size == 0 {
                        return Ok(false);
                    }
                    stream
                        .capture
                        .GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut time))
                        .map(|()| true)
                })
            };
            match read {
                Ok(true) if frames > 0 => {}
                Ok(_) => return Ok(()),
                Err(err) => {
                    // The device is gone; `refresh` finds the next one.
                    log!("sound stopped: {err}");
                    self.stream = None;
                    return Ok(());
                }
            }
            let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
            let stamped = flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == 0;
            // SAFETY: the buffer holds `frames` frames of the format set in
            // `Stream::open` until ReleaseBuffer.
            let bytes = (!silent && !data.is_null()).then(|| unsafe {
                std::slice::from_raw_parts(data, frames as usize * FRAME_BYTES)
            });
            let result = packet(stamped.then_some(time as i64), i64::from(frames), bytes);
            // SAFETY: gives back the buffer obtained above.
            unsafe { stream.capture.ReleaseBuffer(frames)? };
            result?;
        }
    }
}

fn device_id(device: &IMMDevice) -> String {
    // SAFETY: the returned string is copied, then freed as required.
    unsafe {
        let Ok(id) = device.GetId() else {
            return String::new();
        };
        let text = id.to_string().unwrap_or_default();
        CoTaskMemFree(Some(id.0.cast_const().cast()));
        text
    }
}

impl Stream {
    fn open(device: &IMMDevice, id: String, event: HANDLE) -> Result<Stream> {
        // Windows converts from the format of the device.
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: CHANNELS as u16,
            nSamplesPerSec: SAMPLE_RATE as u32,
            nAvgBytesPerSec: SAMPLE_RATE as u32 * FRAME_BYTES as u32,
            nBlockAlign: FRAME_BYTES as u16,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        // SAFETY: COM calls on a live device with an initialized format; the
        // event outlives the stream.
        unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK
                    | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                // Room for a second, in case the encoder keeps this busy.
                SECOND,
                0,
                &format,
                None,
            )?;
            client.SetEventHandle(event)?;
            let capture: IAudioCaptureClient = client.GetService()?;
            client.Start()?;
            Ok(Stream {
                device: id,
                client,
                capture,
            })
        }
    }
}
