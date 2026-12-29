use std::{fs, io::Write, path::Path, time::Duration};
use tokio::time::Instant;

#[cfg(target_os = "macos")]
mod mac {
    use objc2::{
        rc::Retained,
        runtime::{NSObjectProtocol, ProtocolObject},
    };
    use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};

    pub(super) struct Activity(Retained<ProtocolObject<dyn NSObjectProtocol>>);

    impl Activity {
        pub(super) fn begin() -> Self {
            Self(
                NSProcessInfo::processInfo().beginActivityWithOptions_reason(
                    NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
                    &NSString::from_str("Collect proxy usage before queued events expire"),
                ),
            )
        }
    }

    impl Drop for Activity {
        fn drop(&mut self) {
            // SAFETY: this guard owns the token returned by beginActivity and ends it once.
            unsafe { NSProcessInfo::processInfo().endActivity(&self.0) }
        }
    }
}

const STALL_THRESHOLD: Duration = Duration::from_secs(30);
const MAX_LOG_BYTES: u64 = 1024 * 1024;

pub(super) struct CollectorMonitor<'a> {
    root: &'a Path,
    previous: Instant,
    #[cfg(target_os = "macos")]
    activity: Option<mac::Activity>,
}

impl<'a> CollectorMonitor<'a> {
    pub(super) fn new(root: &'a Path) -> Self {
        Self {
            root,
            previous: Instant::now(),
            #[cfg(target_os = "macos")]
            activity: None,
        }
    }

    pub(super) fn collecting(&mut self, _enabled: bool) {
        #[cfg(target_os = "macos")]
        if _enabled {
            self.activity.get_or_insert_with(mac::Activity::begin);
        } else {
            self.activity = None;
        }
    }

    pub(super) fn tick(&mut self) {
        let elapsed = self.previous.elapsed();
        self.previous = Instant::now();
        if elapsed >= STALL_THRESHOLD {
            self.log(&format!(
                "Collector resumed after a {}s loop delay",
                elapsed.as_secs()
            ));
        }
    }

    // Only log local event descriptions and counters. Server errors can include request bodies.
    pub(super) fn log(&self, event: &str) {
        let line = format!("{} {event}", chrono::Local::now().to_rfc3339());
        let write = || -> std::io::Result<()> {
            let path = self.root.join("collector.log");
            if fs::metadata(&path).is_ok_and(|m| m.len() >= MAX_LOG_BYTES) {
                fs::rename(&path, self.root.join("collector.log.1"))?;
            }
            let mut file = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)?;
            writeln!(file, "{line}")
        };
        if let Err(e) = write() {
            eprintln!("Usage collector log unavailable ({e}): {line}");
        }
    }
}

#[derive(Default)]
pub(super) struct Backfill {
    next: Option<Instant>,
    failures: u32,
}

impl Backfill {
    pub(super) fn connected() -> Self {
        Self {
            next: Some(Instant::now()),
            failures: 0,
        }
    }

    pub(super) fn due(&self) -> bool {
        self.next.is_some_and(|at| Instant::now() >= at)
    }

    pub(super) fn failed(&mut self) -> u64 {
        let delay = (2u64 << self.failures.min(4)).min(30);
        self.failures = self.failures.saturating_add(1);
        self.next = Some(Instant::now() + Duration::from_secs(delay));
        delay
    }

    pub(super) fn succeeded(&mut self, full: bool) {
        self.failures = 0;
        self.next = full.then(Instant::now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::tests::TempDir;

    #[test]
    fn retry_is_bounded_and_stops_after_draining_the_queue() {
        let mut state = Backfill::connected();
        assert!(state.due());
        for delay in [2, 4, 8, 16, 30, 30] {
            assert_eq!(state.failed(), delay);
            assert!(!state.due());
            state.next = Some(Instant::now() - Duration::from_secs(1));
            assert!(state.due());
        }
        state.succeeded(true);
        assert!(state.due());
        assert_eq!(state.failed(), 2);
        state.succeeded(false);
        assert!(!state.due());
        assert!(state.next.is_none());
    }

    #[test]
    fn delay_logging_ignores_normal_polls_and_rotates() {
        let dir = TempDir::new("collector-log");
        let mut monitor = CollectorMonitor::new(dir.path());
        let path = dir.path().join("collector.log");
        monitor.tick();
        assert!(!path.exists());
        fs::File::create(&path)
            .unwrap()
            .set_len(MAX_LOG_BYTES)
            .unwrap();
        monitor.previous -= STALL_THRESHOLD;
        monitor.tick();
        monitor.tick();
        assert_eq!(
            fs::metadata(dir.path().join("collector.log.1"))
                .unwrap()
                .len(),
            MAX_LOG_BYTES
        );
        let log = fs::read_to_string(path).unwrap();
        assert_eq!(log.lines().count(), 1);
        assert!(log.contains("loop delay"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn activity_tracks_collection_and_releases_on_stop() {
        let mut monitor = CollectorMonitor::new(Path::new("."));
        assert!(monitor.activity.is_none());
        monitor.collecting(true);
        monitor.collecting(true);
        assert!(monitor.activity.is_some());
        monitor.collecting(false);
        assert!(monitor.activity.is_none());
        monitor.collecting(true);
    }
}
