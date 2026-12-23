use super::*;
use crate::update::Phase;

pub(crate) fn settings(view: &View, blocks: &mut Vec<Block>) {
    let (lang, monitor) = (view.lang, view.monitor);
    blocks.push(Block::Heading(
        tr!(lang, "采样间隔", "Sampling interval").into(),
    ));
    let mut presets = INTERVAL_PRESETS.to_vec();
    let custom = !presets.contains(&monitor.interval());
    if custom {
        presets.push(monitor.interval());
        presets.sort_unstable();
    }
    blocks.push(Block::Choices(
        presets
            .into_iter()
            .map(|seconds| {
                let mut title = interval_label(lang, seconds);
                if custom && seconds == monitor.interval() {
                    title.push_str(tr!(lang, "（启动参数）", " (launch option)"));
                }
                let mut button = Button::new(title, Command::SetInterval(seconds));
                button.primary = seconds == monitor.interval();
                button
            })
            .collect(),
    ));
    blocks.push(Block::Note(
        if monitor.paused() {
            tr!(
                lang,
                "暂停中：继续采集后按所选间隔采样。",
                "Paused: sampling uses this interval after you resume."
            )
        } else {
            tr!(
                lang,
                "间隔越短越及时，开销也略高。修改后下一个样本按新间隔采集。",
                "Shorter intervals react faster and cost slightly more. The next sample uses the new interval."
            )
        }
        .into(),
    ));
    blocks.push(Block::Heading(tr!(lang, "采集", "Monitoring").into()));
    blocks.push(Block::Buttons(vec![Button::new(
        match (monitor.paused(), lang) {
            (true, Lang::Zh) => "继续采集",
            (false, Lang::Zh) => "暂停采集",
            (true, Lang::En) => "Resume",
            (false, Lang::En) => "Pause",
        },
        Command::TogglePause,
    )]));
    notifications(view, blocks);
    menu_bar(view, blocks);
    open_at_login(view, blocks);
    updates(view, blocks);
    // Each option is written in its own language so it stays recognizable either way.
    blocks.push(Block::Heading(
        tr!(lang, "语言 · Language", "Language · 语言").into(),
    ));
    let ui = view.ui;
    blocks.push(Block::Choices(
        LanguageChoice::ALL
            .into_iter()
            .map(|choice| {
                let title = match choice {
                    LanguageChoice::System => tr!(
                        lang,
                        format!("跟随系统（{}）", tr!(ui.system, "中文", "English")),
                        format!("Follow system ({})", tr!(ui.system, "中文", "English"))
                    ),
                    LanguageChoice::Zh => "中文".to_string(),
                    LanguageChoice::En => "English".to_string(),
                };
                let mut button = Button::new(title, Command::SetLanguage(choice));
                button.primary = choice == ui.choice;
                button
            })
            .collect(),
    ));
    blocks.push(Block::Note(
        tr!(
            lang,
            "跟随系统时，按 macOS 首选语言中第一个中文或英文显示，其他语言显示英文。",
            "Follow system uses the first Chinese or English entry in macOS's preferred languages; anything else shows English."
        )
        .into(),
    ));
    // Explanations live on their own page so Settings stays a list of switches.
    blocks.push(Block::Buttons(vec![
        Button::new(
            tr!(lang, "数据说明 ›", "About the data ›"),
            Command::Go(Route::About),
        ),
        Button::new(tr!(lang, "退出 Hostwatch", "Quit Hostwatch"), Command::Quit),
    ]));
}

/// What each figure means, the alert rules and the newest sample's data sources.
pub(crate) fn about(view: &View, blocks: &mut Vec<Block>) {
    let (lang, monitor) = (view.lang, view.monitor);
    let pairs: [(&str, &str, &str, &str); 9] = [
        (
            "内存",
            "“已用”= 应用 + 联动 + 压缩内存，不含文件缓存。“内存压力”是系统给出的等级，比已用量更能反映是否不够用。",
            "Memory",
            "“Used” = app + wired + compressed memory, without file cache. “Memory pressure” is macOS's own level and shows shortage better than the amount used.",
        ),
        (
            "交换读写",
            "内存不够时系统把数据写到磁盘再读回。≥ 1 MiB/s 需要注意，≥ 16 MiB/s 严重；只有交换文件而没有读写不需要处理。",
            "Swap activity",
            "When memory runs short, macOS writes data to disk and reads it back. ≥ 1 MiB/s needs attention, ≥ 16 MiB/s is critical; a swap file without activity needs no action.",
        ),
        (
            "处理器",
            "两次采样之间所有核心的平均使用率；刚启动或刚继续采集时需要两个样本才能算出。",
            "Processor",
            "Average use of all cores between two samples; right after starting or resuming it takes two samples.",
        ),
        (
            "磁盘空间",
            "启动磁盘 Data 卷的可用容量，按 10 亿字节为 1 GB，与“储存空间”设置一样包含系统可自动释放的空间；不包括磁盘健康。",
            "Disk space",
            "Free space on the startup Data volume, with 1 GB = 1,000,000,000 bytes and, like Storage settings, including space macOS can free by itself. Disk health is not included.",
        ),
        (
            "温度",
            "macOS 的散热等级（正常 / 偏热 / 偏高 / 严重）决定是否提示；芯片温度来自传感器，仅供参考。",
            "Temperature",
            "macOS's cooling level (normal / warm / hot / critical) decides alerts; chip temperatures come from sensors and are for reference.",
        ),
        (
            "一键优化",
            "只会请你打开的应用像按 ⌘Q 一样正常退出：应用会先询问是否保存，不强制结束、不删除文件、不改系统设置。",
            "Optimize",
            "Only asks apps you opened to quit normally, like ⌘Q: they can ask you to save first. Nothing is force-quit, no files are deleted, no settings change.",
        ),
        (
            "开始之前",
            "每 30 秒记录一次已打开应用（含辅助进程）和较忙后台进程的内存、处理器与磁盘读写量，只在内存中保留约 10 分钟、不写入磁盘；用来说明问题开始前谁在上升，并发现持续约 5 分钟占满一个核心或大量读写磁盘的单个应用或进程。读不到系统进程（如聚焦索引、时间机器）的用量。",
            "Before it started",
            "Every 30 seconds Hostwatch notes the memory, CPU and disk traffic of each open app (with its helpers) and of busy background processes, kept in memory for about 10 minutes and never written to disk; it shows what was rising before an issue and catches a single app or process keeping a core or the disk busy for about 5 minutes. System processes such as Spotlight indexing or Time Machine cannot be read.",
        ),
        (
            "进程排行",
            "按需读取单个进程的内存占用前 5 名（与活动监视器“内存”列同口径）；部分进程可能因权限读不到。",
            "Processes",
            "On request, the top 5 processes by memory (same figure as Activity Monitor's Memory column); some processes may be unreadable due to permissions.",
        ),
        (
            "提示规则",
            "需要注意要连续 2 个异常样本，严重立即提示；连续 2 个正常样本才确认恢复；读不到的样本既不算异常也不算恢复。阈值是本工具的经验值，不是 Apple 官方标准。",
            "Alert rules",
            "“Needs attention” takes 2 abnormal samples in a row, critical alerts at once; recovery takes 2 normal samples in a row; unreadable samples count as neither. Thresholds are Hostwatch's own, not Apple standards.",
        ),
    ];
    blocks.push(Block::Facts(
        pairs
            .iter()
            .map(|(zh_key, zh, en_key, en)| {
                (
                    tr!(lang, zh_key, en_key).to_string(),
                    tr!(lang, zh, en).to_string(),
                )
            })
            .collect(),
    ));
    match monitor.current() {
        Some(latest) => {
            let sources = &latest.snapshot.sources;
            let unknown_error = tr!(lang, "未知错误", "unknown error");
            let failed: Vec<String> = sources
                .iter()
                .filter(|s| !s.ok)
                .map(|s| {
                    let error = s.error.as_deref().unwrap_or(unknown_error);
                    tr!(
                        lang,
                        format!("{}（{error}）", s.source),
                        format!("{} ({error})", s.source)
                    )
                })
                .collect();
            let (at, ok, total) = (
                clock(latest.snapshot.unix_seconds),
                sources.len() - failed.len(),
                sources.len(),
            );
            let mut line = tr!(
                lang,
                format!("最新样本 {at}：{ok}/{total} 个数据源可用"),
                format!("Latest sample {at}: {ok}/{total} data sources available")
            );
            if !failed.is_empty() {
                line.push_str(&tr!(
                    lang,
                    format!("；不可用：{}", failed.join("、")),
                    format!("; unavailable: {}", failed.join(", "))
                ));
            }
            blocks.push(Block::Note(line));
        }
        None => blocks.push(Block::Note(match monitor.failure() {
            Some((at, error, _)) => {
                let at = clock(at);
                tr!(
                    lang,
                    format!("{at} 采集失败：{error}"),
                    format!("Sampling failed at {at}: {error}")
                )
            }
            None => tr!(lang, "尚无样本。", "No sample yet.").into(),
        })),
    }
    blocks.push(Block::Note(
        tr!(
            lang,
            "Hostwatch 只读取系统统计、不上传任何数据、不在磁盘上保存历史；唯一的联网是开着自动更新时向 GitHub 下载发布信息与新版本。只有你在“一键优化”中确认后才会请所选应用正常退出，只有你在“释放磁盘空间与内存”中确认后才会把所选缓存移到废纸篓（不会清空废纸篓），只有你打开“登录时打开”后才会登记登录项。",
            "Hostwatch only reads system statistics, uploads nothing and keeps no history on disk; its only network use is fetching release information and new versions from GitHub while automatic updates are on. It asks apps to quit only after you confirm in Optimize, moves caches to the Trash (never emptying it) only after you confirm in Free up, and registers a login item only when you turn on Open at login."
        )
        .into(),
    ));
}

fn on_off(lang: Lang, on: bool, enabled: bool, command: fn(bool) -> Command) -> Block {
    Block::Choices(
        [
            (true, tr!(lang, "开", "On")),
            (false, tr!(lang, "关", "Off")),
        ]
        .into_iter()
        .map(|(value, title)| {
            let mut button = Button::new(title, command(value));
            button.primary = value == on;
            button.enabled = enabled;
            button
        })
        .collect(),
    )
}

fn notifications(view: &View, blocks: &mut Vec<Block>) {
    let lang = view.lang;
    let state = view.monitor.integrations();
    let available = state.access != NoticeAccess::Unavailable;
    blocks.push(Block::Heading(tr!(lang, "通知", "Notifications").into()));
    blocks.push(on_off(
        lang,
        state.notifications,
        available,
        Command::SetNotifications,
    ));
    let note = match (state.access, state.notifications) {
        (NoticeAccess::Unavailable, _) => tr!(
            lang,
            "只有从 Hostwatch.app 打开时才能发通知；在终端运行 menubar 时不可用。",
            "Notifications need Hostwatch.app; they are unavailable when menubar runs from a terminal."
        ),
        (_, false) => tr!(
            lang,
            "已关闭：问题只在菜单栏图标和面板中显示。",
            "Off: issues show only in the menu bar icon and this panel."
        ),
        (NoticeAccess::Denied, true) => tr!(
            lang,
            "macOS 未允许 Hostwatch 发通知。可在“通知”设置中允许。",
            "macOS does not allow Hostwatch to post notifications. You can allow it in Notifications settings."
        ),
        (NoticeAccess::NotAsked | NoticeAccess::Unknown, true) => tr!(
            lang,
            "正在等待 macOS 的通知授权；请在弹出的提示中选择“允许”。",
            "Waiting for macOS notification permission; choose Allow when asked."
        ),
        (NoticeAccess::Allowed, true) => tr!(
            lang,
            "内存、交换、处理器、磁盘读写或过热问题持续出现或加重时提醒一次，磁盘空间只在严重时提醒；同一问题 10 分钟内不重复，恢复不提醒。",
            "Alerts once when a memory, swap, processor, disk activity or heat issue persists or gets worse, and for disk space only when critical. The same issue does not repeat within 10 minutes; recovery is not announced."
        ),
    };
    blocks.push(Block::Note(note.into()));
    if state.notifications && state.access == NoticeAccess::Denied {
        blocks.push(Block::Buttons(vec![Button::new(
            open_tool_title(lang, Tool::NotificationSettings),
            Command::Open(Tool::NotificationSettings),
        )]));
        tool_feedback(view, Tool::NotificationSettings, blocks);
    }
}

fn open_at_login(view: &View, blocks: &mut Vec<Block>) {
    let lang = view.lang;
    let state = view.monitor.integrations();
    let available = state.login != LoginItem::Unavailable;
    blocks.push(Block::Heading(
        tr!(lang, "登录时打开", "Open at login").into(),
    ));
    blocks.push(on_off(
        lang,
        matches!(state.login, LoginItem::On | LoginItem::NeedsApproval),
        available,
        Command::SetOpenAtLogin,
    ));
    let note = match state.login {
        LoginItem::Unavailable => tr!(
            lang,
            "只有安装在“应用程序”中的 Hostwatch.app 才能设置；在终端运行 menubar 时不可用。",
            "Needs Hostwatch.app in Applications; unavailable when menubar runs from a terminal."
        ),
        LoginItem::Off => tr!(
            lang,
            "关闭：重新登录后需要手动打开 Hostwatch，期间不会监测。",
            "Off: after you log in again, Hostwatch is not monitoring until you open it."
        ),
        LoginItem::On => tr!(
            lang,
            "登录后 Hostwatch 自动在菜单栏开始监测。",
            "Hostwatch starts monitoring in the menu bar when you log in."
        ),
        LoginItem::NeedsApproval => tr!(
            lang,
            "已登记，但在“登录项”设置中被关闭；在那里打开后才会生效。",
            "Registered, but switched off in Login Items settings; turn it on there for it to take effect."
        ),
    };
    blocks.push(Block::Note(note.into()));
    if let Some(error) = &state.login_error {
        blocks.push(Block::Note(tr!(
            lang,
            format!("上次更改失败：{error}"),
            format!("The last change failed: {error}")
        )));
    }
    if state.login == LoginItem::NeedsApproval || state.login_error.is_some() {
        blocks.push(Block::Buttons(vec![Button::new(
            open_tool_title(lang, Tool::LoginItemSettings),
            Command::Open(Tool::LoginItemSettings),
        )]));
        tool_feedback(view, Tool::LoginItemSettings, blocks);
    }
}

/// The first few lines of release notes, without Markdown emphasis.
fn note_lines(notes: &str) -> Vec<String> {
    notes
        .lines()
        .map(|l| {
            l.trim()
                .trim_start_matches("- ")
                .replace("**", "")
                .replace('`', "")
        })
        .filter(|l| !l.is_empty())
        .take(3)
        .collect()
}

fn updates(view: &View, blocks: &mut Vec<Block>) {
    let lang = view.lang;
    let updater = view.monitor.update();
    let current = updater.current();
    blocks.push(Block::Heading(tr!(lang, "更新", "Updates").into()));
    let unavailable = matches!(updater.phase(), Phase::Unavailable { .. });
    blocks.push(on_off(
        lang,
        updater.automatic,
        !unavailable,
        Command::SetAutoUpdate,
    ));
    let checked = updater.last_check().map(|at| {
        tr!(
            lang,
            format!("上次检查 {}", clock(at)),
            format!("last checked {}", clock(at))
        )
    });
    let mut lines = vec![match checked {
        Some(checked) => tr!(
            lang,
            format!("当前版本 {current}，{checked}。"),
            format!("Version {current}, {checked}.")
        ),
        None => tr!(
            lang,
            format!("当前版本 {current}。"),
            format!("Version {current}.")
        ),
    }];
    let mut buttons = Vec::new();
    let check = Button::new(
        tr!(lang, "检查更新", "Check for updates"),
        Command::CheckUpdates,
    );
    match updater.phase() {
        Phase::Unavailable { reason } => lines.push(reason.clone()),
        Phase::Working { .. } => {
            lines.push(tr!(lang, "正在检查更新…", "Checking for updates…").into())
        }
        Phase::Idle => buttons.push(check),
        Phase::UpToDate { .. } => {
            lines.push(tr!(lang, "已是最新版本。", "Hostwatch is up to date.").into());
            buttons.push(check);
        }
        Phase::Failed { at, error } => {
            let at = clock(*at);
            lines.push(tr!(
                lang,
                format!("{at} 检查失败：{error}"),
                format!("The check at {at} failed: {error}")
            ));
            buttons.push(check);
        }
        Phase::Ready { version, notes } => {
            lines.push(tr!(
                lang,
                format!("新版本 {version} 已下载并验证，重启 Hostwatch 即可使用；不重启的话，下次退出时也会自动换上。"),
                format!("Version {version} is downloaded and verified. Restart Hostwatch to use it; otherwise it is put in place the next time you quit.")
            ));
            lines.extend(note_lines(notes));
            buttons.push(
                Button::new(
                    tr!(
                        lang,
                        format!("重启并更新到 {version}"),
                        format!("Restart to update to {version}")
                    ),
                    Command::InstallUpdate,
                )
                .primary(),
            );
        }
    }
    for line in lines {
        blocks.push(Block::Note(line));
    }
    blocks.push(Block::Note(
        tr!(
            lang,
            "开着时每天最多向 GitHub 询问一次有没有新版本，不发送任何数据；新版本只有签名验证通过才会安装，旧版本会在换上新版本后删除。",
            "When on, Hostwatch asks GitHub at most once a day whether there is a new version and sends no data; a new version is installed only if its signature checks out, and the old one is deleted once it is replaced."
        )
        .into(),
    ));
    if !buttons.is_empty() {
        blocks.push(Block::Buttons(buttons));
    }
}

fn menu_bar(view: &View, blocks: &mut Vec<Block>) {
    let lang = view.lang;
    blocks.push(Block::Heading(
        tr!(lang, "菜单栏读数", "Menu bar reading").into(),
    ));
    blocks.push(on_off(
        lang,
        view.monitor.integrations().readout,
        true,
        Command::SetReadout,
    ));
    blocks.push(Block::Note(
        tr!(
            lang,
            "打开后在图标旁显示简短读数，随每次采样更新、不做动画，不增加耗电；关闭时只显示图标。",
            "Shows a short reading beside the icon, updated with each sample and never animated, so it costs no extra power. Off shows the icon alone."
        )
        .into(),
    ));
}
