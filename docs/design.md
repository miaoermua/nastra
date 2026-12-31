# 设计规范

> 当前版本：v0.6（最终极简 UI 定稿：只有三大核心组件——左侧 Win11 风格垂直任务栏、桌面画布、macOS Launchpad 风格启动台；移除顶栏）。

外壳与模块页面的交互规则。实现约束见 [Web 桌面](web.md)，模块前端形态见[模块与 Provider](modules.md)，本篇只定决策。

## 地址与路由

- 全局地址只有一种：`/app/<module>`，URL 是唯一事实来源，指向**当前聚焦窗口**。
- 设置是唯一带路径分段的模块：`/app/settings/<section>`，`section` 取 `overview`／`storage`／`network`／`users`／`apps`／`desktop`，顺序固定（见「设置」）。
- 登录页独立于桌面：`/login`。
- 模块内部状态放**查询参数**，不做路径分段：日志筛选 `/app/logs?unit=ssh&severity=4`，文件路径 `/app/files?path=/photos`。参数微调用 `replace`，不撑爆历史。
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
| **任务栏** | 左侧垂直、288px、全高 | Win11 风格单图标、横线指示器、悬停 Tooltip、固定+运行中混排、底部通知+用户 |
| **桌面画布** | 右侧剩余空间 | 100dvh、壁纸 fixed、图标网格（随机色块）、窗口管理 |
| **启动台** | 居中浮层 | 点击任务栏顶部 🚀 或 ⌘K 唤起，macOS Launchpad 风格 |

- 壁纸是最底层（`position: fixed; inset: 0`），上面依次是任务栏、桌面画布（图标网格 + 浮动窗口）、抽屉与浮层。
- 任务栏 `fixed left-0 top-0 bottom-0` 占满左侧全高；工作区从任务栏右侧开始（`padding-left` 与任务栏等宽），窗口坐标系以工作区为原点，所以最大化窗口天然只占「任务栏右侧」。
- 浮层层级：任务栏 `z-20`，工作区 `z-10`（窗口叠放序在工作区内部），通知抽屉 / 资源监视器 / 启动台 / 属性对话框 `z-40`–`z-50`。

## 任务栏

左侧垂直任务栏，Windows 11 风格（docs/design.md v0.6「任务栏」）。从上到下：

```text
┌──────────────────┐
│  🚀 启动台按钮    │  ← 点击/⌘K 唤起启动台
├──────────────────┤
│  固定应用（5个）  │  文件、概览、服务、日志、设置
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

- `w-72`（288px）、`h-full`、`fixed left-0 top-0 bottom-0`。
- 毛玻璃底：`bg-white/[0.72]` + `backdrop-blur-[12px]`，暗色 `dark:bg-zinc-900/[0.72]`；右边 `border-r` 1px `rgba(0,0,0,0.06)`（暗色 `rgba(255,255,255,0.10)`）。
- 内边距 `p-4`，项间距 4px（`gap-1`）。
- 768–1023px 收缩为 64px 图标轨（`w-16 p-2`），文字省略、只有图标；<768px 隐藏（见「响应式降级」）。

### 图标规格（Win11 风格）

- **单列单图标**，**不显示应用名称**；48px 圆角方块（`rounded-xl`）内放 36px 图标，整列居中对齐。
- 有图标应用：lucide 字形（见「图标策略」）；无图标应用：16 色调色板按 id 哈希稳定取色的色块 + 首字母。
- **运行态指示器**：图标下方一条细横线（`h-0.5 rounded-full bg-primary`，primary = `#2563eb`）：
  - 运行中：短横线 `w-2`；
  - 聚焦窗口：更长/更亮的横线 `w-6`。
- **悬停 Tooltip**：图标右侧浮出（`role="tooltip"`，`group-hover` / `group-focus-within` 显示），内容 = 20px 预览色块 + 应用名（最小化时追加「已最小化」）；无内联名称。
- 悬停图标本身：轻微上浮 `-translate-y-0.5` + 底片提亮。

### 结构与交互

1. **启动台按钮**（顶部）：Rocket 图标 + 「启动台」+ `⌘K` 提示（紧凑模式只有图标），点击或 `⌘K` 唤起启动台。
2. **固定应用**：默认 5 个——文件、概览、服务、日志、设置（`taskbar.pinned` / `taskbar.order`），只显示图标。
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
  - 分类 Tab：`全部` / `系统` / `存储与网络` / `工具`；映射固定：概览、服务、日志 → 系统，文件 → 存储与网络，设置 → 工具；
  - 大图标网格：5 列（移动端 4 列），gap 20px，56px 色块 + 名称；悬停/选中放大到 1.05x 并加阴影。
- **键盘**：`↑↓←→` 网格移动（循环），`Enter` 打开选中项，`Esc` 关闭，`Tab` / `Shift+Tab` 在面板内循环焦点（搜索框、关闭按钮、分类 Tab），应用格子不单独进 Tab 序；底部提示行显示键位。
- **点击**：点遮罩或应用即关闭并可打开窗口。
- **移动端（<768px）**：面板全屏（`h-full w-full rounded-none`），由底部「应用」Tab 或 `⌘K` 唤起。

## 图标策略

- **有图标应用**：模块清单的 `icon` 字段（lucide 名）——内置模块对应固定的 lucide 图标，渲染为色块底板上的白色字形。
- **无图标应用**：色块底板 + 白色首字母（最多 2 个字母）。
- **底板**：圆角约为边长的 28%（`rounded-xl` 观感），颜色从 16 色预设调色板按 `id` 哈希稳定取色，同一应用永远同一色：

  `#e57373` `#f06292` `#ba68c8` `#9575cd` `#7986cb` `#64b5f6` `#4fc3f7` `#4dd0e1` `#4db6ac` `#81c784` `#aed581` `#dce775` `#fff176` `#ffd54f` `#ffb74d` `#ff8a65`

- **自定义图标 URL**（`settings.desktop.customIcons[appId]`）仍最优先：设置且能加载时直接渲染图片，代替色块底板；加载失败回落色块。
- 尺寸：任务栏 36px（紧凑 32px）、桌面 44px、Launcher 56px、属性对话框 36px、Tooltip 预览 20px、窗口标题栏只画字形不画底板（18px）。
- 图标跟随模块开关：被用户禁用（`disabled`）的模块不显示；主机条件不满足（`unavailable`）的模块仍显示图标，让页面自己解释缺什么；拿不到模块列表时全部回退显示。

## 桌面画布

桌面画布占任务栏右侧剩余空间，也是窗口的工作区。

### 画布与壁纸

- `100dvh`；宽度 = `100vw` 减去任务栏宽度（任务栏 `fixed`，工作区用等宽 `padding-left` 让出）。
- `overflow: hidden`，**无滚动条**（图标网格也不滚动）。
- 壁纸图层 `position: fixed; inset: 0`，等效 `background-attachment: fixed`、`background-size: cover`、`background-position: center`。
- 默认 **Bing 每日壁纸**；支持用户图片 / 视频 / 纯色渐变 / **内置 CSS 壁纸**（暖灰纸纹、浅雾渐变、深炭极简，带模糊 / 暗角开关）/ 动态装饰，详见「壁纸与桌面装饰」。

### 图标网格

- 按列自动排列：每列 8 行，左起向右（`grid-auto-flow: column; grid-template-rows: repeat(8, minmax(0, 1fr)); auto-cols: 96px`），gap 横 20px 竖 12px，从左上角排。
- 每个图标 = 96px 单元的**毛玻璃底板**（`rounded-2xl`、`bg-white/15 backdrop-blur-md`、白描边）+ 44px 色块图标 + 文字：
  - 文字最多两行（`line-clamp-2`）截断，白色 + `text-shadow` 保证可读性（或半透明胶囊底）。
  - 无图标应用：随机色块填充（同任务栏策略）。
- **单击选中**：`ring-2 ring-primary` 蓝环高亮 + 底板提亮；双击打开窗口；`Enter` 打开选中项，`Esc` 取消选中，方向键循环选中；拖拽到另一图标上交换顺序（写回 `desktop.icons`）。
- `desktop.showIcons: false` 时整片图标网格隐藏；模块列表查询失败也保留桌面可用。
- 小组件列仍钉在桌面右侧（`hidden lg:flex`，见「小组件」）。
- **图标右键菜单**：打开 · 固定到任务栏/从任务栏取消固定 · 在新标签页打开（记到该图标的 `openMode`）· 关闭该窗口（若已打开）· 属性 · 从桌面隐藏。
- **桌面空白处右键菜单**：新建快捷方式（打开设置 → 应用）· 更换壁纸（设置 → 桌面）· 排列图标（恢复默认顺序）· 显示/隐藏桌面图标 · 刷新模块列表 · 资源监视器 · 设置。

## 窗口管理器

原生桌面级浮动窗口，由 `WindowManager` 渲染在工作区里。

### 视觉

- 边框：`1px solid rgba(0,0,0,0.06)`（暗色 `rgba(255,255,255,0.08)`）。
- 圆角：`rounded-xl`（12px；最大化/移动端全屏时去掉圆角）。
- 投影：聚焦窗口 `0 8px 32px rgba(0,0,0,0.18)`；失焦窗口 `0 2px 8px rgba(0,0,0,0.08)`。
- 标题栏：`h-9`（36px）、`backdrop-filter: blur(16px)`、半透明底（`bg-white/70`，暗色 `bg-zinc-900/70`），左侧应用字形 + 标题，右侧最大化/还原、最小化、关闭三个按钮。内容区不透明底色（白 / `zinc-950`）。
- 最小化过渡：`scale(0.92→1) + opacity(0.3→1)`，`180ms`、`cubic-bezier(0.2,0,0,1)`；窗口保留挂载（状态不丢），最小化后 `pointer-events` 失效。

### 交互

- **坐标系**：`left/top/width/height` 相对工作区（任务栏右侧），保存在 `nastra.windows`。
- **级联**：新窗口按已开窗口数错开 **+28px**（起点 48,36），默认尺寸取工作区减边距（最大 880×600），最小 320×220。
- **拖动**：拖标题栏移动，**标题栏至少 40px 留在视口（工作区）内**：`x ∈ [40 - width, 工作区宽 - 40]`，`y ∈ [0, 工作区高 - 40]`。
- **8 向缩放**：四条边 + 四个角各一个命中区（n/s/e/w/ne/nw/se/sw），拖动改尺寸，最小 320×220；最大化状态下不响应拖动与缩放。
- **双击标题栏**：最大化 ↔ 还原。
- **最大化**：占满工作区——`left: 0; top: 0; 100% × 100%`，即**任务栏右侧**的整个工作区（v0.6 没有顶栏，高度到视口底；移动端到 Tab 条上沿），**不遮挡任务栏**。
- **最小化**：进入任务栏「最小化窗口」组，点缩略图标或恢复按钮还原；最小化当前窗口后焦点交给叠放序次高的可见窗口，没有则回到桌面。
- **聚焦切换**：任意指针按下未聚焦窗口即提到最前（`z` 递增）、投影加深；聚焦窗口切换时 URL 跟着换到它的模块（设置窗口带自己的分节）。`z` 序随窗口持久化。
- **关闭**：关闭当前窗口后焦点与 URL 给下一个可见窗口；关掉最后一个窗口则回到桌面。
- **移动端（<768px）**：同一时刻只显示聚焦窗口，平铺工作区全屏（无拖动、无缩放、无最大化按钮），其它窗口保持挂载但隐藏。

### 与路由的同步

- 路由模块变化 → 对应窗口不存在则新建并聚焦，存在则聚焦（最小化则还原）；设置分节写入该窗口的 `section`，后台窗口继续显示自己记住的分节，不会被别的模块抢走路由。

## 响应式降级

| 断点 | 行为 |
|---|---|
| **≥1024px** | 完整布局：288px 左侧任务栏 + 桌面画布 + 多窗口浮动 + 最大化/缩放 |
| **768–1023px** | 任务栏收缩为 64px 图标轨（只有图标、无文字、带 Tooltip），窗口仍可浮动/缩放 |
| **<768px** | 隐藏左侧任务栏；单窗全屏；底部 4 Tab 简化导航；启动台全屏；通知铃铛 + 用户菜单收进右上角悬浮胶囊（无顶栏） |

- 移动端底部 4 Tab：**桌面**（最小化全部窗口，露出桌面）· **应用**（打开 Launcher）· **资源**（打开资源监视器）· **设置**（聚焦/打开设置窗口）。当前状态用 `aria-current="page"` 标记。
- 右上角悬浮胶囊：毛玻璃底，内含通知铃铛 + 用户头像菜单（与任务栏底部同款组件），仅 `<768px` 显示。
- 断点通过 `useBreakpoint()`（resize 订阅）实时切换，不刷新即生效。

## 右键菜单

组件：`packages/ui` 手写 `ContextMenu`（定位、点外关闭、`Esc`），**portal 到 `document.body`** 以免被毛玻璃祖先的 `backdrop-filter` 当成 `fixed` 包含块而错位。

| 位置 | 菜单项 |
|---|---|
| 桌面空白处 | 新建快捷方式 · 更换壁纸 · 排列图标 · 显示/隐藏桌面图标 · 刷新模块列表 · 资源监视器 · 设置 |
| 桌面图标 | 打开 · 固定/取消固定任务栏 · 在新标签页打开 · 关闭该窗口（若已打开） · 属性 · 从桌面隐藏 |
| 窗口标题栏 | 最大化/还原 · 最小化 · 关闭（按钮，双击标题栏也可最大化） |
| 任务栏条目（跳转列表） | 恢复（仅最小化项）· 固定/取消固定任务栏 · 关闭窗口 · 属性 |
| 任务栏空白处 | 资源监视器 · 设置 |

「在新标签页打开」会把选择记到该图标的 `openMode`（`window` 嵌入浮动窗口 / `tab` 新标签页）。

## 小组件

- 定义：桌面上**常驻的只读小卡片**，只展示数据，不管理窗口、不可关闭。
- 首批：系统信息（`GET /api/v1/system`）、模块状态（`GET /api/v1/modules` 的状态徽标）。
- 布局：桌面右侧独立一列，固定宽度 288px，`lg` 以上显示，纵向堆叠。
- **独立开关**：`settings.widgets.enabled[]`（`system`、`modules`，默认全部启用），在「设置 → 应用 → 小组件」切换；全部关闭时整列不显示。
- 移动：拖到另一个组件上交换位置，本会话有效。缩放不做。
- 和窗口的关系：小组件不是窗口，不进任务栏；浮动窗口可以盖在它上面。

## 壁纸与桌面装饰

壁纸是外壳最底层的**固定**图层（`position: fixed; inset: 0`、`pointer-events: none`、`aria-hidden`），铺满整个视口（含任务栏背后），盖在页面背景之上、任务栏/窗口/桌面图标之下。默认壁纸是 **Bing 每日**，也可换成内置 CSS 壁纸、用户图片／视频、纯色或渐变、以及 Canvas 粒子的动态装饰。

| 壁纸源 | 行为 | 备注 |
|--------|------|------|
| **Bing 每日** | **默认**。启动时拉取 `https://cn.bing.com/HPImageArchive.aspx?format=js&idx=0&n=1`，下载 1920x1080 图片缓存到 `/var/lib/nastra/wallpapers/bing-<date>.jpg`，每日 04:00 自动更新 | 可选 3840x2160（`bing-<date>-uhd.jpg`，设置页手动刷新时抓取）；版权信息存 `bing-<date>.json`；失败回落纯色；缓存 7 天自动清理 |
| **内置壁纸** | 三张纯 CSS 壁纸：暖灰纸纹（`paper`）、浅雾渐变（`mist`）、深炭极简（`charcoal`），不加载图片资源 | `{ type: "preset", preset, blur, vignette }`；`blur` 模糊背景层、`vignette` 叠加暗角 |
| **用户上传图片** | 拖拽或选择文件（jpg/png/webp/avif），预览、fit 选择（`cover`／`contain`／`fill`／`tile`／`center`），存到 `/var/lib/nastra/wallpapers/user-<uuid>.<ext>` | 单文件 ≤ 50MB；格式按文件头识别，不看扩展名 |
| **用户上传视频** | 支持 mp4/webm/ogv，静音循环播放、可选封面帧、fit 选择，存到 `/var/lib/nastra/wallpapers/user-<uuid>.<ext>` | 单文件 ≤ 200MB；服务端用 ffmpeg 抓一帧作 poster（`user-<uuid>.poster.jpg`），没有 ffmpeg 时无 poster 但不影响播放；离开视口自动暂停以省电 |
| **纯色／渐变** | 颜色选择器、CSS gradient 字符串，配置形如 `{ type: "color", value: "linear-gradient(135deg,#667eea 0%,#764ba2 100%)" }` | 零依赖、秒切；纯色与渐变是同一个 `color` 类型的两种编辑方式 |
| **动态装饰** | Canvas 2D 粒子：`snow`／`blossom`／`ginkgo`／`maple`／`redPaper`，可配 `intensity`（密度倍率）、`color`（`auto` 或任意 CSS 颜色）、`speed`（速度倍率），可关闭，`backdrop` 是画布下方的 CSS 背景 | Canvas 2D，纯矢量绘制不加载图片；`intensity`／`speed` 取 0.2–3；`prefers-reduced-motion` 下不启动动画 |
| **主题联动** | 浅／深色模式各自可独立设置壁纸源与参数，跟随生效主题自动切换 | `settings.desktop.wallpaper.light` / `.dark`；生效主题 = 用户菜单里的主题偏好（浅色／深色／跟随系统 `prefers-color-scheme`） |

- **失败回落**：Bing 当天没有缓存（首次启动还没抓到、或抓取失败）时，桌面回落到纯色（浅色 `#e7e5e4`、深色 `#1c1917`），并在后台继续轮询直到缓存就绪；上传的图片／视频地址失效时同样回落纯色。
- **图片／视频的 fit**：`cover`／`contain`／`fill` 直接映射到 `<img>` / `<video>` 的 `object-fit`；`tile`（平铺）和 `center`（原始尺寸居中）用 CSS `background-image` 实现。
- **视频播放**：`<video autoPlay loop muted playsInline poster={…}>`；用 `IntersectionObserver` 监听视频是否在视口内——离开视口暂停、回到视口恢复播放，页面切到后台也暂停。
- **层级与可读性**：窗口内容区不透明，壁纸只在任务栏、窗口、桌面图标之间的空隙里可见；桌面图标用毛玻璃底板 + 白字阴影压住壁纸。
- **设置入口**：设置页第 6 节「桌面」（`/app/settings/desktop`）；桌面空白处右键「更换壁纸」、用户菜单「壁纸…」直达该页。
- **持久化**：可编辑的浅/深色槽位属于客户端设置存储的 `settings.desktop.wallpaper`（见「设置 → 客户端设置与持久化」）；上传的文件存服务端目录，配置里只记 URL。外壳持久状态 `nastra.windows` 的 `desktop.wallpaper` 与 `ui.wallpaper` 镜像当前生效的那份配置。
- **接口**：Bing 信息与手动刷新、文件服务、上传见 [api.md](api.md)「壁纸」。

### 壁纸设置页

- 左侧二级导航第 6 节「桌面」，内容区分两栏：**浅色模式** 与 **深色模式**，每栏是一套完整的壁纸来源编辑器（主题联动就是两栏各自独立配置）。
- 来源单选：Bing 每日／图片／视频／内置／纯色／渐变／动态装饰。
- **Bing**：显示当前缓存图片缩略图、标题与版权信息、缓存日期；分辨率下拉（1920x1080／3840x2160）与「立即刷新」按钮。
- **图片／视频**：拖拽区 + 文件选择；上传前在客户端校验格式与大小，服务端再校验一次；成功后显示预览与文件名，fit 下拉切换即时生效。
- **内置**：三张预设壁纸卡片（暖灰纸纹／浅雾渐变／深炭极简）+「模糊背景」「暗角」两个开关。
- **纯色／渐变**：预设色板 + 原生颜色选择器 + CSS 值输入框；渐变模式另给预设渐变按钮与预览条。
- **动态装饰**：启用开关、效果下拉、密度／速度滑块、粒子颜色（跟随主题或自定义）、底部背景 CSS 输入框与预览条。
- 所有修改写入 `settings.desktop.wallpaper.<slot>` 后立即生效，无「保存」按钮；切换来源时用该来源的默认配置替换当前槽位。

## 资源监视器

资源监视器是主机资源的只读视图，同时保留窗口与 Job 列表。

- **入口**：桌面或任务栏空白处右键菜单、移动端底部「资源」Tab。
- **形态**：全屏浮层上的右侧抽屉（`fixed inset-0 z-40`，`bg-black/20`），宽 42rem；不占地址；`Esc`/点遮罩/关闭按钮关闭。
- **分页**：「资源」（默认）与「任务与窗口」。

### 资源分页

- **时间序列图**：CPU 使用率、内存使用率各一张折线图（0–100% 纵轴，中点有参考线），只画最近 60 个采样点（2 秒一次 = 2 分钟）。内存使用率 = `used_bytes / total_bytes`。
- **摘要行**：已用／总内存、1/5/15 分钟负载、进程总数。
- **进程树**：后端返回平铺进程列表，前端按 `ppid` 建树；父进程不在快照里（内核线程、父进程刚退出）的作为根节点，不丢进程。
  - 字段：`pid`、`ppid`、`name`、`user`、`cpu_percent`、`memory_bytes`、`state`。
  - **可排序**：CPU、内存、PID、名称，排序作用于每一层兄弟节点。
  - **可搜索**：匹配进程名、用户、PID（不区分大小写）；保留命中节点的祖先以维持树结构，搜索时强制展开，清空搜索恢复折叠状态。
  - **可展开折叠**：有子节点的行显示箭头，折叠状态只在本次打开期间有效，不持久化。
- **采样来源**：服务端 `GET /api/v1/system/resources` 采集 `ps`（或等价读取 `/proc`、cgroup 统计）得到快照；前端每 2 秒轮询一次。面板关闭即停止轮询、abort 未完成请求并释放定时器（[web.md](web.md) 约束）；再次打开从空历史开始。
- **错误**：轮询失败且还没有数据时显示「无法获取资源数据 — <code>: <message>」；已有数据时继续显示最后一次快照。

### 任务与窗口分页

- 保留原任务管理器能力：已打开窗口列表（状态徽标、关闭）与 Job 列表（占位数据，接口留好）。
- 取消 Job、筛选以后加。

## 设置

设置是模块，内容按「节」组织，节写进 URL：`/app/settings/<section>`。左侧二级导航顺序固定，不随语言、模块状态变化：

| 顺序 | 节 | 路由 | 关键内容 |
|---|---|---|---|
| 1 | 概览 | `/app/settings/overview` | 系统摘要（主机名、发行版、内核、运行时间）、nastra-web 版本、到其他节的快速入口 |
| 2 | 存储 | `/app/settings/storage` | 磁盘列表、SMART（健康、温度、通电时间）、阵列、文件系统、同步规则 |
| 3 | 网络 | `/app/settings/network` | 接口／地址／VLAN、防火墙／端口、证书（ACME／自动续期）、代理 |
| 4 | 用户 | `/app/settings/users` | 账号列表、角色、Passkey 管理、2FA、会话、设备令牌 |
| 5 | 应用 | `/app/settings/apps` | 模块开关、桌面快捷方式（自定义 icon URL）、小组件开关、外部服务 |
| 6 | 桌面 | `/app/settings/desktop` | 壁纸与桌面装饰（见「壁纸与桌面装饰」）：Bing 每日／图片／视频／内置／纯色／渐变／动态装饰，浅色与深色模式分栏配置 |

- **布局**：左侧二级导航（`sticky`，宽约 9rem，图标 + 文案，当前节高亮，`aria-current="page"`），右侧内容区纵向堆叠卡片。每张卡片有标题、可选说明和表格／列表；等待中、失败、空三种状态各自有固定文案。
- **懒加载**：每节一个页面组件，各自一个 chunk，只加载当前节。无 `section` 或节名不认识时重定向到 `/app/settings/overview`。
- **URL 优先**：切换节只改路径（React Router `Link`），不新增窗口；刷新/分享按 URL 复原；后台的设置窗口保留自己的 `section` 继续渲染，不被其它模块的路由影响。
- **网络节不做 DDNS**：动态域名交给专门的工具或在路由器上做。这是明确决定。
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
- **桌面快捷方式**：每个内置应用和外部应用一行——32px 图标预览、名称、自定义 icon URL 输入框（实时预览）、「恢复默认」、开关。输入即写入 `settings.desktop.customIcons[appId]`，清空或恢复默认即删除该键、图标回落内置色块。
- **小组件**：每个 widget 一行开关，写 `settings.widgets.enabled[]`。
- **外部服务**：`state: "external"` 的模块列表，只读展示（它们在新标签页打开）。

### i18n key 前缀

外壳打包全部文案（模块自身不注册翻译资源，见 [web.md](web.md)）。设置按节拆前缀：

- `settings.overview.*`
- `settings.storage.*`
- `settings.network.*`
- `settings.users.*`
- `settings.apps.*`
- `settings.desktop.*`

公共文案在 `settings.common.*`，节名在 `settings.nav.*`。登录页在 `login.*`，通知在 `notifications.*`，资源监视器在 `resourcemonitor.*`，任务栏在 `taskbar.*`，启动台在 `launcher.*`，用户菜单在 `userMenu.*`，窗口按钮在 `window.*`，属性对话框在 `properties.*`，移动端 Tab 在 `mobile.*`。

### 客户端设置与持久化

界面自己维护的三类值放在客户端设置存储（由设置模块导出、外壳消费）：

- `settings.widgets.enabled[]`：启用的小组件 id。
- `settings.desktop.customIcons[appId] = url`：桌面图标的自定义 URL。
- `settings.desktop.wallpaper.light` / `.dark`：浅色、深色模式下各自的壁纸配置（见「壁纸与桌面装饰」）。默认两栏都是 `{ "type": "bing", "resolution": "1920x1080" }`。

它们存在 localStorage，键 `nastra.settings`，由 zustand persist 包装成 `{ "state": { "widgets": ..., "desktop": ... }, "version": 0 }`；`state` 里的字段名与服务端 `settings.*` 命名空间一致：

```json
{
  "state": {
    "widgets": { "enabled": ["system"] },
    "desktop": {
      "customIcons": { "files": "https://example.net/files.svg" },
      "wallpaper": {
        "light": { "type": "bing", "resolution": "1920x1080" },
        "dark": {
          "type": "color",
          "value": "linear-gradient(135deg,#667eea 0%,#764ba2 100%)"
        }
      }
    }
  },
  "version": 0
}
```

等设置同步 API 落地只换存储实现，不改键名。登录凭证永不放 localStorage（[web.md](web.md)）。

### 外壳状态持久化（v2）

窗口、任务栏、桌面图标和 UI 主题由外壳自己的 store 持久化，localStorage 键 **`nastra.windows`**，版本 **2**（旧版本直接丢弃重置，不做迁移猜测）：

```ts
interface PersistedState {
  version: 2;
  desktop: { icons: IconState[]; wallpaper: WallpaperConfig; showIcons: boolean };
  taskbar: { pinned: string[]; order: string[]; position: "left" | "bottom" };
  windows: WindowState[];
  ui: { theme: "light" | "dark" | "system"; wallpaper: WallpaperConfig };
}
```

- `IconState = { id, hidden }`，数组顺序即桌面顺序；默认 5 个内置应用。
- `WindowState = { key, x, y, width, height, minimized, maximized, z, section? }`；`section` 只对设置窗口有意义。
- `taskbar.pinned` / `order` 默认都是 `["files","dashboard","services","logs","settings"]`；`position` 保留字段，v0.6 布局固定为左侧。
- `ui.theme` 默认 `system`；`desktop.wallpaper` / `ui.wallpaper` 镜像当前生效的壁纸配置（可编辑槽位仍在 `nastra.settings`）。
- 不持久化：聚焦窗口（由 URL 决定）、`openModes`、小组件顺序、资源监视器与对话框开合、启动台状态。

## 登录

登录页 `/login`，独立于桌面外壳（没有任务栏、桌面画布）。中间一张卡片，自上而下三段：

1. **用户名 + 密码**：提交 `POST /api/v1/auth/login`，成功后进 `/app/dashboard`。
2. **2FA 验证码**：只有服务端回答 `two_factor_required`（或 `TWO_FACTOR_REQUIRED`）时才出现；`autocomplete="one-time-code"`，可填 TOTP 6 位码或备用码，随下次登录请求带上 `code`。
3. **使用 Passkey**：浏览器不支持 WebAuthn 时按钮禁用并给出提示。点击走 `navigator.credentials.get`（`/api/v1/auth/passkey/authenticate/start|finish`）；用户取消浏览器弹窗只提示「已取消 Passkey 验证」，不算失败。

Passkey 注册（`navigator.credentials.create`）不在登录页，在「设置 → 用户 → Passkey」；2FA 注册也在同一处。登录成功后如果是 2FA 账号，密码和 passkey 两条路径都要补验证码。

## 通知

- **铃铛**：任务栏左下角（与用户头像同一行）；移动端在右上角悬浮胶囊里。未读计数 badge（超过 99 显示 `99+`），无未读时不显示 badge。`aria-expanded` 反映抽屉开合。
- **抽屉**：点击铃铛从右侧滑出全高抽屉（`fixed right-0 top-0 bottom-0 w-80`），带左侧边框与毛玻璃底；`Esc` 或点遮罩关闭。列表项：标题、正文、时间、未读圆点；未读项有「标记已读」。抽屉头部：「全部已读」「清空」「关闭」。
- **数据**：`GET /api/v1/notifications?limit=30` 取第一页；`PATCH /api/v1/notifications/{id}/read`、`POST /api/v1/notifications/read-all`、`DELETE /api/v1/notifications` 后重取列表。是否已读和未读计数以服务端为准。
- **实时**：`GET /api/v1/notifications/stream`（SSE），事件名 `notification.new`，`data` 是单条通知 JSON。收到后插入列表顶部并 +1 未读数；SSE 重连成功时重取一次列表补漏。
- **浏览器通知**：首次加载时若 `Notification.permission === "default"` 请求一次权限；已授权时收到 `notification.new` 同时弹系统通知。拒绝或浏览器不支持不影响站内通知。
- **无后端**：铃铛仍在，抽屉里显示「通知暂不可用」。

## 图标库

选 **lucide-react**。理由：MIT；与 shadcn/ui 同生态，风格一致；ESM 按需 tree-shaking；自带 TS 类型。

替代：Tabler Icons（MIT，线条更细）、Phosphor（粗细可调，但生态不齐）、Heroicons（数量少，覆盖不了服务/日志语义）。

全站规范：桌面图标色块 44px，字形描边 1.8；任务栏、标题栏、菜单 16–20px / 默认描边；正文内联 14px。字形颜色一律 `currentColor`（色块底板上固定白色）。自定义图标 URL 只替换图片本身（设置页预览 32px、其它位置按所在容器尺寸 `object-contain`），尺寸规则不变。
