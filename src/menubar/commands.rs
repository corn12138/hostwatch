//! What each control does. Commands change monitor state; none of them touches recovery.

use super::*;

fn take_if<T: Send + 'static>(job: &RefCell<Option<Job<T>>>, wait: bool) -> Option<Job<T>> {
    let ready = job.borrow().as_ref().is_some_and(|j| wait || j.done());
    if ready {
        job.borrow_mut().take()
    } else {
        None
    }
}

impl Controller {
    pub(super) fn refresh_awake(&self) {
        let result = platform::sleep_blockers();
        self.ivars()
            .monitor
            .borrow_mut()
            .set_awake(now_unix(), result);
    }

    pub(super) fn navigate(&self, route: Route) {
        if route == Route::Awake {
            self.refresh_awake();
        }
        let mut routes = self.ivars().routes.borrow_mut();
        // A new analysis replaces the one on screen instead of stacking a second optimize page.
        if matches!(route, Route::Optimize(_)) && matches!(routes.last(), Some(Route::Optimize(_)))
        {
            routes.pop();
        }
        if let Some(i) = routes.iter().position(|r| *r == route) {
            routes.truncate(i + 1);
        } else {
            routes.push(route);
        }
    }

    pub(super) fn handle(&self, command: Command) {
        let now = now_unix();
        match command {
            Command::Go(route) => self.navigate(route),
            Command::Back => {
                let mut routes = self.ivars().routes.borrow_mut();
                if routes.len() > 1 {
                    routes.pop();
                }
            }
            Command::TogglePause => {
                let paused = {
                    let mut monitor = self.ivars().monitor.borrow_mut();
                    let paused = !monitor.paused();
                    monitor.set_paused(paused, now);
                    paused
                };
                if !paused {
                    // Fresh baseline: a rate spanning the whole pause would not describe "now".
                    *self.ivars().trail_base.borrow_mut() = None;
                    match platform::collector() {
                        Ok(collector) => *self.ivars().collector.borrow_mut() = collector,
                        Err(error) => self.ivars().monitor.borrow_mut().record(Err(error), now),
                    }
                    self.schedule();
                    self.sample();
                } else {
                    self.schedule();
                }
                self.refresh_status();
            }
            Command::SetInterval(seconds) => {
                let changed = self.ivars().monitor.borrow_mut().set_interval(seconds, now);
                if changed {
                    self.schedule();
                }
            }
            Command::Open(tool) => {
                let result = open_tool(self.ui().lang, tool);
                self.ivars()
                    .monitor
                    .borrow_mut()
                    .note_open(tool, result, now);
            }
            Command::Retry => {
                self.schedule();
                self.sample();
                return;
            }
            Command::RefreshProcesses => self.start_scan(now),
            Command::Optimize(group) => {
                self.navigate(Route::Optimize(group));
                self.start_plan(group, now);
            }
            Command::ToggleApp(pid) => self
                .ivars()
                .monitor
                .borrow_mut()
                .optimizer_mut()
                .toggle(pid),
            Command::QuitSelected => self.quit_selected(now),
            Command::SetLanguage(choice) => {
                prefs::save_choice(choice);
                self.ivars().ui.set(prefs::current_ui(choice));
                self.refresh_status();
            }
            Command::SetNotifications(on) => {
                prefs::save_notifications(on);
                self.ivars()
                    .monitor
                    .borrow_mut()
                    .integrations_mut()
                    .notifications = on;
                if let (true, Some(notifier)) = (on, self.ivars().notifier.get()) {
                    notifier.authorize();
                }
            }
            Command::SetReadout(on) => {
                prefs::save_readout(on);
                self.ivars().monitor.borrow_mut().integrations_mut().readout = on;
                self.refresh_status();
            }
            Command::SetOpenAtLogin(on) => {
                let error = notify::set_login_item(on).err();
                self.ivars()
                    .monitor
                    .borrow_mut()
                    .integrations_mut()
                    .login_error = error;
            }
            Command::ScanFolder(root) => {
                self.navigate(Route::Space);
                self.start_space(root, now);
            }
            Command::CancelSpace => self.cancel_space(),
            Command::ScanCleanup => self.start_cleanup_scan(now),
            Command::CancelCleanup => self.cancel_cleanup(),
            Command::ToggleClean(index) => self
                .ivars()
                .monitor
                .borrow_mut()
                .cleanup_mut()
                .toggle(index),
            Command::ConfirmTrash(ask) => {
                self.ivars().monitor.borrow_mut().cleanup_mut().confirm(ask)
            }
            Command::TrashSelected => self.trash_selected(now),
            Command::RefreshAwake => self.refresh_awake(),
            Command::CheckUpdates => self.start_update(now),
            Command::SetAutoUpdate(on) => {
                prefs::save_auto_update(on);
                self.ivars().monitor.borrow_mut().update_mut().automatic = on;
            }
            Command::InstallUpdate => {
                if self.apply_update(true) {
                    self.terminate();
                    return;
                }
            }
            Command::Reveal(path) => {
                let result = space::reveal(self.ui().lang, &path);
                self.ivars()
                    .monitor
                    .borrow_mut()
                    .note_open(Tool::Finder, result, now);
            }
            Command::More => {
                self.show_more();
                return;
            }
            Command::Quit => {
                self.quit();
                return;
            }
        }
        self.render(false);
    }

    pub(super) fn start_scan(&self, now: u64) {
        if !self.ivars().monitor.borrow_mut().begin_processes(now) {
            return;
        }
        match Job::spawn("hostwatch-processes", || {
            platform::scan_processes(platform::RankBy::Footprint)
        }) {
            Ok(job) => {
                *self.ivars().scan.borrow_mut() = Some(job);
                self.poll_jobs();
            }
            Err(error) => self.ivars().monitor.borrow_mut().finish_processes(
                Err(tr!(
                    self.ui().lang,
                    format!("无法启动读取：{error}"),
                    format!("Could not start reading: {error}")
                )),
                now,
            ),
        }
    }

    /// Starts the job poll timer unless it is already running.
    pub(super) fn poll_jobs(&self) {
        if self.ivars().poll_timer.borrow().is_none() {
            *self.ivars().poll_timer.borrow_mut() = Some(self.new_timer(0.1, sel!(pollJobs:)));
        }
    }

    /// Applies finished job results; with `wait`, blocks until every job ends (quit).
    pub(super) fn collect_jobs(&self, wait: bool) {
        let now = now_unix();
        let mut changed = false;
        let scan = take_if(&self.ivars().scan, wait);
        if let Some(job) = scan {
            let result = job.finish().unwrap_or_else(|| {
                Err(tr!(
                    self.ui().lang,
                    "读取进程时出错，未得到结果",
                    "Reading processes failed without a result"
                )
                .into())
            });
            self.ivars()
                .monitor
                .borrow_mut()
                .finish_processes(result, now);
            changed = true;
        }
        let plan = take_if(&self.ivars().plan, wait);
        if let Some(job) = plan {
            let result = job.finish().unwrap_or_else(|| {
                Err(tr!(
                    self.ui().lang,
                    "分析时出错，未得到结果",
                    "The analysis failed without a result"
                )
                .into())
            });
            self.ivars()
                .monitor
                .borrow_mut()
                .optimizer_mut()
                .finish(result, now);
            changed = true;
        }
        let notices = take_if(&self.ivars().notices, wait);
        if let Some(job) = notices {
            // A job that ended without a result (it panicked) has nothing left to post.
            if let Some(notices) = job.finish() {
                self.post_now(&notices);
            }
        }
        if self.collect_space(wait, now) {
            changed = true;
        }
        if self.collect_cleanup(wait, now) {
            changed = true;
        }
        if let Some(job) = take_if(&self.ivars().update, wait) {
            let result = job.finish().unwrap_or_else(|| {
                Err(tr!(
                    self.ui().lang,
                    "检查更新时出错，未得到结果",
                    "The update check failed without a result"
                )
                .into())
            });
            self.finish_update(result, now);
            changed = true;
        }
        let idle = self.ivars().scan.borrow().is_none()
            && self.ivars().plan.borrow().is_none()
            && self.ivars().notices.borrow().is_none()
            && self.ivars().space.borrow().is_none()
            && self.ivars().cleanup.borrow().is_none()
            && self.ivars().update.borrow().is_none();
        if idle {
            if let Some(timer) = self.ivars().poll_timer.borrow_mut().take() {
                timer.invalidate();
            }
        }
        if changed && !wait {
            self.render(false);
        }
    }

    pub(super) fn show_more(&self) {
        let mtm = self.mtm();
        let lang = self.ui().lang;
        let Some(button) = self.ivars().more_button.borrow().clone() else {
            return;
        };
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        for (title, tag, key) in [
            (
                tr!(lang, "进程内存排行", "Top memory users"),
                MENU_PROCESSES,
                "",
            ),
            (
                tr!(lang, "释放磁盘空间与内存", "Free up disk space and memory"),
                MENU_FREE_UP,
                "",
            ),
            (
                tr!(lang, "什么在阻止睡眠", "What keeps the Mac awake"),
                MENU_AWAKE,
                "",
            ),
            (tr!(lang, "设置", "Settings"), MENU_SETTINGS, ","),
            ("", 0, ""),
            (
                tr!(lang, "退出 Hostwatch", "Quit Hostwatch"),
                MENU_QUIT,
                "q",
            ),
        ] {
            if tag == 0 {
                menu.addItem(&NSMenuItem::separatorItem(mtm));
                continue;
            }
            // SAFETY: `menuPerform:` is defined on Controller, which outlives the menu.
            let item = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &NSString::from_str(title),
                    Some(sel!(menuPerform:)),
                    &NSString::from_str(key),
                )
            };
            unsafe { item.setTarget(Some(self)) };
            item.setTag(tag);
            menu.addItem(&item);
        }
        let bounds = button.bounds();
        menu.popUpMenuPositioningItem_atLocation_inView(
            None,
            NSPoint::new(0.0, bounds.size.height + 4.0),
            Some(&button),
        );
    }

    /// Quitting installs a staged update quietly (in `willTerminate:`); the next launch is the
    /// new version.
    pub(super) fn quit(&self) {
        self.terminate();
    }

    /// Stops timers and jobs and exits.
    fn terminate(&self) {
        for timer in [
            &self.ivars().timer,
            &self.ivars().ui_timer,
            &self.ivars().poll_timer,
        ] {
            if let Some(timer) = timer.borrow_mut().take() {
                timer.invalidate();
            }
        }
        // Scans can run for seconds; ask them to stop before waiting for them.
        self.cancel_space();
        self.cancel_cleanup();
        self.collect_jobs(true);
        if let Some(panel) = self.panel() {
            panel.popover.close();
        }
        if let Some(item) = self.ivars().status_item.get() {
            NSStatusBar::systemStatusBar().removeStatusItem(item);
        }
        NSApplication::sharedApplication(self.mtm()).terminate(None);
    }
}

/// particular pane is visible or a problem is fixed.
pub(super) fn open_tool(lang: Lang, tool: Tool) -> Result<(), String> {
    let workspace = NSWorkspace::sharedWorkspace();
    let url = match tool {
        Tool::ActivityMonitor => workspace
            .URLForApplicationWithBundleIdentifier(ns_string!("com.apple.ActivityMonitor"))
            .ok_or(tr!(
                lang,
                "未找到活动监视器（com.apple.ActivityMonitor）",
                "Activity Monitor (com.apple.ActivityMonitor) was not found"
            ))?,
        Tool::StorageSettings => {
            NSURL::URLWithString(ns_string!(STORAGE_SETTINGS_URL)).ok_or(tr!(
                lang,
                "储存空间设置地址无效",
                "The Storage settings address is invalid"
            ))?
        }
        Tool::NotificationSettings => NSURL::URLWithString(ns_string!(NOTIFICATION_SETTINGS_URL))
            .ok_or(tr!(
            lang,
            "通知设置地址无效",
            "The Notifications settings address is invalid"
        ))?,
        Tool::Finder => NSURL::fileURLWithPath(&NSString::from_str(
            &std::env::var("HOME").unwrap_or_else(|_| "/".into()),
        )),
        Tool::LoginItemSettings => NSURL::URLWithString(ns_string!(LOGIN_ITEM_SETTINGS_URL))
            .ok_or(tr!(
                lang,
                "登录项设置地址无效",
                "The Login Items settings address is invalid"
            ))?,
    };
    if workspace.openURL(&url) {
        Ok(())
    } else {
        let address = url
            .absoluteString()
            .map_or_else(String::new, |s| s.to_string());
        Err(tr!(
            lang,
            format!("系统未能打开 {address}"),
            format!("macOS could not open {address}")
        ))
    }
}

/// System Settings → General → Storage (macOS 13+).
pub(super) const STORAGE_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.settings.Storage";
/// System Settings → Notifications → Hostwatch (macOS 13+).
pub(super) const NOTIFICATION_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.Notifications-Settings.extension?id=io.github.corn12138.hostwatch";
/// System Settings → General → Login Items (macOS 13+).
pub(super) const LOGIN_ITEM_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.LoginItems-Settings.extension";
