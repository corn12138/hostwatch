# 竞品对照（2026-11-03，2026-12-22 更新）

目的：弄清同类工具各自擅长什么，Hostwatch 在哪里能赢、哪里不必跟。数据来自各自官网 / 介绍文章与本机实测；第三方评测站点质量参差，价格以官网为准。

## 一览

| 工具 | 定位 | 价格 / 许可 | 取数方式 | 自身开销 |
| --- | --- | --- | --- | --- |
| Mole（tw93） | 清理 + 软件管理 + 状态面板 | Mac 版 $19 买断，CLI 开源（GPL-3.0） | 原生 SwiftUI + IOKit | 本机实测：首次打开窗口 3 分钟平均 32% 单核、足迹 183–478 MB；隐藏 5 分钟平均 13% 单核、足迹最高 634 MB（含首次扫描） |
| System Sentinel | 菜单栏「医生」：白话说明 + 指出进程 + 一键处理（可撤销） | 免费，MIT | Swift，调用 `ps`、`netstat`、`pmset` 等命令 | 作者在 M4 Air 实测约 3% 单核 |
| iStat Menus 7 | 可深度定制的菜单栏读数 | App Store $11.99（另有天气订阅），Setapp 可用 | 原生 | 未测 |
| Stats（exelban） | 免费开源的菜单栏读数 | 免费，MIT | 原生 | 未测 |
| 活动监视器 | 系统自带，按需排查 | 免费 | 原生 | — |
| **Hostwatch** | 诊断：一句结论 + 证据 + 谁造成的 | 免费，MIT | Rust + 原生 libproc / host_statistics | 本机实测（30 秒间隔、面板关闭）：足迹约 15 MB、约 0.07% 单核；打开过面板后会更高，见 validation.md |

## 各家要点

- **Mole**：功能最全（清理、卸载、更新、优化、磁盘树图、状态）。状态页有健康分（内存压力、处理器、磁盘、磁盘 I/O、温度、电池扣分）与「为什么在运行」（进程由谁启动、是否阻止睡眠、读写量）。通知只覆盖磁盘空间、摄像头 / 麦克风与蓝牙电量，不对内存、处理器或过热发通知。
- **System Sentinel**（2026-10-19 发布）：与 Hostwatch 理念最接近。每 5 秒采样，白话说明（如「WindowServer 是平时的 10.9 倍」「有 7 个东西在阻止睡眠」），进程页有 15 分钟 / 1 小时 / 6 小时平均；提供结束进程、降低优先级、自动结束规则、WindowServer 相关系统设置修改等操作，均有确认与撤销；有天 / 周趋势与事件日志导出。仅 Apple 芯片发行版、未公证。
- **iStat Menus**：规则（Rules）可配置通知，如「CPU 超过 60% 持续 10 秒」「公网 IP 变化」；强在菜单栏读数的定制，不解释原因。
- **Stats**：模块齐全（CPU、GPU、内存、磁盘含读写、网络、电池、传感器、蓝牙），只显示读数。

## Hostwatch 的优势（继续加强）

1. **开销小一个数量级**：原生内核计数，不调用外部命令；足迹约 15 MB。值得持续用 `scripts/proc-usage.py` 复测并写进 README。
2. **判断可信**：连续样本规则、冷却、未知不当作正常、恢复由样本判定；通知只在引擎新发出或升级时发。
3. **说清楚是谁**：通知与处理方法页写出最重的应用、问题开始前上升最多的应用或后台进程，以及持续占满一个核心的单个进程（这次新增，整机未满时也能发现）。
4. **安全**：不强制结束、不永久删除、不改系统设置；清理只把会自动重新生成的内容在确认后移到废纸篓。

## 差距（按价值排序）

1. ~~阻止睡眠的进程~~（2026-11-03 已做：「更多 › 什么在阻止睡眠」，只读）。
2. ~~磁盘 I/O~~（2026-12-22 已做：持续大量读写时指出是谁，见下节）。
3. **更长的历史与趋势**（System Sentinel 天 / 周）：与「不持久保存」的承诺冲突，需先定是否可选开启。
4. ~~菜单栏数字读数~~（0.5.1 已做：可选、默认关）。

不跟的：卸载 / 应用更新（Mole 已做好）、自动结束进程（与安全定位冲突）、风扇控制、天气。

## 2026-12-22 更新

由四路调研加一轮逐条反驳核实得出；下面只写在原始来源中读到的内容，各家的开销数字均为其作者或用户自测，不是同机对比。

**变化**

- **「一句话说明为什么慢」已不独特**：Fluorescein、Sluggish、WhySoSlow、ySlow、Whirr、System Sentinel、BlitzClean 都在做。较少见的是「开始之前谁在上升」、不留历史与不强制结束的组合（没有逐一确认别家是否有同类功能）。
- **Mole**：1.19.1 起有按应用的网络用量（调用 `nettop`，历史写入磁盘），1.26.0 预览版加入 SSD 健康与累计写入。维护者 2026-10-01 明确[不做磁盘 I/O 监视与进程排行](https://github.com/tw93/Mole/issues/1658)。
- **System Sentinel**：两个多月发布 125 个版本，已公证、有 90 天历史，按应用列出磁盘读写并标出等待磁盘的进程；作者自测约 3% 单核、启动约 156 MB。仓库 6 星、没有任何 issue，看不出真实用户反馈。
- **Stats**：磁盘弹窗按读写排列进程，但磁盘通知只有[容量百分比，不写进程名](https://github.com/exelban/stats/blob/master/Modules/Disk/notifications.swift)。3.1.5 起有 24 小时历史。
- **轻量上的真正对手是 [AirStats](https://github.com/byrencheema/airstats)**：MIT、已公证、有官方 Homebrew cask、545 星，自称 0.046% 处理器、刚启动 11 MB（打开过窗口后约 70 MB）。没有同机实测前不能说 Hostwatch 最轻。

**为什么先做磁盘读写**：Codex 的日志写盘问题（[#28224](https://github.com/openai/codex/issues/28224)，157 条评论）用户要靠 `.diag`、`fs_usage` 才能查到是谁；数据本来就在每 30 秒的读取里。Whirr（单进程持续 50 MB/s）与 Ebb（按应用累计写入）已有近似功能，所以这是补上诊断缺口，不是独家。不拿 SSD 寿命吓人：讨论中多数回复认为不必担心。

**之后的顺序**

1. **一群残留进程合起来很重**：有人遇到 24 个残留进程共占 234% 处理器、每个只有约 10%，现在的「单个进程占满」规则发现不了（[claude-code #89205](https://github.com/anthropics/claude-code/issues/89205)）。只需把已有记录按数量汇总。
2. **读到系统进程与短命子进程**：内核的 resource coalition 能给出 `mds_stores` 等系统进程和已退出子进程的读写与处理器总量，本机 27.3 上无需管理员权限；但没有公开头文件，需要运行时检查、旧系统验证与开销实测。
3. **低电量模式**：直接说明它会让电脑变慢；一次便宜的系统状态读取。
4. **反复打开面板后的内存**：面板关闭后现已整个释放，不再随开合增长，但打开过一次后仍约 27–34 MB，超过 20 MB 预算；对外宣传轻量时要写明这一点。
5. **公证、截图与自建 Homebrew tap**：影响有没有人能装上，需要维护者的 Apple 开发者账号；官方 cask 自荐要 225 星。

**继续不做**：按应用的网络用量（读到的做法都靠 `nettop`）、长期历史（与不持久保存冲突）、Intel 版（macOS 27 已不支持 Intel）。

## 互动与「动起来」的方式（2026-12-03）

- **Mole**：菜单栏实时显示 CPU / 内存 / 网速，或随负载变速的奔跑动画（来自 RunCat），右键快捷菜单。
- **Stats**：13 种菜单栏小组件（迷你折线、柱状、饼图、转速表等）；官方 FAQ 承认定时读取不便宜，建议只开需要的模块。
- **iStat Menus 7**：点按下拉看历史图；论坛用户要求恢复 v6 的悬停历史。
- **Hostwatch 的做法**：只做事件驱动的互动（悬停完整文字、图表十字线读数），面板关闭时零开销；菜单栏读数可选、默认关，取整加滞后；不做常驻动画。实测见 validation.md。

## 来源

- Mole：<https://mole.fit/releases>、<https://mole.tw93.fun/blog/why-is-my-mac-so-slow>；本机实测见本次会话（2026-11-02，1.18.0，公证的 Developer ID 版本）。
- System Sentinel：<https://andrewbaker.ninja/2026/10/19/system-sentinel-a-menu-bar-doctor-for-your-mac/>
- iStat Menus：<https://bjango.com/help/istatmenus7/rules/>、<https://apps.apple.com/app/id6499559693>
- Stats：<https://project-awesome.org/r/exelban-stats>
- Mole 文档：<https://mole.tw93.fun/docs>
- Stats：<https://mac-stats.com/>、<https://cdn.jsdelivr.net/gh/exelban/stats@master/README.md>
- iStat Menus 论坛：<https://forums.macrumors.com/threads/istat-menus-7-0-brings-comprehensive-redesign-and-new-features.2432615/>
- 综述：<https://cindori.com/reviews/best-istat-menus-alternatives-mac>
