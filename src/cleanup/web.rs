//! Caches that Chromium-based apps (browsers, Electron apps) keep inside their own data folders,
//! next to things that must stay: sign-ins, settings, and sites' offline data. A folder counts
//! only when both its name and what is inside it match a cache.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Relative to the home folder.
pub const ROOTS: [&str; 2] = ["Library/Application Support", "Library/Caches"];

/// Folders looked into below a root: vendor, app, and one more for apps that nest their browser.
const DEPTH: usize = 3;

fn is_dir(path: &Path) -> bool {
    // Does not follow symbolic links.
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

fn is_commit(name: &str) -> bool {
    name.len() == 40 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn is_cache(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    is_dir(path)
        && match name {
            "Cache" => is_dir(&path.join("Cache_Data")),
            "Code Cache" => is_dir(&path.join("js")),
            "GPUCache" | "ShaderCache" | "GrShaderCache" | "DawnCache" | "DawnGraphiteCache"
            | "DawnWebGPUCache" => path.join("data_0").is_file(),
            // VS Code and editors built from it: compiled code, one folder per version.
            "CachedData" => std::fs::read_dir(path).is_ok_and(|list| {
                let mut names = list
                    .flatten()
                    .map(|e| e.file_name())
                    .filter(|n| n != ".DS_Store")
                    .peekable();
                names.peek().is_some() && names.all(|n| n.to_str().is_some_and(is_commit))
            }),
            // The same editors: installers of extensions that are already unpacked elsewhere.
            "CachedExtensionVSIXs" => path.parent().is_some_and(|app| is_dir(&app.join("User"))),
            _ => false,
        }
}

fn is_profile(name: &str) -> bool {
    name == "Default" || name == "Partitions" || name.starts_with("Profile ")
}

/// The app's folder relative to its root: the cache's parent without its profile folders.
fn owner(relative: &Path) -> PathBuf {
    let mut kept = PathBuf::new();
    for part in relative.parent().into_iter().flat_map(Path::iter) {
        if part.to_str().is_some_and(is_profile) && !kept.as_os_str().is_empty() {
            break;
        }
        kept.push(part);
    }
    kept
}

fn walk(folder: &Path, depth: usize, stop: &dyn Fn() -> bool, found: &mut Vec<PathBuf>) {
    let Ok(listing) = std::fs::read_dir(folder) else {
        return;
    };
    let in_partitions = folder.file_name().is_some_and(|n| n == "Partitions");
    for entry in listing.flatten() {
        if stop() {
            return;
        }
        // `DirEntry::file_type` does not follow symbolic links.
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let path = entry.path();
        let name = entry.file_name();
        if is_cache(&path) {
            found.push(path);
        } else if depth < DEPTH || in_partitions || name.to_str().is_some_and(is_profile) {
            walk(&path, depth + 1, stop, found);
        }
    }
}

/// Every cache found, by the app folder that owns it. An app's folders under both roots are one
/// entry.
pub fn find(home: &Path, stop: &dyn Fn() -> bool) -> BTreeMap<PathBuf, Vec<PathBuf>> {
    let mut apps: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
    for root in ROOTS {
        let root = home.join(root);
        let Ok(listing) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in listing.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            // Apple's data is left alone; app-named folders in Caches are offered whole already.
            if name.to_ascii_lowercase().starts_with("com.apple.")
                || (root.ends_with("Caches") && super::app_cache_name(&name))
                || !entry.file_type().is_ok_and(|t| t.is_dir())
            {
                continue;
            }
            let mut found = Vec::new();
            walk(&entry.path(), 2, stop, &mut found);
            for path in found {
                if let Ok(relative) = path.strip_prefix(&root) {
                    apps.entry(owner(relative)).or_default().push(path);
                }
            }
        }
    }
    apps
}

/// The app's name for people: a bundle identifier says more than the folders inside it.
pub fn title(owner: &Path) -> String {
    let first = owner.iter().next().unwrap_or_default().to_string_lossy();
    if super::app_cache_name(&first) {
        return first.into_owned();
    }
    owner
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// The folders an open file must not be in for the app's caches to be movable.
pub fn folders(home: &Path, owner: &Path) -> Vec<PathBuf> {
    ROOTS
        .iter()
        .map(|root| home.join(root).join(owner))
        .collect()
}

/// Checked again right before a move: still a cache, and really where it says it is.
pub fn allowed(home: &Path, path: &Path) -> bool {
    let inside = ROOTS.iter().any(|root| {
        let root = home.join(root);
        path.strip_prefix(&root).is_ok_and(|relative| {
            relative.components().count() >= 2
                && matches!((home.canonicalize(), path.canonicalize()),
                    (Ok(real_home), Ok(real)) if path.strip_prefix(home).is_ok_and(|p| real_home.join(p) == real))
        })
    });
    inside && is_cache(path)
}
