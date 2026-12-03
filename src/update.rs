//! Self-update, platform-neutral part: the release manifest, version order and the updater's
//! state. The macOS side fetches, verifies, stages and swaps the app (`menubar::update`).
//!
//! Each release publishes `update-darwin-arm64.json` next to its zip, signed with the release key
//! (P-256 ECDSA over the zip, DER signature in base64). The app checks at most once a day, only
//! when the person leaves automatic updates on, and never uploads anything: the request is a
//! plain download of the manifest from GitHub.

use serde::Deserialize;

/// Always the newest release's manifest (GitHub redirects `latest/download`).
pub const MANIFEST_URL: &str =
    "https://github.com/corn12138/hostwatch/releases/latest/download/update-darwin-arm64.json";
/// Downloads are only taken from this repository's releases.
pub const DOWNLOAD_PREFIX: &str = "https://github.com/corn12138/hostwatch/releases/download/";
/// The release key's public half (uncompressed P-256 point, hex). Empty means this build cannot
/// update itself.
pub const PUBLIC_KEY: &str = "049daaf75c7f770dcd5eba32dfa873c8d590eeeeaf732c89bc836bfd30df7d4222698ddf04dcd673ad92ba031fc55ce1ff86383362c64e1ec1fd40b965161eddb7";
pub const CHECK_EVERY: u64 = 24 * 3600;
/// A failed check (often just offline right after login) is tried again sooner.
pub const RETRY_AFTER: u64 = 3600;
/// A Hostwatch zip is well under 1 MB; anything far larger is not ours.
pub const MAX_SIZE: u64 = 20 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Manifest {
    pub version: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub date: String,
    pub url: String,
    pub size: u64,
    /// Base64 DER ECDSA (P-256, SHA-256) signature of the zip.
    pub signature: String,
}

/// Reads a manifest and checks it is one this app may act on.
pub fn parse(json: &[u8]) -> Result<Manifest, String> {
    let manifest: Manifest =
        serde_json::from_slice(json).map_err(|e| format!("更新信息格式不对：{e}"))?;
    if version(&manifest.version).is_none() {
        return Err(format!("更新信息中的版本号无效：{}", manifest.version));
    }
    if !manifest.url.starts_with(DOWNLOAD_PREFIX) || !manifest.url.ends_with(".zip") {
        return Err(format!("更新地址不是本项目的发布：{}", manifest.url));
    }
    if manifest.size == 0 || manifest.size > MAX_SIZE {
        return Err(format!("更新包大小异常：{} 字节", manifest.size));
    }
    Ok(manifest)
}

/// `1.2.3` as numbers; anything else (pre-release tags included) is not offered.
pub fn version(text: &str) -> Option<(u64, u64, u64)> {
    let mut parts = text.trim().trim_start_matches('v').split('.');
    let mut next = || parts.next()?.parse::<u64>().ok();
    let version = (next()?, next()?, next()?);
    parts.next().is_none().then_some(version)
}

pub fn newer(candidate: &str, current: &str) -> bool {
    match (version(candidate), version(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

pub fn public_key() -> Vec<u8> {
    (0..PUBLIC_KEY.len() / 2)
        .filter_map(|i| u8::from_str_radix(&PUBLIC_KEY[2 * i..2 * i + 2], 16).ok())
        .collect()
}

/// Standard base64 (with padding), enough for a signature; no dependency.
pub fn base64(text: &str) -> Option<Vec<u8>> {
    let value = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let text = text.trim().trim_end_matches('=');
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut buffer, mut bits) = (0u32, 0);
    for c in text.bytes() {
        buffer = (buffer << 6) | u32::from(value(c)?);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    Some(out)
}

/// What the updater is doing, for the Settings page and the overview.
#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Idle,
    /// Checking, or downloading and verifying a newer version.
    Working {
        since: u64,
    },
    UpToDate {
        at: u64,
    },
    /// Downloaded, verified and unpacked next to the app; applied on restart or quit.
    Ready {
        version: String,
        notes: String,
    },
    Failed {
        at: u64,
        error: String,
    },
    /// Not running as a writable Hostwatch.app (a terminal build, or a folder it cannot write).
    Unavailable {
        reason: String,
    },
}

pub struct Updater {
    /// The person's choice; manual checks work either way.
    pub automatic: bool,
    current: String,
    last_check: Option<u64>,
    phase: Phase,
}

/// The result of one check.
#[derive(Debug)]
pub enum Checked {
    UpToDate,
    Staged { version: String, notes: String },
}

impl Updater {
    pub fn new(current: &str, automatic: bool, last_check: Option<u64>) -> Self {
        Self {
            automatic,
            current: current.to_string(),
            last_check,
            phase: Phase::Idle,
        }
    }

    pub fn set_last_check(&mut self, last_check: Option<u64>) {
        self.last_check = last_check;
    }

    pub fn current(&self) -> &str {
        &self.current
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    pub fn last_check(&self) -> Option<u64> {
        self.last_check
    }

    pub fn ready(&self) -> Option<&str> {
        match &self.phase {
            Phase::Ready { version, .. } => Some(version),
            _ => None,
        }
    }

    pub fn set_unavailable(&mut self, reason: String) {
        self.phase = Phase::Unavailable { reason };
    }

    /// Whether an automatic check should run now: on, available, nothing staged or running,
    /// and a day since the last one.
    pub fn due(&self, now: u64) -> bool {
        self.automatic
            && matches!(
                self.phase,
                Phase::Idle | Phase::UpToDate { .. } | Phase::Failed { .. }
            )
            && self.last_check.map_or(true, |at| {
                let wait = match self.phase {
                    Phase::Failed { .. } => RETRY_AFTER,
                    _ => CHECK_EVERY,
                };
                now.saturating_sub(at) >= wait
            })
    }

    /// Starts a check (automatic or asked for); refuses while one runs, once one is staged, or
    /// when updating is unavailable.
    pub fn begin(&mut self, now: u64) -> bool {
        if matches!(
            self.phase,
            Phase::Working { .. } | Phase::Ready { .. } | Phase::Unavailable { .. }
        ) {
            return false;
        }
        self.phase = Phase::Working { since: now };
        true
    }

    /// Putting a staged update in place failed. Shown like a failed check, so the person sees
    /// why and can check again (which downloads it anew).
    pub fn install_failed(&mut self, error: String, now: u64) {
        self.phase = Phase::Failed { at: now, error };
    }

    pub fn finish(&mut self, result: Result<Checked, String>, now: u64) {
        if !matches!(self.phase, Phase::Working { .. }) {
            return;
        }
        self.last_check = Some(now);
        self.phase = match result {
            Ok(Checked::UpToDate) => Phase::UpToDate { at: now },
            Ok(Checked::Staged { version, notes }) => Phase::Ready { version, notes },
            Err(error) => Phase::Failed { at: now, error },
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(version: &str, url: &str, size: u64) -> Vec<u8> {
        format!(
            r#"{{"version":"{version}","notes":"- faster","date":"2026-12-01T00:00:00Z","url":"{url}","size":{size},"signature":"AAAA"}}"#
        )
        .into_bytes()
    }

    #[test]
    fn manifests_are_only_accepted_from_this_repository_and_with_sane_sizes() {
        let url = format!("{DOWNLOAD_PREFIX}v0.4.0/Hostwatch-0.4.0-macos-arm64.zip");
        let ok = parse(&manifest("0.4.0", &url, 400_000)).unwrap();
        assert_eq!(
            (ok.version.as_str(), ok.notes.as_str()),
            ("0.4.0", "- faster")
        );
        assert!(parse(&manifest("0.4.0", "https://example.com/Hostwatch.zip", 1)).is_err());
        assert!(parse(&manifest("0.4.0", &url.replace(".zip", ".dmg"), 1)).is_err());
        assert!(parse(&manifest("0.4.0", &url, 0)).is_err());
        assert!(parse(&manifest("0.4.0", &url, MAX_SIZE + 1)).is_err());
        assert!(parse(&manifest("next", &url, 1)).is_err());
        assert!(parse(b"not json").is_err());
    }

    #[test]
    fn only_strictly_newer_release_versions_are_offered() {
        assert!(newer("0.4.0", "0.3.0"));
        assert!(newer("0.10.0", "0.9.9"));
        assert!(newer("v1.0.0", "0.99.99"));
        assert!(!newer("0.3.0", "0.3.0"));
        assert!(!newer("0.2.9", "0.3.0"));
        assert!(!newer("0.4.0-beta", "0.3.0"));
        assert!(!newer("0.4", "0.3.0"));
    }

    #[test]
    fn decodes_base64_signatures() {
        assert_eq!(base64("aGk=").unwrap(), b"hi");
        assert_eq!(base64("aGVsbG8gd29ybGQ=").unwrap(), b"hello world");
        assert_eq!(base64("").unwrap(), b"");
        assert!(base64("a$b").is_none());
    }

    #[test]
    fn checks_once_a_day_when_on_and_never_over_a_staged_update() {
        let mut updater = Updater::new("0.3.0", true, None);
        assert!(updater.due(0));
        assert!(updater.begin(0));
        assert!(!updater.begin(1), "no overlap");
        assert!(!updater.due(1));
        updater.finish(Ok(Checked::UpToDate), 10);
        assert!(!updater.due(10 + CHECK_EVERY - 1));
        assert!(updater.due(10 + CHECK_EVERY));
        // A manual check works any time.
        assert!(updater.begin(20));
        updater.finish(
            Ok(Checked::Staged {
                version: "0.4.0".into(),
                notes: String::new(),
            }),
            30,
        );
        assert_eq!(updater.ready(), Some("0.4.0"));
        assert!(!updater.due(30 + 2 * CHECK_EVERY));
        assert!(!updater.begin(40), "nothing to do once one is staged");
        // Off: no automatic checks, but the last check time is kept.
        let off = Updater::new("0.3.0", false, Some(5));
        assert!(!off.due(10 * CHECK_EVERY));
        let mut terminal = Updater::new("0.3.0", true, None);
        terminal.set_unavailable("not an app".into());
        assert!(!terminal.due(0) && !terminal.begin(0));
        // A staged update that cannot be put in place says so instead of failing silently.
        let mut stuck = Updater::new("0.3.0", true, None);
        stuck.begin(0);
        stuck.finish(
            Ok(Checked::Staged {
                version: "0.4.0".into(),
                notes: String::new(),
            }),
            1,
        );
        stuck.install_failed("no permission".into(), 2);
        assert!(matches!(stuck.phase(), Phase::Failed { error, .. } if error == "no permission"));
        assert!(stuck.begin(3), "and can be checked again");
        let mut failing = Updater::new("0.3.0", true, None);
        failing.begin(0);
        failing.finish(Err("offline".into()), 1);
        assert!(matches!(failing.phase(), Phase::Failed { .. }));
        assert!(!failing.due(2));
        assert!(
            failing.due(1 + RETRY_AFTER),
            "a failed check is retried after an hour"
        );
    }
}
