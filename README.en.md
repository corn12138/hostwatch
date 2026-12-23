# Hostwatch

English · [中文](README.md)

A tiny, read-only Mac menu-bar app that tells you **why** your Mac is slow, and only speaks up when something is actually wrong. Written in Rust with native AppKit: one process, no WebView, no helper processes, about 0.8 MB on disk.

Hostwatch watches memory pressure, swap activity, processor load, disk space and the system's cooling level. Instead of a wall of gauges it gives one plain sentence ("Nothing needs attention") and, when something persists, what is causing it and what you can do.

## What it does

- **Verdict first.** The popover opens on one conclusion, four rows (memory, processor, disk space, temperature) and at most one suggestion. Each row opens a detail page with a real-timestamp trend; gaps stay gaps.
- **Alerts that wait for evidence.** A warning needs 2 abnormal samples in a row, critical states alert at once, recovery needs 2 normal samples, and the same issue is not repeated within 10 minutes. Samples that cannot be read count as neither problem nor recovery. Normal file cache and an old swap file never trigger "clean up" advice.
- **Notifications that name the cause.** From Hostwatch.app, when an issue is raised or gets worse, you get one notification: the issue (for example *"Memory is running low; the Mac may slow down"*), the evidence, and the open apps using the most of that resource (for example *"Using the most memory: Browser (6.2 GiB), Editor (2.1 GiB)"*). Clicking it opens what to do. Disk space notifies only when critical. Recovery is never announced.
- **What rose before it started.** Every 30 seconds the menu-bar app notes each open app's memory and CPU (with its helpers), kept in memory for about 10 minutes and never written to disk; one read costs about 3 ms of CPU. A memory, processor or heat issue page then names the 1–2 apps whose memory grew the most (≥ 256 MiB) or that averaged the most CPU (≥ 25%) in the 5 minutes before it began, and the notification carries the same line. When the record is too short or nothing stands out, it says so.
- **Optimize, safely.** For memory, processor or heat issues, Optimize measures your open apps (including the helpers they started) and offers the heaviest ones not in front. After you confirm, it asks them to quit like ⌘Q, so they can ask you to save first. Nothing is force-quit, deleted or changed. Finder, the Dock and Hostwatch itself are never offered.
- **One process stuck at full speed.** The same 30-second record also covers busy background processes (≥ 5% CPU or ≥ 512 MiB). When one app or background process averages at least a full core (≥ 100%) for 5 minutes while not in front, Hostwatch raises "A process keeps the processor busy" and notifies you, even though the Mac as a whole is far from maxed out (one core of sixteen). It says this is normal during exports, builds and backups.
- **Who is using the disk.** The same record includes disk reads and writes (background processes from 1 MB/s), and the disk page lists the apps that used the disk most lately. When one app or background process averages ≥ 50 MB/s over about 5 minutes while not in front, Hostwatch raises "Something keeps the disk busy" and the notification names it. That is normal while copying, downloading or backing up. macOS does not let ordinary apps read this for system processes, so Spotlight indexing and Time Machine are not visible.
- **What keeps the Mac awake.** More › What keeps the Mac awake lists, read-only, the processes telling macOS not to sleep (the same IOKit power assertions as `pmset -g assertions`): whether they hold the Mac or the display, for how long, and the reason they gave. When one has held it for over an hour, a line appears at the bottom of the overview. Hostwatch never cancels them. Read every 30 seconds with the usage record.
- **Hover and live reading.** Text cut off on one line shows in full on hover (cleanup list and folder rows included). Detail-page charts show a crosshair with the time and value of the nearest real sample, and nothing inside gaps. Settings › Menu bar reading can show "CPU 25%  MEM 60%" beside the icon; it is off by default, updates with each sample, never animates, and is rounded to 5% with hysteresis so the menu bar is rarely re-laid out.
- **Free up disk space and memory** (More menu, and the disk and memory issue pages). The memory part explains current pressure (high "used" is normal; only pressure matters), lists heavy background processes and leads to Optimize. The disk part scans on request (read-only, at most 20 seconds, time shared fairly between categories) app caches, logs, Xcode DerivedData and device support files, simulator caches, and npm, Cargo, Gradle and `~/.cache` tool caches. Each item shows its size and why it is safe to remove; costly-to-download items start unticked, a running app's cache cannot be ticked, and Apple's own caches or caches of unknown owner are not listed. After you confirm, items go to the Trash (you can put them back); only content inside these known folders moves, never the folders themselves. The space comes back when you empty the Trash, which Hostwatch never does for you. It also finds the web caches that apps such as VS Code and browsers keep inside their own data folders; sites' offline data (Service Worker), sign-ins and settings are never listed. Anything in use (its app is running, or a file in it is open) cannot be ticked. Moving asks for confirmation, and use is checked again right before the move.
- **What uses space.** From a disk-space issue or the disk detail page, "What uses space" measures what is inside your home folder on request and lets you open folders level by level. It only reads file information: nothing is opened, moved or deleted, aliases are not followed, other disks are skipped and hard links count once. Folders take turns, the scan stops after 20 seconds (or when you stop it), and unfinished sizes are marked "≥". Desktop, Documents, Downloads, iCloud Drive and other apps' containers are skipped until you tap one, since macOS may ask permission first.
- **Updates itself** (Hostwatch.app only; Settings › Updates turns it off). At most once a day it fetches the newest release's `update-darwin-arm64.json` from GitHub, sending no data. When there is a newer version it downloads the zip (about 0.4 MB) in the background, checks its size and its release-key signature (P-256 ECDSA, verified with macOS's Security framework), unpacks it and checks the app's identifier and version, and keeps it next to the app. "Restart to update" appears in the overview and Settings; if you don't click it, the update is put in place the next time Hostwatch quits, whether from its menu, the Dock, logout or shutdown. A small helper waits for Hostwatch to exit, swaps the apps (putting the old one back if that fails), then deletes the old version, the download and the temporary folder; the next launch also cleans up anything an interruption left behind. Without permission to write where the app lives, it tells you to download the update yourself.
- **Open at login**, off by default (Settings › Open at login).
- **Matches what macOS shows.** Memory figures follow Activity Monitor; disk space follows Storage settings (1 GB = 10⁹ bytes, including space macOS can free on its own).
- **Chinese and English UI**, following the system language with a manual switch.

## Resource use

Measured on an M3 Max, macOS 27.2, 5-second sampling, popover closed: about 14.5 MB physical memory footprint and about 0.13% of one core. A copy left running for 4.7 days stayed flat at 43 MB and 0.14%. Details and caveats are in [docs/validation.md](docs/validation.md).

## Install

Download `Hostwatch-<version>-macos-arm64.zip` from [Releases](https://github.com/corn12138/hostwatch/releases) (Apple silicon, macOS 13 or later), unzip it, and drag `Hostwatch.app` to Applications.

The app is ad-hoc signed and **not notarized**, so macOS blocks the first launch. Choose *Open Anyway* in System Settings › Privacy & Security, or run:

```sh
xattr -dr com.apple.quarantine /Applications/Hostwatch.app
```

On first launch macOS asks whether Hostwatch may send notifications. If you decline, the menu bar keeps working, and you can change your mind in Settings › Notifications.

## Command line

The same binary is also a CLI:

```sh
hostwatch snapshot --processes          # one reading, with the top processes
hostwatch watch --interval 10 --json    # continuous readings and alert events as JSON
hostwatch menubar --interval 30         # the menu-bar app, from a terminal
```

JSON output uses raw bytes and bytes/s, `schema_version: 2`, and reports each data source's status. Notifications and open at login need Hostwatch.app; they are unavailable when `menubar` runs from a terminal.

## Privacy and limits

- Hostwatch reads system statistics only. It uploads nothing, stores no history on disk, and never reads file contents. Its only network use is the daily update check and download from GitHub while automatic updates are on.
- It changes system state only when you confirm a quit request in Optimize, or turn on Open at login.
- Thresholds are Hostwatch's own heuristics, not Apple's: swap traffic ≥ 1 MiB/s (critical ≥ 16 MiB/s), processor ≥ 90%, free disk space under 20 GB or 15% (critical under 5 GB or 5%), and the macOS cooling level Hot (critical: Critical). Temperatures alone never alert.
- "Before it started" cannot read other users' or protected system processes, and quiet background processes are not noted.
- Folder sizes cover your home folder only.
- Not yet: disk latency and whole-disk throughput, notarized builds, Intel builds, and Windows (the Windows entry point says so instead of showing fake data).

## Build

```sh
./scripts/cargo.sh test --locked
./scripts/cargo.sh clippy --locked --all-targets -- -D warnings
./scripts/package-app.sh      # dist/Hostwatch.app and a zip
./scripts/install.sh          # build, replace /Applications/Hostwatch.app, reopen
```

`scripts/cargo.sh` works around Cargo's trouble with build directories whose path contains `:`; in a normal checkout, plain `cargo` works too. Product principles and resource budgets are in [docs/product.md](docs/product.md); architecture notes are in [docs/architecture.md](docs/architecture.md) and the roadmap is in [docs/roadmap.md](docs/roadmap.md) (both in Chinese).

## License

[MIT](LICENSE)
