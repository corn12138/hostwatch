use super::*;
use crate::cleanup::{self, Cost, Phase};
use crate::monitor::trail::BACKGROUND_MEMORY;

/// What each rule's items are and why removing them is safe.
fn rule_text(lang: Lang, id: &str) -> (&'static str, &'static str) {
    match id {
        "app_caches" => (
            tr!(lang, "应用缓存", "App cache"),
            tr!(lang, "应用会按需重新生成", "The app rebuilds it as needed"),
        ),
        "xcode_derived" => (
            tr!(
                lang,
                "Xcode 编译产物（DerivedData）",
                "Xcode build products (DerivedData)"
            ),
            tr!(lang, "下次编译时重新生成", "Rebuilt on the next build"),
        ),
        "simulator_caches" => (
            tr!(lang, "模拟器缓存", "Simulator caches"),
            tr!(lang, "模拟器会重新生成", "The simulator rebuilds them"),
        ),
        "logs" => (
            tr!(lang, "应用日志", "App logs"),
            tr!(
                lang,
                "只用于排查问题，应用会写新日志",
                "Only for troubleshooting; apps write new ones"
            ),
        ),
        "npm" => (
            tr!(lang, "npm 下载缓存", "npm download cache"),
            tr!(
                lang,
                "下次安装时重新下载",
                "Downloaded again on the next install"
            ),
        ),
        "device_support" => (
            tr!(lang, "iOS 设备支持文件", "iOS device support files"),
            tr!(
                lang,
                "连接该版本的设备时会重新下载，较慢",
                "Downloaded again, slowly, when a device on that version connects"
            ),
        ),
        "tool_caches" => (
            tr!(lang, "命令行工具缓存", "Command-line tool cache"),
            tr!(
                lang,
                "可能含 AI 模型等大文件，重新下载代价较高",
                "May hold AI models and other large downloads that are slow to get again"
            ),
        ),
        "cargo" => (
            tr!(lang, "Cargo 下载的依赖包", "Cargo downloaded crates"),
            tr!(
                lang,
                "下次编译时重新下载",
                "Downloaded again on the next build"
            ),
        ),
        "gradle" => (
            tr!(lang, "Gradle 缓存", "Gradle caches"),
            tr!(
                lang,
                "下次构建时重新下载",
                "Downloaded again on the next build"
            ),
        ),
        _ => (tr!(lang, "其他", "Other"), ""),
    }
}

fn memory_section(view: &View, blocks: &mut Vec<Block>) {
    let lang = view.lang;
    blocks.push(Block::Heading(tr!(lang, "运行内存", "Memory").into()));
    if let Some(latest) = view.monitor.current() {
        let memory = &latest.snapshot.memory;
        let pressure = pressure_label(lang, memory.pressure);
        let used = memory
            .breakdown
            .as_ref()
            .map(|b| format!("{} / {}", size(b.used_bytes), size(memory.total_bytes)));
        blocks.push(Block::Text(match used {
            Some(used) => tr!(
                lang,
                format!("内存压力：{pressure}，已用 {used}。"),
                format!("Memory pressure: {pressure}, {used} used.")
            ),
            None => tr!(
                lang,
                format!("内存压力：{pressure}。"),
                format!("Memory pressure: {pressure}.")
            ),
        }));
    }
    blocks.push(Block::Note(
        tr!(
            lang,
            "macOS 会把空闲内存拿来做缓存，“已用”高是正常的；只有内存压力偏高时才值得释放。释放的方法是退出不用的应用，不需要“清理内存”工具。",
            "macOS uses spare memory as cache, so high “used” is normal; freeing memory only matters when pressure is high. The way to free it is to quit apps you are not using; no “memory cleaner” is needed."
        )
        .into(),
    ));
    let heavy: Vec<String> = view
        .monitor
        .trail()
        .newest()
        .map(|point| {
            let mut big: Vec<_> = point
                .apps
                .iter()
                .filter(|a| a.background && a.footprint >= 2 * BACKGROUND_MEMORY)
                .collect();
            big.sort_by_key(|a| std::cmp::Reverse(a.footprint));
            big.iter()
                .take(3)
                .map(|a| {
                    let (name, amount) = (display_name(lang, &a.name), size(a.footprint));
                    tr!(
                        lang,
                        format!("{name}（后台进程）：{amount}"),
                        format!("{name} (background process): {amount}")
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    if !heavy.is_empty() {
        blocks.push(Block::Text(
            tr!(
                lang,
                "占用较多的后台进程（只列出，可从它所属的应用或活动监视器退出）：",
                "Background processes using a lot (listed only; quit them from their own app or Activity Monitor):"
            )
            .into(),
        ));
        blocks.push(Block::Bullets(heavy));
    }
    blocks.push(Block::Buttons(vec![Button::new(
        tr!(lang, "看看哪些应用最占内存", "See which apps use the most"),
        Command::Optimize(Group::Memory),
    )]));
}

fn disk_section(view: &View, blocks: &mut Vec<Block>) {
    let lang = view.lang;
    blocks.push(Block::Heading(tr!(lang, "磁盘空间", "Disk space").into()));
    let scan = Button::new(
        tr!(lang, "扫描可清理的内容", "Scan for things to clear"),
        Command::ScanCleanup,
    );
    match view.monitor.cleanup().phase() {
        Phase::Idle => {
            blocks.push(Block::Text(
                tr!(
                    lang,
                    "扫描应用缓存、日志和开发工具的缓存等会自动重新生成的内容（只读，最多 20 秒）。勾选后移到废纸篓，随时可以放回。",
                    "Scans app caches, logs and developer tool caches, which are rebuilt automatically (read-only, at most 20 seconds). What you tick goes to the Trash, where you can put it back."
                )
                .into(),
            ));
            blocks.push(Block::Buttons(vec![scan.primary()]));
        }
        Phase::Scanning { items, .. } => {
            blocks.push(Block::Note(tr!(
                lang,
                format!("正在扫描…已查看 {items} 项"),
                format!("Scanning… {items} items so far")
            )));
            blocks.push(Block::Buttons(vec![Button::new(
                tr!(lang, "停止", "Stop"),
                Command::CancelCleanup,
            )]));
        }
        Phase::Ready { at, items } => {
            if items.is_empty() {
                blocks.push(Block::Text(
                    tr!(
                        lang,
                        "没有找到值得清理的内容（每项至少 50 MB 才列出）。",
                        "Nothing worth clearing (items under 50 MB are not listed)."
                    )
                    .into(),
                ));
            } else {
                blocks.push(Block::Checks(
                    items
                        .iter()
                        .enumerate()
                        .map(|(i, item)| {
                            let (kind, why) = rule_text(lang, item.rule);
                            let title = if item.name.is_empty() {
                                kind.to_string()
                            } else {
                                format!("{} · {kind}", item.name)
                            };
                            let amount = if item.partial {
                                format!("≥ {}", gb(item.bytes))
                            } else {
                                gb(item.bytes)
                            };
                            let mut detail = format!("{amount} · {why}");
                            if item.in_use {
                                detail.push_str(tr!(
                                    lang,
                                    " · 正在使用，先退出该应用",
                                    " · in use; quit the app first"
                                ));
                            } else if cleanup::rule(item.rule)
                                .is_some_and(|r| r.cost == Cost::Costly)
                            {
                                detail.push_str(tr!(
                                    lang,
                                    " · 默认不勾选",
                                    " · not ticked by default"
                                ));
                            }
                            Check {
                                title,
                                detail,
                                checked: item.selected,
                                command: Command::ToggleClean(i),
                            }
                        })
                        .collect(),
                ));
            }
            let chosen: Vec<_> = items.iter().filter(|i| i.selected).collect();
            let total: u64 = chosen.iter().map(|i| i.bytes).sum();
            let mut trash = Button::new(
                tr!(
                    lang,
                    format!("移到废纸篓（{} 项，{}）", chosen.len(), gb(total)),
                    format!("Move {} to the Trash ({})", chosen.len(), gb(total))
                ),
                Command::TrashSelected,
            )
            .primary();
            trash.enabled = !chosen.is_empty();
            blocks.push(Block::Buttons(vec![
                trash,
                Button::new(tr!(lang, "重新扫描", "Scan again"), Command::ScanCleanup),
            ]));
            blocks.push(Block::Note(tr!(
                lang,
                format!("扫描于 {}。移到废纸篓后，清空废纸篓才会真正腾出空间；Hostwatch 不会替你清空。", clock(*at)),
                format!("Scanned at {}. After moving, the space comes back only when you empty the Trash; Hostwatch never empties it.", clock(*at))
            )));
        }
        Phase::Trashing { .. } => blocks.push(Block::Note(
            tr!(lang, "正在移到废纸篓…", "Moving to the Trash…").into(),
        )),
        Phase::Done {
            moved,
            count,
            failed,
            ..
        } => {
            let mut body = vec![tr!(
                lang,
                "清空废纸篓后才会真正腾出空间；在那之前都可以从废纸篓放回原处。",
                "The space comes back when you empty the Trash; until then you can put anything back from it."
            )
            .to_string()];
            for (name, reason) in failed {
                body.push(tr!(
                    lang,
                    format!("未移动 {name}：{reason}"),
                    format!("Not moved, {name}: {reason}")
                ));
            }
            blocks.push(Block::Card {
                tone: if failed.is_empty() {
                    Tone::Ok
                } else {
                    Tone::Warning
                },
                title: tr!(
                    lang,
                    format!("已把 {count} 项（{}）移到废纸篓", gb(*moved)),
                    format!("Moved {count} item(s) ({}) to the Trash", gb(*moved))
                ),
                body,
                buttons: vec![scan],
            });
        }
    }
}

pub(crate) fn free_up(view: &View, blocks: &mut Vec<Block>) {
    memory_section(view, blocks);
    disk_section(view, blocks);
}
