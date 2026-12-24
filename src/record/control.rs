//! What the app knows about a recording and what comes next: paused or not,
//! ending or not, and how long it is. Pure logic.

use std::time::{Duration, Instant};

use super::Command;

/// What becomes of the video when it ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    Save,
    Discard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The process prepares the encoder; nothing is recorded yet.
    Starting,
    Recording,
    Paused,
    /// The file is being finished.
    Ending(Ending),
}

/// How to end the recording process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// Tell it to finish the file.
    Finish,
    /// There is nothing in the file yet: just end it.
    Kill,
}

#[derive(Debug, Default)]
pub struct Control {
    /// The first frame was written.
    started: bool,
    paused: bool,
    ending: Option<Ending>,
    /// Time recorded before the last pause, and when it went on.
    recorded: Duration,
    running: Option<Instant>,
}

impl Control {
    pub fn phase(&self) -> Phase {
        match self.ending {
            Some(ending) => Phase::Ending(ending),
            None if self.paused => Phase::Paused,
            None if self.started => Phase::Recording,
            None => Phase::Starting,
        }
    }

    pub fn has_started(&self) -> bool {
        self.started
    }

    /// The first frame was written. Returns what to tell the process: the
    /// user may have paused before it was ready.
    pub fn start(&mut self, now: Instant) -> Option<Command> {
        self.started = true;
        if self.paused {
            return Some(Command::Pause);
        }
        self.running = Some(now);
        None
    }

    /// Pauses, or goes on.
    pub fn toggle(&mut self, now: Instant) -> Option<Command> {
        if self.ending.is_some() {
            return None;
        }
        self.paused = !self.paused;
        if !self.started {
            return None;
        }
        if self.paused {
            self.recorded = self.length(now);
            self.running = None;
            Some(Command::Pause)
        } else {
            self.running = Some(now);
            Some(Command::Resume)
        }
    }

    /// Ends the recording. `None` when it is already ending.
    pub fn stop(&mut self, ending: Ending) -> Option<Stop> {
        if self.ending.is_some() {
            return None;
        }
        self.ending = Some(ending);
        Some(if self.started {
            Stop::Finish
        } else {
            Stop::Kill
        })
    }

    /// The length of the video.
    pub fn length(&self, now: Instant) -> Duration {
        self.recorded
            + self
                .running
                .map_or(Duration::ZERO, |at| now.saturating_duration_since(at))
    }
}

/// A length as players show it: `0:42`, `1:02:03`.
pub fn clock(length: Duration) -> String {
    let seconds = length.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn the_length_leaves_out_the_pauses() {
        let t = Instant::now();
        let mut control = Control::default();
        assert_eq!(control.phase(), Phase::Starting);
        assert_eq!(control.start(t), None);
        assert_eq!(control.phase(), Phase::Recording);
        assert_eq!(control.toggle(t + 3 * SECOND), Some(Command::Pause));
        assert_eq!(control.phase(), Phase::Paused);
        assert_eq!(control.length(t + 9 * SECOND), 3 * SECOND);
        assert_eq!(control.toggle(t + 10 * SECOND), Some(Command::Resume));
        assert_eq!(control.length(t + 12 * SECOND), 5 * SECOND);
    }

    #[test]
    fn a_pause_before_it_starts_is_not_lost() {
        let t = Instant::now();
        let mut control = Control::default();
        assert_eq!(control.toggle(t), None);
        assert_eq!(control.phase(), Phase::Paused);
        assert_eq!(control.start(t + SECOND), Some(Command::Pause));
        assert_eq!(control.length(t + 5 * SECOND), Duration::ZERO);
        assert_eq!(control.toggle(t + 5 * SECOND), Some(Command::Resume));
        assert_eq!(control.length(t + 6 * SECOND), SECOND);
    }

    #[test]
    fn it_ends_once() {
        let t = Instant::now();
        let mut control = Control::default();
        control.start(t);
        assert_eq!(control.stop(Ending::Discard), Some(Stop::Finish));
        assert_eq!(control.stop(Ending::Save), None);
        assert_eq!(control.toggle(t), None);
        assert_eq!(control.phase(), Phase::Ending(Ending::Discard));
        // Before the first frame there is no file to finish.
        assert_eq!(Control::default().stop(Ending::Save), Some(Stop::Kill));
    }

    #[test]
    fn lengths_read_like_in_a_player() {
        let clock = |s| clock(Duration::from_secs(s));
        assert_eq!(clock(0), "0:00");
        assert_eq!(clock(62), "1:02");
        assert_eq!(clock(3_723), "1:02:03");
    }
}
