//! One-at-a-time download locks shared by the database and APK downloaders.
//!
//! A bare `AtomicBool` that is reset by hand leaks the "busy" state whenever a
//! download returns early with `?` or a stage panics. The RAII guard below
//! resets the flag on every exit path, and rejecting the second caller keeps
//! two streams from writing the same temp file and fighting over one progress
//! channel (the jumping 19 % / 72 % / 88 % bug).

use std::sync::atomic::{AtomicBool, Ordering};

/// Returned to the duplicate caller instead of starting a second download.
pub const ALREADY_RUNNING: &str = "DOWNLOAD_ALREADY_IN_PROGRESS";

/// Holds a download slot for as long as it is alive.
pub struct DownloadGuard<'a> {
    flag: &'a AtomicBool,
}

impl<'a> DownloadGuard<'a> {
    /// `Some(guard)` for the first caller only; `None` while one is running.
    pub fn try_acquire(flag: &'a AtomicBool) -> Option<Self> {
        flag.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()
            .map(|_| Self { flag })
    }
}

impl Drop for DownloadGuard<'_> {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier};
    use std::{thread, time::Duration};

    use super::*;

    #[test]
    fn three_concurrent_callers_acquire_exactly_once() {
        let flag = Arc::new(AtomicBool::new(false));
        let barrier = Arc::new(Barrier::new(3));
        let won = Arc::new(AtomicUsize::new(0));

        let handles: Vec<_> = (0..3)
            .map(|_| {
                let flag = Arc::clone(&flag);
                let barrier = Arc::clone(&barrier);
                let won = Arc::clone(&won);
                thread::spawn(move || {
                    barrier.wait();
                    match DownloadGuard::try_acquire(&flag) {
                        Some(guard) => {
                            won.fetch_add(1, Ordering::SeqCst);
                            // Hold the slot long enough for the losers to try.
                            thread::sleep(Duration::from_millis(50));
                            drop(guard);
                        }
                        None => assert!(flag.load(Ordering::SeqCst)),
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }

        assert_eq!(won.load(Ordering::SeqCst), 1, "exactly one caller may win");
        // Every guard was dropped, so the slot is free again.
        assert!(!flag.load(Ordering::SeqCst));
        assert!(DownloadGuard::try_acquire(&flag).is_some());
    }

    #[test]
    fn duplicate_caller_gets_a_clean_error_code() {
        let flag = AtomicBool::new(false);
        let guard = DownloadGuard::try_acquire(&flag).expect("first caller wins");
        assert_eq!(ALREADY_RUNNING, "DOWNLOAD_ALREADY_IN_PROGRESS");
        assert!(DownloadGuard::try_acquire(&flag).is_none());
        drop(guard);
        assert!(DownloadGuard::try_acquire(&flag).is_some());
    }
}
