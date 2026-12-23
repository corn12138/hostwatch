//! Suggestions for freeing disk space: known places that only hold data apps and tools rebuild
//! by themselves (caches, logs, build products). Scanning only reads sizes; nothing moves until
//! the person ticks items and confirms, and then they go to the Trash, where they can be put
//! back. Hostwatch never empties the Trash.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::space;

mod web;

/// Smaller items are not worth a row.
pub const MIN_BYTES: u64 = 50_000_000;
pub const BUDGET: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cost {
    /// Rebuilt automatically and quickly; ticked by default.
    Free,
    /// Rebuilt, but it costs a long build or a large download; not ticked by default.
    Costly,
}

pub struct Rule {
    pub id: &'static str,
    /// Relative to the home folder.
    pub folder: &'static str,
    /// One item per sub-folder (app caches) or one item for everything inside.
    pub each: bool,
    pub cost: Cost,
    /// The app that uses this folder; while it runs, the item cannot be ticked.
    pub app: Option<&'static str>,
}

/// Caches inside apps' own data folders; found by `web`, not by folder alone.
const WEB: &str = "web_caches";

/// In the order they are scanned, most space usually first.
pub const RULES: &[Rule] = &[
    Rule {
        id: "app_caches",
        folder: "Library/Caches",
        each: true,
        cost: Cost::Free,
        app: None,
    },
    Rule {
        id: WEB,
        folder: web::ROOTS[0],
        each: true,
        cost: Cost::Free,
        app: None,
    },
    Rule {
        id: "xcode_derived",
        folder: "Library/Developer/Xcode/DerivedData",
        each: false,
        cost: Cost::Free,
        app: Some("com.apple.dt.Xcode"),
    },
    Rule {
        id: "simulator_caches",
        folder: "Library/Developer/CoreSimulator/Caches",
        each: false,
        cost: Cost::Free,
        app: Some("com.apple.iphonesimulator"),
    },
    Rule {
        id: "logs",
        folder: "Library/Logs",
        each: false,
        cost: Cost::Free,
        app: None,
    },
    Rule {
        id: "npm",
        folder: ".npm/_cacache",
        each: false,
        cost: Cost::Free,
        app: None,
    },
    Rule {
        id: "device_support",
        folder: "Library/Developer/Xcode/iOS DeviceSupport",
        each: true,
        cost: Cost::Costly,
        app: Some("com.apple.dt.Xcode"),
    },
    Rule {
        id: "tool_caches",
        folder: ".cache",
        each: true,
        cost: Cost::Costly,
        app: None,
    },
    Rule {
        id: "cargo",
        folder: ".cargo/registry/cache",
        each: false,
        cost: Cost::Costly,
        app: None,
    },
    Rule {
        id: "gradle",
        folder: ".gradle/caches",
        each: false,
        cost: Cost::Costly,
        app: None,
    },
];

pub fn rule(id: &str) -> Option<&'static Rule> {
    RULES.iter().find(|r| r.id == id)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub rule: &'static str,
    /// A sub-folder's name for per-folder rules; empty for whole-folder rules.
    pub name: String,
    /// What moves to the Trash: one folder, or everything inside a whole-folder rule (the folder
    /// itself stays, so the apps that write there keep working).
    pub paths: Vec<PathBuf>,
    pub bytes: u64,
    /// Part could not be measured in time: at least `bytes`.
    pub partial: bool,
    /// The app using it is running, or something has a file in it open; quit it first.
    pub in_use: bool,
    /// An open file inside any of these means the item is in use.
    pub watch: Vec<PathBuf>,
    pub selected: bool,
}

/// Apple's own caches are left alone; so is a cache whose folder is not named after an app
/// (reverse-DNS), since it cannot be told who owns it.
fn app_cache_name(name: &str) -> bool {
    name.matches('.').count() >= 2 && !name.to_ascii_lowercase().starts_with("com.apple.")
}

/// What is being used right now.
#[derive(Default)]
pub struct Activity {
    /// Bundle identifiers of running apps.
    pub running: Vec<String>,
    /// Files open under the home folder; `None` when that could not be read.
    pub open: Option<Vec<PathBuf>>,
}

impl Activity {
    fn runs(&self, id: &str) -> bool {
        self.running.iter().any(|r| r.eq_ignore_ascii_case(id))
    }

    /// A cache named after a running app or one of its helpers (`com.example.app.updater`).
    fn runs_owner(&self, name: &str) -> bool {
        let name = name.to_ascii_lowercase();
        self.running.iter().any(|r| {
            name.strip_prefix(&r.to_ascii_lowercase())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
        })
    }

    fn opens(&self, folder: &Path) -> bool {
        self.open
            .as_ref()
            .is_some_and(|open| open.iter().any(|p| p.starts_with(folder)))
    }

    /// Whether `item` must stay where it is.
    pub fn uses(&self, item: &Item) -> bool {
        rule(item.rule).and_then(|r| r.app).is_some_and(|app| self.runs(app))
            || (item.rule == "app_caches" && self.runs_owner(&item.name))
            // These folders carry no app identity, so open files are the only sign of use.
            || (item.rule == WEB && self.open.is_none())
            || item.watch.iter().any(|folder| self.opens(folder))
    }
}

/// One item per app whose caches add up to something, all of its cache folders together.
fn scan_web(home: &Path, share: Duration, cancel: &AtomicBool, progress: &AtomicU64) -> Vec<Item> {
    let deadline = Instant::now() + share;
    let stop = || cancel.load(Ordering::Relaxed) || Instant::now() >= deadline;
    let apps = web::find(home, &stop);
    let mut left = apps.values().map(Vec::len).sum::<usize>() as u32;
    let mut items = Vec::new();
    for (owner, folders) in apps {
        let mut item = Item {
            rule: WEB,
            name: web::title(&owner),
            paths: Vec::new(),
            bytes: 0,
            partial: false,
            in_use: false,
            selected: false,
            watch: web::folders(home, &owner),
        };
        for folder in folders {
            let share = deadline.saturating_duration_since(Instant::now()) / left.max(1);
            left = left.saturating_sub(1);
            match space::scan(&folder, &[], share, cancel, progress) {
                Ok(report) => {
                    item.bytes += report.total;
                    item.partial |=
                        report.stopped.is_some() || report.entries.iter().any(|e| e.partial);
                    item.paths.push(folder);
                }
                Err(_) => item.partial = true,
            }
        }
        if item.bytes >= MIN_BYTES {
            items.push(item);
        }
    }
    items
}

/// Measures every rule's folder under `home`. Each rule gets a fair share of `budget`; sizes cut short are marked partial.
pub fn scan(
    home: &Path,
    activity: &Activity,
    budget: Duration,
    cancel: &AtomicBool,
    progress: &AtomicU64,
) -> Vec<Item> {
    let deadline = Instant::now() + budget;
    let mut items = Vec::new();
    for (index, rule) in RULES.iter().enumerate() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || cancel.load(Ordering::Relaxed) {
            break;
        }
        // A fair share of what is left, so one huge folder cannot starve the rules after it;
        // a rule that finishes early leaves its unused time to the next ones.
        let share = left / (RULES.len() - index) as u32;
        if rule.id == WEB {
            items.extend(scan_web(home, share, cancel, progress));
            continue;
        }
        let root = home.join(rule.folder);
        let Ok(mut report) = space::scan(&root, &[], share, cancel, progress) else {
            continue;
        };
        if rule.each {
            for entry in report.entries {
                if entry.bytes < MIN_BYTES || entry.kind != space::Kind::Folder {
                    continue;
                }
                let named = rule.id != "app_caches" || app_cache_name(&entry.name);
                if !named {
                    continue;
                }
                items.push(Item {
                    rule: rule.id,
                    name: entry.name,
                    watch: vec![entry.path.clone()],
                    paths: vec![entry.path],
                    bytes: entry.bytes,
                    partial: entry.partial,
                    in_use: false,
                    selected: false,
                });
            }
            continue;
        }
        if rule.id == "logs" {
            // An app keeps writing to an open log after it moves, so only the others are offered.
            report.entries.retain(|e| !activity.opens(&e.path));
            report.total = report.entries.iter().map(|e| e.bytes).sum();
        }
        if report.total >= MIN_BYTES {
            items.push(Item {
                rule: rule.id,
                name: String::new(),
                paths: report.entries.iter().map(|e| e.path.clone()).collect(),
                bytes: report.total,
                partial: report.stopped.is_some() || report.entries.iter().any(|e| e.partial),
                in_use: false,
                selected: false,
                watch: report.entries.into_iter().map(|e| e.path).collect(),
            });
        }
    }
    for item in &mut items {
        item.in_use = activity.uses(item);
        item.selected = !item.in_use && rule(item.rule).is_some_and(|rule| rule.cost == Cost::Free);
    }
    items.sort_by_key(|i| std::cmp::Reverse(i.bytes));
    items
}

/// Only paths inside a rule's folder may be moved, never the folder itself or anything else.
pub fn allowed(home: &Path, path: &Path) -> bool {
    web::allowed(home, path)
        || RULES.iter().filter(|rule| rule.id != WEB).any(|rule| {
            let root = home.join(rule.folder);
            path.starts_with(&root)
                && path != root
                && !path.components().any(|c| c.as_os_str() == "..")
        })
}

/// The reason given for an item that came into use after the scan.
pub const NOW_IN_USE: &str = "in use since the scan";

/// What moving the ticked items to the Trash did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Moved {
    /// Bytes now in the Trash (freed once the Trash is emptied).
    pub bytes: u64,
    /// Items whose every path moved.
    pub count: usize,
    /// (item, reason) for items that did not move, or moved only in part.
    pub failed: Vec<(String, String)>,
}

/// A short name for an item in messages: its folder name, or its rule for whole-folder rules.
pub fn label(item: &Item) -> String {
    if item.name.is_empty() {
        item.rule.to_string()
    } else {
        item.name.clone()
    }
}

/// Moves the paths of `items` to the Trash with `trash`, never touching a path outside the
/// known folders (`allowed`) nor an item that came into use after the scan. `trash` is swappable so this can be tested without the real Trash.
pub fn move_to_trash(
    home: &Path,
    items: &[Item],
    activity: &Activity,
    trash: impl Fn(&Path) -> Result<(), String>,
) -> Moved {
    let mut moved = Moved::default();
    // Skip what is unsafe or fails, and carry on with the rest. An item counts (with its bytes)
    // only when every path moved: sizes are known per item, not per path, so an item that moved
    // in part adds nothing to the total rather than an amount that may be too high.
    for item in items {
        if activity.uses(item) {
            moved.failed.push((label(item), NOW_IN_USE.into()));
            continue;
        }
        let mut problems = Vec::new();
        for path in &item.paths {
            if !allowed(home, path) {
                problems.push(format!(
                    "{}: outside the folders Hostwatch cleans",
                    path.display()
                ));
            } else if let Err(error) = trash(path) {
                problems.push(format!("{}: {error}", path.display()));
            }
        }
        if problems.is_empty() {
            moved.count += 1;
            moved.bytes += item.bytes;
        } else {
            moved.failed.push((label(item), problems.join("; ")));
        }
    }
    moved
}

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Idle,
    Scanning {
        since: u64,
        items: u64,
    },
    Ready {
        at: u64,
        items: Vec<Item>,
        /// The person asked to move the ticked items and has not confirmed yet.
        confirming: bool,
    },
    Trashing {
        since: u64,
    },
    Done {
        at: u64,
        moved: u64,
        count: usize,
        failed: Vec<(String, String)>,
    },
}

/// The disk half of the Free up page.
pub struct Cleanup {
    home: PathBuf,
    phase: Phase,
}

impl Cleanup {
    pub fn new(home: PathBuf) -> Self {
        Self {
            home,
            phase: Phase::Idle,
        }
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    pub fn begin_scan(&mut self, now: u64) -> bool {
        if matches!(self.phase, Phase::Scanning { .. } | Phase::Trashing { .. }) {
            return false;
        }
        self.phase = Phase::Scanning {
            since: now,
            items: 0,
        };
        true
    }

    pub fn progress(&mut self, count: u64) {
        if let Phase::Scanning { items, .. } = &mut self.phase {
            *items = count;
        }
    }

    pub fn scanned(&mut self, items: Vec<Item>, now: u64) {
        if matches!(self.phase, Phase::Scanning { .. }) {
            self.phase = Phase::Ready {
                at: now,
                items,
                confirming: false,
            };
        }
    }

    /// Asks before moving, or takes the question back.
    pub fn confirm(&mut self, ask: bool) {
        let any = !self.selected().is_empty();
        if let Phase::Ready { confirming, .. } = &mut self.phase {
            *confirming = ask && any;
        }
    }

    pub fn toggle(&mut self, index: usize) {
        if let Phase::Ready {
            items,
            confirming: false,
            ..
        } = &mut self.phase
        {
            if let Some(item) = items.get_mut(index).filter(|i| !i.in_use) {
                item.selected = !item.selected;
            }
        }
    }

    pub fn selected(&self) -> Vec<Item> {
        match &self.phase {
            Phase::Ready { items, .. } => items.iter().filter(|i| i.selected).cloned().collect(),
            _ => Vec::new(),
        }
    }

    /// The confirmed items; empty unless the person was asked first.
    pub fn begin_trash(&mut self, now: u64) -> Vec<Item> {
        if !matches!(
            self.phase,
            Phase::Ready {
                confirming: true,
                ..
            }
        ) {
            return Vec::new();
        }
        let chosen = self.selected();
        if !chosen.is_empty() {
            self.phase = Phase::Trashing { since: now };
        }
        chosen
    }

    pub fn trashed(&mut self, result: Moved, now: u64) {
        self.phase = Phase::Done {
            at: now,
            moved: result.bytes,
            count: result.count,
            failed: result.failed,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    use crate::testdir::Dir;

    fn file(path: &Path, bytes: u64) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let f = fs::File::create(path).unwrap();
        // Real blocks, so allocated size matches.
        f.set_len(0).unwrap();
        std::io::Write::write_all(&mut &f, &vec![1u8; bytes as usize]).unwrap();
    }

    fn run(home: &Path, running: &[&str]) -> Vec<Item> {
        let activity = Activity {
            running: running.iter().map(|s| s.to_string()).collect(),
            open: Some(Vec::new()),
        };
        scan(
            home,
            &activity,
            BUDGET,
            &AtomicBool::new(false),
            &AtomicU64::new(0),
        )
    }

    #[test]
    fn finds_rebuildable_data_and_ticks_only_what_is_cheap_and_not_in_use() {
        let dir = Dir::new("cleanup-scan");
        let home = &dir.0;
        file(
            &home.join("Library/Caches/com.example.browser/a.bin"),
            80_000_000,
        );
        file(
            &home.join("Library/Caches/com.example.editor/a.bin"),
            60_000_000,
        );
        file(
            &home.join("Library/Caches/com.apple.Safari/a.bin"),
            90_000_000,
        );
        file(&home.join("Library/Caches/somedaemon/a.bin"), 90_000_000);
        file(
            &home.join("Library/Caches/com.example.tiny/a.bin"),
            1_000_000,
        );
        // Sizes kept apart so the largest-first order is not decided by block rounding.
        file(&home.join("Library/Logs/App/old.log"), 36_000_000);
        file(&home.join("Library/Logs/Other/old.log"), 36_000_000);
        file(&home.join(".cache/huggingface/model.bin"), 70_000_000);
        let items = run(home, &["com.example.editor"]);
        let names: Vec<(&str, &str, bool, bool)> = items
            .iter()
            .map(|i| (i.rule, i.name.as_str(), i.selected, i.in_use))
            .collect();
        assert_eq!(
            names,
            [
                ("app_caches", "com.example.browser", true, false),
                ("logs", "", true, false),
                ("tool_caches", "huggingface", false, false),
                ("app_caches", "com.example.editor", false, true),
            ]
        );
        // A whole-folder rule moves what is inside, never the folder itself.
        let logs = items.iter().find(|i| i.rule == "logs").unwrap();
        assert_eq!(logs.paths.len(), 2);
        assert!(logs
            .paths
            .iter()
            .all(|p| p.parent() == Some(&home.join("Library/Logs"))));
        assert!(logs.bytes >= 72_000_000);
    }

    fn small(path: &Path) {
        file(path, 10);
    }

    #[test]
    fn finds_caches_inside_app_folders_and_leaves_everything_else() {
        let dir = Dir::new("cleanup-web");
        let home = &dir.0;
        let support = home.join("Library/Application Support");
        let caches = home.join("Library/Caches");
        file(&support.join("Editor/Cache/Cache_Data/f_1"), 40_000_000);
        file(
            &support.join("Editor/Partitions/web/Code Cache/js/a"),
            30_000_000,
        );
        file(
            &support.join(format!("Editor/CachedData/{}/a", "a1".repeat(20))),
            1_000_000,
        );
        file(
            &support.join("Editor/CachedExtensionVSIXs/x.vsix"),
            1_000_000,
        );
        small(&support.join("Editor/User/settings.json"));
        file(
            &caches.join("Vendor/Browser/Default/Cache/Cache_Data/f"),
            60_000_000,
        );
        file(
            &support.join("Vendor/Browser/Profile 1/GPUCache/data_0"),
            1_000_000,
        );
        // Never offered: sites' offline data, sign-ins, a cache only by name, Apple's own.
        file(
            &support.join("Vendor/Browser/Default/Service Worker/CacheStorage/a"),
            60_000_000,
        );
        small(&support.join("Vendor/Browser/Default/Cookies"));
        file(&support.join("Notes/Cache/my only copy.txt"), 60_000_000);
        file(&support.join("Notes/CachedData/draft/a"), 60_000_000);
        file(
            &support.join("com.apple.thing/Cache/Cache_Data/f"),
            60_000_000,
        );
        std::os::unix::fs::symlink(support.join("Editor/Cache"), support.join("Cache")).unwrap();

        let items = run(home, &[]);
        let names: Vec<(&str, &str, usize, bool)> = items
            .iter()
            .map(|i| (i.rule, i.name.as_str(), i.paths.len(), i.selected))
            .collect();
        assert_eq!(names, [(WEB, "Editor", 4, true), (WEB, "Browser", 2, true)]);
        for path in items.iter().flat_map(|i| &i.paths) {
            assert!(allowed(home, path), "{path:?}");
        }
        for path in [
            "Vendor/Browser/Default/Service Worker/CacheStorage",
            "Vendor/Browser/Default/Cookies",
            "Vendor/Browser",
            "Notes/Cache",
            "Notes/CachedData",
            "Cache",
            "Editor",
            "Editor/../Editor/Cache",
        ] {
            assert!(!allowed(home, &support.join(path)), "{path}");
        }

        // Moving one of an app's folders does not get the next one refused.
        let gone = std::cell::Cell::new(0);
        let moved = move_to_trash(
            home,
            &items[..1],
            &Activity {
                running: Vec::new(),
                open: Some(Vec::new()),
            },
            |path| {
                gone.set(gone.get() + 1);
                fs::rename(path, home.join(format!("trash-{}", gone.get())))
                    .map_err(|e| e.to_string())
            },
        );
        assert_eq!((moved.count, gone.get(), moved.failed.len()), (1, 4, 0));
        file(&support.join("Editor/Cache/Cache_Data/f_1"), 70_000_000);

        // A link swapped in for a parent folder after the scan leads somewhere else.
        std::os::unix::fs::symlink(support.join("Editor"), support.join("Linked")).unwrap();
        assert!(!allowed(home, &support.join("Linked/Cache")));

        let scan_with = |open: Option<Vec<PathBuf>>| {
            let activity = Activity {
                running: Vec::new(),
                open,
            };
            let (stop, count) = (AtomicBool::new(false), AtomicU64::new(0));
            scan(home, &activity, BUDGET, &stop, &count)
        };
        let busy = scan_with(Some(vec![support.join("Editor/Local Storage/LOCK")]));
        assert!(busy[0].in_use && !busy[0].selected, "its app is open");
        assert!(!busy[1].in_use);
        assert!(
            scan_with(None).iter().all(|i| i.in_use),
            "unknown counts as in use"
        );
    }

    #[test]
    fn open_logs_and_running_helpers_stay() {
        let dir = Dir::new("cleanup-open");
        let home = &dir.0;
        file(&home.join("Library/Logs/Old/a.log"), 60_000_000);
        file(&home.join("Library/Logs/Live/a.log"), 60_000_000);
        file(
            &home.join("Library/Caches/com.example.app.ShipIt/a"),
            55_000_000,
        );
        file(&home.join("Library/Caches/com.example.apple/a"), 52_000_000);
        let activity = Activity {
            running: vec!["com.example.app".into()],
            open: Some(vec![home.join("Library/Logs/Live/a.log")]),
        };
        let (stop, count) = (AtomicBool::new(false), AtomicU64::new(0));
        let items = scan(home, &activity, BUDGET, &stop, &count);
        assert_eq!(items[0].paths, [home.join("Library/Logs/Old")]);
        let in_use: Vec<(&str, bool)> = items.iter().map(|i| (i.name.as_str(), i.in_use)).collect();
        assert_eq!(
            in_use,
            [
                ("", false),
                ("com.example.app.ShipIt", true),
                ("com.example.apple", false),
            ]
        );
    }

    #[test]
    fn an_item_that_came_into_use_after_the_scan_is_not_moved() {
        let dir = Dir::new("cleanup-late");
        let home = &dir.0;
        file(&home.join("Library/Caches/com.example.one/a"), 60_000_000);
        file(&home.join("Library/Caches/com.example.two/a"), 55_000_000);
        let items = run(home, &[]);
        let later = Activity {
            running: vec!["com.example.one".into()],
            open: None,
        };
        let moved = move_to_trash(home, &items, &later, |path| {
            assert!(path.ends_with("com.example.two"));
            Ok(())
        });
        assert_eq!(moved.count, 1);
        assert_eq!(
            moved.failed,
            [("com.example.one".to_string(), NOW_IN_USE.to_string())]
        );
    }

    #[test]
    fn only_paths_inside_known_folders_may_move() {
        let home = Path::new("/Users/me");
        assert!(allowed(home, &home.join("Library/Caches/com.example.app")));
        assert!(allowed(home, &home.join("Library/Logs/App")));
        assert!(
            !allowed(home, &home.join("Library/Caches")),
            "never the folder itself"
        );
        assert!(!allowed(home, &home.join("Documents/report.pdf")));
        assert!(!allowed(home, &home.join("Library/Caches/../Preferences")));
        assert!(!allowed(home, Path::new("/System/Library/Caches/x")));
    }

    #[test]
    fn skips_unsafe_paths_and_failures_and_moves_the_rest() {
        let home = Path::new("/Users/me");
        let item = |name: &str, paths: &[&str], bytes| Item {
            rule: "app_caches",
            name: name.into(),
            paths: paths.iter().map(|p| home.join(p)).collect(),
            bytes,
            partial: false,
            in_use: false,
            selected: true,
            watch: Vec::new(),
        };
        let items = [
            item("good", &["Library/Caches/com.a.good"], 100),
            item("escape", &["Documents/report.pdf"], 200),
            item("half", &["Library/Logs/ok", "Library/Logs/busy"], 300),
            item("after", &["Library/Caches/com.c.after"], 400),
        ];
        let tried = std::cell::RefCell::new(Vec::new());
        let moved = move_to_trash(home, &items, &Activity::default(), |path| {
            tried.borrow_mut().push(path.to_path_buf());
            if path.ends_with("busy") {
                Err("in use".into())
            } else {
                Ok(())
            }
        });
        assert_eq!(
            (moved.count, moved.bytes),
            (2, 500),
            "good and after; half adds nothing"
        );
        let failed: Vec<&str> = moved.failed.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(failed, ["escape", "half"]);
        assert!(moved.failed[1].1.contains("in use"));
        assert!(
            !tried.borrow().iter().any(|p| p.ends_with("report.pdf")),
            "a path outside the known folders is never handed to the Trash"
        );
        assert!(
            tried.borrow().iter().any(|p| p.ends_with("com.c.after")),
            "keeps going"
        );
    }

    #[test]
    fn phases_select_and_report() {
        let mut cleanup = Cleanup::new(PathBuf::from("/Users/me"));
        assert!(cleanup.begin_scan(0));
        assert!(!cleanup.begin_scan(1));
        let item = |name: &str, selected, in_use| Item {
            rule: "app_caches",
            name: name.into(),
            paths: vec![PathBuf::from(format!("/Users/me/Library/Caches/{name}"))],
            bytes: 100_000_000,
            partial: false,
            in_use,
            selected,
            watch: Vec::new(),
        };
        cleanup.scanned(
            vec![item("a.b.c", true, false), item("d.e.f", false, true)],
            2,
        );
        cleanup.toggle(1);
        assert_eq!(
            cleanup.selected().len(),
            1,
            "an item in use cannot be ticked"
        );
        cleanup.toggle(0);
        cleanup.confirm(true);
        assert!(
            cleanup.begin_trash(3).is_empty(),
            "nothing ticked, nothing moves"
        );
        cleanup.toggle(0);
        assert!(cleanup.begin_trash(3).is_empty(), "never without asking");
        cleanup.confirm(true);
        cleanup.toggle(0);
        assert_eq!(cleanup.selected().len(), 1, "fixed while asking");
        cleanup.confirm(false);
        assert!(cleanup.begin_trash(3).is_empty(), "taken back");
        cleanup.confirm(true);
        assert_eq!(cleanup.begin_trash(3).len(), 1);
        assert!(!cleanup.begin_scan(4), "not while moving");
        cleanup.trashed(
            Moved {
                bytes: 100_000_000,
                count: 1,
                failed: vec![],
            },
            5,
        );
        assert!(matches!(cleanup.phase(), Phase::Done { count: 1, .. }));
    }
}

/// Read-only dry run on the real home folder; moves nothing:
/// `cargo test real_cleanup -- --ignored --nocapture`.
#[cfg(test)]
#[test]
#[ignore]
fn real_cleanup() {
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    let started = Instant::now();
    let reading = Instant::now();
    let activity = Activity {
        running: Vec::new(),
        open: crate::platform::open_files(&home).ok(),
    };
    println!(
        "{} open files read in {:?}",
        activity.open.as_ref().map_or(0, Vec::len),
        reading.elapsed()
    );
    let items = scan(
        &home,
        &activity,
        BUDGET,
        &AtomicBool::new(false),
        &AtomicU64::new(0),
    );
    let ticked: u64 = items.iter().filter(|i| i.selected).map(|i| i.bytes).sum();
    let all: u64 = items.iter().map(|i| i.bytes).sum();
    println!(
        "{:?}: {} items, {:.1} GB in all, {:.1} GB ticked by default",
        started.elapsed(),
        items.len(),
        all as f64 / 1e9,
        ticked as f64 / 1e9
    );
    for item in items.iter().take(30) {
        println!(
            "{:>6.2} GB {} {:<16} {}{}",
            item.bytes as f64 / 1e9,
            if item.selected { "[x]" } else { "[ ]" },
            item.rule,
            item.name,
            match (item.partial, item.in_use) {
                (true, true) => " (≥, in use)",
                (true, false) => " (≥)",
                (false, true) => " (in use)",
                (false, false) => "",
            }
        );
    }
}
