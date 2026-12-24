//! Recording a part of the screen, with the sound of the computer.
//!
//! The recording runs in a second process of the same executable
//! (`recorder.rs`), only while it lasts: the graphics driver and the encoder
//! take about 100 MB, which go away with it, and the app stays as small as
//! before. The app shows what is going on and tells that process what to do.

mod bar;
mod border;
mod control;
mod encoder;
mod recorder;
mod screen;
mod session;
mod sound;
mod timeline;

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use windows::Win32::UI::WindowsAndMessaging::WM_APP;

use crate::capture::Monitor;
use crate::export;
use crate::geometry::Rect;

pub use bar::Choice;
pub use control::{Ending, Phase};
pub use recorder::run;
pub use session::{Outcome, Recording, FINISH_MS};

/// Sent to the app's window once the first frame is written; `lparam` is
/// the window that takes [`Command`]s.
pub const STARTED: u32 = WM_APP + 5;

/// The option that starts the recording process.
const OPTION: &str = "--record";
/// Ends the name of a recording that is not finished.
const PARTIAL: &str = ".partial.mp4";
/// The smallest side of a recording: encoders refuse less.
const MIN_SIDE: i32 = 64;

/// What the app tells the recording process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Pause,
    Resume,
    Stop,
}

impl Command {
    fn message(self) -> u32 {
        WM_APP
            + match self {
                Command::Pause => 1,
                Command::Resume => 2,
                Command::Stop => 3,
            }
    }

    fn from_message(message: u32) -> Option<Command> {
        [Command::Pause, Command::Resume, Command::Stop]
            .into_iter()
            .find(|c| c.message() == message)
    }
}

/// What the recording process needs to know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    /// The process id of the app and its window for messages.
    pub app: u32,
    pub window: isize,
    /// The recorded part, in desktop coordinates.
    pub area: Rect,
    /// The unfinished file.
    pub file: PathBuf,
}

impl Job {
    /// The command line that starts the process.
    pub fn to_args(&self) -> Vec<OsString> {
        let r = self.area;
        let numbers = [r.left, r.top, r.right, r.bottom].map(|n| n.to_string());
        let mut args = vec![OPTION.into(), self.app.to_string().into()];
        args.push(self.window.to_string().into());
        args.extend(numbers.map(OsString::from));
        args.push(self.file.clone().into());
        args
    }

    /// The job in a command line (without the executable), if it is one.
    pub fn from_args(mut args: impl Iterator<Item = OsString>) -> Option<Job> {
        if args.next()? != OsStr::new(OPTION) {
            return None;
        }
        let mut number = || args.next()?.to_str()?.parse::<i64>().ok();
        let (app, window) = (number()?, number()?);
        let mut side = || i32::try_from(number()?).ok();
        let area = Rect::new(side()?, side()?, side()?, side()?);
        Some(Job {
            app: u32::try_from(app).ok()?,
            window: window as isize,
            area,
            file: args.next()?.into(),
        })
    }
}

/// What to record: a part of a monitor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Target {
    pub area: Rect,
    pub monitor: Monitor,
}

/// What to record for `selection`: video covers one monitor (the one with
/// most of the selection) and has even sides, and encoders need a minimum
/// size.
pub fn target(selection: Rect, monitors: &[Monitor]) -> Option<Target> {
    let shared = |m: &Monitor| {
        let r = m.rect.intersect(selection);
        i64::from(r.width()) * i64::from(r.height())
    };
    let monitor = *monitors.iter().max_by_key(|m| shared(m))?;
    let r = monitor.rect.intersect(selection);
    if r.is_empty() {
        return None;
    }
    let side = |length: i32| (length & !1).max(MIN_SIDE);
    let sized = Rect::new(
        r.left,
        r.top,
        r.left + side(r.width()),
        r.top + side(r.height()),
    );
    Some(Target {
        area: sized.moved_inside(monitor.rect),
        monitor,
    })
}

/// The unfinished file of a recording with this name.
pub fn partial_file(folder: &Path, name: &str) -> PathBuf {
    folder.join(format!("{name}{PARTIAL}"))
}

/// Gives a finished recording its name, without overwriting any file.
pub fn publish(partial: &Path) -> windows::core::Result<PathBuf> {
    let name = partial
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = name.strip_suffix(PARTIAL).unwrap_or(&name).to_owned();
    export::publish(partial, |attempt| {
        crate::paths::numbered(&name, attempt, "mp4")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_job_survives_the_command_line() {
        let job = Job {
            app: 1234,
            window: -98_765,
            area: Rect::new(-1920, 0, -960, 540),
            file: PathBuf::from(r"C:\My videos\2026-12-24_10-00-00.partial.mp4"),
        };
        assert_eq!(Job::from_args(job.to_args().into_iter()), Some(job));
        let other = ["--settings", "1", "2"].map(OsString::from);
        assert_eq!(Job::from_args(other.into_iter()), None);
        let cut = ["--record", "1", "2", "x"].map(OsString::from);
        assert_eq!(Job::from_args(cut.into_iter()), None);
    }

    #[test]
    fn commands_survive_the_message() {
        for command in [Command::Pause, Command::Resume, Command::Stop] {
            assert_eq!(Command::from_message(command.message()), Some(command));
        }
        assert_eq!(Command::from_message(STARTED), None);
    }

    #[test]
    fn the_area_is_on_one_monitor_with_even_sides() {
        let monitor = |rect| Monitor { rect, scale: 1.0 };
        let monitors = [
            monitor(Rect::new(0, 0, 1920, 1080)),
            monitor(Rect::new(1920, 0, 4480, 1440)),
        ];
        let area = |l, t, r, b| target(Rect::new(l, t, r, b), &monitors).map(|t| t.area);
        assert_eq!(
            area(100, 100, 501, 401),
            Some(Rect::new(100, 100, 500, 400))
        );
        // Across both monitors: the one with most of it.
        assert_eq!(
            area(1820, 100, 2420, 400),
            Some(Rect::new(1920, 100, 2420, 400))
        );
        // Tiny: grown to what encoders take, and kept on the monitor.
        assert_eq!(
            area(1900, 1070, 1910, 1075),
            Some(Rect::new(1856, 1016, 1920, 1080))
        );
        assert_eq!(area(5000, 0, 5100, 100), None);
        // On a monitor with an odd size, still even.
        let odd = [monitor(Rect::new(0, 0, 1367, 769))];
        let all = target(odd[0].rect, &odd).map(|t| t.area);
        assert_eq!(all, Some(Rect::new(0, 0, 1366, 768)));
    }
}
