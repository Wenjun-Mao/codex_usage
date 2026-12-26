//! Independent deadlines on the capture worker. An idle pass never becomes a
//! flight: a manual request always starts or joins an actual capture.
use super::{Agent, Flight, Reply, State};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
    time::{Duration, Instant},
};

#[cfg(test)]
#[path = "idle_tests.rs"]
mod worker_tests;

const IMAGE_WAIT: Duration = Duration::from_secs(3);
const AUDIO_WAIT: Duration = Duration::from_millis(100);
const MIB: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Pass {
    Images,
    Audio(u64),
}

pub(super) struct Idle {
    images: Option<Instant>,
    audio: Option<Instant>,
    budget: u64,
}

impl Default for Idle {
    fn default() -> Self {
        Self {
            images: None,
            audio: None,
            budget: 16 * MIB,
        }
    }
}

impl Idle {
    pub(super) fn arm(&mut self, now: Instant, images: bool, audio: bool) {
        self.images = images.then(|| now + IMAGE_WAIT);
        self.audio = audio.then(|| now + AUDIO_WAIT);
    }

    fn next(&self) -> Option<(Instant, Pass)> {
        self.images
            .map(|at| (at, Pass::Images))
            .into_iter()
            .chain(self.audio.map(|at| (at, Pass::Audio(self.budget))))
            .min_by_key(|(at, _)| *at)
    }

    fn finish(&mut self, pass: Pass, more: bool, now: Instant, elapsed: Duration) {
        match pass {
            Pass::Images => self.images = more.then(|| now + IMAGE_WAIT),
            Pass::Audio(bytes) => {
                // Include writer admission and publication in the wall budget.
                // Slow storage gets smaller reads and more time between them.
                self.budget = match elapsed.as_millis() {
                    0..100 => (bytes * 2).min(64 * MIB),
                    100..=200 => bytes,
                    _ => (bytes / 2).max(8 * MIB),
                };
                let wait = elapsed.clamp(AUDIO_WAIT, Duration::from_millis(300));
                self.audio = more.then(|| now + wait);
            }
        }
    }
}

impl State {
    fn can_resume(&self, now: Instant) -> bool {
        // The runtime tick owns scheduled flights. Don't start another pass
        // between the monotonic deadline and its tick.
        self.active.is_none() && self.idle.is_some() && self.next.is_some_and(|at| at > now)
    }
}

impl Agent {
    pub(super) fn wait_for_capture(&self, once: bool) -> Option<Arc<Flight>> {
        let mut s = self.state();
        loop {
            if self.stopped() {
                if let Some(job) = s.active.take() {
                    job.complete(Reply::error(503, "collector stopping"));
                }
                return None;
            }
            if let Some(flight) = s.active.clone() {
                // Disabling during capture or recovery revokes this grant.
                // Re-enabling alone never resurrects it.
                s.idle = (!once
                    && s.settings.capture_interval_minutes.is_some()
                    && s.settings.codex_home == self.home)
                    .then(Idle::default);
                return Some(flight);
            }
            let now = Instant::now();
            if s.can_resume(now)
                && let Some((at, pass)) = s.idle.as_ref().and_then(Idle::next)
            {
                if at > now {
                    s = self.work.wait_timeout(s, at - now).unwrap().0;
                    continue;
                }
                drop(s);
                let more = self.resume(pass);
                s = self.state();
                s.completed = s.completed.wrapping_add(1);
                if let Some(idle) = &mut s.idle {
                    let end = Instant::now();
                    idle.finish(pass, more, end, end - now);
                }
            } else {
                s = self.work.wait(s).unwrap();
            }
        }
    }

    fn resume(&self, pass: Pass) -> bool {
        let should_yield = || self.stopped() || !self.state().can_resume(Instant::now());
        let result = catch_unwind(AssertUnwindSafe(|| {
            if should_yield() {
                return Ok(false);
            }
            self.owner.verify()?;
            match pass {
                Pass::Images => self.backend.resume_images(&self.home),
                Pass::Audio(bytes) => self.backend.resume_audio(&self.home, bytes, &should_yield),
            }
        }));
        matches!(result, Ok(Ok(true)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_budget_and_wait_follow_wall_time_with_hard_limits() {
        let mut idle = Idle::default();
        let now = Instant::now();
        idle.arm(now, false, true);
        assert_eq!(idle.next(), Some((now + AUDIO_WAIT, Pass::Audio(16 * MIB))));
        for (ms, mib, wait) in [
            (0, 32, 100),
            (99, 64, 100),
            (50, 64, 100),
            (100, 64, 100),
            (150, 64, 150),
            (200, 64, 200),
            (201, 32, 201),
            (300, 16, 300),
            (500, 8, 300),
            (700, 8, 300),
        ] {
            let (at, pass) = idle.next().unwrap();
            let elapsed = Duration::from_millis(ms);
            let end = at + elapsed;
            idle.finish(pass, true, end, elapsed);
            assert_eq!(
                idle.next(),
                Some((end + Duration::from_millis(wait), Pass::Audio(mib * MIB)))
            );
        }
    }

    #[test]
    fn busy_audio_never_postpones_images_and_each_queue_retires_independently() {
        let start = Instant::now();
        let mut idle = Idle::default();
        idle.arm(start, true, true);
        for n in 1..=2 {
            let deadline = start + n * IMAGE_WAIT;
            while let Some((at, pass @ Pass::Audio(_))) = idle.next() {
                assert!(at < deadline);
                idle.finish(pass, true, at, Duration::ZERO);
            }
            assert_eq!(idle.next(), Some((deadline, Pass::Images)));
            idle.finish(Pass::Images, n == 1, deadline, Duration::ZERO);
        }
        let (at, audio) = idle.next().unwrap();
        assert!(matches!(audio, Pass::Audio(_)));
        idle.finish(audio, false, at, Duration::ZERO);
        assert_eq!(idle.next(), None);
        idle.arm(start, true, true);
        let (at, audio) = idle.next().unwrap();
        idle.finish(audio, false, at, Duration::ZERO);
        assert_eq!(idle.next(), Some((start + IMAGE_WAIT, Pass::Images)));
    }
}
