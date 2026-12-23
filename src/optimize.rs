//! One-click optimization: which open apps to ask to quit, and what happened to each request.
//!
//! The only action is a normal quit request to apps the person opened (like ⌘Q): apps may ask to
//! save or decline, nothing is force-killed, no files or settings change. Helper processes count
//! toward the app that started them. Whether the alert then recovers is still decided by the
//! alert Engine from later samples.

use std::collections::HashMap;

use crate::monitor::Group;

/// Apps that keep the desktop working or are Hostwatch itself; never offered.
const PROTECTED: &[&str] = &[
    "com.apple.finder",
    "com.apple.dock",
    "com.apple.loginwindow",
    "com.apple.systemuiserver",
    "com.apple.controlcenter",
    "com.apple.WindowManager",
    "io.github.corn12138.hostwatch",
];

const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;
/// Offered at all / preselected; product heuristics.
const MEMORY_FLOOR: u64 = 200 * MIB;
const MEMORY_PRESELECT: u64 = GIB;
const CPU_FLOOR: f64 = 5.0;
const CPU_PRESELECT: f64 = 25.0;
const MAX_ROWS: usize = 5;
const MAX_PRESELECTED: usize = 3;
/// Length of the CPU measurement window.
pub const CPU_WINDOW_MS: u64 = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Memory,
    Cpu,
}

impl Focus {
    /// The resource whose biggest users are offered for an issue; neither disk issue offers a quit:
    /// space is not freed by it, and stopping a copy or backup midway can lose work.
    pub fn for_group(group: Group) -> Option<Self> {
        match group {
            Group::Memory => Some(Focus::Memory),
            Group::Cpu | Group::Thermal => Some(Focus::Cpu),
            Group::Disk | Group::DiskActivity => None,
        }
    }
}

/// A regular app the person can see in the Dock.
#[derive(Clone, Debug, PartialEq)]
pub struct RunningApp {
    pub pid: u32,
    pub name: String,
    pub bundle_id: Option<String>,
    pub active: bool,
}

/// One process at one moment.
#[derive(Clone, Debug, PartialEq)]
pub struct ProcSample {
    pub pid: u32,
    pub ppid: u32,
    pub name: String,
    pub footprint: u64,
    pub cpu_ns: u64,
    pub disk_read: u64,
    pub disk_written: u64,
}

/// Disk traffic over a window, bytes per second.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DiskRate {
    pub read: f64,
    pub written: f64,
}

impl DiskRate {
    pub fn total(self) -> f64 {
        self.read + self.written
    }
}

/// What a group of processes used between two moments.
#[derive(Default)]
struct Used {
    footprint: u64,
    cpu_ns: u64,
    disk_read: u64,
    disk_written: u64,
    processes: usize,
}

impl Used {
    /// A process without a baseline adds memory only.
    fn add(&mut self, before: Option<&ProcSample>, after: &ProcSample) {
        self.footprint += after.footprint;
        self.processes += 1;
        if let Some(before) = before {
            self.cpu_ns += after.cpu_ns.saturating_sub(before.cpu_ns);
            self.disk_read += after.disk_read.saturating_sub(before.disk_read);
            self.disk_written += after.disk_written.saturating_sub(before.disk_written);
        }
    }

    fn cpu_percent(&self, elapsed_ns: u64) -> f64 {
        self.cpu_ns as f64 / elapsed_ns.max(1) as f64 * 100.0
    }

    fn disk(&self, elapsed_ns: u64) -> DiskRate {
        let seconds = elapsed_ns.max(1) as f64 / 1e9;
        DiskRate {
            read: self.disk_read as f64 / seconds,
            written: self.disk_written as f64 / seconds,
        }
    }
}

/// Processes that belong to no open app (daemons, agents, command-line tools), summed by name.
#[derive(Clone, Debug, PartialEq)]
pub struct Background {
    pub name: String,
    pub footprint_bytes: u64,
    /// Percent of one core over the window.
    pub cpu_percent: f64,
    pub disk: DiskRate,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub pid: u32,
    pub name: String,
    pub bundle_id: Option<String>,
    /// The app and every process it started.
    pub footprint_bytes: u64,
    /// Percent of one core over the measurement window, as Activity Monitor counts it.
    pub cpu_percent: f64,
    pub disk: DiskRate,
    pub processes: usize,
    /// The app in front, probably in use: shown but never preselected.
    pub active: bool,
    pub selected: bool,
}

/// Ranks open apps by the resource behind the alert.
pub fn plan(
    focus: Focus,
    apps: &[RunningApp],
    before: &[ProcSample],
    after: &[ProcSample],
    elapsed_ns: u64,
    own_pid: u32,
) -> Vec<Candidate> {
    let offered = per_app(apps, before, after, elapsed_ns, own_pid)
        .into_iter()
        .filter(|c| match focus {
            Focus::Memory => c.footprint_bytes >= MEMORY_FLOOR,
            Focus::Cpu => c.cpu_percent >= CPU_FLOOR,
        })
        .collect();
    rank(focus, offered)
}

/// Every offered open app with its own and its helpers' memory, and CPU over the window.
/// Processes without a baseline in `before` contribute no CPU or disk traffic.
pub fn per_app(
    apps: &[RunningApp],
    before: &[ProcSample],
    after: &[ProcSample],
    elapsed_ns: u64,
    own_pid: u32,
) -> Vec<Candidate> {
    let offered: HashMap<u32, &RunningApp> = apps
        .iter()
        .filter(|app| app.pid != own_pid)
        .filter(|app| {
            app.bundle_id
                .as_deref()
                .map_or(true, |id| !PROTECTED.contains(&id))
        })
        .map(|app| (app.pid, app))
        .collect();
    let parent: HashMap<u32, u32> = after.iter().map(|p| (p.pid, p.ppid)).collect();
    let earlier: HashMap<u32, &ProcSample> = before.iter().map(|p| (p.pid, p)).collect();
    let owner = |pid| owner(&parent, |pid| offered.contains_key(&pid), pid);
    let mut totals: HashMap<u32, Used> = HashMap::new();
    for process in after {
        let Some(app) = owner(process.pid) else {
            continue;
        };
        totals
            .entry(app)
            .or_default()
            .add(earlier.get(&process.pid).copied(), process);
    }
    totals
        .into_iter()
        .map(|(pid, used)| {
            let app = offered[&pid];
            Candidate {
                pid,
                name: app.name.clone(),
                bundle_id: app.bundle_id.clone(),
                footprint_bytes: used.footprint,
                cpu_percent: used.cpu_percent(elapsed_ns),
                disk: used.disk(elapsed_ns),
                processes: used.processes,
                active: app.active,
                selected: false,
            }
        })
        .collect()
}

/// The app (by pid) a process belongs to: itself, or the nearest ancestor that is one.
fn owner(parent: &HashMap<u32, u32>, is_app: impl Fn(u32) -> bool, mut pid: u32) -> Option<u32> {
    // Parent chains are short; the bound guards against a pid reused into a cycle.
    for _ in 0..32 {
        if is_app(pid) {
            return Some(pid);
        }
        match parent.get(&pid) {
            Some(&ppid) if ppid > 1 && ppid != pid => pid = ppid,
            _ => return None,
        }
    }
    None
}

/// Every readable process that no regular app started (any regular app, protected ones
/// included), summed by process name, with CPU and disk traffic over the window. Hostwatch itself is left out.
pub fn background(
    apps: &[RunningApp],
    before: &[ProcSample],
    after: &[ProcSample],
    elapsed_ns: u64,
    own_pid: u32,
) -> Vec<Background> {
    let regular: HashMap<u32, ()> = apps.iter().map(|a| (a.pid, ())).collect();
    let parent: HashMap<u32, u32> = after.iter().map(|p| (p.pid, p.ppid)).collect();
    let earlier: HashMap<u32, &ProcSample> = before.iter().map(|p| (p.pid, p)).collect();
    let mut totals: HashMap<&str, Used> = HashMap::new();
    for process in after {
        if process.pid == own_pid
            || process.name.is_empty()
            || owner(
                &parent,
                |pid| regular.contains_key(&pid) || pid == own_pid,
                process.pid,
            )
            .is_some()
        {
            continue;
        }
        totals
            .entry(&process.name)
            .or_default()
            .add(earlier.get(&process.pid).copied(), process);
    }
    totals
        .into_iter()
        .map(|(name, used)| Background {
            name: name.to_string(),
            footprint_bytes: used.footprint,
            cpu_percent: used.cpu_percent(elapsed_ns),
            disk: used.disk(elapsed_ns),
        })
        .collect()
}

fn rank(focus: Focus, mut candidates: Vec<Candidate>) -> Vec<Candidate> {
    candidates.sort_by(|a, b| match focus {
        Focus::Memory => b.footprint_bytes.cmp(&a.footprint_bytes),
        Focus::Cpu => b.cpu_percent.total_cmp(&a.cpu_percent),
    });
    candidates.truncate(MAX_ROWS);
    let mut preselected = 0;
    for candidate in &mut candidates {
        let heavy = match focus {
            Focus::Memory => candidate.footprint_bytes >= MEMORY_PRESELECT,
            Focus::Cpu => candidate.cpu_percent >= CPU_PRESELECT,
        };
        if heavy && !candidate.active && preselected < MAX_PRESELECTED {
            candidate.selected = true;
            preselected += 1;
        }
    }
    candidates
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuitState {
    /// Request delivered; the app has not quit yet.
    Requested,
    /// The system did not deliver the request (the app is gone or refused).
    NotSent,
    Quit,
    /// Still running when checked; usually waiting for the person to save or confirm.
    StillRunning,
}

#[derive(Clone, Debug, PartialEq)]
pub struct QuitOutcome {
    pub pid: u32,
    pub name: String,
    pub state: QuitState,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Optimization {
    Analyzing {
        group: Group,
        since: u64,
    },
    Ready {
        group: Group,
        at: u64,
        candidates: Vec<Candidate>,
    },
    Failed {
        group: Group,
        at: u64,
        error: String,
    },
    Applied {
        group: Group,
        at: u64,
        outcomes: Vec<QuitOutcome>,
    },
}

impl Optimization {
    pub fn group(&self) -> Group {
        match self {
            Optimization::Analyzing { group, .. }
            | Optimization::Ready { group, .. }
            | Optimization::Failed { group, .. }
            | Optimization::Applied { group, .. } => *group,
        }
    }
}

#[derive(Default)]
pub struct Optimizer {
    state: Option<Optimization>,
}

impl Optimizer {
    pub fn state(&self) -> Option<&Optimization> {
        self.state.as_ref()
    }

    /// Starts an analysis; refuses to overlap one already running.
    pub fn begin(&mut self, group: Group, now: u64) -> bool {
        if matches!(self.state, Some(Optimization::Analyzing { .. })) {
            return false;
        }
        self.state = Some(Optimization::Analyzing { group, since: now });
        true
    }

    pub fn finish(&mut self, result: Result<Vec<Candidate>, String>, now: u64) {
        let Some(Optimization::Analyzing { group, .. }) = self.state else {
            return;
        };
        self.state = Some(match result {
            Ok(candidates) => Optimization::Ready {
                group,
                at: now,
                candidates,
            },
            Err(error) => Optimization::Failed {
                group,
                at: now,
                error,
            },
        });
    }

    pub fn toggle(&mut self, pid: u32) {
        if let Some(Optimization::Ready { candidates, .. }) = &mut self.state {
            if let Some(candidate) = candidates.iter_mut().find(|c| c.pid == pid) {
                candidate.selected = !candidate.selected;
            }
        }
    }

    pub fn selected(&self) -> Vec<Candidate> {
        match &self.state {
            Some(Optimization::Ready { candidates, .. }) => {
                candidates.iter().filter(|c| c.selected).cloned().collect()
            }
            _ => Vec::new(),
        }
    }

    pub fn applied(&mut self, outcomes: Vec<QuitOutcome>, now: u64) {
        if let Some(group) = self.state.as_ref().map(Optimization::group) {
            self.state = Some(Optimization::Applied {
                group,
                at: now,
                outcomes,
            });
        }
    }

    /// Pids whose quit request is still pending a check.
    pub fn pending(&self) -> Vec<u32> {
        match &self.state {
            Some(Optimization::Applied { outcomes, .. }) => outcomes
                .iter()
                .filter(|o| o.state == QuitState::Requested)
                .map(|o| o.pid)
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Records which pending apps have quit; on the final check the rest are still running.
    pub fn verified(&mut self, quit: impl Fn(u32) -> bool, last: bool) {
        if let Some(Optimization::Applied { outcomes, .. }) = &mut self.state {
            for outcome in outcomes
                .iter_mut()
                .filter(|o| o.state == QuitState::Requested)
            {
                if quit(outcome.pid) {
                    outcome.state = QuitState::Quit;
                } else if last {
                    outcome.state = QuitState::StillRunning;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(pid: u32, name: &str, bundle: &str, active: bool) -> RunningApp {
        RunningApp {
            pid,
            name: name.into(),
            bundle_id: Some(bundle.into()),
            active,
        }
    }

    fn proc(pid: u32, ppid: u32, footprint: u64, cpu_ns: u64) -> ProcSample {
        ProcSample {
            pid,
            ppid,
            name: format!("p{pid}"),
            footprint,
            cpu_ns,
            disk_read: 0,
            disk_written: 0,
        }
    }

    const SECOND: u64 = 1_000_000_000;

    #[test]
    fn helpers_count_toward_their_app_and_protected_apps_are_never_offered() {
        let apps = [
            app(100, "Browser", "com.example.browser", false),
            app(200, "Editor", "com.example.editor", true),
            app(300, "访达", "com.apple.finder", false),
            app(400, "Hostwatch", "io.github.corn12138.hostwatch", false),
        ];
        let after = [
            proc(1, 0, 50 * MIB, 0),
            proc(100, 1, GIB, 0),
            proc(101, 100, GIB, 0),
            proc(102, 101, GIB / 2, 0),
            proc(200, 1, 2 * GIB, 0),
            proc(300, 1, 4 * GIB, 0),
            proc(400, 1, 4 * GIB, 0),
            // Started by launchd, not by an app: not attributed to anyone.
            proc(500, 1, 8 * GIB, 0),
        ];
        let plan = plan(Focus::Memory, &apps, &after, &after, SECOND, 400);
        let names: Vec<&str> = plan.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Browser", "Editor"]);
        assert_eq!(plan[0].footprint_bytes, 2 * GIB + GIB / 2);
        assert_eq!(plan[0].processes, 3);
        assert!(plan[0].selected);
        assert!(!plan[1].selected, "the app in front is never preselected");
    }

    #[test]
    fn cpu_is_measured_over_the_window_like_activity_monitor() {
        let apps = [
            app(100, "Encoder", "com.example.encoder", false),
            app(200, "Idle", "com.example.idle", false),
        ];
        let before = [proc(100, 1, 0, 0), proc(101, 100, 0, 0), proc(200, 1, 0, 5)];
        let after = [
            proc(100, 1, 0, SECOND),
            proc(101, 100, 0, SECOND / 2),
            proc(200, 1, 0, 5 + SECOND / 100),
            // Appeared during the window: no baseline, contributes no CPU.
            proc(102, 100, 0, 9 * SECOND),
        ];
        let plan = plan(Focus::Cpu, &apps, &before, &after, SECOND, 0);
        assert_eq!(plan.len(), 1, "1% is below the floor");
        assert!((plan[0].cpu_percent - 150.0).abs() < 1e-9);
        assert_eq!(plan[0].processes, 3);
        assert!(plan[0].selected);
    }

    #[test]
    fn background_sums_unowned_processes_by_name() {
        let apps = [app(100, "Browser", "com.example.browser", false)];
        let before = [
            proc(100, 1, 0, 0),
            proc(101, 100, 0, 0),
            proc(300, 1, 0, 0),
            proc(301, 1, 0, 0),
            proc(9, 1, 0, 0),
        ];
        let mut after = [
            proc(100, 1, GIB, SECOND),
            // A browser helper belongs to the browser, not the background.
            proc(101, 100, GIB, SECOND),
            proc(300, 1, GIB, SECOND / 2),
            proc(301, 1, GIB, SECOND),
            // Hostwatch itself.
            proc(9, 1, GIB, 4 * SECOND),
        ];
        after[2].name = "mdworker".into();
        after[3].name = "mdworker".into();
        let background = background(&apps, &before, &after, SECOND, 9);
        assert_eq!(background.len(), 1);
        assert_eq!(background[0].name, "mdworker");
        assert_eq!(background[0].footprint_bytes, 2 * GIB);
        assert!((background[0].cpu_percent - 150.0).abs() < 1e-9);
    }

    #[test]
    fn disk_traffic_is_a_rate_over_the_window_including_helpers() {
        let io = |pid, ppid, read, written| ProcSample {
            disk_read: read,
            disk_written: written,
            ..proc(pid, ppid, 0, 0)
        };
        let apps = [app(100, "Sync", "com.example.sync", false)];
        let before = [
            io(100, 1, 10 * MIB, 5 * MIB),
            io(101, 100, 0, 0),
            io(300, 1, 7, 7),
        ];
        let after = [
            io(100, 1, 30 * MIB, 5 * MIB),
            io(101, 100, 0, 40 * MIB),
            // No baseline: its lifetime total is not this window's traffic.
            io(102, 100, GIB, GIB),
            // A reused pid whose counter went backwards adds nothing.
            io(300, 1, 0, 7 + 2 * MIB),
        ];
        let used = per_app(&apps, &before, &after, 2 * SECOND, 0);
        assert_eq!(used[0].disk.read, 10.0 * MIB as f64);
        assert_eq!(used[0].disk.written, 20.0 * MIB as f64);
        assert_eq!(used[0].disk.total(), 30.0 * MIB as f64);
        let rest = background(&apps, &before, &after, 2 * SECOND, 0);
        assert_eq!(rest[0].disk.read, 0.0);
        assert_eq!(rest[0].disk.written, MIB as f64);
    }

    #[test]
    fn at_most_three_are_preselected() {
        let apps: Vec<RunningApp> = (1..=7)
            .map(|i| {
                app(
                    i * 10,
                    &format!("App{i}"),
                    &format!("com.example.{i}"),
                    false,
                )
            })
            .collect();
        let after: Vec<ProcSample> = (1..=7)
            .map(|i| proc(i * 10, 1, i as u64 * GIB, 0))
            .collect();
        let plan = plan(Focus::Memory, &apps, &after, &after, SECOND, 0);
        assert_eq!(plan.len(), MAX_ROWS);
        assert_eq!(plan[0].name, "App7");
        assert_eq!(plan.iter().filter(|c| c.selected).count(), 3);
    }

    #[test]
    fn lifecycle_toggles_applies_and_verifies() {
        let mut optimizer = Optimizer::default();
        assert!(optimizer.begin(Group::Memory, 1));
        assert!(
            !optimizer.begin(Group::Memory, 2),
            "no overlapping analysis"
        );
        let candidate = |pid, selected| Candidate {
            pid,
            name: format!("A{pid}"),
            bundle_id: None,
            footprint_bytes: GIB,
            cpu_percent: 0.0,
            disk: DiskRate::default(),
            processes: 1,
            active: false,
            selected,
        };
        optimizer.finish(Ok(vec![candidate(1, true), candidate(2, false)]), 3);
        optimizer.toggle(2);
        optimizer.toggle(1);
        let selected: Vec<u32> = optimizer.selected().iter().map(|c| c.pid).collect();
        assert_eq!(selected, [2]);
        optimizer.applied(
            vec![
                QuitOutcome {
                    pid: 2,
                    name: "A2".into(),
                    state: QuitState::Requested,
                },
                QuitOutcome {
                    pid: 3,
                    name: "A3".into(),
                    state: QuitState::NotSent,
                },
            ],
            4,
        );
        assert_eq!(optimizer.pending(), [2]);
        optimizer.verified(|_| false, false);
        assert_eq!(
            optimizer.pending(),
            [2],
            "slow apps stay pending until the last check"
        );
        optimizer.verified(|_| false, true);
        assert!(optimizer.pending().is_empty());
        match optimizer.state() {
            Some(Optimization::Applied { outcomes, .. }) => {
                assert_eq!(outcomes[0].state, QuitState::StillRunning);
                assert_eq!(outcomes[1].state, QuitState::NotSent);
            }
            other => panic!("{other:?}"),
        }
        let mut failed = Optimizer::default();
        failed.begin(Group::Cpu, 1);
        failed.finish(Err("x".into()), 2);
        assert!(matches!(failed.state(), Some(Optimization::Failed { .. })));
    }
}

/// Manual check of background-process attribution on this Mac:
/// `cargo test real_background -- --ignored --nocapture`.
#[cfg(all(test, target_os = "macos"))]
#[test]
#[ignore]
fn real_background() {
    let sample = |t: &crate::platform::ProcTable| -> Vec<ProcSample> {
        t.readable
            .iter()
            .map(|p| ProcSample {
                pid: p.pid,
                ppid: p.ppid,
                name: p.name.clone(),
                footprint: p.footprint,
                cpu_ns: p.cpu_ns,
                disk_read: p.disk_read,
                disk_written: p.disk_written,
            })
            .collect()
    };
    let before = crate::platform::process_table().unwrap();
    let started = std::time::Instant::now();
    std::thread::sleep(std::time::Duration::from_secs(5));
    let after = crate::platform::process_table().unwrap();
    let elapsed = started.elapsed().as_nanos() as u64;
    // No app list in a test: every readable process counts as background here.
    let mut all = background(&[], &sample(&before), &sample(&after), elapsed, 0);
    all.sort_by(|a, b| b.cpu_percent.total_cmp(&a.cpu_percent));
    println!("readable {} of {}", after.readable.len(), after.listed);
    for b in all
        .iter()
        .filter(|b| b.cpu_percent >= 5.0 || b.footprint_bytes >= 512 * MIB)
        .take(12)
    {
        println!(
            "{:>6.1}% {:>8.0} MiB {}",
            b.cpu_percent,
            b.footprint_bytes as f64 / MIB as f64,
            b.name
        );
    }
}
