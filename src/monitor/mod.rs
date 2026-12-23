//! Platform-neutral state behind the menu-bar popover.
//!
//! Holds the latest sample, the alert `Engine`, bounded `History`, evidence for gaps between
//! samples, on-demand process results and tool-launch feedback. AppKit renders pages built from
//! this state by `panel`, so every transition is testable without a window server. Issue grouping
//! and Engine-owned recovery live in `issues`.

mod integrations;
mod issues;
#[cfg(test)]
pub mod tests;
pub mod trail;

use std::collections::VecDeque;

use crate::advice::{self, Finding, Observation};
use crate::alerts::{Engine, History, Policy, Sample};
use crate::cleanup::Cleanup;
use crate::model::{EventKind, ProcessScan, RateStatus, Severity, SleepBlocker, Snapshot};
use crate::optimize::Optimizer;
use crate::space::Space;
use crate::update::Updater;
pub use integrations::{Integrations, LoginItem, NoticeAccess};
pub use issues::{ActiveRule, Current, Group, Issue, Recovery};
use trail::{HeavyDiskCheck, Point, RunawayCheck, Trail};

/// One app or background process keeping at least a core busy; judged from the trail.
pub const RUNAWAY_RULE: &str = "runaway_process";
const RUNAWAY_ACTION: &str = "打开活动监视器 → CPU，按「% CPU」排序确认是哪个进程；正在导出、编译或备份时属于正常，否则用它自己的退出命令退出，或重新启动该应用。";

/// One app or background process reading and writing heavily; judged from the trail.
pub const HEAVY_DISK_RULE: &str = "heavy_disk";
const HEAVY_DISK_ACTION: &str = "打开活动监视器 → 磁盘，找到上面的进程，看它的「写入字节」或「读取字节」是否还在快速增加（启动以来的累计值）；正在复制、下载、备份或编译时属于正常，等它完成即可。";

pub const INTERVAL_PRESETS: [u64; 5] = [5, 10, 30, 60, 300];
pub const INTERVAL_RANGE: std::ops::RangeInclusive<u64> = 5..=3600;

/// Read-only system tools that handling steps point to. Opening one never changes system state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    ActivityMonitor,
    StorageSettings,
    NotificationSettings,
    LoginItemSettings,
    /// A folder shown in Finder.
    Finder,
}

/// Recorded evidence about time between samples. Only these explain a gap; a long timestamp
/// difference on its own is shown as "no data", never as sleep.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// A collection attempt failed.
    Failed(u64),
    Paused(u64),
    Resumed(u64),
    /// The sample at this time measured wall time running far ahead of monotonic time.
    SleepGap(u64),
    /// Sampling cadence in effect from this time.
    Interval(u64, u64),
}

impl Mark {
    fn at(self) -> u64 {
        match self {
            Mark::Failed(t)
            | Mark::Paused(t)
            | Mark::Resumed(t)
            | Mark::SleepGap(t)
            | Mark::Interval(t, _) => t,
        }
    }
}

pub struct Latest {
    pub snapshot: Snapshot,
    pub findings: Vec<Finding>,
}

impl Latest {
    pub fn observation(&self, id: &str) -> Option<&Observation> {
        self.findings
            .iter()
            .find(|f| f.id == id)
            .map(|f| &f.observation)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    /// No collection attempt yet.
    Loading,
    Paused,
    /// The newest collection attempt failed as a whole.
    Failed,
    /// Sampling is running but no attempt happened for several intervals.
    Stale,
    Issues(Severity),
    /// Every active issue currently reads normal and awaits Engine confirmation.
    Recovering,
    /// Some sources or rules could not be judged.
    Partial,
    /// First sample after start or resume: rates need one more sample.
    Warmup,
    Normal,
}

#[derive(Debug)]
pub struct ProcessResult {
    pub at: u64,
    pub outcome: Result<ProcessScan, String>,
}

#[derive(Debug)]
pub enum Processes {
    NotRead,
    Loading {
        since: u64,
        previous: Option<ProcessResult>,
    },
    Done(ProcessResult),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolFeedback {
    pub tool: Tool,
    pub at: u64,
    pub result: Result<(), String>,
}

pub struct Monitor {
    interval: u64,
    paused: bool,
    paused_at: Option<u64>,
    engine: Engine,
    history: History,
    marks: VecDeque<Mark>,
    /// Latest successful sample; kept after a failure only for its timestamp and old values,
    /// which are never presented as current.
    latest: Option<Latest>,
    failure: Option<(u64, String)>,
    consecutive_failures: u32,
    /// Most recent collection attempt, interval change or resume; staleness is measured from it.
    cadence_from: Option<u64>,
    /// Groups whose last active rule recovered in the newest sample.
    recovered: Option<(u64, Vec<Group>)>,
    /// Groups the Engine raised or escalated in the newest sample; what notifications announce.
    raised: Vec<Group>,
    processes: Processes,
    tool: Option<ToolFeedback>,
    optimizer: Optimizer,
    integrations: Integrations,
    /// Per-app use over the last minutes, for what changed before an issue.
    trail: Trail,
    /// The runaway rule's newest reading, judged from the trail rather than from a sample.
    runaway: Option<Finding>,
    /// The heavy-disk rule's newest reading, also from the trail.
    heavy_disk: Option<Finding>,
    space: Space,
    /// Newest read of what keeps the Mac awake, and when.
    awake: Option<(u64, Result<Vec<SleepBlocker>, String>)>,
    update: Updater,
    cleanup: Cleanup,
}

impl Monitor {
    pub fn new(interval: u64) -> Self {
        let mut marks = VecDeque::new();
        marks.push_back(Mark::Interval(0, interval));
        Self {
            interval,
            paused: false,
            paused_at: None,
            engine: Engine::new(Policy::default()),
            history: History::new(),
            marks,
            latest: None,
            failure: None,
            consecutive_failures: 0,
            cadence_from: None,
            recovered: None,
            raised: Vec::new(),
            processes: Processes::NotRead,
            tool: None,
            optimizer: Optimizer::default(),
            integrations: Integrations::default(),
            trail: Trail::default(),
            runaway: None,
            heavy_disk: None,
            awake: None,
            update: Updater::new(env!("CARGO_PKG_VERSION"), true, None),
            cleanup: Cleanup::new(std::env::var_os("HOME").map_or_else(|| "/".into(), Into::into)),
            space: Space::new(std::env::var_os("HOME").map_or_else(|| "/".into(), Into::into)),
        }
    }

    pub fn interval(&self) -> u64 {
        self.interval
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    pub fn paused_at(&self) -> Option<u64> {
        self.paused_at
    }

    pub fn policy(&self) -> Policy {
        self.engine.policy()
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    pub fn marks(&self) -> impl Iterator<Item = &Mark> {
        self.marks.iter()
    }

    pub fn latest(&self) -> Option<&Latest> {
        self.latest.as_ref()
    }

    pub fn failure(&self) -> Option<(u64, &str, u32)> {
        self.failure
            .as_ref()
            .map(|(at, error)| (*at, error.as_str(), self.consecutive_failures))
    }

    /// The latest sample when it describes the newest attempt.
    pub fn current(&self) -> Option<&Latest> {
        self.latest.as_ref().filter(|_| self.failure.is_none())
    }

    pub fn recovered(&self) -> Option<(u64, &[Group])> {
        self.recovered.as_ref().map(|(at, g)| (*at, g.as_slice()))
    }

    pub fn raised(&self) -> &[Group] {
        &self.raised
    }

    pub fn integrations(&self) -> &Integrations {
        &self.integrations
    }

    /// Notification and login-item state; never touches samples or the Engine.
    pub fn integrations_mut(&mut self) -> &mut Integrations {
        &mut self.integrations
    }

    pub fn trail(&self) -> &Trail {
        &self.trail
    }

    #[cfg(test)]
    pub fn trail_mut(&mut self) -> &mut Trail {
        &mut self.trail
    }

    /// Adds per-app use and judges the runaway and heavy-disk rules from it. They go through the
    /// Engine like the sample rules, so each needs two abnormal points to raise and two clear to
    /// recover; while there are too few points neither is judged at all, so it never reads as
    /// unknown.
    pub fn record_trail(&mut self, point: Point) {
        let at = point.at;
        self.trail.push(point);
        let runaway = match self.trail.runaway() {
            RunawayCheck::NotEnough => None,
            RunawayCheck::Clear => Some(Observation::Clear),
            RunawayCheck::Found(found) => {
                let top = &found[0];
                Some(Observation::Abnormal(
                    Severity::Warning,
                    format!("{} 5 分钟平均占用 {:.0}% 处理器", top.name, top.percent),
                ))
            }
        };
        if let Some(observation) = runaway {
            self.runaway = Some(self.judge(at, RUNAWAY_RULE, RUNAWAY_ACTION, observation));
        }
        let heavy_disk = match self.trail.heavy_disk() {
            HeavyDiskCheck::NotEnough => None,
            HeavyDiskCheck::Clear => Some(Observation::Clear),
            HeavyDiskCheck::Found(severity, found) => {
                let top = &found[0];
                Some(Observation::Abnormal(
                    severity,
                    format!(
                        "{} 5 分钟平均读写 {:.0} MB/s",
                        top.name,
                        top.disk.total() / 1e6
                    ),
                ))
            }
        };
        if let Some(observation) = heavy_disk {
            self.heavy_disk = Some(self.judge(at, HEAVY_DISK_RULE, HEAVY_DISK_ACTION, observation));
        }
    }

    /// Passes one trail-based reading through the Engine and notes the group it raised or cleared.
    fn judge(
        &mut self,
        at: u64,
        id: &'static str,
        action: &'static str,
        observation: Observation,
    ) -> Finding {
        let finding = Finding {
            id,
            observation,
            action,
        };
        let before = self.active_groups();
        for event in self.engine.observe(at, std::slice::from_ref(&finding)) {
            let Some(group) = Group::of_rule(event.id) else {
                continue;
            };
            if event.kind != EventKind::Recovered && !self.raised.contains(&group) {
                self.raised.push(group);
            }
        }
        let after = self.active_groups();
        let cleared = before.into_iter().filter(|g| !after.contains(g));
        let (_, groups) = self.recovered.get_or_insert_with(|| (at, Vec::new()));
        groups.extend(cleared);
        if groups.is_empty() {
            self.recovered = None;
        }
        finding
    }

    pub fn awake(&self) -> Option<&(u64, Result<Vec<SleepBlocker>, String>)> {
        self.awake.as_ref()
    }

    /// A read of power assertions; never touches samples or the Engine.
    pub fn set_awake(&mut self, at: u64, result: Result<Vec<SleepBlocker>, String>) {
        self.awake = Some((at, result));
    }

    pub fn cleanup(&self) -> &Cleanup {
        &self.cleanup
    }

    /// Cleanup suggestions; never touch samples or the Engine.
    pub fn cleanup_mut(&mut self) -> &mut Cleanup {
        &mut self.cleanup
    }

    pub fn update(&self) -> &Updater {
        &self.update
    }

    /// Self-update state; never touches samples or the Engine.
    pub fn update_mut(&mut self) -> &mut Updater {
        &mut self.update
    }

    pub fn space(&self) -> &Space {
        &self.space
    }

    /// Folder scans; never touch samples or the Engine.
    pub fn space_mut(&mut self) -> &mut Space {
        &mut self.space
    }

    pub fn processes(&self) -> &Processes {
        &self.processes
    }

    pub fn tool_feedback(&self) -> Option<&ToolFeedback> {
        self.tool.as_ref()
    }

    pub fn optimizer(&self) -> &Optimizer {
        &self.optimizer
    }

    /// Quit requests never touch samples or the Engine.
    pub fn optimizer_mut(&mut self) -> &mut Optimizer {
        &mut self.optimizer
    }

    pub fn record(&mut self, result: Result<Snapshot, String>, now: u64) {
        self.cadence_from = Some(now);
        self.recovered = None;
        self.raised.clear();
        let snapshot = match result {
            Ok(snapshot) => snapshot,
            Err(error) => {
                // The engine sees nothing: a failed sample neither confirms nor clears alerts.
                if !matches!(self.marks.back(), Some(Mark::Failed(_))) {
                    self.marks.push_back(Mark::Failed(now));
                }
                self.failure = Some((now, error));
                self.consecutive_failures += 1;
                return;
            }
        };
        self.failure = None;
        self.consecutive_failures = 0;
        let at = snapshot.unix_seconds;
        if snapshot.activity.status == RateStatus::SleepGap {
            self.marks.push_back(Mark::SleepGap(at));
        }
        self.history.push(Sample::from_snapshot(&snapshot));
        self.prune_marks();
        let before = self.active_groups();
        let findings = advice::assess(&snapshot);
        for event in self.engine.observe(at, &findings) {
            if event.kind == EventKind::Recovered {
                continue;
            }
            if let Some(group) = Group::of_rule(event.id) {
                if !self.raised.contains(&group) {
                    self.raised.push(group);
                }
            }
        }
        let after = self.active_groups();
        let recovered: Vec<Group> = before.into_iter().filter(|g| !after.contains(g)).collect();
        if !recovered.is_empty() {
            self.recovered = Some((at, recovered));
        }
        self.latest = Some(Latest { snapshot, findings });
    }

    /// Returns whether sampling should be (re)scheduled; changing it while paused does not resume.
    pub fn set_interval(&mut self, seconds: u64, now: u64) -> bool {
        if !INTERVAL_RANGE.contains(&seconds) || seconds == self.interval {
            return false;
        }
        self.interval = seconds;
        self.marks.push_back(Mark::Interval(now, seconds));
        if !self.paused {
            self.cadence_from = Some(now);
        }
        true
    }

    pub fn set_paused(&mut self, paused: bool, now: u64) {
        if paused == self.paused {
            return;
        }
        self.paused = paused;
        if paused {
            self.paused_at = Some(now);
            self.marks.push_back(Mark::Paused(now));
        } else {
            self.paused_at = None;
            self.marks.push_back(Mark::Resumed(now));
            self.cadence_from = Some(now);
        }
    }

    /// Records the outcome of opening a system tool. It is not a sample: health, alerts and
    /// recovery are untouched.
    pub fn note_open(&mut self, tool: Tool, result: Result<(), String>, now: u64) {
        self.tool = Some(ToolFeedback {
            tool,
            at: now,
            result,
        });
    }

    pub fn clear_tool_feedback(&mut self) {
        self.tool = None;
    }

    /// Starts an on-demand process read; refuses to overlap a read already in flight.
    pub fn begin_processes(&mut self, now: u64) -> bool {
        let previous = match std::mem::replace(&mut self.processes, Processes::NotRead) {
            Processes::Loading { since, previous } => {
                self.processes = Processes::Loading { since, previous };
                return false;
            }
            Processes::Done(result) => Some(result),
            Processes::NotRead => None,
        };
        self.processes = Processes::Loading {
            since: now,
            previous,
        };
        true
    }

    pub fn finish_processes(&mut self, outcome: Result<ProcessScan, String>, now: u64) {
        self.processes = Processes::Done(ProcessResult { at: now, outcome });
    }
    /// Whether sampling has fallen behind its schedule, e.g. after the machine slept.
    pub fn stale(&self, now: u64) -> bool {
        !self.paused
            && self
                .cadence_from
                .is_some_and(|from| now.saturating_sub(from) > 3 * self.interval + 5)
    }

    pub fn health(&self, now: u64) -> Health {
        if self.paused {
            return Health::Paused;
        }
        if self.cadence_from.is_none() {
            return Health::Loading;
        }
        if self.failure.is_some() {
            return Health::Failed;
        }
        if self.stale(now) {
            return Health::Stale;
        }
        let issues = self.issues();
        if let Some(top) = issues.first() {
            if issues
                .iter()
                .all(|i| matches!(i.recovery, Recovery::Confirming { .. }))
            {
                return Health::Recovering;
            }
            return Health::Issues(top.severity);
        }
        let Some(latest) = self.current() else {
            return Health::Loading;
        };
        if latest.snapshot.sources.iter().any(|s| !s.ok) || !unmeasured(latest).is_empty() {
            return Health::Partial;
        }
        if latest.snapshot.activity.status != RateStatus::Ready {
            return Health::Warmup;
        }
        Health::Normal
    }

    /// Cadence in effect at `t`.
    pub fn interval_at(&self, t: u64) -> u64 {
        self.marks
            .iter()
            .filter_map(|m| match *m {
                Mark::Interval(at, seconds) if at <= t => Some(seconds),
                _ => None,
            })
            .next_back()
            .unwrap_or(self.interval)
    }

    /// Drops marks older than the oldest retained sample, keeping the cadence in effect then.
    fn prune_marks(&mut self) {
        let Some(oldest) = self.history.samples().next().map(|s| s.unix_seconds) else {
            return;
        };
        let base = self.interval_at(oldest);
        let before = self.marks.len();
        self.marks.retain(|m| m.at() >= oldest);
        if self.marks.len() != before {
            self.marks.push_front(Mark::Interval(oldest, base));
        }
    }
}

/// Rules (by id) the newest sample could not judge. While rates are warming up, the
/// rate-based rules are expected to be unknown and are reported as warmup instead.
pub fn unmeasured(latest: &Latest) -> Vec<&'static str> {
    let rates_pending = latest.snapshot.activity.status != RateStatus::Ready;
    latest
        .findings
        .iter()
        .filter(|f| f.observation == Observation::Unknown)
        .filter(|f| !(rates_pending && matches!(f.id, "swap_activity" | "cpu_saturation")))
        .map(|f| f.id)
        .collect()
}
