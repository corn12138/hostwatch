//! A short in-memory record of how much memory, processor and disk traffic each open app (and
//! each busy background process) used, so an issue can say which one was rising before it started, and a
//! single process that keeps a core or the disk busy can be caught even when the whole Mac is not.
//! Nothing is written to disk.
//!
//! The menu-bar app adds a point at most every `EVERY` seconds; `CAPACITY` keeps about ten minutes.
//! Each point's processor and disk figures cover the time since the previous point.

use std::collections::VecDeque;

use crate::model::Severity;
use crate::optimize::{DiskRate, Focus};

const MIB: u64 = 1024 * 1024;

pub const EVERY: u64 = 30;
pub const CAPACITY: usize = 21;
/// How far before an issue started to look.
pub const LOOKBACK: u64 = 300;
/// Rises smaller than this are ordinary fluctuation.
pub const MEMORY_RISE: u64 = 256 * MIB;
/// Average processor use, percent of one core, worth naming.
pub const CPU_BUSY: f64 = 25.0;
const NAMED: usize = 2;
/// Background processes are kept in a point only above one of these, to keep points small.
pub const BACKGROUND_CPU: f64 = 5.0;
pub const BACKGROUND_MEMORY: u64 = 512 * MIB;
/// Bytes per second.
pub const BACKGROUND_DISK: f64 = 1e6;
/// A runaway averages at least one full core over `LOOKBACK`.
pub const RUNAWAY_CPU: f64 = 100.0;
/// Average read + write traffic worth raising, bytes per second.
const HEAVY_DISK: f64 = 50e6;
/// Both are judged from measured points spanning at least this long, so slower sampling still qualifies...
pub const RUNAWAY_SPAN: u64 = 210;
/// ...and from at least this many of them.
const RUNAWAY_POINTS: usize = 3;
/// Seconds of measured use that are enough whatever the number of points.
const COVERED: u64 = LOOKBACK - EVERY;
/// Awake time a point must cover. After a wake the clock says a point is due although only
/// moments were measured, and a rate over moments would weigh as much as one over `EVERY`.
pub const MEASURABLE: std::time::Duration = std::time::Duration::from_secs(EVERY / 2);

#[derive(Clone, Debug, PartialEq)]
pub struct AppUse {
    /// Bundle identifier, or the name when there is none; matches an app across points.
    pub key: String,
    pub name: String,
    pub footprint: u64,
    /// `None` on the first point, which has nothing to measure from.
    pub cpu_percent: Option<f64>,
    /// `None` on the first point, likewise.
    pub disk: Option<DiskRate>,
    /// A process no open app started (a daemon, agent or command-line tool).
    pub background: bool,
    /// The app in front, probably in use on purpose.
    pub active: bool,
}

/// One app or background process that kept at least a core busy.
#[derive(Clone, Debug, PartialEq)]
pub struct Runaway {
    pub name: String,
    pub percent: f64,
    pub background: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RunawayCheck {
    /// Too few measured points in the window to judge.
    NotEnough,
    Clear,
    Found(Vec<Runaway>),
}

/// One app's or background process's average disk traffic.
#[derive(Clone, Debug, PartialEq)]
pub struct DiskUse {
    pub name: String,
    pub disk: DiskRate,
    pub background: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum HeavyDiskCheck {
    /// Too few measured points in the window to judge.
    NotEnough,
    Clear,
    /// The most serious severity, and everything heavy, most traffic first.
    Found(Severity, Vec<DiskUse>),
}

/// How serious an average over `LOOKBACK` is; `None` when it is ordinary. Reads count as much as
/// writes, since either keeps the disk busy. Never critical: that would alert on the first
/// reading, and most heavy traffic is a copy or backup that ends by itself.
fn disk_severity(disk: DiskRate) -> Option<Severity> {
    (disk.total() >= HEAVY_DISK).then_some(Severity::Warning)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Point {
    pub at: u64,
    pub apps: Vec<AppUse>,
}

impl Point {
    fn measured(&self) -> bool {
        self.apps.iter().any(|a| a.cpu_percent.is_some())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Rise {
    /// `from` is `None` when the app was not open at the start of the window, or a background
    /// process was below the level a point keeps.
    Memory {
        name: String,
        background: bool,
        from: Option<u64>,
        to: u64,
    },
    Cpu {
        name: String,
        background: bool,
        percent: f64,
    },
}

/// What the trail says about the minutes before an issue started.
#[derive(Clone, Debug, PartialEq)]
pub enum Lead {
    /// Fewer than two points around the start.
    NotEnough,
    /// No open app rose enough to name, between `from` and `to`.
    Quiet { from: u64, to: u64 },
    Rose {
        from: u64,
        to: u64,
        rises: Vec<Rise>,
    },
}

#[derive(Default)]
pub struct Trail {
    points: VecDeque<Point>,
}

impl Trail {
    pub fn due(&self, now: u64) -> bool {
        self.points
            .back()
            .map_or(true, |p| now.saturating_sub(p.at) >= EVERY)
    }

    pub fn newest(&self) -> Option<&Point> {
        self.points.back()
    }

    pub fn push(&mut self, point: Point) {
        if self.points.back().is_some_and(|p| p.at >= point.at) {
            return;
        }
        self.points.push_back(point);
        while self.points.len() > CAPACITY {
            self.points.pop_front();
        }
    }

    /// Points of the last `LOOKBACK` seconds that measured anything, and how many seconds of use
    /// they cover: each measures from the point before it.
    fn window(&self) -> (Vec<&Point>, u64) {
        let floor = self
            .points
            .back()
            .map_or(0, |newest| newest.at.saturating_sub(LOOKBACK));
        let mut covered = 0;
        let mut before = None;
        let mut window = Vec::new();
        for point in &self.points {
            let since = before.replace(point.at).unwrap_or(point.at);
            if point.at > floor && point.measured() {
                covered += point.at - since;
                window.push(point);
            }
        }
        (window, covered)
    }

    /// `window`, when it is long enough to call something sustained: enough points spread over
    /// it, or fewer long ones that cover it, as at the 5-minute sampling interval.
    fn sustained(&self) -> Option<Vec<&Point>> {
        let (window, covered) = self.window();
        let spread = window
            .first()
            .zip(self.points.back())
            .is_some_and(|(first, newest)| newest.at.saturating_sub(first.at) >= RUNAWAY_SPAN);
        (window.len() >= RUNAWAY_POINTS && spread || covered >= COVERED).then_some(window)
    }

    /// Whether any app or background process averaged `RUNAWAY_CPU` over the last `LOOKBACK`
    /// seconds without being in front at any point of it. Most busy first.
    pub fn runaway(&self) -> RunawayCheck {
        let Some(window) = self.sustained() else {
            return RunawayCheck::NotEnough;
        };
        let mut found: Vec<Runaway> = by_app(&window)
            .into_iter()
            .filter(|uses| !uses.iter().any(|a| a.active))
            .filter_map(|uses| {
                let percent =
                    uses.iter().filter_map(|a| a.cpu_percent).sum::<f64>() / window.len() as f64;
                (percent >= RUNAWAY_CPU).then(|| Runaway {
                    name: uses[0].name.clone(),
                    percent,
                    background: uses[0].background,
                })
            })
            .collect();
        if found.is_empty() {
            return RunawayCheck::Clear;
        }
        found.sort_by(|a, b| b.percent.total_cmp(&a.percent));
        RunawayCheck::Found(found)
    }

    /// Whether any app or background process averaged heavy disk traffic over the last
    /// `LOOKBACK` seconds without being in front at any point of it.
    pub fn heavy_disk(&self) -> HeavyDiskCheck {
        let Some(window) = self.sustained() else {
            return HeavyDiskCheck::NotEnough;
        };
        let away = by_app(&window)
            .into_iter()
            .filter(|uses| !uses.iter().any(|a| a.active));
        let found: Vec<(Severity, DiskUse)> = most_disk_first(away, window.len())
            .into_iter()
            .filter_map(|used| Some((disk_severity(used.disk)?, used)))
            .collect();
        match found.iter().map(|(severity, _)| *severity).max() {
            Some(worst) => {
                HeavyDiskCheck::Found(worst, found.into_iter().map(|(_, used)| used).collect())
            }
            None => HeavyDiskCheck::Clear,
        }
    }

    /// Average disk traffic of every recorded app and process, most first, with the seconds the
    /// average covers and when it ends. `None` before anything was measured.
    pub fn disk_users(&self) -> Option<(u64, u64, Vec<DiskUse>)> {
        let (window, covered) = self.window();
        let end = window.last()?.at;
        let users = most_disk_first(by_app(&window).into_iter(), window.len());
        Some((covered, end, users))
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.points.len()
    }

    /// Compares the window from up to `LOOKBACK` seconds before `start` to the first point at or
    /// after it (or the newest point when the issue started after it).
    pub fn lead(&self, focus: Focus, start: u64) -> Lead {
        let floor = start.saturating_sub(LOOKBACK);
        let Some(base) = self.points.iter().find(|p| p.at >= floor && p.at <= start) else {
            return Lead::NotEnough;
        };
        let Some(end) = self
            .points
            .iter()
            .find(|p| p.at >= start && p.at > base.at)
            .or_else(|| self.points.back().filter(|p| p.at > base.at))
        else {
            return Lead::NotEnough;
        };
        let (from, to) = (base.at, end.at);
        let mut rises: Vec<(f64, Rise)> = match focus {
            Focus::Memory => end
                .apps
                .iter()
                .filter_map(|app| {
                    let before = base.apps.iter().find(|b| b.key == app.key);
                    let was = before.map_or(0, |b| b.footprint);
                    let grew = app.footprint.saturating_sub(was);
                    (grew >= MEMORY_RISE).then(|| {
                        (
                            grew as f64,
                            Rise::Memory {
                                name: app.name.clone(),
                                background: app.background,
                                from: before.map(|b| b.footprint),
                                to: app.footprint,
                            },
                        )
                    })
                })
                .collect(),
            Focus::Cpu => {
                // Each point's figure covers the interval before it, so the window starts after base.
                let window: Vec<&Point> = self
                    .points
                    .iter()
                    .filter(|p| p.at > from && p.at <= to)
                    .collect();
                let measured = window
                    .iter()
                    .filter(|p| p.apps.iter().any(|a| a.cpu_percent.is_some()))
                    .count();
                if measured == 0 {
                    return Lead::NotEnough;
                }
                let mut keys: Vec<(&str, &str, bool)> = Vec::new();
                for app in window.iter().flat_map(|p| &p.apps) {
                    if !keys.iter().any(|(k, ..)| *k == app.key) {
                        keys.push((&app.key, &app.name, app.background));
                    }
                }
                keys.into_iter()
                    .filter_map(|(key, name, background)| {
                        // An app missing from a point used nothing then.
                        let total: f64 = window
                            .iter()
                            .flat_map(|p| p.apps.iter().filter(|a| a.key == key))
                            .filter_map(|a| a.cpu_percent)
                            .sum();
                        let percent = total / measured as f64;
                        (percent >= CPU_BUSY).then(|| {
                            (
                                percent,
                                Rise::Cpu {
                                    name: name.to_string(),
                                    background,
                                    percent,
                                },
                            )
                        })
                    })
                    .collect()
            }
        };
        if rises.is_empty() {
            return Lead::Quiet { from, to };
        }
        rises.sort_by(|a, b| b.0.total_cmp(&a.0));
        Lead::Rose {
            from,
            to,
            rises: rises.into_iter().take(NAMED).map(|(_, r)| r).collect(),
        }
    }
}

/// Each app's or process's records in the window, in order of first appearance.
fn by_app<'a>(window: &[&'a Point]) -> Vec<Vec<&'a AppUse>> {
    let mut apps: Vec<Vec<&AppUse>> = Vec::new();
    for app in window.iter().flat_map(|p| &p.apps) {
        match apps.iter_mut().find(|uses| uses[0].key == app.key) {
            Some(uses) => uses.push(app),
            None => apps.push(vec![app]),
        }
    }
    apps
}

/// Averages over all `points`: an app missing from one used too little to be recorded then.
fn most_disk_first<'a>(apps: impl Iterator<Item = Vec<&'a AppUse>>, points: usize) -> Vec<DiskUse> {
    let mut used: Vec<DiskUse> = apps
        .map(|uses| {
            let sum = |part: fn(DiskRate) -> f64| {
                uses.iter().filter_map(|a| a.disk).map(part).sum::<f64>() / points as f64
            };
            DiskUse {
                name: uses[0].name.clone(),
                disk: DiskRate {
                    read: sum(|d| d.read),
                    written: sum(|d| d.written),
                },
                background: uses[0].background,
            }
        })
        .collect();
    used.sort_by(|a, b| b.disk.total().total_cmp(&a.disk.total()));
    used
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::advice::GIB;

    fn app(key: &str, footprint: u64, cpu: Option<f64>) -> AppUse {
        AppUse {
            key: key.into(),
            name: key.to_uppercase(),
            footprint,
            cpu_percent: cpu,
            disk: None,
            background: false,
            active: false,
        }
    }

    #[test]
    fn a_single_process_keeping_a_core_busy_is_a_runaway() {
        let mut trail = Trail::default();
        assert_eq!(trail.runaway(), RunawayCheck::NotEnough);
        trail.push(point(0, vec![app("daemon", 0, None)]));
        for i in 1..=8u64 {
            let mut daemon = app("daemon", 0, Some(150.0));
            daemon.background = true;
            let mut editor = app("editor", 0, Some(300.0));
            editor.active = i == 3;
            let short = app("short", 0, Some(if i == 1 { 900.0 } else { 0.0 }));
            trail.push(point(i * EVERY, vec![daemon, editor, short]));
        }
        // The editor was in front once, so it is in use on purpose. The short burst averages
        // 900 / 8 = 112.5% and counts too, ranked below the steadier daemon.
        match trail.runaway() {
            RunawayCheck::Found(found) => {
                let names: Vec<&str> = found.iter().map(|r| r.name.as_str()).collect();
                assert_eq!(names, ["DAEMON", "SHORT"]);
                assert!(found[0].background);
                assert!((found[0].percent - 150.0).abs() < 1e-9);
            }
            other => panic!("{other:?}"),
        }
        // Three minutes of record are not enough.
        let mut short = Trail::default();
        for i in 0..=6u64 {
            short.push(point(i * EVERY, vec![app("daemon", 0, Some(400.0))]));
        }
        assert_eq!(short.runaway(), RunawayCheck::NotEnough);
        // Sampling every 60 s still covers the window with five points.
        let mut slow = Trail::default();
        for i in 0..=5u64 {
            slow.push(point(i * 60, vec![app("daemon", 0, Some(400.0))]));
        }
        assert!(matches!(slow.runaway(), RunawayCheck::Found(_)));
        let mut quiet = Trail::default();
        for i in 0..=8u64 {
            quiet.push(point(i * EVERY, vec![app("daemon", 0, Some(60.0))]));
        }
        assert_eq!(quiet.runaway(), RunawayCheck::Clear);
    }

    #[test]
    fn sustained_disk_traffic_names_who_but_a_burst_does_not() {
        let io = |key: &str, mb: f64| AppUse {
            disk: Some(DiskRate {
                read: mb * 0.25e6,
                written: mb * 0.75e6,
            }),
            ..app(key, 0, Some(1.0))
        };
        let mut trail = Trail::default();
        assert_eq!(trail.heavy_disk(), HeavyDiskCheck::NotEnough);
        assert_eq!(trail.disk_users(), None);
        trail.push(point(0, vec![app("sync", 0, None)]));
        assert_eq!(trail.disk_users(), None, "nothing measured yet");
        for i in 1..=8u64 {
            let mut copy = io("copy", 900.0);
            copy.active = i == 2;
            let mut apps = vec![io("sync", 80.0), copy];
            // 240 MB/s for 30 s is 30 MB/s over the window: a burst, not a sustained load.
            if i == 5 {
                apps.push(io("burst", 240.0));
            }
            trail.push(point(i * EVERY, apps));
        }
        match trail.heavy_disk() {
            HeavyDiskCheck::Found(_, found) => {
                assert_eq!(found.len(), 1, "{found:?}");
                assert_eq!(found[0].name, "SYNC");
                assert!((found[0].disk.read - 20e6).abs() < 1.0);
                assert!((found[0].disk.written - 60e6).abs() < 1.0);
            }
            other => panic!("{other:?}"),
        }
        // The page lists everyone, the app in front included.
        let (covered, end, users) = trail.disk_users().unwrap();
        assert_eq!((covered, end), (8 * EVERY, 8 * EVERY));
        let names: Vec<&str> = users.iter().map(|u| u.name.as_str()).collect();
        assert_eq!(names, ["COPY", "SYNC", "BURST"]);
        let mut quiet = Trail::default();
        for i in 0..=8u64 {
            quiet.push(point(i * EVERY, vec![io("sync", 5.0)]));
        }
        assert_eq!(quiet.heavy_disk(), HeavyDiskCheck::Clear);
    }

    #[test]
    fn five_minute_points_can_raise_and_recover_but_short_ones_do_not_stand_in() {
        let busy = |cpu| vec![app("daemon", 0, cpu)];
        // One point at the 5-minute interval is itself a 5-minute average.
        let mut slow = Trail::default();
        slow.push(point(0, busy(None)));
        assert_eq!(slow.runaway(), RunawayCheck::NotEnough);
        slow.push(point(300, busy(Some(150.0))));
        assert!(matches!(slow.runaway(), RunawayCheck::Found(_)));
        slow.push(point(600, busy(Some(1.0))));
        assert_eq!(slow.runaway(), RunawayCheck::Clear);
        // Two short points either side of a pause do not cover the window.
        let mut paused = Trail::default();
        paused.push(point(0, busy(None)));
        paused.push(point(30, busy(Some(150.0))));
        paused.push(point(270, busy(None)));
        paused.push(point(300, busy(Some(150.0))));
        assert_eq!(paused.runaway(), RunawayCheck::NotEnough);
    }

    fn point(at: u64, apps: Vec<AppUse>) -> Point {
        Point { at, apps }
    }

    #[test]
    fn records_at_most_every_interval_and_keeps_ten_minutes() {
        let mut trail = Trail::default();
        assert!(trail.due(0));
        trail.push(point(0, vec![]));
        assert!(!trail.due(EVERY - 1));
        assert!(trail.due(EVERY));
        trail.push(point(0, vec![]));
        assert_eq!(trail.len(), 1, "a point at the same time is ignored");
        for i in 1..100 {
            trail.push(point(i * EVERY, vec![]));
        }
        assert_eq!(trail.len(), CAPACITY);
    }

    #[test]
    fn memory_names_the_apps_that_grew_before_the_start() {
        let mut trail = Trail::default();
        trail.push(point(0, vec![app("old", 5 * GIB, None)]));
        trail.push(point(
            100,
            vec![app("browser", GIB, None), app("editor", GIB, None)],
        ));
        trail.push(point(
            130,
            vec![
                app("browser", 2 * GIB, Some(10.0)),
                app("editor", GIB, None),
            ],
        ));
        trail.push(point(
            400,
            vec![
                app("browser", 3 * GIB, Some(10.0)),
                app("editor", GIB + 100 * MIB, None),
                app("new", GIB, None),
            ],
        ));
        // Started at 390: the window runs from the first point within 5 minutes (100) to 400.
        assert_eq!(
            trail.lead(Focus::Memory, 390),
            Lead::Rose {
                from: 100,
                to: 400,
                rises: vec![
                    Rise::Memory {
                        name: "BROWSER".into(),
                        background: false,
                        from: Some(GIB),
                        to: 3 * GIB
                    },
                    Rise::Memory {
                        name: "NEW".into(),
                        background: false,
                        from: None,
                        to: GIB
                    },
                ],
            }
        );
        // Nothing within 5 minutes before the start.
        assert_eq!(trail.lead(Focus::Memory, 2000), Lead::NotEnough);
        // A single point is not a comparison.
        let mut one = Trail::default();
        one.push(point(0, vec![app("browser", GIB, None)]));
        assert_eq!(one.lead(Focus::Memory, 10), Lead::NotEnough);
    }

    #[test]
    fn processor_averages_the_window_and_ignores_brief_spikes() {
        let mut trail = Trail::default();
        trail.push(point(0, vec![app("encoder", 0, None)]));
        trail.push(point(
            30,
            vec![app("encoder", 0, Some(180.0)), app("spike", 0, Some(60.0))],
        ));
        trail.push(point(60, vec![app("encoder", 0, Some(160.0))]));
        trail.push(point(90, vec![app("encoder", 0, Some(170.0))]));
        match trail.lead(Focus::Cpu, 90) {
            Lead::Rose { from, to, rises } => {
                assert_eq!((from, to), (0, 90));
                // spike: 60 / 3 points = 20%, below the floor.
                assert_eq!(rises.len(), 1);
                assert!(
                    matches!(&rises[0], Rise::Cpu { name, percent, .. } if name == "ENCODER" && (*percent - 170.0).abs() < 1e-9)
                );
            }
            other => panic!("{other:?}"),
        }
        let mut quiet = Trail::default();
        quiet.push(point(0, vec![app("a", 0, None)]));
        quiet.push(point(30, vec![app("a", 0, Some(5.0))]));
        assert_eq!(quiet.lead(Focus::Cpu, 30), Lead::Quiet { from: 0, to: 30 });
        // Only the unmeasured first point inside the window: no average to give.
        let mut first = Trail::default();
        first.push(point(0, vec![app("a", 0, None)]));
        first.push(point(30, vec![app("a", 0, None)]));
        assert_eq!(first.lead(Focus::Cpu, 30), Lead::NotEnough);
    }
}
