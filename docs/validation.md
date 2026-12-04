# 本机验证记录

日期：2026-10-19。环境：macOS 27.2（26B5112a），Apple silicon（arm64），48 GiB 内存，16 KiB 内核页；Rust 1.79，`--release`（LTO、strip）。只代表这一台机器。

## 自动化检查

```sh
./scripts/cargo.sh fmt --check
./scripts/cargo.sh clippy --locked --all-targets -- -D warnings
./scripts/cargo.sh test --locked   # 2026-10-20：57 单元 + 4 集成，全部通过
```

固定样本覆盖：首个样本 warmup、源不可用、计数器回退、睡眠（墙钟远超单调时钟）、墙钟倒退、CPU tick 32 位回绕；未知压力不算正常；warmup 时不宣称 CPU/交换健康；警告需 2 个连续样本、严重立即；未知样本不触发也不恢复；单个正常样本不恢复；冷却内抖动不重复提示、冷却后重新布防；升级立即提示；历史上限 120。菜单栏视图模型（`src/menu.rs`）另覆盖：加载中 → 预热 → 正常；持续告警带证据/建议与最近事件；采集失败不显示旧值且不清除告警；源失败/压力未知显示「部分数据不可用」而非正常；暂停标题与菜单项；间隔/命令编码往返；长文本换行与进程名转义；按需进程排行在后续常规样本中保留。

## 采集口径对照

同一时刻与系统命令对照（`vm_stat`、`sysctl vm.swapusage hw.memsize`）：

| 项 | hostwatch | 系统命令 | 结论 |
| --- | --- | --- | --- |
| 联动 | 4.25 GiB | wired 278492 页 × 16 KiB = 4.25 GiB | 一致 |
| 压缩 | 3.98 GiB | occupied by compressor 260695 页 = 3.98 GiB | 一致 |
| 缓存文件 | 13.15 GiB | file-backed 810450 + purgeable 51252 页 = 13.15 GiB | 一致 |
| 空闲 | 1.78 GiB | free 113753 + speculative 3468 页 ≈ 1.79 GiB | 一致（含 speculative） |
| swap | 0 / 0 | `vm.swapusage` total 0 | 一致；本机当时无交换文件 |

尚未与活动监视器界面逐项截图对照；「应用内存」用 内部页 − 可清除页 推导，与活动监视器的差异未量化。

## 资源占用

用 `/usr/bin/time -l` 测整个进程：

| 场景 | 时长 | 峰值 RSS | 峰值内存足迹 | CPU 时间（user+sys） |
| --- | --- | --- | --- | --- |
| `watch --interval 5 --count 36 --json`，无进程排行 | 175 s | 5.6 MiB | 2.0 MiB | 0.01 s（≈ 0.006% 单核） |
| `watch --interval 5 --count 12 --json --processes` | 55 s | 7.9 MiB | 4.1 MiB | 0.55 s（≈ 1% 单核，进程扫描为主） |

36 个样本中采集耗时（所有源合计）中位 135 µs、最大 260 µs；无源失败；首个样本 warmup，其余 35 个 ready；无告警事件（当时负载 CPU 约 35%、无交换）。

默认 30 秒间隔下成本按比例更低。进程排行在 5 秒间隔时接近 1% 预算，应保持默认关闭或在 UI 中按需刷新。

## 菜单栏 MVP（`hostwatch menubar`）

release 构建，`--interval 5`（比默认 30 秒更密，作为上限情形）。整个产品只有这一个进程：`pgrep` 运行时只见 `hostwatch menubar`，无 WebView 或辅助进程。证据分为五类，结论不可互相替代。

### 1. 单元测试（固定样本，`src/menu.rs`）

- **CPU 不可用却显示正常（审计 P2）**：`cpu_rate_missing_after_recovery_or_zero_delta_is_not_normal` 经生产代码 `activity::derive` 构造两类样本（上一样本无 CPU ticks / tick 零差分），数据源全部成功。修复前失败（`headline=("HW ✓", "未见持续异常")`，见 `docs/evidence/step3-2026-10-19/regression-before-fix.log`），修复后通过（`regression-after-fix.log`）。现在标题 `HW ?`、摘要「部分数据不可用：CPU 占用」；持续告警仍优先；下一个可测样本直接回到正常。规则：任何建议规则的观测为「未知」即不算正常（速率预热期仍报预热），告警引擎与冷却逻辑未改。
- **只读操作入口**：`advice_offers_matching_read_only_tools`（交换/内存/CPU → 打开活动监视器，磁盘 → 打开储存空间设置，健康摘要不附入口）；`failed_tool_open_stays_visible_until_a_success`（失败原因显示在菜单顶部直到下次成功，不改变标题、告警和样本）；tag 编码往返。
- 全部：30 单元 + 4 集成通过；`fmt --check`、`clippy -D warnings`、release 构建、`git diff --check` 通过。

### 2. 临时 harness（不在产品代码中；源码与输出存于 `docs/evidence/step3-2026-10-19/runloop-harness/`）

条件：独立二进制，主线程，`NSApplication` 已创建但未 `run()`；手动以 `NSEventTrackingRunLoopMode`（菜单跟踪使用的模式）运行主 run loop 2.1 s，每次 `runMode:beforeDate:` 外包 `autoreleasepool`；两个 0.2 s 重复定时器。

| 定时器注册方式 | 跟踪模式下触发次数 |
| --- | --- |
| `scheduledTimerWithTimeInterval…`（旧实现，仅默认模式） | 0 |
| `timerWithTimeInterval…` + `addTimer:forMode:NSRunLoopCommonModes`（新实现） | 10 |

同一 harness：`URLForApplicationWithBundleIdentifier("com.apple.ActivityMonitor")` 返回 `/System/Applications/Utilities/Activity Monitor.app`，伪造 bundle id 返回 nil（菜单走「未找到」错误分支）；`openURL` 对活动监视器与 `x-apple.systempreferences:com.apple.settings.Storage` 均返回 true，随后 `pgrep` 可见两个应用进程。**未能截图确认系统设置停在「储存空间」页**；也不是经菜单点击触发。

### 3. 真实 UI 检查：**被阻塞，未通过**

- `osascript`（System Events 读取菜单栏项）：`osascript is not allowed assistive access. (-1719)`。
- `screencapture -x`：`could not create image from display`（无屏幕录制权限）。
- 本会话没有可用的桌面控制工具。故总览 / 建议 / 诊断 / 排行 / 间隔勾选 / 暂停无采样 / 继续首样本预热 / 菜单中打开工具 / 菜单展开期间标题更新 / 菜单退出码 0，均**未做真实点击验收**。
- 本轮的 release 实例（PID 96395）在 30 分钟采样结束后被发现已退出，输出为空，退出原因与退出码未知；**不计作 Quit 验证**。

### 4. 资源（`scripts/proc-usage.py`，`proc_pid_rusage` v0）

可复跑：`hostwatch menubar --interval 5` 后执行 `scripts/proc-usage.py <PID> 1800 30`。单位：RSS 为 MiB（2^20 字节），物理内存足迹为 MB（10^6 字节），CPU 为 user+system 秒（Mach timebase 125/3 换算）。条件：正常 `NSApplication.run()` 事件循环（AppKit 每个事件排空自动释放池），采样回调自带 `autoreleasepool`；release 二进制 SHA-256 与系统信息见 `menubar-idle-30min.env`；原始数据 `menubar-idle-30min.tsv`。

| 阶段（2026-10-19，macOS 27.2，arm64，48 GiB） | RSS MiB | 足迹 MB | CPU |
| --- | --- | --- | --- |
| 0–150 s，菜单未打开 | 65.5–67.4 | 12.55–12.67 | 150 s 内 0.024 s |
| 约 180–210 s 出现阶跃（Claude 未操作菜单；GUI 未受控，形态与外部打开菜单一致） | → 96.0 | → 25.8 | 该 30 s 内 0.74 s |
| 210–1800 s | 96.0–96.6 | 25.8–26.5，无持续增长 | 约 1.05 s / 1590 s（≈ 0.07% 单核） |
| 全程 1800 s，61 个样本 | 65.5–96.6 | 12.55–26.46 | 2.14 s（平均 0.119% 单核） |

只能说明：本机、本版本、该场景下，菜单未打开时约 67 MiB RSS / 12.7 MB 足迹；出现一次未受控的跳升后在其余约 26 分钟内未见持续增长。**不能**说明长期无泄漏、8 小时行为、睡眠唤醒或菜单展开期间持续采样的 CPU 成本（菜单未能受控打开）。

### 5. 上一轮记录（Claude 自述，本仓库无可复跑钩子，审计未独立复验）

上一轮用临时自测钩子经 `perform:` 触发刷新排行、改间隔、暂停、继续、退出（报告退出码 0），并报告 12 000 次「重建菜单 + 采样」后足迹 14 MB、200 次开合后约 94 MiB RSS / 23 MB 足迹，以及「同机空 NSStatusItem 基线约 67 MiB RSS / 12 MB 足迹」。这些数字保留为参考，**不作为本轮验收证据**；钩子在 `app.run()` 之外打开菜单且不包自动释放池时足迹每次约增 2 MB，包池后不增长——这是钩子条件，不是正常事件循环下的结论。

### 预算与采样策略结论

- **40 MiB RSS 仍是已接受的暂定目标，本机未满足**（菜单未打开时已约 67 MiB）。同机空状态栏项基线与之相近只说明本机 RSS 大部分来自系统框架页，不能推出所有系统、硬件或所有 AppKit 应用都有固定 RSS 下限，也不能证明 Hostwatch 自身成本为零。
- **提议（待用户确认，未批准、未生效）**：以物理内存足迹（10^6 字节 MB）为主预算、RSS 保留为对照，足迹 ≤ 40 MB。在用户确认前，验收仍按 RSS 目标判为未通过。
- **菜单展开期间：继续采样**（定时器在 common modes）。标题、告警与历史持续更新；已展开菜单的内容是打开时的快照，重新打开才刷新；「指标限制」中向用户说明。机制由 harness 证实，真实菜单中的行为与 CPU 未实测。
- 状态栏标题仅在标题/摘要变化时更新（源码确认）。

## 弹出面板（NSPopover，2026-10-19）

`hostwatch menubar` 与 Hostwatch.app 改为原生弹出面板，取代上一节的文字菜单。证据目录：`docs/evidence/popover-2026-10-19/`。以下三类证据彼此不能替代。

### 1. 自动化（固定样本，`src/monitor.rs`、`src/panel.rs`、`src/alerts.rs`）

`fmt --check`、`clippy --all-targets -D warnings`、`test --locked`（47 单元 + 4 集成）、`build --release --locked`、`git diff --check` 全部通过。新增回归覆盖：

- 数值与图表一致：首页处理器数值 = 图表末点 = 无障碍摘要「最近」值；详情大数字同源。
- 时间戳历史：改间隔后旧样本保留各自时间戳、不算缺口；无证据的长间隔标「无数据」，记录的采集失败 / 暂停 / 睡眠（墙钟远超单调时钟）分别标注；缺失值不画、不补 0、不跨缺口连线；交换纵轴容纳 80 MiB/s。
- 缺失 ≠ 0：预热时处理器「正在建立基线」、交换图「需要至少 2 个样本」；交换源缺失显示「未知」。
- 告警：`Engine::status` 只读暴露连续计数、首个异常样本时间和最后异常证据，原有事件语义测试不变；恢复中的旧证据带触发时刻并标注「当前已回到正常范围」；内存压力 + 交换合并为一项，严重度取较高者，问题数（项）与规则数分别计数，只有组内全部规则恢复才显示已恢复；打开工具不改变恢复进度。
- 采集失败保留告警、不显示旧值；数据过时变淡并标注；部分数据缺失点名未知项。
- 暂停期间改间隔不重启采样；自定义间隔（启动参数）在设置中显示为选中；首页 / 设置 / 底栏间隔一致。
- 进程排行：未读取 → 读取中（按钮禁用、不重叠）→ 结果 / 空 / 失败；只有确实读不到的进程数（RSS 为 0）才提示受限，结果少于 5 个不推断权限问题；进程名去除控制字符。

### 2. 原生旅程（临时 harness，在正常 `NSApplication.run()` 事件循环中执行，release 代码路径）

条件：屏幕录制与辅助功能权限均未授予（`screencapture`：could not create image from display；System Events：-1719 / -25211），未更改权限，因此无法用系统级鼠标点击或截取真实屏幕。改用不进入产品代码的 harness 模块（源码 `harness-module.rs.txt`，与产品文件的差异 `harness-vs-product-menubar.diff`）：真实显示 NSPopover；每次「点击」先在弹出窗口做 `hitTest:` 确认目标按钮是最上层视图，再 `performClick:` 走 AppKit target/action；Esc 用 `NSEvent` keyDown（keyCode 53）经 `-[NSWindow sendEvent:]` 送入响应链；截图为对应视图的 `cacheDisplayInRect:` 位图（原生绘制，不是屏幕截图，不含弹出面板材质与箭头）。日志 `native-journey.log`，截图 `screens/`（进程排行结果截图与日志中的本机进程名未提交，只保留数量）。

| 旅程 | 结果 |
| --- | --- |
| 启动 | 单进程、无 Dock 图标（Accessory）；首个样本预热，结论「正在准备」 |
| 资源行 → 内存 / 处理器 / 磁盘详情 → 返回 | 三行均命中最上层按钮；Esc 与「‹ 概览」都回到首页 |
| 更多 › 进程排行 → 读取 | 读取中 → 约 3 秒内返回前 5 名（本机 1226 个进程中 397 个读不到 RSS，界面如实提示）；工作线程已 join |
| 设置：10 秒 → 暂停 → 改 5 秒 | 定时器 10 s → 无；暂停中改间隔后仍无定时器；暂停 12 秒内样本数 2 → 2 |
| 继续 | 立即取样，状态预热（基线重建）；5.6 秒后速率可用，间隔 5 s |
| 面板打开时采样 | 11 秒内样本 4 → 6 |
| 内存详情 › 打开活动监视器 | 系统接受请求，界面显示「已请求打开」及手动路径（不宣称已定位到「内存」页）；活动监视器激活后瞬态面板按系统行为关闭 |
| 面板关闭时采样 | 11 秒内样本 6 → 8 |
| 首页 Esc 关闭；重新打开 | 上一轮运行中 Esc 在首页关闭面板；重新打开回到首页并显示最新样本 |
| 更多 › 退出 | 退出码 0，无残留进程 |
| 浅色 / 深色 | `01-home-light.png`、`02-home-dark.png` 等，均为系统语义色 |

警告、严重、多项问题、问题列表、处理方法（含工具打开失败 + 手动路径 + 重试）、恢复观察、采集失败、部分缺失、数据过时的截图以 `fixture-*.png` 命名：**固定样本数据**送入真实原生渲染，不是本机实时读数。前几轮 harness 运行中出现过非脚本发起的导航和面板关闭（当时有人在使用这台 Mac，日志中当前事件为鼠标移动），已用最终一轮无干扰运行作为记录。

### 3. 资源（`scripts/proc-usage.py`，release 构建，5 秒间隔；原始数据 `perf/`）

| 场景 | RSS MiB | 足迹 MB | CPU |
| --- | --- | --- | --- |
| 面板关闭，30 分钟中的前约 24 分钟（随后该实例被外部打开过面板，见下） | 69.9–73.1 | 13.78–13.93 | 约 1.9 s / 1440 s（≈ 0.13% 单核） |
| 同一实例被打开后的剩余约 5 分钟 | 120.1 | 49.5（打开瞬间单个采样点 311.9） | — |
| 面板持续打开 60 秒（`popover-held-open.tsv`） | 102.1 | 33.3（打开瞬间单点 324.1） | 每 5 秒重绘一次，60 秒约 0.01 s |
| 200 次开合（每次 0.8 秒，含导航；`opens-200.tsv`） | 116–118.5 | 开合期间 324–377；结束后 65.0，后 165 秒持平 | 约 0.19 s / 次开合 |
| 一次按需进程扫描（`process-scan.tsv`） | 72.8 → 74.5 | +1.8 MB，随后回落 | 约 0.05 s |

`footprint -p` 显示面板打开时还有约 197 MB「可回收」的图形内存（owned physical footprint, graphics），打开瞬间与快速开合时的 `phys_footprint` 尖峰主要来自这部分；`footprint` 工具同时报告的常驻足迹约 36 MB。

结论：**RSS ≤ 40 MiB 目标未满足**（关闭时约 72 MiB）。足迹 ≤ 40 MB 仍是**待确认的提议，未批准**：按该提议，关闭（13.8 MB）和持续打开（33 MB）在线内，反复开合后（50–65 MB）超出。8 小时运行与真实睡眠唤醒**未测**。

## 数据对照、温度与一键优化（2026-10-20）

证据目录：`docs/evidence/refine-2026-10-20/`。环境同上（macOS 27.2，Apple M3 Max，48 GiB）。

### 与系统数值的对照（同一时刻，命令行实测）

| 项 | 改动前 Hostwatch | 系统来源 | 结论与处理 |
| --- | --- | --- | --- |
| 已用内存 | 35.2 GiB（应用 17.7 + 联动 6.2 + 压缩 11.3） | 活动监视器“已使用的内存”= 应用 + 联动 + 被压缩；`top` 的 PhysMem 47G 另含 11.5 GiB 缓存文件 | 口径一致，不是缺陷。活动监视器按 1024 进制但标作 GB；内存详情页加说明 |
| 磁盘可用 | 263.9 **GiB**（statfs） | “储存空间”设置 / 访达：306.7 **GB**（`NSURLVolumeAvailableCapacityForImportantUsageKey`，含可清除空间） | **真实差异**（单位 + 可清除空间）。改为 10^9 字节 GB，并加上系统可自动释放的空间：现显示 304–306 GB，与设置一致；详情页拆分「可立即写入」与「系统可自动释放」 |
| 进程内存 | RSS（如 Finder 偏小） | 活动监视器“内存”列 = 物理内存占用；`footprint -p` Finder 129 MB | **真实差异**。改用 libproc `ri_phys_footprint`：Finder 129 MB = `top` MEM 129M。CLI 保持 RSS 排序，JSON 增加 `footprint_bytes` |
| 处理器 | 两次采样间平均（如 37%） | 活动监视器“系统 + 用户”按自身短间隔刷新 | 定义相同、窗口不同，读数会起伏；详情页说明采样窗口 |

可清除空间查询每次耗时 0.2–0.6 s（release，4 次实测），因此放到后台线程、每 10 分钟一次；每个样本用 statfs + 最近一次的可清除量。

### 温度

- 散热等级：`NSProcessInfo.thermalState`（公开接口）。规则 `thermal_state`：偏高 = 警告（连续 2 样本）、严重 = 严重（立即）；「偏热」只显示不提示；温度数字不触发提示。
- 芯片 / 电池温度：IOHID 温度传感器（无 root；非公开接口，运行时 `dlsym`）。本机读到 23 个 "PMU tdie" 芯片传感器与电池传感器：均值 46.7–49.2°C、最高 48.3–49.1°C、电池约 31°C。传感器句柄只打开一次。非 Apple 芯片或接口缺失时只显示等级（未在 Intel 机器验证）。

### 一键优化

- 单元测试（`src/optimize.rs`、`src/panel/tests.rs`）：辅助进程按父进程链归属到应用；访达、程序坞等与 Hostwatch 自身永不出现；前台应用永不默认勾选；最多默认勾选 3 个；CPU 按 1 秒窗口计算（新出现的进程无基线不计）；分析不重叠；点击退出不改变告警与恢复；慢速退出在最后一次复查前保持“正在确认”；磁盘告警不提供自动操作。
- 原生（临时 harness，正常事件循环，`native-journey.log`）：对本机真实已打开应用分别完成内存与处理器分析（约 2 秒，后台任务已 join；列出 5 / 4 个应用，默认勾选 3 个；截图含本机应用名，未提交）。退出路径只用 harness 自己打开的「计算器」验证：`terminate` 请求送达 → 状态「已请求退出，正在确认」→ 复查为「已退出」，`pgrep` 确认进程已不在；用户已打开的文本编辑未受影响。
- 保存提示、拒绝退出与实际收益（原生，`optimize-run*.log`、`test-app.swift.txt`）：用自建测试应用，不涉及本机其他应用。HWTest-hog 占用 2 GiB 并占满 2 个线程；HWTest-prompt 收到退出请求时弹出“有未保存的更改”；HWTest-refuse 拒绝退出。真实分析中 hog 在处理器分析排第 1（200%，默认勾选），在内存分析排第 4（2.0 GiB；前 3 个本机应用已占满 3 个默认勾选名额）；测试前从列表中移除了 4 个本机应用，只对 3 个测试应用发送退出请求。
  - 结果：hog「已退出」；refuse「仍在运行（可能在等你保存或确认）」，未被强制结束；prompt 在无人应答时同样显示「仍在运行」，其对话框一直保持（测试应用日志没有返回记录），Hostwatch 不代替用户作答。第一轮中对话框被人工点了「保存」，应用随之正常退出，界面如实显示「已退出」。
  - 收益（Hostwatch 自身样本，5 秒间隔，退出前后各 2 个样本）：第 1 轮已用内存 33.95 → 31.52 GiB（−2.4 GiB）、处理器总占用 36–38% → 19–21%；第 2 轮 33.38 → 31.42 GiB（−2.0 GiB）、26–28% → 19%。收益来自退出的应用本身；Hostwatch 不承诺额外提速。
  - 修正：在一键优化页再次发起分析时会叠加第二层页面（返回按钮显示“一键优化”），已改为替换当前页。
- 真实负载（经用户同意，只退出用户指定的 Telegram，`optimize-run3-real-telegram.log`）：Telegram 出现在真实内存分析的 5 个应用中（238 MiB，1 个进程，未达 1 GiB 默认勾选线）；退出请求送达后约 5 秒内复查为「已退出」，`pgrep` 确认；之后已重新打开。系统已用内存 33.27–33.32 → 33.58–33.70 GiB、处理器 20–27% → 23–30%：其他应用的正常波动大于 238 MiB，**测不出系统级收益**。结论：小而空闲的应用退出几乎无收益，这正是默认只勾选 ≥ 1 GiB（内存）或 ≥ 25%（处理器）的原因；明显收益来自退出占用大的应用（见上方测试应用的 −2.0 至 −2.4 GiB）。
- 未验证：受管设备（MDM）对退出请求的限制；Intel Mac 上的芯片温度（本机为 Apple M3 Max，非 Apple 芯片会只显示散热等级，未实测）。

### 资源（release，`release-idle-interval5-5min.tsv`）

| 场景 | RSS MiB | 足迹 MB | CPU |
| --- | --- | --- | --- |
| 面板关闭，5 秒间隔，5 分钟 | 62.7–74.1 | 14.16–14.34（此前 13.8） | 0.40 s / 300 s（≈ 0.13% 单核，与此前相同） |
| `snapshot --processes`（一次进程扫描） | — | 峰值 4.2 | user 0.02 s（此前 sysinfo 约 0.05 s） |

移除 sysinfo 依赖；release 二进制 755 KB。RSS ≤ 40 MiB 目标仍未满足，足迹预算仍待确认。

## 系统通知与登录时打开（2026-11-02）

### 1. 自动化（固定样本，`src/panel/tests.rs`）

- `notices_follow_engine_transitions_only`：只在告警引擎新发出或升级时产生通知；严重交换与严重磁盘首个样本即通知，压力与处理器需第 2 个样本；持续异常不重复；采集失败与恢复不通知；关闭后不通知。
- `disk_space_notifies_only_when_critical`：磁盘「提醒」级不通知，升级为「严重」时通知且不提「一键优化」。
- `english_notices_contain_no_chinese`、`settings_show_notification_and_login_state`：通知与设置页在不可用 / 未询问 / 拒绝 / 允许、登录项关 / 开 / 待批准 / 失败各状态下的文案、按钮与英文覆盖。
- `notices_name_the_heaviest_open_apps`：内存 / 处理器通知写出最重的 2 个应用（按一键优化同一 `optimize::plan` 排序），无突出应用时不加行，磁盘空间不点名，中英文各一。
- `trail` 三个单元测试与 `issue_page_shows_what_rose_before_it_started`：30 秒节流与 10 分钟容量；内存按开始前 5 分钟窗口比较增长（≥ 256 MiB，含期间新打开的应用），处理器按窗口平均（≥ 25%，短暂尖峰不点名）；记录不足、无明显上升时的说明；通知附同一行；中英文覆盖。
- `space` 四个单元测试（临时目录）与 `space_page_from_scan_to_drill_down`：分配大小、硬链接只算一次、不跟随替身；受保护文件夹列出但不进入、点选后才统计；停止 / 超时后各文件夹都有部分大小并标为至少值；只在个人文件夹内、不重叠；页面逐层点进、上一层、在访达中显示、中英文覆盖。
- 真实个人文件夹（`cargo test real_home -- --ignored`，debug 构建）：20 秒内查看约 83 万项、所有顶层项目都有大小，14 个大文件夹标为至少值，3 个受保护文件夹未进入，8 个文件夹读不到；改为轮流统计前，按字母顺序只统计到点开头的文件夹，Library 等 107 项未统计。
- 单个进程持续占满：`background_sums_unowned_processes_by_name`、`a_single_process_keeping_a_core_busy_is_a_runaway`（含 60 秒间隔仍可判断、3 分钟记录不足）与 `a_runaway_process_raises_a_processor_issue_the_whole_mac_misses`（整机 20% 时后台进程 150% 在第 9 个记录点提示、通知文案、恢复不通知、中英文）。本机手动检查（`cargo test real_background -- --ignored`）：1,089 个进程中可读 738 个；5 秒内 `python3.13` 后台进程约 116%、7.5 GB，若持续 5 分钟会被提示。
- 加入后台进程记录后的开销（release，`menubar --interval 5`，5 分钟）：足迹 14.6–15.0 MB（不变），平均 0.26% 单核；此前一次为 0.07%。本次测量时本机另有约 116% 的 `python3.13` 后台任务，未做同条件对照，不能区分新增工作与负载波动，留待安静时复测。
- 什么在阻止睡眠：`reads_without_error_and_skips_momentary_types`（在本机真实读取，排除 powerd 自身）与 `keeping_awake_page_and_overview_hint`（空 / 有 / 读取失败、框架名“Electron”不显示、超过 1 小时才进概览、中英文）。本机读到 ChatGPT（约 1 小时 37 分）与 Claude（约 44 分）以 NoIdleSleepAssertion 阻止睡眠，另有 sharingd（Handoff）与 coreaudiod（正在播放），与 `pmset -g assertions` 一致。
- `fmt --check`、`clippy -D warnings`、86 个测试全部通过（另有 2 个手动测试）。

### 2. 真实 app（`dist/Hostwatch.app`，ad-hoc 签名，macOS 27.2，M3 Max）

- 已验证：启动后创建通知中心并以 `alert` 选项请求权限；系统日志（`usernoted`）显示权限请求已登记并呈现给用户。同一时刻 `SMAppService` 状态读数为 3（NotFound，界面显示为「关」）。
- 未验证：用户点按「允许 / 不允许」后的状态显示、通知实际送达（含应用点名约 1 秒的延迟）与点按跳转、登录项登记 / 取消 / 待批准（本环境无法点击面板，也无屏幕录制权限）。
- 「开始之前」开销（release，`menubar --interval 5`，面板关闭，5 分钟）：物理内存足迹 14.8–15.1 MB、平均 0.07% 单核；此前同条件无记录时为 14.5–14.7 MB、0.13%，即约多 0.3–0.4 MB，处理器差异在波动范围内。单次读取进程表实测约 3 ms 处理器时间（约 1,100 个进程）。真实问题页上的点名结果未在实机上看到。
- 未验证：真实高负载触发通知。从本会话启动的负载进程被限制在约 37.5% 总 CPU，launchd 临时任务同样拿不到 CPU；当时 WindowServer 与 `avconferenced` 正忙，为避免干扰未继续加压。

## 轻量复测（2026-11-30）

`scripts/proc-usage.py <pid> 300 10`（新增每分钟唤醒次数）与 `sample <pid> 60 1`，默认 30 秒间隔、面板关闭，本机 macOS 27.3、M3 Max：

- 优化前（安装版 0f50592）：足迹 14.5–15.1 MB、RSS 51 MiB、0.20% 单核、5.4 次唤醒 / 分钟；定时器主线程约 84 ms / 分钟，其中 37 ms 是 `NSRunningApplication.activationPolicy` 逐个向 LaunchServices 往返，29 ms 温度传感器，12 ms 进程表。
- 第一次修改（按进程缓存应用类型）无效：`processIdentifier` / `bundleIdentifier` 同样触发往返（约 65 ms / 分钟），处理器下降只因等待跨进程回复不计入处理器时间。
- 改为随工作区通知更新应用列表后：足迹 14.8–15.4 MB、0.09% 单核、7.0 次唤醒 / 分钟；定时器主线程约 50 ms / 分钟（温度 30 ms、进程表 14 ms），LaunchServices 往返只剩 1 次。
- `native_sources_report_consistent_values` 偶发失败：两次采样相隔 200 ms 时处理器计数可能未变，采集按设计给出「未知」；测试间隔改为 1 秒，连续 3 次全部通过。

## 自动更新（2026-11-30）

- 单元测试：`update`（清单只接受本仓库发布地址与合理大小、只认更高的正式版本号、base64、每天一次 / 失败一小时后重试 / 已准备好时不再检查）、`signature`（openssl 生成的 P-256 签名被 Security 框架接受，改动一个字节即拒绝）、`installer`（用 openssl 与 ditto 现做的签名发布：0.3.0 → 0.4.0 解压、核对、助手等进程退出后替换，旧版本、zip 与临时文件夹全部删除；篡改的包、标识不对的包、没有公钥都拒绝且不留文件）、`updates_section_follows_the_updater`（设置与概览各状态、中英文）。
- `scripts/sign-update.sh` 用本机发布密钥对 0.3.0 打包结果签名，生成的清单 `openssl dgst -verify` 通过，追加一个字节后失败；用不匹配的密钥签名时脚本拒绝并退出 1。
- 真实应用（dist 版）：启动约 70 秒后进行第一次检查并记下时间；目前最新发布没有清单（404），按失败处理、一小时后重试，没有留下 `.hostwatch-update`。
- 未验证：从 GitHub 真实下载并替换（需要先用带清单的新版本发布一次）、无写入权限时的提示、点「重启并更新」与退出时安装的实际界面。

## 0.4.0 → 0.4.1 真实更新（2026-12-02）

- 已安装的 0.4.0 在启动约 1 分钟后从 GitHub 取到 0.4.1 的清单，下载、验证签名与版本后解压到 `/Applications/.hostwatch-update/new/`，下载包已删除。
- 点「重启并更新」没有反应：系统日志显示面板内的按钮一次都没有发出动作（三次动作都是点菜单栏图标）。推测是面板打开时应用没有被激活（`activateIgnoringOtherApps` 在 macOS 14 起已弃用，这里看来被忽略），非活跃窗口里的第一次点按只激活窗口。另外 0.4.0 中安装失败的错误被 `finish` 忽略，界面上看不到。
- 0.4.1 由维护者按助手脚本相同步骤手动换上（旧版与更新文件夹已删除）。0.4.2 改用 `activate()`、所有面板按钮接受第一次点按，安装失败显示在「设置 › 更新」。
- 0.4.1 的 GitHub 发布工作流两次因 macOS 托管运行器容量不足未被接单（15 分钟后失败）；0.4.1 在维护者本机从 `v0.4.1` 标签构建、测试、签名后发布。

## 释放空间与内存（2026-12-03）

- 单元测试：`cleanup` 五个（临时目录中的规则识别、默认勾选与「正在使用」、只允许已知文件夹内的路径、跳过不安全路径与失败并继续、各阶段）与 `free_up_page_scans_ticks_and_reports_the_move`（内存说明、扫描进度、勾选行、移动按钮的数量与大小、结果卡片与失败原因、中英文）；`moves_an_item_to_the_trash` 会真的往废纸篓放文件，标为手动测试。
- 本机只读试跑（`cargo test real_cleanup -- --ignored`，不移动任何东西）：第一版把 20 秒全部用在 `~/Library/Caches` 上，只找到 0.6 GB；改为各类别平均分配剩余时间后，18 秒内找到 8 项共 4.4 GB（默认勾选 2.3 GB）：日志 1.51 GB、两份 iOS 设备支持文件约 1.8 GB（默认不勾选）、Cargo 0.27 GB、npm ≥ 0.18 GB（时间到，未统计完）等。
- 未验证：在真实面板中勾选并移到废纸篓、正在运行的应用的缓存在界面上不能勾选。

## 悬停与菜单栏读数（2026-12-03）

- 单元测试：`hovering_a_chart_names_the_nearest_point_and_nothing_inside_a_gap`（最近样本、缺口与空图不显示）、`rounds_holds_and_leaves_out_what_cannot_be_read`（5% 取整、1.5 档滞后、读不到的不显示、暂停时只显示图标）。
- 资源（release，默认 30 秒间隔，面板关闭，各 5 分钟）：读数关闭 14.2–14.6 MB、0.07% 单核、6.6 次唤醒 / 分钟；读数打开、只取整时 14.4 次 / 分钟（超出 10 次预算，每次换字约 8 次唤醒）；加滞后后 15.1–15.5 MB、0.05% 单核、8.0 次 / 分钟。悬停提示与图表追踪在面板关闭时没有开销。
- 未验证：真实面板里的悬停效果与菜单栏读数的外观。

## 未验证

- 30 分钟 / 8 小时长时间运行与实际睡眠唤醒（睡眠判定只在固定样本中验证）。
- 真实内存压力、交换风暴、CPU 饱和、磁盘将满时的告警触发（只在固定样本中验证）。
- Intel Mac、旧版 macOS（`host_statistics64` 字段数检查有降级，但未在旧系统运行）。
- 权限受限环境（沙盒、MDM）下各源失败的展示。
- 弹出面板的系统级鼠标点击与真实屏幕截图（无屏幕录制 / 辅助功能权限；harness 验证见上一节）；VoiceOver 实机朗读、全键盘访问下的 Tab 顺序、「降低透明度」、刘海屏菜单栏拥挤时的显示。
- 系统设置是否停在「储存空间」页；状态栏图标在各状态下的实际外观（SF Symbols 模板图）。
- 非 ad-hoc 签名、公证、下载后 Gatekeeper 流程的实测。
- 菜单栏受控的 30 分钟空闲（本轮 30 分钟中途有未受控 GUI 事件）/ 8 小时运行、睡眠唤醒（计时器在睡眠后的行为）、受控的多次进程排行；系统设置是否落在「储存空间」页。
- 磁盘 I/O、Windows、公证分发均未实现；通知送达、点按跳转与登录项只在固定样本中验证（见上一节）。
