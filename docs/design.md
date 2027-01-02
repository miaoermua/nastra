# 设计规范

> 当前版本：v0.7（`@nastra/ui` 设计系统 + 窗口模式经典/现代双标题栏；三大核心组件不变：固定宽度垂直任务栏、桌面画布、启动台）。

外壳与模块页面的交互规则。实现约束见 [Web 桌面](web.md)，模块前端形态见[模块与 Provider](modules.md)，本篇只定决策。

## 地址与路由

- 全局地址只有一种：`/app/<module>`，URL 是唯一事实来源，指向**当前聚焦窗口**。
- 设置是唯一带路径分段的模块：`/app/settings/<section>`，`section` 取 `overview`／`system`／`storage`／`shares`／`network`／`power`／`users`／`apps`／`appearance`，顺序固定（见「设置」）。
- 登录页独立于桌面：`/login`。
- 模块内部状态放**查询参数**，不做路径分段：日志筛选 `/app/logs?unit=ssh&severity=4`，文件路径 `/app/files?path=/photos`。参数微调用 `replace`，不撑爆历史。日志的视图预设（全部日志 / 内核 / 警告及以上 / 错误及以上 / 严重及以上）放在窗口侧栏的 `LogsNav`，由模块内 `viewState` 在导航与页面间共享；主面板头部只保留「单元过滤」输入框与连接状态。
- **刷新**：`nastra.windows` 里保存的窗口几何与开关全部恢复；URL 里的模块窗口获得焦点（不存在则按默认级联位置打开），最小化的窗口恢复显示，设置窗口回到 URL 里的那一节。
- **分享**：URL 自包含，发出去就是那个视图。
- **后退**：聚焦窗口切换进历史；参数微调不进。
- 关闭最后一个窗口时 URL 保持不变，桌面画布露出；再次刷新才会按 URL 重开。

## 整体布局

```text
┌─────────────────────────────────────────────────────────────┐
│                                                             │
│  ┌──────────┐                                               │
│  │ 任务栏   │                                               │
│  │ (左侧)   │           桌面画布                            │
│  │          │    (100dvh, 壁纸 fixed，图标网格)              │
│  │  🚀启动台 │   ┌─────────────────────────────────────┐   │
│  ├──────────┤   │  窗口（标题栏、毛玻璃、阴影、缩放）     │   │
│  │ 固定应用  │   │  拖拽/缩放/最小化/最大化/级联          │   │
│  ├──────────┤   │  不遮挡任务栏                          │   │
│  │ 运行中    │   └─────────────────────────────────────┘   │
│  ├──────────┤                                               │
│  │ 最小化    │                                               │
│  ├──────────┤                                               │
│  │ 🔔 👤     │  ← 底部固定                                   │
│  └──────────┘                                               │
└─────────────────────────────────────────────────────────────┘
```

只有三大核心 UI 组件，没有顶栏：

| 组件 | 位置 | 关键特性 |
|------|------|----------|
| **任务栏** | 左侧垂直、固定 72px、全高 | 图标轨单图标、横线指示器、悬停 Tooltip、固定+运行中混排、底部通知+用户；任何屏幕宽度都不变宽 |
| **桌面画布** | 右侧剩余空间 | 100dvh、壁纸 fixed、图标网格（随机色块）、窗口管理 |
| **启动台** | 居中浮层 | 点击任务栏顶部 🚀 或 ⌘K 唤起，macOS Launchpad 风格 |

- 壁纸是最底层（`position: fixed; inset: 0`），上面依次是任务栏、桌面画布（图标网格 + 浮动窗口）、抽屉与浮层。
- 任务栏 `fixed left-0 top-0 bottom-0` 占满左侧全高；工作区从任务栏右侧开始（`padding-left` 与任务栏等宽），窗口坐标系以工作区为原点，所以最大化窗口天然只占「任务栏右侧」。
- 浮层层级：任务栏 `z-20`，工作区 `z-10`（窗口叠放序在工作区内部），通知抽屉 / 启动台 / 属性对话框 `z-40`–`z-50`；资源监视器是普通应用窗口，不再占浮层。

## 设计系统（@nastra/ui）

所有颜色、圆角、阴影、布局常量和动效都来自 `web/packages/ui/src/tokens.css`，动效类在 `motion.css`，组件样式与 Tailwind 映射在 `styles.css`；外壳在 `index.css` 里一次引入，模块只消费 token 与组件，不散落写死数值。后续整套 UI 可把 `@nastra/ui` 单独抽出。

### Token 与圆角

- 圆角用**同心圆角**：内圆角 = 外圆角 − 间距。窗口外圆角 18px，窗框内缩 6px，主面板圆角因此是 12px；导航项 10px、卡片 10px、控件 8px、小标签 6px，胶囊/圆点走全圆。
- 颜色用语义 token：`--nastra-color-chrome`（窗框/标题栏/侧栏底）、`--nastra-color-surface`（主面板/卡片）、`--nastra-color-border`、`--nastra-color-text` / `-muted` / `-subtle`、`--nastra-color-accent`（主色 `#2563eb`，深色 `#3b82f6`）、`--nastra-color-action`（主按钮）。`.dark` 上整体换一套深色值，组件不用写两套类。
- 布局常量：`--nastra-taskbar-width: 72px`、`--nastra-titlebar-height: 40px`、`--nastra-window-inset: 6px`、`--nastra-window-nav-width: 168px`、`--nastra-panel-padding: 14px`。任务栏宽度是固定值，**不随视口宽度缩放**，宽屏不出现超大任务栏；工作区让出的 `padding-left` 也读同一个值。
- Tailwind v4 通过 `@theme inline` 暴露同名 token 工具类：`bg-nui-surface`、`text-nui-text-muted`、`border-nui-border`、`rounded-nui-lg`、`shadow-nui-window`、`ease-nui-standard` 等。

### 窗口结构

- 窗口是一个圆角 chrome 容器（`AppWindow`，`nui-window`）：外圆角 18px、chrome 底、聚焦/失焦两档阴影；内部左右两列（`nui-window-layout`，左右下各内缩 6px）。
- **左列是 sidebar（可选，`nui-window-sidebar`）**：通高 chrome 列，宽 168px；顶部 40px 是窗口控制区（现代模式的红黄绿控制点放在这里），下面才是导航列表（`nui-window-nav`，现用于设置，`SettingsNav`），当前项是白色圆角片。导航首项的顶边与主面板顶边共用一条线（40px 头部 + 6px 内缩，`padding-top: var(--nastra-window-inset)`），不各写临时值。
- **右列是 main 列（`nui-window-main`）**：顶部 40px 是应用头部（`nui-window-header`）——应用图标 + 应用名放在这里，**在 sidebar 安全区之外、主面板安全区上方**；头部右侧放操作按钮（折叠 sidebar 的按钮 `nui-headerbtn`，经典模式还放窗口按钮组）。**头部与 chrome 同底色，没有下边框线**。
- 应用头部下方留 6px，再放主面板（`nui-window-panel`）：圆角 12px、表面色底、无描边无投影，内缩 6px（左、右、下）；从头部到主面板没有任何分隔线。
- 没有 sidebar 的窗口（服务、文件）：窗口控制点/按钮直接进应用头部（现代模式在左、经典模式在右），应用图标 + 应用名同样在头部，头部下方直接是主面板；没有从标题栏/头部到主面板的线缝。
- **折叠 sidebar**：头部按钮（`aria-expanded` / `aria-label`「折叠导航栏 / 展开导航栏」）切换 sidebar 收起（宽度 0、淡出，180ms；折叠后窗口控制点自动回到应用头部左侧），按钮本身始终留在应用头部，不在 sidebar 里；每个窗口的折叠状态相互独立。
- **哪些窗口有 sidebar**：设置（7 节导航，`SettingsNav`）、日志（`LogsNav`：全部日志 / 内核 / 警告及以上 / 错误及以上 / 严重及以上）、资源监视器（`MonitorNav`：资源 / 任务与窗口）、快速开始（`QuickStartNav`：欢迎 / 版本变更）。侧栏导航组件由模块以独立子路径导出（`@nastra/settings/nav`、`@nastra/logs/nav`），外壳在 `AppWindow` 的 `nav` 槽位渲染；视图状态由模块内部 store 在导航与页面间共享，主面板只渲染当前视图。
- 最大化/移动端全屏时去掉外圆角和阴影（`nui-window--flush`），主面板的圆角与内缩保留。

### 窗口模式（习惯模式）

- `settings.appearance.windowMode` 取 `classic` 或 `modern`，默认 `modern`；设置 → 外观 → 窗口模式可即时切换，保存在 `nastra.settings`。
- 两种模式是并列的「习惯布局」，**主题类型完全一样**（颜色、圆角、面板、动效共用同一套 token），只有窗口控制的位置/样式不同：
  - **经典**（`classic`）：窗口按钮（最小化 / 最大化 / 关闭）图标按钮组放在应用头部右侧。
  - **现代**（`modern`）：红黄绿三颗控制点（关闭 / 最小化 / 最大化，悬停时显出符号）放在左列：有 sidebar 时在 sidebar 顶部，没有 sidebar（或 sidebar 已折叠）时在应用头部最左侧。
- 命名不用任何操作系统品牌：产品文案只写「经典 / 现代」，说明用位置描述（「窗口按钮在右」「左侧红黄绿控制点」）。Linux 主题生态里常见直接叫 Windows / macOS 风格或「按钮在左/右」，这里取中性说法避免品牌混淆。
- 实现上两者共用 `AppWindow` 与 `WindowControls`，只是 `mode` 决定控制点的顺序与位置（`data-mode` 落在窗口根上）。

### 全局动效

- 时长一档到底：`instant 80ms`（按压）、`fast 120ms`（悬停/颜色）、`base 180ms`（状态变化、面板切换）、`slow 240ms`（窗口、启动台、抽屉）、`slower 320ms`（大块面）。缓动：`standard`（大多数状态）、`emphasized`（进入/回弹）、`decelerate`（进入）、`accelerate/exit`（离开）。
- 统一入口 `.nui-interactive`（按钮、导航项、菜单项、可点卡片共享同一组过渡属性）和 `.nui-pressable:active`（按压缩放 0.97）。
- 场景动画：窗口打开 `nui-window-in`（0.97 → 1 + 上移 6px + 淡入，240ms emphasized，`backwards` 填充不压住最小化过渡）；面板/设置切节 `nui-panel-in`（上移 4px + 淡入 180ms）；菜单/右键 `nui-anim-pop`（0.96 → 1，120ms）；启动台/对话框 `nui-anim-sheet`（上移 10px + 0.98 → 1，240ms）；通知/资源抽屉 `nui-anim-drawer`（右移 16px 进入，240ms）；遮罩 `nui-anim-fade`。
- 窗口最小化/还原走 `transform` + `opacity` 过渡（0.92 ↔ 1、0.3 ↔ 1，180ms standard）。
- `prefers-reduced-motion: reduce` 时把所有时长 token 归零，并统一禁用动画/过渡。

### 组件清单

- 基础：`Button`、`Card`（`CardHeader`/`CardBody`，标题与内容之间不画分隔线）、`Badge`、`Switch`、`Tabs`。
- 浮层菜单：共享 `MenuList` 内核（焦点即当前项，↑↓ / Home / End / 首字母检索，Esc、Tab 关闭并还原焦点到触发器；项支持图标、快捷键、分组标签、分隔线与复选态，危险项用 danger 色与 danger-soft 悬停）。`ContextMenu`（指针坐标锚点，按实测尺寸夹在视口内）与 `DropdownMenu`（trigger 锚点，render-prop 触发器自带 ARIA 与键盘开合；空间不足向上翻转、滚动/resize 重定位、`align` 取 `start` / `end`）。
- 对话框：`Modal`（portal、焦点圈闭、Esc 与遮罩可关、关闭还原焦点、body 滚动锁、多弹窗栈只有最上层响应 Esc、`description` 接 `aria-describedby`、右上关闭按钮、初始焦点优先正文控件）。`ConfirmDialog`（基于 Modal 的 `alertdialog`：初始焦点在取消、点外不关、`busy` 锁住整个对话框并禁用确认，`tone="danger"` 给图标与确认按钮上 danger 语气）。
- 桌面外壳：`AppWindow`（chrome + 标题栏 + 可选导航槽 + 内嵌圆角主面板）、`WindowControls`（经典/现代）、`SidebarNav` / `navItemClass`。
- 样式常量与动效类：`nui-window*`、`nui-taskbar`、`nui-glass`、`nui-glass-strong`、`nui-nav*`、`nui-menu*`、`nui-modal*`、`nui-interactive`、`nui-anim-*`。

## 任务栏

左侧垂直固定宽度任务栏（docs/design.md v0.7「任务栏」）。从上到下：

```text
┌──────────────────┐
│  🚀 启动台按钮    │  ← 点击/⌘K 唤起启动台
├──────────────────┤
│  固定应用（5个）  │  文件、资源监视器、服务、日志、设置
├──────────────────┤
│ ┊ 细竖线分隔符    │
├──────────────────┤
│ 运行中未固定      │  动态、带横线指示器
├──────────────────┤
│ 最小化窗口缩略项  │  可选
├──────────────────┤
│           🔔 👤   │  ← 底部固定：通知铃铛 + 用户头像
└──────────────────┘
```

### 容器规格

- 固定宽 72px（`--nastra-taskbar-width` / `nui-taskbar`）、`h-full`、`fixed left-0 top-0 bottom-0`。**任何桌面视口宽度都是这一档**：不再有 288px 与 64px 两档，宽屏不会把任务栏拉大。
- 毛玻璃底读 token：`--nastra-glass-bg` + `--nastra-glass-blur`，右侧 1px `--nastra-glass-border`；浅/深色由 token 自动切换。**毛玻璃材质是全局唯一的**：`.nui-taskbar` 与 `.nui-glass` 共用同一条定义（背景、模糊、饱和度完全一致），通知抽屉、移动端悬浮胶囊都用 `.nui-glass`，因此它们与任务栏读作同一连串表面。
- 内边距 `p-2`，项间距 4px（`gap-1`），整列居中；启动台按钮是 44px 圆角方块。
- <768px 隐藏（见「响应式降级」）；768px 以上始终是图标轨（只有图标、无文字、带 Tooltip）。

### 图标规格（Win11 风格）

- **单列单图标**，**不显示应用名称**；48px 圆角方块（`rounded-nui-lg`）内放 36px 图标，整列居中对齐。
- 有图标应用：lucide 字形（见「图标策略」）；无图标应用：16 色调色板按 id 哈希稳定取色的色块 + 首字母。
- **运行态指示器**：图标下方一条细横线（`h-0.5 rounded-full bg-primary`，primary = `#2563eb`）：
  - 运行中：短横线 `w-2`；
  - 聚焦窗口：更长/更亮的横线 `w-6`。
- **悬停 Tooltip**：图标右侧浮出（`role="tooltip"`，`group-hover` / `group-focus-within` 显示），内容 = 20px 预览色块 + 应用名（最小化时追加「已最小化」）；无内联名称。
- 悬停图标本身：轻微上浮 `-translate-y-0.5` + 底片提亮。

### 结构与交互

1. **启动台按钮**（顶部）：Rocket 图标 + 「启动台」+ `⌘K` 提示（紧凑模式只有图标），点击或 `⌘K` 唤起启动台。
2. **固定应用**：默认 5 个——文件、资源监视器、服务、日志、设置（`taskbar.pinned` / `taskbar.order`），只显示图标。旧的内置「概览」入口已取消（设置里仍有自己的「概览」节）。
3. **细竖线分隔符**：`w-px h-6 mx-auto` 竖线，只在固定应用与运行中未固定之间（以及最小化组之前）出现。
4. **运行中未固定**：有窗口但没固定的模块，动态列出，同款单图标 + 横线指示器；与固定应用混排在同一列图标里。
5. **最小化窗口（可选）**：分隔线之后的一组单图标（`opacity-60`，短横线淡化），Tooltip 带「已最小化」，点击恢复。
6. **底部固定**（`mt-auto`）：通知铃铛 + 用户头像同一行（紧凑模式竖排）。铃铛带未读红点，点击从右侧滑出通知抽屉；用户头像 + 账户文字，向上展开用户菜单（语言、主题、壁纸…、重置布局、锁定 / 退出登录）。

- 点击：未打开则打开窗口并聚焦；已打开则恢复/聚焦（最小化则还原），URL 同步到该模块。
- 右键（跳转列表）：固定到任务栏 / 从任务栏取消固定 · 关闭窗口（有窗口时可用）· 属性（打开属性对话框：标识、名称、分类、模块状态、版本、Provider）；最小化项额外有「恢复」。
- 任务栏空白处右键：资源监视器 · 设置。

## 启动台 Launcher

macOS Launchpad 风格的应用启动台。

- **唤起**：任务栏顶部「启动台」按钮（🚀），以及全局快捷键 `⌘K` / `Ctrl+K`（`useHotkeys` 在壳层统一监听）。打开时搜索框自动聚焦。
- **状态**：`useLauncherStore` 持有打开/关闭、搜索词、分类与键盘选中索引；`LauncherSearch` 渲染搜索框 + 分类 Tab + 大图标网格，`Launcher` 负责浮层、面板与键盘控制。
- **面板**：`fixed inset-0 z-50 flex items-start justify-center pt-20`，遮罩 `bg-black/40 backdrop-blur-sm`，面板 `w-[720px] max-w-full max-h-[80vh] rounded-2xl bg-white/90 dark:bg-zinc-900/90 shadow-2xl backdrop-blur-xl`。四周至少留 60px，不是全屏遮罩。
- **结构**：
  - 顶部搜索框（自动聚焦，实时过滤应用名与 id，命中片段用 `<mark>` 高亮）；
  - 分类 Tab：`全部` / `系统` / `存储与网络` / `工具`；映射固定：资源监视器、服务、日志 → 系统，文件 → 存储与网络，欢迎中心、设置 → 工具；
  - 大图标网格：5 列（移动端 4 列），gap 20px，56px 色块 + 名称；悬停/选中放大到 1.05x 并加阴影。
- **键盘**：`↑↓←→` 网格移动（循环），`Enter` 打开选中项，`Esc` 关闭，`Tab` / `Shift+Tab` 在面板内循环焦点（搜索框、关闭按钮、分类 Tab），应用格子不单独进 Tab 序；底部提示行显示键位。
- **点击**：点遮罩或应用即关闭并可打开窗口。
- **移动端（<768px）**：面板全屏（`h-full w-full rounded-none`），由底部「应用」Tab 或 `⌘K` 唤起。

## 图标策略

- **有图标应用**：模块清单的 `icon` 字段（lucide 名）——内置模块对应固定的 lucide 图标，渲染为色块底板上的白色字形。
- **无图标应用**：色块底板 + 白色首字母（最多 2 个字母）。
- **底板**：圆角约为边长的 28%（`rounded-xl` 观感），颜色从 16 色预设调色板按 `id` 哈希稳定取色，同一应用永远同一色：

  `#e57373` `#f06292` `#ba68c8` `#9575cd` `#7986cb` `#64b5f6` `#4fc3f7` `#4dd0e1` `#4db6ac` `#81c784` `#aed581` `#dce775` `#fff176` `#ffd54f` `#ffb74d` `#ff8a65`

- **自定义图标 URL**（`settings.appearance.customIcons[appId]`）仍最优先：设置且能加载时直接渲染图片，代替色块底板；加载失败回落色块。
- 尺寸：任务栏 36px、桌面 44px、Launcher 56px、属性对话框 36px、Tooltip 预览 20px、窗口标题栏只画字形不画底板（16px）。
- 图标跟随模块开关：被用户禁用（`disabled`）的模块不显示；主机条件不满足（`unavailable`）的模块仍显示图标，让页面自己解释缺什么；拿不到模块列表时全部回退显示。

## 桌面画布

桌面画布占任务栏右侧剩余空间，也是窗口的工作区。

### 画布与壁纸

- `100dvh`；宽度 = `100vw` 减去任务栏宽度（任务栏 `fixed`，工作区用等宽 `padding-left` 让出）。
- `overflow: hidden`，**无页面滚动条**。`html/body` 设 `overscroll-behavior: none`，窗口面板（`.nui-window-panel`）、侧栏导航、菜单、弹窗正文设 `overscroll-behavior: contain`，启动台、通知抽屉、小组件列也各自 `contain`——触摸板滑到内页底部时只停在该页，不会把整页（整个外壳）拖着弹跳。
- 壁纸图层 `position: fixed; inset: 0`，等效 `background-attachment: fixed`、`background-size: cover`、`background-position: center`。
- 默认 **Bing 每日壁纸**；支持自定义 URL 或上传的图片 / 视频 / **内置 CSS 壁纸**（暖灰纸纹、浅雾渐变、深炭极简，带模糊 / 暗角开关）/ 动态装饰；同一张壁纸同时用于浅色与深色主题，详见「壁纸与桌面装饰」。

### 图标网格

- **固定格子、按高度算行数**：每个图标单元恒为 96×96px，不再用 `1fr` 行高按高度拉伸；`ResizeObserver` 量工作区高度，行数 = `max(1, floor((高 − 48 + 12) / 108))`，按列向下排、满了向右开新列（`grid-auto-flow: column; grid-template-rows: repeat(rows, 96px); grid-auto-columns: 96px`），gap 横 20px 竖 12px，内边距 24px，从左上角排。
  - 小分辨率下图标也不会被挤扁/重叠：行数变少→列数变多，列超出工作区宽度时图标网格自身横向滚动（隐藏滚动条，`overscroll-behavior: contain`），不牵动整页。
- 每个图标：静止时**没有底板和边框**，只有 44px 色块图标 + 文字；**悬停或选中时**才出现透明边框毛玻璃底板（`rounded-2xl`、`border-white/20`–`/25`、`bg-white/15`–`/25`、`backdrop-blur-md`），禁止蓝色描边环：
  - 文字最多两行（`line-clamp-2`）截断，白色 + `text-shadow` 保证可读性（或半透明胶囊底）。
  - 无图标应用：随机色块填充（同任务栏策略）。
- **桌面端单击选中、双击打开**：底板提亮（同悬停的透明边框样式，不再使用蓝环）；`Enter` 打开选中项，`Esc` 取消选中；方向键上下在当前列循环、左右跨一列；手机端单击图标直接打开应用。
- **拖拽排列**：指针驱动（不用原生 HTML5 drag——悬停态的 `backdrop-filter` 会让原生拖拽快照不可靠）：按下移动超过 6px 进入拖拽，跟手指针走一个浮层 ghost，原项半透明、目标项高亮，松手把图标插到目标索引（写回 `desktop.icons`）；拖拽后的这一次点击不会误触发选中，右键菜单与双击不变。
- `desktop.showIcons: false` 时整片图标网格隐藏；模块列表查询失败也保留桌面可用。
- 小组件列仍钉在桌面右侧（`hidden lg:flex`，见「小组件」）。
- **图标右键菜单**：打开 · 固定到任务栏/从任务栏取消固定 · 在新标签页打开（记到该图标的 `openMode`）· 关闭该窗口（若已打开）· 属性 · 从桌面隐藏。
- **桌面空白处右键菜单**：新建快捷方式（打开设置 → 应用）· 更换壁纸（设置 → 桌面）· 排列图标（恢复默认顺序）· 显示/隐藏桌面图标 · 刷新模块列表 · 资源监视器 · 设置。

## 窗口管理器

原生桌面级浮动窗口，由 `WindowManager` 渲染在工作区里。

### 视觉

- 窗口由 `@nastra/ui` 的 `AppWindow` 渲染（见「设计系统（@nastra/ui）」）：chrome 外框圆角 18px、无描边，聚焦/失焦两档投影读 `--nastra-shadow-window[-focused]`；最大化时去掉外圆角与阴影（`nui-window--flush`），手机窗口化状态保留外框。
- 结构：左列 sidebar（可选，通高，顶部窗口控制区 + 导航）与右列 main（应用头部 + 主面板）。应用图标、应用名和折叠 sidebar 按钮在 main 列头部，其中折叠按钮紧邻应用名；不在 sidebar 安全区内。
- 应用头部：高 40px，与 chrome 同底色，无下边框线；主面板（`nui-window-panel`）在头部下方留 6px，圆角 12px、表面色、无描边，模块内容渲染在面板里。
- 打开动画：`nui-window-in`（0.97 → 1、上移 6px、淡入，240ms）；最小化/还原过渡 `scale(0.92↔1) + opacity(0.3↔1)`，180ms、`cubic-bezier(0.2,0,0,1)`；sidebar 折叠宽度 0 ↔ 168px，180ms standard；窗口保留挂载（状态不丢），最小化后 `pointer-events` 失效。

### 交互

- **坐标系**：`left/top/width/height` 相对工作区（任务栏右侧），保存在 `nastra.windows`。
- **级联**：新窗口按已开窗口数错开 **+28px**（起点 48,36），默认尺寸取工作区减边距（最大 880×600），最小 320×220。
- **拖动**：拖标题栏移动，**标题栏至少 40px 留在视口（工作区）内**：`x ∈ [40 - width, 工作区宽 - 40]`，`y ∈ [0, 工作区高 - 40]`。
- **8 向缩放**：四条边 + 四个角各一个命中区（n/s/e/w/ne/nw/se/sw），拖动改尺寸，最小 320×220；最大化状态下不响应拖动与缩放。
- **双击标题栏**：最大化 ↔ 还原。
- **最大化**：占满工作区——桌面端占任务栏右侧的工作区；手机端从顶部通知/用户入口下方延伸到 Tab 条上沿，不遮挡全局入口和底部导航。
- **最小化**：进入任务栏「最小化窗口」组，点缩略图标或恢复按钮还原；最小化当前窗口后焦点交给叠放序次高的可见窗口，没有则回到桌面。
- **聚焦切换**：任意指针按下未聚焦窗口即提到最前（`z` 递增）、投影加深；聚焦窗口切换时 URL 跟着换到它的模块（设置窗口带自己的分节）。`z` 序随窗口持久化。
- **关闭**：关闭当前窗口后焦点与 URL 给下一个可见窗口；关掉最后一个窗口则回到桌面。
- **移动端（<768px）**：同一时刻只显示聚焦窗口，其它窗口保持挂载但隐藏。聚焦窗口默认以居中浮窗显示，可通过最大化/还原按钮切换为铺满工作区；手机端暂不提供拖动与边缘缩放。窗口导航默认折叠，仍可通过标题栏按钮展开。

### 与路由的同步

- 路由模块变化 → 对应窗口不存在则新建并聚焦，存在则聚焦（最小化则还原）；设置分节写入该窗口的 `section`，后台窗口继续显示自己记住的分节，不会被别的模块抢走路由。

## 响应式降级

| 断点 | 行为 |
|---|---|
| **≥1024px** | 完整布局：固定 72px 左侧任务栏 + 桌面画布 + 多窗口浮动 + 最大化/缩放 |
| **768–1023px** | 同一 72px 任务栏（宽度不变、无文字、带 Tooltip），窗口仍可浮动/缩放 |
| **<768px** | 隐藏左侧任务栏；单个聚焦窗口默认浮窗，可最大化/还原；底部 4 Tab 简化导航；启动台全屏；通知铃铛 + 用户菜单收进右上角悬浮胶囊（无顶栏） |

- 移动端底部 4 Tab：**桌面**（最小化全部窗口，露出桌面）· **应用**（打开 Launcher）· **资源**（聚焦/打开资源监视器窗口）· **设置**（聚焦/打开设置窗口）。当前状态用 `aria-current="page"` 标记。
- 右上角悬浮胶囊：毛玻璃底与任务栏同款（`.nui-glass`），内含通知铃铛 + 用户头像菜单（与任务栏底部同款组件），仅 `<768px` 显示。
- 断点通过 `useBreakpoint()`（resize 订阅）实时切换，不刷新即生效。

## 右键菜单

组件：`packages/ui` 的 `ContextMenu`（与 `DropdownMenu` 共用 `MenuList` 内核：键盘上下/首字母导航、Esc 关闭、按实测尺寸夹在视口内、点外关闭），**portal 到 `document.body`** 以免被毛玻璃祖先的 `backdrop-filter` 当成 `fixed` 包含块而错位。

| 位置 | 菜单项 |
|---|---|
| 桌面空白处 | 新建快捷方式 · 更换壁纸 · 排列图标 · 显示/隐藏桌面图标 · 刷新模块列表 · 资源监视器 · 设置 |
| 桌面图标 | 打开 · 固定/取消固定任务栏 · 在新标签页打开 · 关闭该窗口（若已打开） · 属性 · 从桌面隐藏 |
| 窗口标题栏 | 最大化/还原 · 最小化 · 关闭（按钮，双击标题栏也可最大化） |
| 任务栏条目（跳转列表） | 恢复（仅最小化项）· 固定/取消固定任务栏 · 关闭窗口 · 属性 |
| 任务栏空白处 | 资源监视器 · 设置 |

「在新标签页打开」会把选择记到该图标的 `openMode`（`window` 嵌入浮动窗口 / `tab` 新标签页）。

## 小组件（桌面小组件 / 状态信息栏）

- 定义：悬浮在桌面右侧、常驻右上角的**只读卡片集合**（Desktop Widgets），只展示数据，不管理窗口、不可关闭；结构与常见桌面系统的「状态信息栏」一致，但视觉和代码均按 `@nastra/ui` 自行实现。
- 组件清单（`WIDGET_IDS`）：`status` 运行状态（主机 + CPU/内存占用条 + 内存缓存/缓冲/空闲 + 运行时间）、`network` 网络吞吐（发送/接收）、`disk_io` 存储读写（读写速率 + 各盘繁忙度）、`space` 存储空间（`/api/v1/storage/filesystems` 的已用/总量进度条）、`system` 系统信息、`modules` 模块状态；默认全部启用。
- **同一来源**：资源类卡片（`status` / `network` / `disk_io`）与资源监视器共用外壳唯一的 `useResourceFeed` 轮询源和 `useResourcesStore` 快照，不重复请求；存储空间卡片读 `/api/v1/storage/filesystems`（15 秒刷新），系统信息读 `/api/v1/system`。
- **自己拼**：在「设置 → 应用 → 小组件」逐项开关（`settings.widgets.enabled[]`）；小组件头部有齿轮按钮直达该设置节；卡片可拖拽互换顺序（本会话有效）；全部关闭时整列不显示。
- **展开收缩**：头部胶囊按钮切换 `settings.widgets.collapsed`（持久化）；收起后只保留右上角的展开按钮，同时暂停资源轮询；展开后按当前顺序恢复卡片。
- 布局：桌面右侧透明列（`lg` 以上显示），宽 320px，卡片纵向堆叠、可滚动；卡片用 `Card` + `shadow-nui-card`，悬浮在壁纸上。
- 和窗口的关系：小组件不是窗口，不进任务栏；浮动窗口可以盖在它上面。

## 壁纸与桌面装饰

壁纸是外壳最底层的**固定**图层（`position: fixed; inset: 0`、`pointer-events: none`、`aria-hidden`），铺满整个视口（含任务栏背后），盖在页面背景之上、任务栏/窗口/桌面图标之下。默认壁纸是 **Bing 每日**，也可换成自定义 URL 或上传的图片／视频、内置 CSS 壁纸、以及 Canvas 粒子的动态装饰。**壁纸只有一份配置，不区分浅色/深色**（外观默认跟随系统主题）；纯色与渐变来源已取消。

| 壁纸源 | 行为 | 备注 |
|--------|------|------|
| **Bing 每日** | **默认**。启动时拉取 `https://cn.bing.com/HPImageArchive.aspx?format=js&idx=0&n=1`，下载 1920x1080 图片缓存到 `/var/lib/nastra/wallpapers/bing-<date>.jpg`，每日 04:00 自动更新 | 可选 3840x2160（`bing-<date>-uhd.jpg`，设置页手动刷新时抓取）；版权信息存 `bing-<date>.json`；失败回落纯色；缓存 7 天自动清理 |
| **内置壁纸** | 三张纯 CSS 壁纸：暖灰纸纹（`paper`）、浅雾渐变（`mist`）、深炭极简（`charcoal`），不加载图片资源 | `{ type: "preset", preset, blur, vignette }`；`blur` 模糊背景层、`vignette` 叠加暗角 |
| **图片（URL 或上传）** | 在「图片 URL」输入框填写自定义地址，或拖拽/选择文件上传（jpg/png/webp/avif）；预览、fit 选择（`cover`／`contain`／`fill`／`tile`／`center`）；上传文件存到 `/var/lib/nastra/wallpapers/user-<uuid>.<ext>` | 单文件 ≤ 50MB；格式按文件头识别，不看扩展名；URL 原样使用（`http(s)` / `data:` / `blob:`） |
| **视频（URL 或上传）** | 填写「视频 URL」或上传 mp4/webm/ogv 文件，静音循环播放、fit 选择；上传文件存到 `/var/lib/nastra/wallpapers/user-<uuid>.<ext>` | 单文件 ≤ 200MB；服务端用 ffmpeg 抓一帧作 poster（`user-<uuid>.poster.jpg`），没有 ffmpeg 时无 poster 但不影响播放；离开视口自动暂停以省电 |
| **动态装饰** | Canvas 2D 粒子：`snow`／`blossom`／`ginkgo`／`maple`／`redPaper`，可配 `intensity`（密度倍率）、`color`（`auto` 或任意 CSS 颜色）、`speed`（速度倍率），可关闭，`backdrop` 是画布下方的 CSS 背景 | Canvas 2D，纯矢量绘制不加载图片；`intensity`／`speed` 取 0.2–3；`prefers-reduced-motion` 下不启动动画 |
| **主题** | 一张壁纸同时用于浅色与深色；外观默认跟随系统主题 | `settings.appearance.wallpaper` 为单一 `WallpaperConfig`；旧版 `{ light, dark }` 槽位与 `color` 配置在读取时自动迁移（按当前系统主题选一栏，不再支持的来源回落 Bing 每日） |

- **失败回落**：Bing 当天没有缓存（首次启动还没抓到、或抓取失败）时，桌面回落到纯色（浅色 `#e7e5e4`、深色 `#1c1917`），并在后台继续轮询直到缓存就绪；上传的图片／视频地址失效时同样回落纯色。
- **图片／视频的 fit**：`cover`／`contain`／`fill` 直接映射到 `<img>` / `<video>` 的 `object-fit`；`tile`（平铺）和 `center`（原始尺寸居中）用 CSS `background-image` 实现。
- **视频播放**：`<video autoPlay loop muted playsInline poster={…}>`；用 `IntersectionObserver` 监听视频是否在视口内——离开视口暂停、回到视口恢复播放，页面切到后台也暂停。
- **层级与可读性**：窗口内容区不透明，壁纸只在任务栏、窗口、桌面图标之间的空隙里可见；桌面图标用白字阴影压住壁纸，悬停/选中时才出现毛玻璃底板。
- **设置入口**：设置页「外观」（`/app/settings/appearance`）；桌面空白处右键「更换壁纸」直达该页，用户菜单提供「外观设置」入口。
- **持久化**：单一壁纸配置存在客户端设置存储的 `settings.appearance.wallpaper`（见「设置 → 客户端设置与持久化」）；上传的文件存服务端目录，配置里只记 URL。外壳持久状态 `nastra.windows` 的 `desktop.wallpaper` 与 `ui.wallpaper` 镜像这份配置。
- **接口**：Bing 信息与手动刷新、文件服务、上传见 [api.md](api.md)「壁纸」。

### 外观设置页

- 二级导航第 8 节「外观」，按顺序提供界面语言、主题模式、窗口模式、壁纸、布局重置与重启／关机入口。用户菜单保留「外观设置」直达入口和锁定／退出登录操作。
- **语言**：简体中文与 English 即时切换。
- **主题模式**：浅色／深色／跟随系统，保存到 `settings.appearance.theme`；旧主题偏好从 `nastra.windows` 的 `ui.theme` 迁入。
- **窗口模式**：经典 / 现代两个带标题栏小预览的单选项，立即生效。
- **壁纸**：只有一套来源编辑器，不再分浅色／深色两栏。来源单选为 Bing 每日／图片／视频／内置／动态装饰（纯色、渐变已取消）。
- **Bing**：显示当前缓存图片缩略图、标题与版权信息、缓存日期；分辨率下拉（1920x1080／3840x2160）与「立即刷新」按钮。
- **图片／视频**：顶部是「图片 URL / 视频 URL」输入框 +「应用」按钮（回车也可应用，直接使用自定义地址）；下方保留拖拽区 + 文件选择上传，上传前在客户端校验格式与大小，服务端再校验一次；成功后显示预览与文件名，fit 下拉切换即时生效。
- **内置**：三张预设壁纸卡片（暖灰纸纹／浅雾渐变／深炭极简）+「模糊背景」「暗角」两个开关。
- **动态装饰**：启用开关、效果下拉、密度／速度滑块、粒子颜色（跟随主题或自定义）、底部背景 CSS 输入框与预览条。
- **布局重置**：二次确认后恢复窗口、桌面图标与任务栏布局默认值；不会重置语言、主题或壁纸设置。
- **重启／关机**：提供到电源管理节的入口；实际电源操作仍走该节已有的安全计划与确认流程。
- 所有壁纸修改写入 `settings.appearance.wallpaper` 后立即生效，无「保存」按钮；切换来源时用该来源的默认配置替换当前配置。

## 资源监视器

资源监视器是主机资源的只读视图，同时保留窗口与 Job 列表。它是**独立应用**（`monitor`，路由 `/app/monitor`），和文件、服务、日志、设置一样出现在任务栏、桌面图标与启动台里；原「概览」（`dashboard`）应用入口已取消（系统摘要仍在设置 → 概览与桌面小组件里）。

- **入口**：任务栏图标、桌面图标、启动台、桌面/任务栏空白处右键菜单、移动端底部「资源」Tab；登录后默认进入 `/app/monitor`。
- **形态**：普通浮动窗口（`WindowManager`），左侧是 `MonitorNav` 侧栏（「运行状态」默认 /「进程管理」/「任务与窗口」），右侧主面板按当前侧栏项渲染；窗口按钮、最小化/最大化/关闭、侧栏折叠由窗口 chrome 提供；不再使用右侧抽屉浮层，也不再有 `resourceMonitorOpen` 状态。
- **持久化迁移**：旧版 `nastra.windows` 里的 `dashboard` 窗口、固定项、桌面图标在读取时自动改名为 `monitor`，布局不丢。
- **数据来源**：与桌面小组件共用外壳的单一资源轮询源 `useResourceFeed`（引用计数：任一消费者存在时按 2 秒轮询 `GET /api/v1/system/resources`，最后一个消费者卸载才停止并清空历史）。快照除 CPU/内存/进程外，还包含内存细分（已使用 / 缓存 / 缓冲 / 空闲）、CPU 温度、网络上下行吞吐和每块物理硬盘的繁忙度 / 温度 / 读写速度 / 挂载点。

### 运行状态（总览）

- **指标卡片**：与常见资源管理器一致的卡片布局，但用 `@nastra/ui` 的 `Card` 与 token 自行实现：
  - 主机：主机名 + 「本次运行」时长（由 `/api/v1/system` 运行时间按秒推进）。
  - CPU：只显示温度（拿不到显示「—」）与 1/5/15 分钟 Load 值，不再显示占用环。
  - 内存：环形占用率 + 已使用／总量 + 缓存 / 缓冲 / 空闲 / 可用（MemAvailable）细分行（`used + buffers + cached + free = total`）；下方「交换空间明细」逐项列出 `/proc/swaps` 的 swap 文件、swap 分区与 zram，显示类型、已用／总量、优先级，zram 另显示压缩算法与原始／压缩／实际占用数据。
  - 网络：发送↑ / 接收↓速率。
  - 硬盘：读取 / 写入速率合计。
- **时间序列图**：CPU 使用率、内存使用率各一张折线图，只画最近 60 个采样点（2 秒一次 = 2 分钟）。内存使用率 = `used_bytes / total_bytes`。
- **硬盘信息表**：序号、硬盘（型号与容量）、温度、繁忙度、读取速度、写入速度、用途（挂载点为 `/` 显示「系统安装」，其它挂载点列出路径，无挂载显示「未挂载」）；无物理盘时显示空状态。
- **错误**：轮询失败且还没有数据时显示「无法获取资源数据 — <code>: <message>」；已有数据时继续显示最后一次快照。

### 进程管理

- **进程树**：后端返回平铺进程列表，前端按 `ppid` 建树；父进程不在快照里（内核线程、父进程刚退出）的作为根节点，不丢进程。
  - 字段：`pid`、`ppid`、`name`、`user`、`cpu_percent`、`memory_bytes`、`state`。
  - **可排序**：CPU、内存、PID、名称，排序作用于每一层兄弟节点。
  - **可搜索**：匹配进程名、用户、PID（不区分大小写）；保留命中节点的祖先以维持树结构，搜索时强制展开，清空搜索恢复折叠状态。
  - **可展开折叠**：有子节点的行显示箭头，折叠状态只在本次打开期间有效，不持久化。

### 任务与窗口

- 保留原任务管理器能力：已打开窗口列表（状态徽标、关闭）与 Job 列表（占位数据，接口留好）。
- 取消 Job、筛选以后加。

## 欢迎中心（Welcome Center）

欢迎中心是桌面启动后可自动弹出的独立应用（`welcome`，路由 `/app/welcome`），侧栏包含「欢迎」与「版本变更」两个视图。应用名在中英文界面分别显示为「欢迎中心」与「Welcome Center」。

- **自动弹出**：外壳加载后最多自动打开一次；直达其他应用的深链接（如 `/app/logs`）不抢焦点，落地路由与默认的 `/app/monitor` 才会弹出。用户可关闭「启动时自动打开欢迎中心」。
- **欢迎**：项目口号、简介、「查看版本变更」按钮、主机卡片（`GET /api/v1/system` 的主机名 / 版本 / 发行版 / 内核）、常用入口（资源监视器 / 文件 / 日志 / 外观设置）与自动打开开关。
- **版本变更**：直接读取 GitHub Releases（`GET https://api.github.com/repos/miaoermua/nastra/releases?per_page=20`，不带凭据），只在切到该视图时才请求，结果缓存 5 分钟；展示版本名、tag、发布日期、预发布徽标与更新说明，每条附 GitHub 链接。加载中 / 读取失败（带重试）/ 仓库还没有发布版本三种状态各自有文案与 GitHub 链接。
- **更新说明渲染**：不引入 Markdown 依赖，内置最小子集（标题、无序列表、围栏代码、段落，行内链接 / 裸链接 / 行内代码 / 加粗），全部渲染成 React 节点，不注入原始 HTML。
- **持久化**：当前视图与自动打开开关存在 localStorage 键 `nastra.welcome`；升级时从旧键 `nastra.quickstart` 迁移。窗口几何照常走 `nastra.windows`，其中旧模块标识 `quickstart` 会映射为 `welcome`。不固定到任务栏（`taskbar.pinned` 默认不变），桌面图标、启动台、窗口标题照常显示；旧路由 `/app/quickstart` 重定向至 `/app/welcome`。
- **未来方向（尚未实现）**：可在欢迎中心之外增加独立的 Setup / OOBE（首次启动体验）流程，承接未来设备初始化、账户或系统初始配置等必须逐步完成的事项。届时应让 Setup 负责首次配置与完成状态，Welcome Center 继续作为可重复打开的产品介绍、系统信息和常用入口；当前版本不提供 Setup/OOBE 页面或配置能力。

## 设置

设置是模块，内容按「节」组织，节写进 URL：`/app/settings/<section>`。左侧二级导航顺序固定，不随语言、模块状态变化：

| 顺序 | 节 | 路由 | 关键内容 |
|---|---|---|---|
| 1 | 概览 | `/app/settings/overview` | 系统摘要（主机名、发行版、内核、运行时间）、nastra-web 版本、到其他节的快速入口 |
| 2 | 系统 | `/app/settings/system` | 预留系统管理面板；当前不展示数据或操作 |
| 3 | 存储 | `/app/settings/storage` | 磁盘列表、SMART（健康、温度、通电时间）、阵列、文件系统、同步规则；磁盘/SMART 行可打开详情子页（`?disk=<名称>`）查看解析后的完整 SMART 属性与自检记录 |
| 4 | 共享 | `/app/settings/shares` | SMB 与 NFS 协议开关 |
| 5 | 网络 | `/app/settings/network` | 接口／地址（环回折叠）、防火墙／端口、证书与 HTTPS（设备自签／导入、80/443 跳转）、代理 |
| 6 | 电源管理 | `/app/settings/power` | 电源模式、CPU 调频、磁盘休眠；安全重启／关机计划确认（仅管理员） |
| 7 | 用户 | `/app/settings/users` | 账号列表、角色、Passkey 管理、2FA、会话、设备令牌 |
| 8 | 应用 | `/app/settings/apps` | 模块开关、桌面快捷方式（自定义 icon URL）、小组件开关、外部服务 |
| 9 | 外观 | `/app/settings/appearance` | 界面语言、主题模式、窗口模式、布局重置、壁纸与桌面装饰；提供重启／关机入口 |


- **布局**：二级导航不放在内容区里，而是渲染在窗口 chrome 左侧通高 sidebar 列的 `nui-window-nav` 槽位（`SettingsNav`，宽 168px，图标 + 文案，当前节白色圆角片高亮，`aria-current="page"`，可从主列头部按钮折叠）；右侧是应用头部（图标 + 标题「设置」）与圆角主面板（`nui-window-panel`），面板内纵向堆叠卡片。每张卡片有标题、可选说明和表格／列表；等待中、失败、空三种状态各自有固定文案。切换节时内容重放 `nui-anim-panel`（上移 4px + 淡入，180ms）。
- **懒加载**：每节一个页面组件，各自一个 chunk，只加载当前节。无 `section` 或节名不认识时重定向到 `/app/settings/overview`。
- **URL 优先**：切换节只改路径（React Router `Link`），不新增窗口；刷新/分享按 URL 复原；后台的设置窗口保留自己的 `section` 继续渲染，不被其它模块的路由影响。
- **网络节不做 DDNS**：动态域名交给专门的工具或在路由器上做。这是明确决定。
- **接口与地址**：地址列按 IPv4 / IPv6 标签分栏对齐、每个地址独占一行（长 IPv6 折行）；本地环回地址（`127.0.0.0/8`、`::1`）折叠在「本地环回地址（N）」里默认收起；不显示 VLAN 列，VLAN 子接口（父接口 `vlans[].name` 命中的接口）也不列。
- **失败隔离**：每张卡片各自查询，失败显示「暂不可用 — <code>: <message>」，一个端点失败不影响同页其他卡片。
- **写操作**：模块开关走 `PATCH /api/v1/modules/{id}`，成功后重取模块列表；条件不满足（`unavailable`）的模块开关禁用。危险操作仍走计划流程（[api.md](api.md)）。

### 用户节

- **账号与角色**：账号列表只读展示（用户名、角色、是否启用 2FA、创建时间）；角色只有管理员／普通用户两级，说明文字对应 [access.md](access.md)。
- **Passkey**：当前用户的 passkey 列表，可重命名、删除；「添加 Passkey」调用浏览器 `navigator.credentials.create`（不支持 WebAuthn 时按钮禁用）。
- **2FA**：显示启用状态与剩余备用码；启用流程 = 服务端返回 `secret`、`otpauth_uri`、`backup_codes` → 客户端本地用 `otpauth_uri` 生成二维码（不发给第三方）→ 输入验证码确认。停用会作废所有备用码。
- **会话**：当前用户的浏览器会话列表，当前会话有标记且不能在这里终止。
- **设备令牌**：签发（`secret` 只显示一次，带复制）、吊销。

### 应用节

- **模块开关**：列表来自 `GET /api/v1/modules`，每行名称、版本、状态徽标、开关。
- **桌面快捷方式**：每个内置应用和外部应用一行——32px 图标预览、名称、自定义 icon URL 输入框（实时预览）、「恢复默认」、开关。输入即写入 `settings.appearance.customIcons[appId]`，清空或恢复默认即删除该键、图标回落内置色块。
- **小组件**：每个 widget 一行开关，写 `settings.widgets.enabled[]`。
- **外部服务**：`state: "external"` 的模块列表，只读展示（它们在新标签页打开）。

### i18n key 前缀

外壳打包全部文案（模块自身不注册翻译资源，见 [web.md](web.md)）。设置按节拆前缀：

- `settings.overview.*`
- `settings.storage.*`
- `settings.network.*`
- `settings.users.*`
- `settings.apps.*`
- `settings.appearance.*`

公共文案在 `settings.common.*`，节名在 `settings.nav.*`。登录页在 `login.*`，通知在 `notifications.*`，资源监视器在 `resourcemonitor.*`，任务栏在 `taskbar.*`，启动台在 `launcher.*`，用户菜单在 `userMenu.*`，窗口按钮在 `window.*`，属性对话框在 `properties.*`，移动端 Tab 在 `mobile.*`。

### 客户端设置与持久化

界面自己维护的几类值放在客户端设置存储（由设置模块导出、外壳消费）：

- `settings.widgets.enabled[]`：启用的小组件 id。
- `settings.appearance.customIcons[appId] = url`：桌面图标的自定义 URL。
- `settings.appearance.wallpaper`：单一壁纸配置（见「壁纸与桌面装饰」），默认 `{ "type": "bing", "resolution": "1920x1080" }`；不再区分浅色/深色，也没有 `color` 类型。
- `settings.appearance.windowMode`：窗口标题栏模式，`"modern"`（默认，左侧控制点）或 `"classic"`（右侧按钮组）。
- `settings.appearance.theme`：`"light"`、`"dark"` 或 `"system"`（默认）。

它们存在 localStorage，键 `nastra.settings`，由 zustand persist 包装成 `{ "state": { "widgets": ..., "appearance": ... }, "version": 2 }`；`state` 里的字段名与服务端 `settings.*` 命名空间一致：

```json
{
  "state": {
    "widgets": { "enabled": ["system"] },
    "appearance": {
      "theme": "system",
      "customIcons": { "files": "https://example.net/files.svg" },
      "wallpaper": {
        "type": "image",
        "url": "https://example.com/wallpaper.jpg",
        "fit": "cover"
      },
      "windowMode": "modern"
    }
  },
  "version": 2
}
```

等设置同步 API 落地只换存储实现，不改键名。登录凭证永不放 localStorage（[web.md](web.md)）。

### 外壳状态持久化（v2）

窗口、任务栏与桌面图标由外壳自己的 store 持久化，localStorage 键 **`nastra.windows`**，版本 **2**（旧版本直接丢弃重置，不做迁移猜测）。主题偏好归设置模块所有，保存在 `nastra.settings`；`nastra.windows` 中的 `ui.theme` 仅为旧主题偏好的迁移来源：

```ts
interface PersistedState {
  version: 2;
  desktop: { icons: IconState[]; wallpaper: WallpaperConfig; showIcons: boolean };
  taskbar: { pinned: string[]; order: string[]; position: "left" | "bottom" };
  windows: WindowState[];
  ui: { theme: "light" | "dark" | "system"; wallpaper: WallpaperConfig };
}
```

- `IconState = { id, hidden }`，数组顺序即桌面顺序；默认 6 个内置应用（欢迎中心、资源监视器、服务、日志、文件、设置）；读取旧状态时缺失的应用图标自动补到末尾。
- `WindowState = { key, x, y, width, height, minimized, maximized, z, section? }`；`section` 只对设置窗口有意义。
- `taskbar.pinned` / `order` 默认都是 `["files","monitor","services","logs","settings"]`；`position` 保留字段，v0.7 布局固定为左侧。读取旧状态时 `dashboard` 自动迁移为 `monitor`。
- `ui.theme` 是历史遗留兼容字段，不再作为当前主题状态；设置存储从旧版本迁移时读取它并写入 `settings.appearance.theme`。该字段仍留在 `nastra.windows` v2 结构中以兼容既有状态。`desktop.wallpaper` / `ui.wallpaper` 仅镜像单一壁纸配置（可编辑配置仍在 `nastra.settings`）。
- 不持久化：聚焦窗口（由 URL 决定）、`openModes`、小组件顺序、属性对话框开合、启动台状态。

## 登录

登录页 `/login`，独立于桌面外壳（没有任务栏、桌面画布）。中间一张卡片，自上而下三段：

1. **用户名 + 密码**：提交 `POST /api/v1/auth/login`，成功后进 `/app/monitor`（资源监视器）。
2. **2FA 验证码**：只有服务端回答 `two_factor_required`（或 `TWO_FACTOR_REQUIRED`）时才出现；`autocomplete="one-time-code"`，可填 TOTP 6 位码或备用码，随下次登录请求带上 `code`。
3. **使用 Passkey**：浏览器不支持 WebAuthn 时按钮禁用并给出提示。点击走 `navigator.credentials.get`（`/api/v1/auth/passkey/authenticate/start|finish`）；用户取消浏览器弹窗只提示「已取消 Passkey 验证」，不算失败。
4. **首次启动初始化码**：密码下方有「首次启动？填写初始化码」链接，展开后出现初始化码输入框（随请求带 `init_code`）。用户名填 `admin`，密码即要设置的新密码，初始化码取自主机日志（一次性，不是密码）；账号创建后该码作废。

Passkey 注册（`navigator.credentials.create`）不在登录页，在「设置 → 用户 → Passkey」；2FA 注册也在同一处。登录成功后如果是 2FA 账号，密码和 passkey 两条路径都要补验证码。

## 通知

- **铃铛**：任务栏左下角（与用户头像同一行）；移动端在右上角悬浮胶囊里。未读计数 badge（超过 99 显示 `99+`），无未读时不显示 badge。`aria-expanded` 反映抽屉开合。
- **抽屉**：点击铃铛从右侧滑出全高抽屉（`fixed right-0 top-0 bottom-0 w-80`），带左侧边框，毛玻璃底与任务栏同款（`.nui-glass`，同一材质定义、同一 `--nastra-glass-border` 边框）；`Esc` 或点遮罩关闭。列表项：标题、正文、时间、未读圆点；未读项有「标记已读」。带 `link` 的条目（如硬盘健康告警）标题可点，另有「查看」按钮：点击标记已读、关闭抽屉并跳到对应站内页面（硬盘告警打开 `/app/settings/storage?disk=<名称>` 的 SMART 详情子页）。抽屉头部：「全部已读」「清空」「关闭」。
- **数据**：`GET /api/v1/notifications?limit=30` 取第一页；`PATCH /api/v1/notifications/{id}/read`、`POST /api/v1/notifications/read-all`、`DELETE /api/v1/notifications` 后重取列表。是否已读和未读计数以服务端为准。
- **实时**：`GET /api/v1/notifications/stream`（SSE），事件名 `notification.new`，`data` 是单条通知 JSON。收到后插入列表顶部并 +1 未读数；SSE 重连成功时重取一次列表补漏。
- **浏览器通知**：首次加载时若 `Notification.permission === "default"` 请求一次权限；已授权时收到 `notification.new` 同时弹系统通知。拒绝或浏览器不支持不影响站内通知。
- **无后端**：铃铛仍在，抽屉里显示「通知暂不可用」。

- **操作反馈（toast）**：服务启停、壁纸上传与刷新、共享计划应用、模块开关、Passkey／2FA／会话／设备令牌等写操作的成功与失败用 sonner 提示，由 `@nastra/ui` 导出 `toast`、外壳挂载 `<Toaster />`；通知抽屉里的标记已读与清空只在失败时提示，避免高频噪弹。sonner 保持默认外观，不接设计系统 token 与主题，样式统一留待后续。

## 加载、空态与错误

- `@nastra/ui` 提供 `LoadingState`、`ErrorState`、`EmptyState`，外壳通过 `StateTranslatorProvider` 注入 `t` 让标签跟随语言，不额外引入 i18next 依赖。所有应用、设置各节、小组件、通知抽屉与模块懒加载兜底统一使用这组状态；查询失败提供「重试」，日志的历史记录加载失败可单独重试而不中断实时流。
- `@nastra/api` 的 `ERROR_CODES` 与协议和 `docs/api.md` 完全对齐（17 个码，含 `INTERNAL`、`TWO_FACTOR_REQUIRED`、`NOT_IMPLEMENTED`、`PATH_NOT_ALLOWED`、`FILE_NOT_FOUND`、`TARGET_EXISTS`）。`apiErrorTitle` / `apiErrorDetail` / `apiErrorText` 只按 `code` 选中文案，不解析服务端 `message`；未知码保留原始 `code` 并显示服务端详情，HTTP 无 JSON 时按状态码兜底到对应码，网络异常显示「无法连接到服务器」。
- 所有查询遇到 `UNAUTHORIZED` / `TWO_FACTOR_REQUIRED` 时由查询缓存统一跳回 `/login`；`RATE_LIMITED`、`PLAN_STALE`、`MODULE_UNAVAILABLE` 等各自显示对应的可操作文案。资源监视器与桌面小组件共用的轮询把错误存成 `{ code, message }`，按码翻译后展示。

## 图标库

选 **lucide-react**。理由：MIT；与 shadcn/ui 同生态，风格一致；ESM 按需 tree-shaking；自带 TS 类型。

替代：Tabler Icons（MIT，线条更细）、Phosphor（粗细可调，但生态不齐）、Heroicons（数量少，覆盖不了服务/日志语义）。

全站规范：桌面图标色块 44px，字形描边 1.8；任务栏、标题栏、菜单 16–20px / 默认描边；正文内联 14px。字形颜色一律 `currentColor`（色块底板上固定白色）。自定义图标 URL 只替换图片本身（设置页预览 32px、其它位置按所在容器尺寸 `object-contain`），尺寸规则不变。
