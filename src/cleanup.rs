//! Suggestions for freeing disk space: known places that only hold data apps and tools rebuild
//! by themselves (caches, logs, build products). Scanning only reads sizes; nothing moves until
//! the person ticks items and confirms, and then they go to the Trash, where they can be put
//! back. Hostwatch never empties the Trash.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::time::{Duration, Instant};

use crate::space;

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
    /// The app using it is running; quit it first.
    pub in_use: bool,
    pub selected: bool,
}

/// Apple's own caches are left alone; so is a cache whose folder is not named after an app
/// (reverse-DNS), since it cannot be told who owns it.
fn app_cache_name(name: &str) -> bool {
    name.matches('.').count() >= 2 && !name.to_ascii_lowercase().starts_with("com.apple.")
}

/// Measures every rule's folder under `home`. `running` holds the bundle identifiers of running
/// apps. Each rule gets a fair share of `budget`; sizes cut short are marked partial.
pub fn scan(
    home: &Path,
    running: &[String],
    budget: Duration,
    cancel: &AtomicBool,
    progress: &AtomicU64,
) -> Vec<Item> {
    let deadline = Instant::now() + budget;
    let runs = |id: &str| running.iter().any(|r| r.eq_ignore_ascii_case(id));
    let mut items = Vec::new();
    for (index, rule) in RULES.iter().enumerate() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || cancel.load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
        // A fair share of what is left, so one huge folder cannot starve the rules after it;
        // a rule that finishes early leaves its unused time to the next ones.
        let share = left / (RULES.len() - index) as u32;
        let root = home.join(rule.folder);
        let Ok(report) = space::scan(&root, &[], share, cancel, progress) else {
            continue;
        };
        let app_running = rule.app.is_some_and(runs);
        if rule.each {
            for entry in report.entries {
                if entry.bytes < MIN_BYTES || entry.kind != space::Kind::Folder {
                    continue;
                }
                let named = rule.id != "app_caches" || app_cache_name(&entry.name);
                if !named {
                    continue;
                }
                let in_use = app_running || runs(&entry.name);
                items.push(Item {
                    rule: rule.id,
                    selected: rule.cost == Cost::Free && !in_use,
                    name: entry.name,
                    paths: vec![entry.path],
                    bytes: entry.bytes,
                    partial: entry.partial,
                    in_use,
                });
            }
        } else if report.total >= MIN_BYTES {
            items.push(Item {
                rule: rule.id,
                name: String::new(),
                paths: report.entries.iter().map(|e| e.path.clone()).collect(),
                bytes: report.total,
                partial: report.stopped.is_some() || report.entries.iter().any(|e| e.partial),
                in_use: app_running,
                selected: rule.cost == Cost::Free && !app_running,
            });
        }
    }
    items.sort_by_key(|i| std::cmp::Reverse(i.bytes));
    items
}

/// Only paths inside a rule's folder may be moved, never the folder itself or anything else.
pub fn allowed(home: &Path, path: &Path) -> bool {
    RULES.iter().any(|rule| {
        let root = home.join(rule.folder);
        path.starts_with(&root) && path != root && !path.components().any(|c| c.as_os_str() == "..")
    })
}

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
/// known folders (`allowed`). `trash` is swappable so this can be tested without the real Trash.
pub fn move_to_trash(
    home: &Path,
    items: &[Item],
    trash: impl Fn(&Path) -> Result<(), String>,
) -> Moved {
    let mut moved = Moved::default();
    // Skip what is unsafe or fails, and carry on with the rest. An item counts (with its bytes)
    // only when every path moved: sizes are known per item, not per path, so an item that moved
    // in part adds nothing to the total rather than an amount that may be too high.
    for item in items {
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
            self.phase = Phase::Ready { at: now, items };
        }
    }

    pub fn toggle(&mut self, index: usize) {
        if let Phase::Ready { items, .. } = &mut self.phase {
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

    pub fn begin_trash(&mut self, now: u64) -> Vec<Item> {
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

    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("hostwatch-cleanup-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Dir(path)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn file(path: &Path, bytes: u64) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let f = fs::File::create(path).unwrap();
        // Real blocks, so allocated size matches.
        f.set_len(0).unwrap();
        std::io::Write::write_all(&mut &f, &vec![1u8; bytes as usize]).unwrap();
    }

    fn run(home: &Path, running: &[&str]) -> Vec<Item> {
        let running: Vec<String> = running.iter().map(|s| s.to_string()).collect();
        scan(
            home,
            &running,
            BUDGET,
            &AtomicBool::new(false),
            &AtomicU64::new(0),
        )
    }

    #[test]
    fn finds_rebuildable_data_and_ticks_only_what_is_cheap_and_not_in_use() {
        let dir = Dir::new("scan");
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
        };
        let items = [
            item("good", &["Library/Caches/com.a.good"], 100),
            item("escape", &["Documents/report.pdf"], 200),
            item("half", &["Library/Logs/ok", "Library/Logs/busy"], 300),
            item("after", &["Library/Caches/com.c.after"], 400),
        ];
        let tried = std::cell::RefCell::new(Vec::new());
        let moved = move_to_trash(home, &items, |path| {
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
        assert!(
            cleanup.begin_trash(3).is_empty(),
            "nothing ticked, nothing moves"
        );
        cleanup.toggle(0);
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
    let items = scan(
        &home,
        &[],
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
    for item in items.iter().take(15) {
        println!(
            "{:>6.2} GB {} {:<16} {}{}",
            item.bytes as f64 / 1e9,
            if item.selected { "[x]" } else { "[ ]" },
            item.rule,
            item.name,
            if item.partial { " (≥)" } else { "" }
        );
    }
}
