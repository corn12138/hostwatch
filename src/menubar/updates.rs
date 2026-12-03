//! Self-update on the AppKit side: when to check, the background job that checks, downloads,
//! verifies and stages a new version, and installing it on restart or quit.

use std::path::PathBuf;

use super::*;
use crate::platform::installer;
use crate::update::{self, Checked};

pub(super) type UpdateJob = Job<Result<Checked, String>>;

/// Automatic checks wait this long after launch, so login is not slowed and the network is up.
const SETTLE: Duration = Duration::from_secs(60);

impl Controller {
    /// Finds where the app lives and whether it can replace itself; removes a leftover update.
    pub(super) fn set_up_updates(&self) {
        let mut monitor = self.ivars().monitor.borrow_mut();
        let updater = monitor.update_mut();
        updater.automatic = prefs::load_auto_update();
        updater.set_last_check(prefs::load_last_update_check());
        if !notify::in_app_bundle() {
            updater.set_unavailable(
                tr!(
                    self.ui().lang,
                    "只有 Hostwatch.app 能自动更新；在终端运行时请用 scripts/install.sh。",
                    "Only Hostwatch.app updates itself; from a terminal, use scripts/install.sh."
                )
                .into(),
            );
            return;
        }
        let bundle = PathBuf::from(NSBundle::mainBundle().bundlePath().to_string());
        match installer::target(&bundle) {
            Ok(app) => {
                installer::clean_leftovers(&app);
                let _ = self.ivars().app_path.set(app);
            }
            Err(reason) => updater.set_unavailable(reason),
        }
    }

    /// Starts an automatic check when one is due.
    pub(super) fn maybe_check_updates(&self, now: u64) {
        let due = self.ivars().launched.elapsed() >= SETTLE
            && self.ivars().monitor.borrow().update().due(now);
        if due {
            self.start_update(now);
        }
    }

    pub(super) fn start_update(&self, now: u64) {
        let Some(app) = self.ivars().app_path.get().cloned() else {
            return;
        };
        let current = {
            let mut monitor = self.ivars().monitor.borrow_mut();
            if !monitor.update_mut().begin(now) {
                return;
            }
            monitor.update().current().to_string()
        };
        let job = Job::spawn("hostwatch-update", move || {
            let key = update::public_key();
            installer::check(&current, &app, &key, installer::fetch)
        });
        match job {
            Ok(job) => {
                *self.ivars().update.borrow_mut() = Some(job);
                self.poll_jobs();
            }
            Err(error) => self.finish_update(Err(error.to_string()), now),
        }
    }

    pub(super) fn finish_update(&self, result: Result<Checked, String>, now: u64) {
        self.ivars()
            .monitor
            .borrow_mut()
            .update_mut()
            .finish(result, now);
        prefs::save_last_update_check(now);
    }

    /// Hands the staged update to the swap helper; with `relaunch`, the new version opens.
    /// Returns whether an update was handed over. Only once per run: quitting after "Restart to
    /// update" must not start a second helper.
    pub(super) fn apply_update(&self, relaunch: bool) -> bool {
        let staged = self.ivars().monitor.borrow().update().ready().is_some();
        let (Some(app), true, false) = (
            self.ivars().app_path.get(),
            staged,
            self.ivars().update_applied.get(),
        ) else {
            return false;
        };
        match installer::apply(app, std::process::id(), relaunch) {
            Ok(()) => {
                self.ivars().update_applied.set(true);
                true
            }
            Err(error) => {
                // `finish_update` only accepts the result of a running check.
                self.ivars()
                    .monitor
                    .borrow_mut()
                    .update_mut()
                    .install_failed(error, now_unix());
                false
            }
        }
    }
}
