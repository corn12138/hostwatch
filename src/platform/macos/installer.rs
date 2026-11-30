//! Self-update on macOS: fetch the manifest, download and verify the zip, unpack it next to the
//! app, and swap the bundles after Hostwatch exits.
//!
//! Everything happens in one work folder beside the app (`.hostwatch-update`), on the same volume
//! so the swap is a rename. The swap runs in a small `/bin/sh` helper that waits for this process
//! to exit, moves the running app aside, moves the new one in (moving the old one back if that
//! fails), then deletes the work folder: the old app, the zip and anything unpacked. A leftover
//! folder from an interrupted update is removed at the next launch.

use std::path::{Path, PathBuf};
use std::process::Command;

use objc2::rc::autoreleasepool;
use objc2_foundation::{NSData, NSDataReadingOptions, NSString, NSURL};

use super::signature::verify_p256;
use crate::update::{self, Checked, Manifest};

pub const WORK: &str = ".hostwatch-update";
const BUNDLE_ID: &str = "io.github.corn12138.hostwatch";
const APP: &str = "Hostwatch.app";

/// Downloads `url` (HTTPS; redirects are followed). Runs off the main thread.
pub fn fetch(url: &str) -> Result<Vec<u8>, String> {
    autoreleasepool(|_| {
        let url = NSURL::URLWithString(&NSString::from_str(url)).ok_or("地址无效")?;
        NSData::dataWithContentsOfURL_options_error(&url, NSDataReadingOptions::empty())
            .map(|data| data.to_vec())
            .map_err(|e| format!("下载失败：{}", e.localizedDescription()))
    })
}

/// Where the running app is, when it can replace itself there.
pub fn target(bundle: &Path) -> Result<PathBuf, String> {
    if bundle.extension().map_or(true, |e| e != "app") {
        return Err("只有 Hostwatch.app 能自动更新；在终端运行时请用 scripts/install.sh。".into());
    }
    let parent = bundle.parent().ok_or("找不到应用所在的文件夹")?;
    let c =
        std::ffi::CString::new(parent.as_os_str().as_encoded_bytes()).map_err(|_| "路径无效")?;
    // SAFETY: a valid C string; access only checks permission.
    if unsafe { libc::access(c.as_ptr(), libc::W_OK) } != 0 {
        return Err(format!(
            "没有写入 {} 的权限，无法自动替换；请从发布页下载新版本。",
            parent.display()
        ));
    }
    Ok(bundle.to_path_buf())
}

fn plist_value(app: &Path, key: &str) -> Option<String> {
    let out = Command::new("/usr/bin/plutil")
        .args(["-extract", key, "raw", "-o", "-"])
        .arg(app.join("Contents/Info.plist"))
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Checks the manifest and, when it offers a newer version, downloads, verifies and unpacks it
/// into the work folder beside `app`. `fetch` is swappable for tests.
pub fn check(
    current: &str,
    app: &Path,
    public_key: &[u8],
    fetch: impl Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<Checked, String> {
    if public_key.is_empty() {
        return Err("这个版本没有内置更新公钥，无法自动更新。".into());
    }
    let manifest: Manifest = update::parse(&fetch(update::MANIFEST_URL)?)?;
    if !update::newer(&manifest.version, current) {
        return Ok(Checked::UpToDate);
    }
    let zip = fetch(&manifest.url)?;
    if zip.len() as u64 != manifest.size {
        return Err(format!(
            "更新包大小不符：应为 {} 字节，实际 {} 字节",
            manifest.size,
            zip.len()
        ));
    }
    let signature = update::base64(&manifest.signature).ok_or("更新签名格式不对")?;
    verify_p256(public_key, &zip, &signature)?;
    stage(app, &zip, &manifest.version)?;
    Ok(Checked::Staged {
        version: manifest.version,
        notes: manifest.notes,
    })
}

fn work(app: &Path) -> PathBuf {
    app.with_file_name(WORK)
}

/// The unpacked, checked new app waiting to be swapped in.
pub fn staged(app: &Path) -> PathBuf {
    work(app).join("new").join(APP)
}

/// Unpacks the verified zip and checks it holds Hostwatch at the promised version.
fn stage(app: &Path, zip: &[u8], version: &str) -> Result<(), String> {
    let work = work(app);
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|e| format!("无法创建更新文件夹：{e}"))?;
    let archive = work.join("update.zip");
    std::fs::write(&archive, zip).map_err(|e| format!("无法保存更新包：{e}"))?;
    let status = Command::new("/usr/bin/ditto")
        .args(["-x", "-k"])
        .arg(&archive)
        .arg(work.join("new"))
        .status()
        .map_err(|e| format!("无法解压：{e}"))?;
    let new = staged(app);
    let fail = |message: String| {
        let _ = std::fs::remove_dir_all(&work);
        Err(message)
    };
    if !status.success() || !new.is_dir() {
        return fail("更新包里没有 Hostwatch.app".into());
    }
    if plist_value(&new, "CFBundleIdentifier").as_deref() != Some(BUNDLE_ID) {
        return fail("更新包不是 Hostwatch".into());
    }
    if plist_value(&new, "CFBundleShortVersionString").as_deref() != Some(version) {
        return fail(format!("更新包的版本与说明不符（应为 {version}）"));
    }
    let _ = std::fs::remove_file(&archive);
    Ok(())
}

/// Starts the helper that swaps in the staged app once `pid` has exited, deletes the old app and
/// the work folder, and reopens Hostwatch when `relaunch`. Call right before quitting.
pub fn apply(app: &Path, pid: u32, relaunch: bool) -> Result<(), String> {
    let new = staged(app);
    if !new.is_dir() {
        return Err("没有已准备好的更新".into());
    }
    let work = work(app);
    // Positional arguments keep paths out of the script text.
    let script = r#"
pid=$1 app=$2 new=$3 work=$4 relaunch=$5
while kill -0 "$pid" 2>/dev/null; do sleep 0.2; done
old="$work/old.app"
if mv "$app" "$old"; then
  if ! mv "$new" "$app"; then
    mv "$old" "$app"
  fi
fi
rm -rf "$work"
if [ "$relaunch" = 1 ]; then open "$app"; fi
"#;
    Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .arg("hostwatch-update")
        .arg(pid.to_string())
        .arg(app)
        .arg(&new)
        .arg(&work)
        .arg(if relaunch { "1" } else { "0" })
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("无法开始更新：{e}"))
}

/// Removes a work folder left by an interrupted update; safe at launch, when no helper runs.
pub fn clean_leftovers(app: &Path) {
    let _ = std::fs::remove_dir_all(work(app));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("hostwatch-installer-{name}-{}", std::process::id()));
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

    fn fake_app(at: &Path, id: &str, version: &str, marker: &str) {
        let contents = at.join("Contents");
        fs::create_dir_all(contents.join("MacOS")).unwrap();
        fs::write(
            contents.join("Info.plist"),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>{id}</string>
<key>CFBundleShortVersionString</key><string>{version}</string>
</dict></plist>"#
            ),
        )
        .unwrap();
        fs::write(contents.join("MacOS/hostwatch"), marker).unwrap();
    }

    /// A signed release built with openssl and ditto, served by a fake `fetch`.
    fn release(dir: &Path, id: &str, version: &str) -> (Vec<u8>, Vec<u8>, String) {
        let build = dir.join(format!("build-{version}"));
        fake_app(&build.join(APP), id, version, &format!("new {version}"));
        let zip = dir.join(format!("Hostwatch-{version}.zip"));
        assert!(Command::new("/usr/bin/ditto")
            .args(["-c", "-k", "--keepParent"])
            .arg(build.join(APP))
            .arg(&zip)
            .status()
            .unwrap()
            .success());
        let key = dir.join("key.pem");
        if !key.exists() {
            assert!(Command::new("openssl")
                .args([
                    "ecparam",
                    "-name",
                    "prime256v1",
                    "-genkey",
                    "-noout",
                    "-out"
                ])
                .arg(&key)
                .status()
                .unwrap()
                .success());
        }
        let der = Command::new("openssl")
            .args(["ec", "-pubout", "-outform", "DER", "-in"])
            .arg(&key)
            .output()
            .unwrap()
            .stdout;
        let public_key = der[der.len() - 65..].to_vec();
        let signature = Command::new("openssl")
            .args(["dgst", "-sha256", "-sign"])
            .arg(&key)
            .arg(&zip)
            .output()
            .unwrap()
            .stdout;
        let bytes = fs::read(&zip).unwrap();
        let manifest = format!(
            r#"{{"version":"{version}","notes":"- new","url":"{}v{version}/Hostwatch-{version}-macos-arm64.zip","size":{},"signature":"{}"}}"#,
            update::DOWNLOAD_PREFIX,
            bytes.len(),
            encode(&signature)
        );
        (bytes, public_key, manifest)
    }

    fn encode(bytes: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let n =
                chunk.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - chunk.len()));
            for i in 0..=chunk.len() {
                out.push(TABLE[(n >> (18 - 6 * i) & 63) as usize] as char);
            }
            out.push_str(&"=".repeat(3 - chunk.len()));
        }
        out
    }

    fn serve(manifest: String, zip: Vec<u8>) -> impl Fn(&str) -> Result<Vec<u8>, String> {
        move |url| {
            if url == update::MANIFEST_URL {
                Ok(manifest.clone().into_bytes())
            } else {
                Ok(zip.clone())
            }
        }
    }

    #[test]
    fn stages_a_verified_update_then_swaps_it_in_and_deletes_the_old_app() {
        let dir = Dir::new("swap");
        let apps = dir.0.join("Applications");
        let app = apps.join(APP);
        fake_app(&app, BUNDLE_ID, "0.3.0", "old");
        let (zip, key, manifest) = release(&dir.0, BUNDLE_ID, "0.4.0");

        // Same version: nothing to do.
        let current = check("0.4.0", &app, &key, serve(manifest.clone(), zip.clone())).unwrap();
        assert!(matches!(current, Checked::UpToDate));
        assert!(!work(&app).exists());

        let staged_result = check("0.3.0", &app, &key, serve(manifest, zip)).unwrap();
        assert!(matches!(staged_result, Checked::Staged { ref version, .. } if version == "0.4.0"));
        assert!(staged(&app).is_dir());
        assert!(
            !work(&app).join("update.zip").exists(),
            "the zip is gone once unpacked"
        );

        // The helper waits for "Hostwatch" (here a short sleep) to exit before swapping.
        let mut running = Command::new("/bin/sleep").arg("0.5").spawn().unwrap();
        apply(&app, running.id(), false).unwrap();
        running.wait().unwrap();
        for _ in 0..50 {
            if !work(&app).exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert_eq!(
            fs::read_to_string(app.join("Contents/MacOS/hostwatch")).unwrap(),
            "new 0.4.0"
        );
        assert!(!work(&app).exists(), "old app, zip and staging are deleted");
        let left: Vec<_> = fs::read_dir(&apps).unwrap().collect();
        assert_eq!(left.len(), 1, "only Hostwatch.app remains");
    }

    #[test]
    fn refuses_tampered_or_foreign_updates_and_leaves_nothing_behind() {
        let dir = Dir::new("refuse");
        let app = dir.0.join("Applications").join(APP);
        fake_app(&app, BUNDLE_ID, "0.3.0", "old");
        let (mut zip, key, manifest) = release(&dir.0, BUNDLE_ID, "0.4.0");
        let last = zip.len() - 1;
        zip[last] ^= 1;
        let error = check("0.3.0", &app, &key, serve(manifest, zip)).unwrap_err();
        assert!(error.contains("签名"), "{error}");
        assert!(!work(&app).exists());

        let (zip, key, manifest) = release(&dir.0, "com.example.other", "0.5.0");
        let error = check("0.3.0", &app, &key, serve(manifest, zip)).unwrap_err();
        assert!(error.contains("不是 Hostwatch"), "{error}");
        assert!(!work(&app).exists());

        assert!(check("0.3.0", &app, &[], |_| Ok(Vec::new())).is_err());
        assert!(
            apply(&app, std::process::id(), false).is_err(),
            "nothing staged"
        );
        assert!(
            target(&dir.0.join("hostwatch")).is_err(),
            "not an app bundle"
        );
    }
}
