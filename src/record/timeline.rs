//! The clock of a recording: where frames and sound go in the video, whose
//! time stops while the recording is paused. Pure logic. Times are in units
//! of 100 ns, as Windows stamps frames and sound.

pub const SECOND: i64 = 10_000_000;
/// Sound is recorded at this rate, in frames (one value per channel).
pub const SAMPLE_RATE: i64 = 48_000;

/// How long `frames` of sound take.
pub fn duration(frames: i64) -> i64 {
    frames * SECOND / SAMPLE_RATE
}

/// Frames of sound by which it may be off before it is moved back in step
/// (40 ms, below what one notices). Correcting less would be heard more.
const SLACK: i64 = SAMPLE_RATE / 25;

/// Maps the time of the computer to the time of the video.
#[derive(Debug, Default)]
pub struct Timeline {
    start: Option<i64>,
    paused_at: Option<i64>,
    resumed_at: i64,
    /// How long the recording was paused, in all.
    skipped: i64,
}

impl Timeline {
    /// The first frame is written now: the video starts here.
    pub fn begin(&mut self, now: i64) {
        self.start.get_or_insert(now);
    }

    pub fn has_begun(&self) -> bool {
        self.start.is_some()
    }

    pub fn is_paused(&self) -> bool {
        self.paused_at.is_some()
    }

    pub fn pause(&mut self, now: i64) {
        self.paused_at.get_or_insert(now);
    }

    pub fn resume(&mut self, now: i64) {
        if let Some(paused_at) = self.paused_at.take() {
            if self.has_begun() {
                self.skipped += now - paused_at;
            }
            self.resumed_at = now;
        }
    }

    /// Leaves out the time in which the computer slept.
    pub fn skip(&mut self, from: i64, to: i64) {
        if !self.is_paused() {
            self.pause(from);
            self.resume(to);
        }
    }

    /// Where something that happened at `time` goes in the video. `None`
    /// before it starts and while it is paused.
    pub fn at(&self, time: i64) -> Option<i64> {
        let start = self.start?;
        let paused = self.paused_at.is_some_and(|paused_at| time >= paused_at);
        if paused || time < start || time < self.resumed_at {
            return None;
        }
        Some(time - start - self.skipped)
    }

    /// Where a frame captured at `time` goes. One from before the video or
    /// from a pause is what the screen still shows when that ends.
    pub fn frame_at(&self, time: i64) -> Option<i64> {
        self.at(time.max(self.resumed_at).max(self.start?))
    }

    /// How long the video is at `now`.
    pub fn length(&self, now: i64) -> i64 {
        let now = self.paused_at.map_or(now, |paused_at| paused_at.min(now));
        self.start
            .map_or(0, |start| (now - start - self.skipped).max(0))
    }
}

/// Chooses the frames to record. A monitor shows its frames at a fixed rate;
/// taking one of every few of them, always as many, keeps motion even. A
/// rate that does not divide it would alternate short and long frames.
#[derive(Clone, Copy, Debug)]
pub struct Pacer {
    /// The time between two frames of the monitor.
    refresh: i64,
    /// One of how many frames is recorded.
    every: i64,
}

impl Pacer {
    /// For a monitor of `refresh_rate` Hz, as close as possible to `wanted`
    /// frames per second.
    pub fn new(refresh_rate: u32, wanted: u32) -> Pacer {
        // Windows reports 0 or 1 for "the default of the hardware".
        let rate = if refresh_rate > 1 { refresh_rate } else { 60 };
        let wanted = wanted.max(1);
        Pacer {
            refresh: SECOND / i64::from(rate),
            every: i64::from(((rate + wanted / 2) / wanted).max(1)),
        }
    }

    /// The resulting rate.
    pub fn frames_per_second(&self) -> u32 {
        let step = self.refresh * self.every;
        ((SECOND + step / 2) / step) as u32
    }

    /// The least time between two recorded frames: half a frame of the
    /// monitor less than the exact one, for times that wander.
    pub fn least(&self) -> i64 {
        self.refresh * self.every - self.refresh / 2
    }

    /// When to record a frame captured at `time`, after one captured at
    /// `last`: at once, or, when it came too early, once no better one can
    /// follow.
    pub fn due(&self, last: i64, time: i64) -> i64 {
        if time - last >= self.least() {
            time
        } else {
            last + self.refresh * (self.every + 1)
        }
    }
}

/// How a packet of sound joins what was written: frames of silence before
/// it, and frames to leave out at its start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub silence: i64,
    pub skip: i64,
}

/// Keeps the sound in step with the video. Windows gives no sound at all
/// while nothing plays, and its clock is not the clock of the frames.
#[derive(Debug, Default)]
pub struct SoundClock {
    /// Frames of sound written.
    written: i64,
    /// The last thing written was sound, which the next packet continues.
    playing: bool,
}

impl SoundClock {
    /// Where the next frame of sound goes in the video.
    pub fn position(&self) -> i64 {
        duration(self.written)
    }

    /// Joins a packet of `frames` that belongs at `at`.
    pub fn place(&mut self, at: i64, frames: i64) -> Place {
        let gap = at * SAMPLE_RATE / SECOND - self.written;
        let slack = if self.playing { SLACK } else { 0 };
        let place = Place {
            silence: if gap > slack { gap } else { 0 },
            skip: if gap < -slack { (-gap).min(frames) } else { 0 },
        };
        self.playing = true;
        self.written += place.silence + frames - place.skip;
        place
    }

    /// The frames of silence that bring the sound up to `until`.
    pub fn fill(&mut self, until: i64) -> i64 {
        let gap = until * SAMPLE_RATE / SECOND - self.written;
        if gap <= 0 {
            return 0;
        }
        self.playing = false;
        self.written += gap;
        gap
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: i64 = SECOND / 1000;

    #[test]
    fn the_video_stops_while_paused() {
        let mut t = Timeline::default();
        assert_eq!(t.at(5 * SECOND), None);
        t.begin(10 * SECOND);
        assert_eq!(t.at(9 * SECOND), None, "before the first frame");
        assert_eq!(t.at(12 * SECOND), Some(2 * SECOND));
        t.pause(13 * SECOND);
        assert_eq!(t.at(12 * SECOND), Some(2 * SECOND), "read late");
        assert_eq!(t.at(14 * SECOND), None);
        assert_eq!(t.length(20 * SECOND), 3 * SECOND);
        t.resume(23 * SECOND);
        // It goes on exactly where it stopped.
        assert_eq!(t.at(23 * SECOND), Some(3 * SECOND));
        assert_eq!(t.at(22 * SECOND), None, "sound of the pause");
        assert_eq!(t.length(24 * SECOND), 4 * SECOND);
        // A second pause adds up.
        t.pause(24 * SECOND);
        t.resume(30 * SECOND);
        assert_eq!(t.at(31 * SECOND), Some(5 * SECOND));
    }

    #[test]
    fn a_change_during_the_pause_shows_when_it_ends() {
        let mut t = Timeline::default();
        t.begin(0);
        t.pause(2 * SECOND);
        assert_eq!(t.frame_at(3 * SECOND), None);
        t.resume(5 * SECOND);
        assert_eq!(t.frame_at(3 * SECOND), Some(2 * SECOND));
        assert_eq!(t.frame_at(6 * SECOND), Some(3 * SECOND));
    }

    #[test]
    fn the_first_frame_may_be_older_than_the_video() {
        let mut t = Timeline::default();
        assert_eq!(t.frame_at(SECOND), None);
        t.begin(2 * SECOND);
        assert_eq!(t.frame_at(SECOND), Some(0));
        assert_eq!(t.at(SECOND), None, "sound from before it");
    }

    #[test]
    fn pausing_twice_and_resuming_without_a_pause_change_nothing() {
        let mut t = Timeline::default();
        t.begin(0);
        t.resume(SECOND);
        assert_eq!(t.at(2 * SECOND), Some(2 * SECOND));
        t.pause(2 * SECOND);
        t.pause(3 * SECOND);
        assert_eq!(t.length(9 * SECOND), 2 * SECOND);
        // Before the first frame there is nothing to leave out.
        let mut t = Timeline::default();
        t.pause(SECOND);
        t.resume(5 * SECOND);
        t.begin(6 * SECOND);
        assert_eq!(t.at(7 * SECOND), Some(SECOND));
    }

    #[test]
    fn sleep_is_left_out() {
        let mut t = Timeline::default();
        t.begin(0);
        t.skip(2 * SECOND, 3_600 * SECOND);
        assert_eq!(t.length(3_601 * SECOND), 3 * SECOND);
        // A pause around it already leaves it out.
        t.pause(3_601 * SECOND);
        t.skip(3_602 * SECOND, 7_200 * SECOND);
        t.resume(7_201 * SECOND);
        assert_eq!(t.length(7_202 * SECOND), 4 * SECOND);
    }

    /// The times of the frames recorded from a monitor that always changes.
    fn recorded(refresh_rate: u32, wanted: u32) -> Vec<i64> {
        let pacer = Pacer::new(refresh_rate, wanted);
        let mut times = vec![0];
        for i in 1..i64::from(refresh_rate) * 3 {
            // The times of real frames wander a little.
            let time = i * SECOND / i64::from(refresh_rate) + (i % 3 - 1) * MS / 4;
            if pacer.due(times[times.len() - 1], time) <= time {
                times.push(time);
            }
        }
        times
    }

    #[test]
    fn motion_is_even_on_every_monitor() {
        for (refresh_rate, wanted, expected) in [
            (60, 60, 60),
            (75, 60, 75),
            (120, 60, 60),
            (144, 60, 72),
            (159, 60, 53),
            (240, 60, 60),
            (60, 30, 30),
            (159, 30, 32),
        ] {
            let pacer = Pacer::new(refresh_rate, wanted);
            assert_eq!(pacer.frames_per_second(), expected, "{refresh_rate} Hz");
            let times = recorded(refresh_rate, wanted);
            let steps: Vec<i64> = times.windows(2).map(|t| t[1] - t[0]).collect();
            let exact = pacer.refresh * pacer.every;
            assert!(steps.iter().all(|step| (step - exact).abs() < MS));
        }
        assert_eq!(Pacer::new(0, 60).frames_per_second(), 60, "unknown");
    }

    #[test]
    fn the_last_change_shows_also_when_it_came_early() {
        let pacer = Pacer::new(120, 60);
        let early = SECOND / 120;
        let due = pacer.due(0, early);
        assert!(due > SECOND / 60, "a better frame may follow");
        assert!(due <= SECOND / 40);
        // After a still screen, at once.
        assert_eq!(pacer.due(0, SECOND), SECOND);
    }

    #[test]
    fn sound_starts_where_it_belongs() {
        let mut clock = SoundClock::default();
        let place = clock.place(500 * MS, 480);
        assert_eq!((place.silence, place.skip), (24_000, 0));
        assert_eq!(clock.position(), 510 * MS);
        // The next packets follow, also when their stamps wander a little.
        assert_eq!(clock.place(515 * MS, 480), Place::default());
        assert_eq!(clock.place(512 * MS, 480), Place::default());
    }

    #[test]
    fn sound_gets_back_in_step() {
        let mut clock = SoundClock::default();
        clock.place(0, 48_000);
        // 50 ms of sound were lost.
        assert_eq!(clock.place(1050 * MS, 480).silence, 2_400);
        // The device runs fast: a packet comes 50 ms too early.
        let place = clock.place(1010 * MS, 480);
        assert_eq!((place.silence, place.skip), (0, 480));
        assert_eq!(clock.position(), 1060 * MS);
    }

    #[test]
    fn silence_fills_the_time_without_sound() {
        let mut clock = SoundClock::default();
        assert_eq!(clock.fill(2 * SECOND), 96_000);
        assert_eq!(clock.fill(SECOND), 0);
        // Sound that comes after the silence is aligned exactly.
        assert_eq!(clock.place(2 * SECOND + 10 * MS, 480).silence, 480);
        // A late packet loses only what was already filled.
        clock.fill(3 * SECOND);
        assert_eq!(clock.place(2995 * MS, 480).skip, 240);
    }
}
