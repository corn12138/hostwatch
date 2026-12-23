//! App lifecycle: status item, popover, sampling and UI timers, wake handling.

use super::*;
use crate::monitor::NoticeAccess;
use notify::Notifier;
use objc2::Message;
use objc2_app_kit::{
    NSApplicationWillTerminateNotification, NSWorkspaceDidActivateApplicationNotification,
    NSWorkspaceDidLaunchApplicationNotification, NSWorkspaceDidTerminateApplicationNotification,
};
use objc2_foundation::NSNotificationCenter;

pub(super) type ScanJob = Job<Result<ProcessScan, String>>;
pub(super) type PlanJob = Job<Result<Vec<Candidate>, String>>;
pub(super) type NoticeJob = Job<Vec<Notice>>;

/// The popover and its fixed views. They exist only while it is shown: a closed `NSPopover` keeps
/// its window, and with it graphics memory and a wakeup for every mouse movement.
#[derive(Clone)]
pub(super) struct Panel {
    pub(super) popover: Retained<NSPopover>,
    pub(super) root: Retained<RootView>,
    pub(super) scroll: Retained<NSScrollView>,
}

pub(super) struct Ivars {
    pub(super) monitor: RefCell<Monitor>,
    pub(super) collector: RefCell<Box<dyn Collector>>,
    pub(super) status_item: OnceCell<Retained<NSStatusItem>>,
    pub(super) panel: RefCell<Option<Panel>>,
    pub(super) timer: RefCell<Option<Retained<NSTimer>>>,
    pub(super) ui_timer: RefCell<Option<Retained<NSTimer>>>,
    pub(super) poll_timer: RefCell<Option<Retained<NSTimer>>>,
    pub(super) routes: RefCell<Vec<Route>>,
    /// Commands of the rendered page; a control's tag is its index + 1.
    pub(super) commands: RefCell<Vec<Command>>,
    pub(super) more_button: RefCell<Option<Retained<NSButton>>>,
    /// What the status item shows now: tone, sentence, and the optional reading beside it.
    pub(super) status: RefCell<Option<(Tone, String, Option<panel::Reading>)>>,
    pub(super) rendered: Cell<Option<(Health, Route)>>,
    pub(super) closed_at: Cell<Option<Instant>>,
    pub(super) scan: RefCell<Option<ScanJob>>,
    pub(super) plan: RefCell<Option<PlanJob>>,
    /// Fresh notices waiting for the apps behind them to be named.
    pub(super) notices: RefCell<Option<NoticeJob>>,
    /// The folder-size scan in flight, if any.
    pub(super) space: RefCell<Option<space::SpaceJob>>,
    pub(super) space_ticks: Cell<u32>,
    /// The Free up scan or Trash move in flight, if any.
    pub(super) cleanup: RefCell<Option<cleanup::CleanupJob>>,
    pub(super) cleanup_ticks: Cell<u32>,
    /// The update check in flight, if any.
    pub(super) update: RefCell<Option<updates::UpdateJob>>,
    /// Where this Hostwatch.app is, when it can replace itself.
    pub(super) app_path: OnceCell<std::path::PathBuf>,
    pub(super) launched: Instant,
    /// Set once the swap helper has the staged update.
    pub(super) update_applied: Cell<bool>,
    /// Running regular apps, kept current from workspace notifications.
    pub(super) apps: RefCell<optimizer::Apps>,
    /// Process counters from the last trail point, for processor use since then.
    pub(super) trail_base: RefCell<Option<(Instant, Vec<optimize::ProcSample>)>>,
    /// Checks left before pending quit requests are reported as still running.
    pub(super) quit_checks: Cell<u32>,
    /// Interface language, re-resolved whenever the popover opens.
    pub(super) ui: Cell<Ui>,
    /// Set only when running as Hostwatch.app.
    pub(super) notifier: OnceCell<Notifier>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and `Controller` does not implement Drop.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "HostwatchController"]
    #[ivars = Ivars]
    pub(super) struct Controller;

    impl Controller {
        // SAFETY: NSTimer calls its selector with the timer as the only argument.
        #[unsafe(method(tick:))]
        fn tick(&self, _timer: &NSTimer) {
            self.sample();
        }

        // SAFETY: as above; runs only while the popover is shown.
        #[unsafe(method(uiTick:))]
        fn ui_tick(&self, _timer: &NSTimer) {
            let health = self.ivars().monitor.borrow().health(now_unix());
            if self.ivars().rendered.get().map(|r| r.0) != Some(health) {
                self.render(false);
                self.refresh_status();
            }
        }

        // SAFETY: as above; runs only while a background job is in flight.
        #[unsafe(method(pollJobs:))]
        fn poll_jobs_tick(&self, _timer: &NSTimer) {
            self.collect_jobs(false);
        }

        // SAFETY: as above; a one-shot timer a few seconds after quit requests.
        #[unsafe(method(verifyQuit:))]
        fn verify_quit(&self, _timer: &NSTimer) {
            self.verify_quit_requests();
        }

        // SAFETY: controls send their action with themselves as the argument.
        #[unsafe(method(perform:))]
        fn perform(&self, sender: &NSControl) {
            let command = usize::try_from(sender.tag() - 1)
                .ok()
                .and_then(|i| self.ivars().commands.borrow().get(i).cloned());
            if let Some(command) = command {
                self.handle(command);
            }
        }

        // SAFETY: menu items send their action with themselves as the argument.
        #[unsafe(method(menuPerform:))]
        fn menu_perform(&self, item: &NSMenuItem) {
            match item.tag() {
                MENU_PROCESSES => self.handle(Command::Go(Route::Processes)),
                MENU_SETTINGS => self.handle(Command::Go(Route::Settings)),
                MENU_AWAKE => self.handle(Command::Go(Route::Awake)),
                MENU_FREE_UP => self.handle(Command::Go(Route::FreeUp)),
                MENU_QUIT => self.handle(Command::Quit),
                _ => {}
            }
        }

        // SAFETY: the status bar button sends its action with itself as the argument.
        #[unsafe(method(toggle:))]
        fn toggle(&self, _sender: Option<&AnyObject>) {
            self.toggle_popover();
        }

        // SAFETY: notification observers receive the NSNotification.
        #[unsafe(method(willTerminate:))]
        fn will_terminate(&self, _note: &NSNotification) {
            // However Hostwatch quits (its menu, the Dock, logout, shutdown), a staged update is
            // put in place once it has exited.
            self.apply_update(false);
        }

        // SAFETY: notification observers receive the NSNotification.
        #[unsafe(method(appLaunched:))]
        fn app_launched(&self, note: &NSNotification) {
            if let Some(app) = optimizer::notified_app(note) {
                self.ivars().apps.borrow_mut().learn(&app);
            }
        }

        // SAFETY: as above.
        #[unsafe(method(appTerminated:))]
        fn app_terminated(&self, note: &NSNotification) {
            if let Some(app) = optimizer::notified_app(note) {
                self.ivars().apps.borrow_mut().forget(app.processIdentifier());
            }
        }

        // SAFETY: as above.
        #[unsafe(method(appActivated:))]
        fn app_activated(&self, note: &NSNotification) {
            if let Some(app) = optimizer::notified_app(note) {
                self.ivars().apps.borrow_mut().activated(&app);
            }
        }

        // SAFETY: notification observers receive the NSNotification.
        #[unsafe(method(didWake:))]
        fn did_wake(&self, _note: &NSNotification) {
            // Sample now so a wake does not leave old values up for a whole interval.
            if !self.ivars().monitor.borrow().paused() {
                self.sample();
                self.schedule();
            }
        }
    }

    unsafe impl NSObjectProtocol for Controller {}

    unsafe impl NSPopoverDelegate for Controller {
        // SAFETY: signature matches `-[NSPopoverDelegate popoverDidClose:]`.
        #[unsafe(method(popoverDidClose:))]
        fn popover_did_close(&self, _notification: &NSNotification) {
            self.closed();
        }
    }
);

/// Brings Hostwatch forward so its popover becomes the key window. macOS 14 replaced
/// `activateIgnoringOtherApps:` (which it may ignore) with `activate`; macOS 13 has only the old.
fn activate(mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    let modern: bool = unsafe { msg_send![&*app, respondsToSelector: sel!(activate)] };
    if modern {
        app.activate();
    } else {
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
    }
}

impl Controller {
    pub(super) fn new(
        mtm: MainThreadMarker,
        collector: Box<dyn Collector>,
        interval: u64,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars {
            monitor: RefCell::new(Monitor::new(interval)),
            collector: RefCell::new(collector),
            status_item: OnceCell::new(),
            panel: RefCell::new(None),
            timer: RefCell::new(None),
            ui_timer: RefCell::new(None),
            poll_timer: RefCell::new(None),
            routes: RefCell::new(vec![Route::Home]),
            commands: RefCell::new(Vec::new()),
            more_button: RefCell::new(None),
            status: RefCell::new(None),
            rendered: Cell::new(None),
            closed_at: Cell::new(None),
            scan: RefCell::new(None),
            plan: RefCell::new(None),
            notices: RefCell::new(None),
            trail_base: RefCell::new(None),
            apps: RefCell::new(optimizer::Apps::default()),
            update: RefCell::new(None),
            cleanup: RefCell::new(None),
            cleanup_ticks: Cell::new(0),
            app_path: OnceCell::new(),
            launched: Instant::now(),
            update_applied: Cell::new(false),
            space: RefCell::new(None),
            space_ticks: Cell::new(0),
            quit_checks: Cell::new(0),
            ui: Cell::new(prefs::current_ui(prefs::load_choice())),
            notifier: OnceCell::new(),
        });
        unsafe { msg_send![super(this), init] }
    }

    pub(super) fn install(this: &Retained<Self>) {
        let mtm = this.mtm();
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        if let Some(button) = item.button(mtm) {
            // SAFETY: `toggle:` is defined on Controller, which lives for the whole app.
            unsafe {
                button.setTarget(Some(this));
                button.setAction(Some(sel!(toggle:)));
            }
            button.setImagePosition(NSCellImagePosition::ImageLeading);
        }
        let _ = this.ivars().status_item.set(item);

        this.ivars().apps.borrow_mut().load();
        // SAFETY: each selector takes the notification; the observer outlives the app run loop.
        unsafe {
            let center = NSWorkspace::sharedWorkspace().notificationCenter();
            for (selector, name) in [
                (sel!(didWake:), NSWorkspaceDidWakeNotification),
                (
                    sel!(appLaunched:),
                    NSWorkspaceDidLaunchApplicationNotification,
                ),
                (
                    sel!(appTerminated:),
                    NSWorkspaceDidTerminateApplicationNotification,
                ),
                (
                    sel!(appActivated:),
                    NSWorkspaceDidActivateApplicationNotification,
                ),
            ] {
                center.addObserver_selector_name_object(this, selector, Some(name), None);
            }
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                this,
                sel!(willTerminate:),
                Some(NSApplicationWillTerminateNotification),
                None,
            );
        }
        this.ivars().monitor.borrow_mut().integrations_mut().readout = prefs::load_readout();
        let notifications = prefs::load_notifications();
        this.ivars()
            .monitor
            .borrow_mut()
            .integrations_mut()
            .notifications = notifications;
        if let Some(notifier) = Notifier::new(this) {
            if notifications {
                notifier.authorize();
            }
            let _ = this.ivars().notifier.set(notifier);
        }
        this.set_up_updates();
        this.sync_integrations();
        this.refresh_status();
        this.sample();
        this.schedule();
    }

    pub(super) fn sample(&self) {
        autoreleasepool(|_| {
            let result = self.ivars().collector.borrow_mut().collect(false);
            let now = now_unix();
            self.ivars().monitor.borrow_mut().record(result, now);
            self.record_trail(now);
            self.post_notices(now);
            self.maybe_check_updates(now);
            self.refresh_status();
            self.render(false);
        });
    }

    /// Announces issues the Engine just raised or escalated. Skipped while the popover is open,
    /// since the same issue is already on screen.
    fn post_notices(&self, now: u64) {
        if self.ivars().notifier.get().is_none() || self.shown() {
            return;
        }
        let notices = panel::notices(&self.ivars().monitor.borrow(), now, self.ui());
        if !notices.is_empty() {
            self.attribute_and_post(notices);
        }
    }

    pub(super) fn post_now(&self, notices: &[Notice]) {
        if let Some(notifier) = self.ivars().notifier.get() {
            for notice in notices {
                notifier.post(notice);
            }
        }
    }

    /// Copies notification permission and login-item state from macOS into the monitor.
    pub(super) fn sync_integrations(&self) {
        let access = self
            .ivars()
            .notifier
            .get()
            .map_or(NoticeAccess::Unavailable, Notifier::access);
        let login = notify::login_item();
        let mut monitor = self.ivars().monitor.borrow_mut();
        let state = monitor.integrations_mut();
        state.access = access;
        state.login = login;
    }

    /// Opens the popover on an issue's handling page, e.g. after a notification is clicked.
    pub(super) fn show_issue(&self, group: Group) {
        if !self.shown() {
            self.toggle_popover();
        }
        let route = if self
            .ivars()
            .monitor
            .borrow()
            .issues()
            .iter()
            .any(|i| i.group == group)
        {
            Route::Handling(group)
        } else {
            // Already recovered: the overview says so.
            Route::Home
        };
        *self.ivars().routes.borrow_mut() = vec![Route::Home];
        if route != Route::Home {
            self.navigate(route);
        }
        self.render(false);
    }

    pub(super) fn refresh_status(&self) {
        let (tone, title, reading) = {
            let monitor = self.ivars().monitor.borrow();
            let (tone, title) = panel::conclusion(&monitor, now_unix(), self.ui());
            let shown = self
                .ivars()
                .status
                .borrow()
                .as_ref()
                .and_then(|s| s.2.clone());
            let reading = monitor
                .integrations()
                .readout
                .then(|| panel::readout(&monitor, self.ui().lang, shown.as_ref()))
                .flatten();
            (tone, title, reading)
        };
        let status = (tone, title, reading);
        // Nothing is redrawn unless what the menu bar shows actually changed.
        if self.ivars().status.borrow().as_ref() == Some(&status) {
            return;
        }
        let mtm = self.mtm();
        let Some(button) = self.ivars().status_item.get().and_then(|i| i.button(mtm)) else {
            return;
        };
        let (tone, title, reading) = &status;
        let name = match tone {
            Tone::Ok | Tone::Neutral => "gauge.with.dots.needle.33percent",
            Tone::Warning => "exclamationmark.triangle",
            Tone::Critical => "exclamationmark.octagon",
            Tone::Unknown => "questionmark.circle",
            Tone::Paused => "pause.circle",
            Tone::Recovering => "circle.lefthalf.filled",
            Tone::Loading => "circle.dotted",
        };
        let label = NSString::from_str(&tr!(
            self.ui().lang,
            format!("Hostwatch：{title}"),
            format!("Hostwatch: {title}")
        ));
        match NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str(name),
            Some(&label),
        ) {
            Some(image) => {
                image.setTemplate(true);
                button.setImage(Some(&image));
                match reading {
                    Some(text) => {
                        // Fixed-width digits, so the item does not shift as numbers change.
                        button.setFont(Some(&NSFont::monospacedDigitSystemFontOfSize_weight(
                            12.0,
                            unsafe { NSFontWeightRegular },
                        )));
                        button.setTitle(&NSString::from_str(&format!(" {}", text.text)));
                    }
                    None => button.setTitle(ns_string!("")),
                }
            }
            None => button.setTitle(ns_string!("HW")),
        }
        button.setToolTip(Some(&label));
        button.setAccessibilityLabel(Some(&label));
        let changed = self.ivars().status.borrow().is_some();
        *self.ivars().status.borrow_mut() = Some(status.clone());
        if changed && self.shown() {
            self.announce(&status.1);
        }
    }

    pub(super) fn announce(&self, text: &str) {
        let Some(Panel { root, .. }) = self.panel() else {
            return;
        };
        let message = NSString::from_str(text);
        let priority = NSNumber::new_isize(NSAccessibilityPriorityLevel::High.0);
        let values: [&AnyObject; 2] = [message.as_ref(), priority.as_ref()];
        // SAFETY: the keys are AppKit's static accessibility user-info keys.
        let keys = unsafe { [NSAccessibilityAnnouncementKey, NSAccessibilityPriorityKey] };
        let info = NSDictionary::from_slices(&keys, &values);
        // SAFETY: `root` is a live view; the user info uses the documented keys and value types.
        unsafe {
            NSAccessibilityPostNotificationWithUserInfo(
                &root,
                NSAccessibilityAnnouncementRequestedNotification,
                Some(&info),
            )
        };
    }

    pub(super) fn new_timer(
        &self,
        seconds: f64,
        selector: objc2::runtime::Sel,
    ) -> Retained<NSTimer> {
        self.add_timer(seconds, selector, true)
    }

    pub(super) fn once(&self, seconds: f64, selector: objc2::runtime::Sel) {
        self.add_timer(seconds, selector, false);
    }

    fn add_timer(
        &self,
        seconds: f64,
        selector: objc2::runtime::Sel,
        repeats: bool,
    ) -> Retained<NSTimer> {
        // SAFETY: the selector takes one object argument; the timer retains `self` until invalidated.
        let timer = unsafe {
            NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
                seconds, self, selector, None, repeats,
            )
        };
        // Lets macOS coalesce wakeups with other timers.
        timer.setTolerance(seconds * 0.1);
        // Common modes include event tracking, so an open popover or menu does not stop it.
        // SAFETY: the main run loop is used from the main thread; the mode is a system constant.
        unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes) };
        timer
    }

    /// (Re)starts the sampling timer for the current interval, or stops it while paused.
    pub(super) fn schedule(&self) {
        if let Some(timer) = self.ivars().timer.borrow_mut().take() {
            timer.invalidate();
        }
        let (paused, interval) = {
            let monitor = self.ivars().monitor.borrow();
            (monitor.paused(), monitor.interval())
        };
        if !paused {
            *self.ivars().timer.borrow_mut() = Some(self.new_timer(interval as f64, sel!(tick:)));
        }
    }

    pub(super) fn ui(&self) -> Ui {
        self.ivars().ui.get()
    }

    pub(super) fn shown(&self) -> bool {
        self.panel().is_some_and(|p| p.popover.isShown())
    }

    pub(super) fn panel(&self) -> Option<Panel> {
        self.ivars().panel.borrow().clone()
    }

    fn new_panel(&self) -> Panel {
        let mtm = self.mtm();
        let root = RootView::alloc(mtm).set_ivars(RootIvars {
            controller: OnceCell::new(),
        });
        let root: Retained<RootView> =
            unsafe { msg_send![super(root), initWithFrame: rect(0.0, 0.0, WIDTH, 200.0)] };
        let _ = root
            .ivars()
            .controller
            .set(Weak::from_retained(&self.retain()));
        let scroll =
            NSScrollView::initWithFrame(NSScrollView::alloc(mtm), rect(0.0, 0.0, WIDTH, 160.0));
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setDrawsBackground(false);
        root.addSubview(&scroll);
        let controller = NSViewController::new(mtm);
        controller.setView(&root);
        let popover = NSPopover::new(mtm);
        popover.setBehavior(NSPopoverBehavior::Transient);
        popover.setAnimates(false);
        popover.setContentViewController(Some(&controller));
        popover.setDelegate(Some(ProtocolObject::from_ref(self)));
        Panel {
            popover,
            root,
            scroll,
        }
    }

    pub(super) fn toggle_popover(&self) {
        let mtm = self.mtm();
        if let Some(panel) = self.panel().filter(|p| p.popover.isShown()) {
            panel.popover.close();
            return;
        }
        // The click on the status item that dismissed a transient popover must not reopen it.
        if self
            .ivars()
            .closed_at
            .get()
            .is_some_and(|at| at.elapsed() < Duration::from_millis(300))
        {
            return;
        }
        *self.ivars().routes.borrow_mut() = vec![Route::Home];
        // A system language change takes effect the next time the panel opens.
        let ui = prefs::current_ui(self.ui().choice);
        if ui != self.ui() {
            self.ivars().ui.set(ui);
            self.refresh_status();
        }
        self.ivars().monitor.borrow_mut().clear_tool_feedback();
        // Permission may have changed in System Settings; the answer shows on the next render.
        if let Some(notifier) = self.ivars().notifier.get() {
            notifier.refresh();
        }
        let Some(button) = self.ivars().status_item.get().and_then(|i| i.button(mtm)) else {
            return;
        };
        let panel = self.new_panel();
        *self.ivars().panel.borrow_mut() = Some(panel.clone());
        self.render(true);
        activate(mtm);
        panel.popover.showRelativeToRect_ofView_preferredEdge(
            button.bounds(),
            &button,
            NSRectEdge::MinY,
        );
        if let Some(window) = panel.root.window() {
            window.makeFirstResponder(Some(&panel.root));
        }
        *self.ivars().ui_timer.borrow_mut() = Some(self.new_timer(5.0, sel!(uiTick:)));
    }

    pub(super) fn closed(&self) {
        if let Some(timer) = self.ivars().ui_timer.borrow_mut().take() {
            timer.invalidate();
        }
        self.ivars().closed_at.set(Some(Instant::now()));
        self.ivars().rendered.set(None);
        self.ivars().commands.borrow_mut().clear();
        *self.ivars().more_button.borrow_mut() = None;
        let panel = self.ivars().panel.borrow_mut().take();
        if let Some(panel) = panel {
            panel.popover.setContentViewController(None);
            // The popover is still on the stack here, calling its delegate; the pool lets it go
            // once this event is over.
            let _ = Retained::autorelease_ptr(panel.popover);
        }
    }

    pub(super) fn escape(&self) {
        let depth = self.ivars().routes.borrow().len();
        if depth > 1 {
            self.handle(Command::Back);
        } else if let Some(panel) = self.panel() {
            panel.popover.close();
        }
    }
}
