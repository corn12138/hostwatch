//! One-click optimization on the AppKit side: list the person's open apps, measure them in the
//! background, then send normal quit requests (like ⌘Q) to the apps the person confirmed. The same
//! measurement names the apps behind fresh notifications.

use std::collections::HashMap;

use objc2_app_kit::NSWorkspaceApplicationKey;

use super::*;

/// Regular apps (the ones with a Dock icon), kept current from workspace notifications.
///
/// Asking `NSWorkspace` for its apps every 30 seconds costs a LaunchServices round trip per app
/// (each property of a fresh `NSRunningApplication` is fetched on demand), so the list is read
/// once at launch and then updated only when an app launches, quits or comes to the front.
#[derive(Default)]
pub(super) struct Apps {
    regular: HashMap<i32, RunningApp>,
    front: i32,
}

impl Apps {
    /// Remembers `app` if it is a regular app; called once per launched app.
    pub(super) fn learn(&mut self, app: &NSRunningApplication) {
        let pid = app.processIdentifier();
        if pid <= 0 || app.activationPolicy() != NSApplicationActivationPolicy::Regular {
            return;
        }
        self.regular.insert(
            pid,
            RunningApp {
                pid: pid as u32,
                name: app
                    .localizedName()
                    .map_or_else(String::new, |n| n.to_string()),
                bundle_id: app.bundleIdentifier().map(|id| id.to_string()),
                active: false,
            },
        );
    }

    pub(super) fn forget(&mut self, pid: i32) {
        self.regular.remove(&pid);
    }

    pub(super) fn activated(&mut self, app: &NSRunningApplication) {
        let pid = app.processIdentifier();
        if !self.regular.contains_key(&pid) {
            self.learn(app);
        }
        self.front = pid;
    }

    /// Reads every running app; done once, at launch.
    pub(super) fn load(&mut self) {
        autoreleasepool(|_| {
            let workspace = NSWorkspace::sharedWorkspace();
            for app in workspace.runningApplications().iter() {
                self.learn(&app);
            }
            if let Some(front) = workspace.frontmostApplication() {
                self.front = front.processIdentifier();
            }
        });
    }

    fn list(&self) -> Vec<RunningApp> {
        self.regular
            .values()
            .map(|app| RunningApp {
                active: app.pid as i32 == self.front,
                ..app.clone()
            })
            .collect()
    }
}

/// The app a workspace notification is about.
pub(super) fn notified_app(note: &NSNotification) -> Option<Retained<NSRunningApplication>> {
    let info = note.userInfo()?;
    // SAFETY: the key is AppKit's static workspace key.
    let app = info.objectForKey(unsafe { NSWorkspaceApplicationKey })?;
    app.downcast::<NSRunningApplication>().ok()
}

fn samples(table: &platform::ProcTable) -> Vec<optimize::ProcSample> {
    table
        .readable
        .iter()
        .map(|p| optimize::ProcSample {
            pid: p.pid,
            ppid: p.ppid,
            name: p.name.clone(),
            footprint: p.footprint,
            cpu_ns: p.cpu_ns,
            disk_read: p.disk_read,
            disk_written: p.disk_written,
        })
        .collect()
}

const QUIT_CHECKS: u32 = 4;
const QUIT_CHECK_SECONDS: f64 = 5.0;

/// Whether the process is gone; `kill` with signal 0 only checks existence.
fn exited(pid: u32) -> bool {
    // SAFETY: signal 0 sends nothing.
    let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
    result != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

impl Controller {
    /// Regular apps that are running now, from the notification-kept list.
    pub(super) fn running_apps(&self) -> Vec<RunningApp> {
        self.ivars().apps.borrow().list()
    }

    /// Adds a point to the per-app trail when one is due (every `trail::EVERY` seconds). Reading
    /// the process table takes a few milliseconds, so it runs inline; a failed read skips the point.
    pub(super) fn record_trail(&self, now: u64) {
        {
            let monitor = self.ivars().monitor.borrow();
            if monitor.current().is_none() || !monitor.trail().due(now) {
                return;
            }
        }
        let Ok(table) = platform::process_table() else {
            return;
        };
        let taken = Instant::now();
        let current = samples(&table);
        let apps = self.running_apps();
        let previous = self
            .ivars()
            .trail_base
            .borrow_mut()
            .replace((taken, current.clone()));
        let (before, elapsed) = match &previous {
            Some((at, before)) => (
                before.as_slice(),
                taken.duration_since(*at).as_nanos() as u64,
            ),
            None => (current.as_slice(), 1),
        };
        let measured = previous
            .as_ref()
            .is_some_and(|(at, _)| taken.duration_since(*at) >= trail::MEASURABLE);
        let own = std::process::id();
        let mut uses: Vec<trail::AppUse> = optimize::per_app(&apps, before, &current, elapsed, own)
            .into_iter()
            .map(|c| trail::AppUse {
                key: c.bundle_id.unwrap_or_else(|| c.name.clone()),
                name: c.name,
                footprint: c.footprint_bytes,
                cpu_percent: measured.then_some(c.cpu_percent),
                disk: measured.then_some(c.disk),
                background: false,
                active: c.active,
            })
            .collect();
        uses.extend(
            optimize::background(&apps, before, &current, elapsed, own)
                .into_iter()
                .filter(|b| {
                    b.cpu_percent >= trail::BACKGROUND_CPU
                        || b.footprint_bytes >= trail::BACKGROUND_MEMORY
                        || b.disk.total() >= trail::BACKGROUND_DISK
                })
                .map(|b| trail::AppUse {
                    // Kept apart from an app of the same name.
                    key: format!("process:{}", b.name),
                    name: b.name,
                    footprint: b.footprint_bytes,
                    cpu_percent: measured.then_some(b.cpu_percent),
                    disk: measured.then_some(b.disk),
                    background: true,
                    active: false,
                }),
        );
        self.ivars()
            .monitor
            .borrow_mut()
            .record_trail(trail::Point {
                at: now,
                apps: uses,
            });
        // Same cadence for what keeps the Mac awake: one cheap IOKit call.
        self.refresh_awake();
    }

    /// Names the open apps behind fresh notices in the background (about 1 second when the
    /// processor is involved), then posts them. Notices are posted unnamed when there is nothing
    /// to name or the analysis cannot start; a second batch never waits behind the first.
    pub(super) fn attribute_and_post(&self, notices: Vec<Notice>) {
        let named = notices.iter().any(|n| n.focus().is_some());
        if !named || self.ivars().notices.borrow().is_some() {
            self.post_now(&notices);
            return;
        }
        let apps = self.running_apps();
        let own = std::process::id();
        let unnamed = notices.clone();
        let job = Job::spawn("hostwatch-notices", move || {
            let mut notices = notices;
            let cpu = notices
                .iter()
                .any(|n| n.focus() == Some(optimize::Focus::Cpu));
            let Ok(before) = platform::process_table() else {
                return notices;
            };
            let started = Instant::now();
            let after = if cpu {
                std::thread::sleep(Duration::from_millis(optimize::CPU_WINDOW_MS));
                match platform::process_table() {
                    Ok(after) => after,
                    Err(_) => return notices,
                }
            } else {
                platform::ProcTable {
                    readable: before.readable.clone(),
                    listed: before.listed,
                }
            };
            let elapsed = started.elapsed().as_nanos() as u64;
            let (before, after) = (samples(&before), samples(&after));
            for notice in &mut notices {
                if let Some(focus) = notice.focus() {
                    notice.attribute(&optimize::plan(focus, &apps, &before, &after, elapsed, own));
                }
            }
            notices
        });
        match job {
            Ok(job) => {
                *self.ivars().notices.borrow_mut() = Some(job);
                self.poll_jobs();
            }
            Err(_) => self.post_now(&unnamed),
        }
    }

    pub(super) fn start_plan(&self, group: Group, now: u64) {
        let Some(focus) = optimize::Focus::for_group(group) else {
            return;
        };
        if !self
            .ivars()
            .monitor
            .borrow_mut()
            .optimizer_mut()
            .begin(group, now)
        {
            return;
        }
        let apps = self.running_apps();
        let own = std::process::id();
        let job = Job::spawn("hostwatch-optimize", move || {
            let before = platform::process_table()?;
            let started = Instant::now();
            let after = if focus == optimize::Focus::Cpu {
                std::thread::sleep(Duration::from_millis(optimize::CPU_WINDOW_MS));
                platform::process_table()?
            } else {
                platform::ProcTable {
                    readable: before.readable.clone(),
                    listed: before.listed,
                }
            };
            let elapsed = started.elapsed().as_nanos() as u64;
            Ok(optimize::plan(
                focus,
                &apps,
                &samples(&before),
                &samples(&after),
                elapsed,
                own,
            ))
        });
        match job {
            Ok(job) => {
                *self.ivars().plan.borrow_mut() = Some(job);
                self.poll_jobs();
            }
            Err(error) => self.ivars().monitor.borrow_mut().optimizer_mut().finish(
                Err(tr!(
                    self.ui().lang,
                    format!("无法开始分析：{error}"),
                    format!("Could not start the analysis: {error}")
                )),
                now,
            ),
        }
    }

    pub(super) fn quit_selected(&self, now: u64) {
        let selected = self.ivars().monitor.borrow().optimizer().selected();
        if selected.is_empty() {
            return;
        }
        let outcomes: Vec<QuitOutcome> = autoreleasepool(|_| {
            selected
                .iter()
                .map(|candidate| {
                    let app = NSRunningApplication::runningApplicationWithProcessIdentifier(
                        candidate.pid as libc::pid_t,
                    );
                    // A reused pid must not receive a request meant for another app.
                    let same = app.as_ref().is_some_and(|app| {
                        app.bundleIdentifier().map(|id| id.to_string()) == candidate.bundle_id
                            && !app.isTerminated()
                    });
                    let state = match app {
                        Some(app) if same && app.terminate() => QuitState::Requested,
                        _ => QuitState::NotSent,
                    };
                    QuitOutcome {
                        pid: candidate.pid,
                        name: candidate.name.clone(),
                        state,
                    }
                })
                .collect()
        });
        self.ivars()
            .monitor
            .borrow_mut()
            .optimizer_mut()
            .applied(outcomes, now);
        // Apps may save state or ask the person first; check back a few times, not continuously.
        self.ivars().quit_checks.set(QUIT_CHECKS);
        self.once(QUIT_CHECK_SECONDS, sel!(verifyQuit:));
    }

    pub(super) fn verify_quit_requests(&self) {
        if self
            .ivars()
            .monitor
            .borrow()
            .optimizer()
            .pending()
            .is_empty()
        {
            return;
        }
        let left = self.ivars().quit_checks.get().saturating_sub(1);
        self.ivars().quit_checks.set(left);
        self.ivars()
            .monitor
            .borrow_mut()
            .optimizer_mut()
            .verified(exited, left == 0);
        if left > 0
            && !self
                .ivars()
                .monitor
                .borrow()
                .optimizer()
                .pending()
                .is_empty()
        {
            self.once(QUIT_CHECK_SECONDS, sel!(verifyQuit:));
        }
        self.render(false);
    }
}
