//! The Free up page's disk scan and Trash move on the AppKit side: background jobs the main
//! thread polls, like the folder-size scan.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use super::*;
use crate::cleanup::{self, Activity, Item, Moved};

pub(super) enum CleanupJob {
    Scan {
        job: Job<Vec<Item>>,
        cancel: Arc<AtomicBool>,
        progress: Arc<AtomicU64>,
    },
    Trash(Job<Moved>),
}

fn activity(home: &std::path::Path, running: Vec<String>) -> Activity {
    Activity {
        running,
        open: platform::open_files(home).ok(),
    }
}

impl Controller {
    fn running_ids(&self) -> Vec<String> {
        self.running_apps()
            .into_iter()
            .filter_map(|a| a.bundle_id)
            .collect()
    }

    pub(super) fn start_cleanup_scan(&self, now: u64) {
        if self.ivars().cleanup.borrow().is_some() {
            return;
        }
        let home = {
            let mut monitor = self.ivars().monitor.borrow_mut();
            if !monitor.cleanup_mut().begin_scan(now) {
                return;
            }
            monitor.cleanup().home().to_path_buf()
        };
        let running = self.running_ids();
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(AtomicU64::new(0));
        let (stop, count) = (Arc::clone(&cancel), Arc::clone(&progress));
        let job = Job::spawn("hostwatch-cleanup", move || {
            let activity = activity(&home, running);
            cleanup::scan(&home, &activity, cleanup::BUDGET, &stop, &count)
        });
        match job {
            Ok(job) => {
                *self.ivars().cleanup.borrow_mut() = Some(CleanupJob::Scan {
                    job,
                    cancel,
                    progress,
                });
                self.poll_jobs();
            }
            Err(_) => self
                .ivars()
                .monitor
                .borrow_mut()
                .cleanup_mut()
                .scanned(Vec::new(), now),
        }
    }

    pub(super) fn cancel_cleanup(&self) {
        if let Some(CleanupJob::Scan { cancel, .. }) = self.ivars().cleanup.borrow().as_ref() {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    pub(super) fn trash_selected(&self, now: u64) {
        if self.ivars().cleanup.borrow().is_some() {
            return;
        }
        let (home, chosen) = {
            let mut monitor = self.ivars().monitor.borrow_mut();
            let chosen = monitor.cleanup_mut().begin_trash(now);
            (monitor.cleanup().home().to_path_buf(), chosen)
        };
        if chosen.is_empty() {
            return;
        }
        let running = self.running_ids();
        let job = Job::spawn("hostwatch-trash", move || {
            // Read again: an app may have opened since the scan.
            let activity = activity(&home, running);
            cleanup::move_to_trash(&home, &chosen, &activity, platform::trash)
        });
        match job {
            Ok(job) => {
                *self.ivars().cleanup.borrow_mut() = Some(CleanupJob::Trash(job));
                self.poll_jobs();
            }
            Err(error) => self.ivars().monitor.borrow_mut().cleanup_mut().trashed(
                Moved {
                    failed: vec![(String::new(), error.to_string())],
                    ..Moved::default()
                },
                now,
            ),
        }
    }

    /// Applies a finished scan or move, or copies scan progress; returns whether to redraw.
    pub(super) fn collect_cleanup(&self, wait: bool, now: u64) -> bool {
        let done = match self.ivars().cleanup.borrow().as_ref() {
            None => return false,
            Some(CleanupJob::Scan { job, .. }) => wait || job.done(),
            Some(CleanupJob::Trash(job)) => wait || job.done(),
        };
        if !done {
            if let Some(CleanupJob::Scan { progress, .. }) = self.ivars().cleanup.borrow().as_ref()
            {
                let count = progress.load(Ordering::Relaxed);
                self.ivars()
                    .monitor
                    .borrow_mut()
                    .cleanup_mut()
                    .progress(count);
            }
            // Redraw about once a second (polls come every 0.1 s), like the folder scan.
            let ticks = self.ivars().cleanup_ticks.get().wrapping_add(1);
            self.ivars().cleanup_ticks.set(ticks);
            return ticks % 10 == 0;
        }
        let Some(finished) = self.ivars().cleanup.borrow_mut().take() else {
            return false;
        };
        let mut monitor = self.ivars().monitor.borrow_mut();
        match finished {
            CleanupJob::Scan { job, .. } => {
                let items = job.finish().unwrap_or_default();
                monitor.cleanup_mut().scanned(items, now);
            }
            CleanupJob::Trash(job) => {
                let moved = job.finish().unwrap_or_default();
                monitor.cleanup_mut().trashed(moved, now);
            }
        }
        true
    }
}
