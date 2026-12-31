# 设计规范

> 当前版本：v0.3（新增「壁纸与桌面装饰」）。

外壳与模块页面的交互规则。实现约束见 [Web 桌面](web.md)，模块前端形态见[模块与 Provider](modules.md)，本篇只定决策。

## 地址与路由

- 全局地址只有一种：`/app/<module>`，URL 是唯一事实来源。
- 设置是唯一带路径分段的模块：`/app/settings/<section>`，`section` 取 `overview`／`storage`／`network`／`users`／`apps`／`desktop`，顺序固定（见「设置」）。
- 登录页独立于桌面：`/login`。
- 模块内部状态放**查询参数**，不做路径分段：日志筛选 `/app/logs?unit=ssh&severity=4`，文件路径 `/app/files?path=/photos`。参数微调用 `replace`，不撑爆历史。
- **刷新**：按 URL 重建窗口状态并重新拉数据；窗口位置不持久化，刷新后回默认布局。
- **分享**：URL 自包含，发出去就是那个视图。设置节也一样，`/app/settings/network` 打开就是网络页。
- **后退**：窗口切换进历史；参数微调不进。
- 小屏：同一套 URL，外壳换成「应用列表 + 全屏页面」，列表项就是桌面图标，模块页面本身不变。

## 打开方式：嵌入 vs 新标签页

每个桌面应用支持两种打开方式，图标右键菜单里选择，选择结果按图标记住（`openMode: "window" | "tab"`，本会话有效）：

| 方式 | 行为 | 默认 |
|---|---|---|
| **嵌入**（window） | 在壳子窗口里渲染模块页 | 官方模块默认 |
| **新标签页**（tab） | `window.open` 打开直达地址 `/app/<module>` | 外部服务默认 |

嵌入的内部实现分两种，由模块类型决定，用户不感知：

- **官方 React 模块**：直接在窗口里渲染组件，不走 iframe——同源、无隔离需求，iframe 只会浪费内存（性能预算见[架构](architecture.md)）。
- **第三方 HTML 模块**：沙箱 iframe 加载模块页 URL，经 `postMessage` 与外壳通信（[modules.md](modules.md) 的既定约定）。

### 沙箱 iframe 的 sandbox 属性

第三方模块的 iframe 只给这三项：

```html
<iframe sandbox="allow-scripts allow-forms allow-popups" …>
```

- **不给 `allow-same-origin`**：给了就等于让第三方脚本读写外壳的存储和 Cookie，沙箱形同虚设。
- 不给 `allow-top-navigation`：模块页不能把整个桌面顶掉。
- 通信只走 `postMessage`，外壳校验 `event.origin` 后转发，不暴露 Nastra 的 API 令牌。

### 登录态

- 新标签页与嵌入窗口打开的都是**同源地址**，HttpOnly Cookie 自动携带，不需要传递凭证。
- 第三方模块 iframe 是跨源文档，拿不到 Nastra 的 Cookie 也不该拿到；模块需要什么身份，由外壳通过 `postMessage` 按最小权限下发短时令牌。
- **外部服务链接**（Provider 为 external 的模块）不属于嵌入式模块：它有自己的登录体系，默认新标签页打开，永不 iframe——既不共享登录态，也不受 Nastra 的 CSP 管辖。

### 嵌入被拒绝时的回退

第三方页面可能带 `X-Frame-Options` 或 CSP `frame-ancestors` 拒绝嵌入。浏览器不会告诉外壳原因，所以：

- 外壳给嵌入加载设超时；超时或加载失败时，窗口内显示占位提示「该服务禁止嵌入」+ 一个**「在新标签页打开」**按钮。
- 用户点按钮即切换到 tab 方式并记住选择。
- 后端如果知道某服务不可嵌入（探测响应头），直接在模块数据里标记，前端提前显示提示而不是等超时。

## 桌面图标

- 网格：单元 96px，间距 20px，从左上角排。
- 图标字形 48px，标签在下方，超长截断。
- 图标对应**已启用模块**（`active`/`external`/`degraded`）；拿不到模块列表时回退显示全部，保证无后端可用。
- 单击选中，双击按 `openMode` 打开；`Enter` 打开选中项。
- 键盘：方向键循环选中，`Esc` 取消选中。
- 拖拽排序，仅本会话有效；默认顺序 = 模块列表顺序。
- **自定义图标**：图标先找 `settings.desktop.customIcons[appId]`，有 URL 就渲染图片（48px，`object-fit: contain`，`draggable=false`），没设置或加载失败就回落到 lucide 图标。侧边栏的同一应用图标同样优先用自定义 URL。设置在「设置 → 应用 → 桌面快捷方式」里改（见「设置」）。

## 右键菜单

组件：`packages/ui` 手写 `ContextMenu`（定位、点外关闭、`Esc`）。暂不值得引入 Radix。

| 位置 | 菜单项 |
|---|---|
| 桌面空白处 | 刷新模块列表 · 更换壁纸 · 资源监视器 · 设置 |
| 桌面图标 | 打开 · **嵌入打开** · **在新标签页打开** · 关闭该窗口（若已打开） · 从桌面隐藏 |
| 窗口标题栏 | 最小化 · 关闭 |
| 任务栏条目 | 恢复/最小化 · 关闭 |
| 任务栏空白处 | 资源监视器 · 设置 |

「嵌入打开」「在新标签页打开」都会把选择记到该图标的 `openMode`。「更换壁纸」打开设置窗口并跳到 `/app/settings/desktop`。

## 顶栏

- 桌面主区顶部一条 36px 细条，仅右侧放通知铃铛，其余留空。
- 它属于外壳，不属于任何窗口；窗口在它下面渲染。
- 小屏时并入「应用列表 + 全屏页面」的列表页顶条。

## 小组件

- 定义：桌面上**常驻的只读小卡片**，只展示数据，不管理窗口、不可关闭。
- 首批：系统信息（`GET /api/v1/system`）、模块状态（`GET /api/v1/modules` 的状态徽标）。
- 布局：桌面右侧独立一列，固定宽度，纵向堆叠。
- **独立开关**：每个小组件一个开关，持久化在 `settings.widgets.enabled[]`（元素为 widget id，`system`、`modules`，默认全部启用），在「设置 → 应用 → 小组件」里切换。桌面只渲染启用项；全部关闭时整列不显示。开关读写客户端设置存储（见「设置 → 客户端设置与持久化」）。
- 移动：拖到另一个组件上交换位置，本会话有效。缩放 v0.1 不做。
- 和窗口的关系：小组件不是窗口，不进任务栏，窗口开关不影响它。

## 壁纸与桌面装饰

壁纸是外壳最底层的一个不可交互图层（`pointer-events: none`、`aria-hidden`），盖在页面背景之上、所有窗口和桌面图标之下。默认壁纸是 **Bing 每日**，也可换成用户图片／视频、纯色或渐变、以及 Canvas 粒子的动态装饰。

| 壁纸源 | 行为 | 备注 |
|--------|------|------|
| **Bing 每日** | **默认**。启动时拉取 `https://cn.bing.com/HPImageArchive.aspx?format=js&idx=0&n=1`，下载 1920x1080 图片缓存到 `/var/lib/nastra/wallpapers/bing-<date>.jpg`，每日 04:00 自动更新 | 可选 3840x2160（Bing 的 UHD 图，缓存为 `bing-<date>-uhd.jpg`，在设置页手动刷新时抓取）；版权信息随图存进 `bing-<date>.json`；失败回落纯色；缓存 7 天自动清理 |
| **用户上传图片** | 拖拽或选择文件（jpg/png/webp/avif），预览、fit 选择（`cover`／`contain`／`fill`／`tile`／`center`），存到 `/var/lib/nastra/wallpapers/user-<uuid>.<ext>` | 单文件 ≤ 50MB；格式按文件头识别，不看扩展名 |
| **用户上传视频** | 支持 mp4/webm/ogv，静音循环播放、可选封面帧、fit 选择，存到 `/var/lib/nastra/wallpapers/user-<uuid>.<ext>` | 单文件 ≤ 200MB；服务端用 ffmpeg 抓一帧作 poster（`user-<uuid>.poster.jpg`），没有 ffmpeg 时无 poster 但不影响播放；离开视口自动暂停以省电 |
| **纯色／渐变** | 颜色选择器、CSS gradient 字符串，配置形如 `{ type: "color", value: "linear-gradient(135deg,#667eea 0%,#764ba2 100%)" }` | 零依赖、秒切；纯色与渐变是同一个 `color` 类型的两种编辑方式 |
| **动态装饰** | Canvas 2D 粒子：`snow`／`blossom`／`ginkgo`／`maple`／`redPaper`，可配 `intensity`（密度倍率）、`color`（`auto` 或任意 CSS 颜色）、`speed`（速度倍率），可关闭，`backdrop` 是画布下方的 CSS 背景 | Canvas 2D，纯矢量绘制不加载图片；`intensity`／`speed` 取 0.2–3；`prefers-reduced-motion` 下不启动动画 |
| **主题联动** | 浅／深色模式各自可独立设置壁纸源与参数，跟随系统主题自动切换 | `settings.desktop.wallpaper.light` / `.dark`；系统主题变化（`prefers-color-scheme`）时立即换成对应槽位的配置 |

- **失败回落**：Bing 当天没有缓存（首次启动还没抓到、或抓取失败）时，桌面回落到纯色（浅色 `#e7e5e4`、深色 `#1c1917`），并在后台继续轮询直到缓存就绪；上传的图片／视频地址失效时同样回落纯色。
- **图片／视频的 fit**：`cover`／`contain`／`fill` 直接映射到 `<img>` / `<video>` 的 `object-fit`；`tile`（平铺）和 `center`（原始尺寸居中）用 CSS `background-image` 实现。
- **视频播放**：`<video autoPlay loop muted playsInline poster={…}>`；用 `IntersectionObserver` 监听视频是否在视口内——离开视口暂停、回到视口恢复播放，页面切到后台也暂停。
- **层级与可读性**：壁纸层只在最底部；窗口内容区保持不透明底色，桌面图标与小组件直接叠在壁纸上。
- **设置入口**：设置页「应用」下的「桌面」一节（`/app/settings/desktop`）；桌面空白处右键菜单「更换壁纸」直达该页。
- **持久化**：壁纸配置属于客户端设置存储的 `settings.desktop.wallpaper`（见「设置 → 客户端设置与持久化」）；上传的文件本身存服务端目录，配置里只记 URL。
- **接口**：Bing 信息与手动刷新、文件服务、上传见 [api.md](api.md)「壁纸」。

### 壁纸设置页

- 左侧二级导航第 6 节「桌面」，内容区分两栏：**浅色模式** 与 **深色模式**，每栏是一套完整的壁纸来源编辑器（主题联动就是两栏各自独立配置）。
- 来源单选：Bing 每日／图片／视频／纯色／渐变／动态装饰。
- **Bing**：显示当前缓存图片缩略图、标题与版权信息、缓存日期；分辨率下拉（1920x1080／3840x2160）与「立即刷新」按钮。
- **图片／视频**：拖拽区 + 文件选择；上传前在客户端校验格式与大小，服务端再校验一次；成功后显示预览与文件名，fit 下拉切换即时生效。
- **纯色／渐变**：预设色板 + 原生颜色选择器 + CSS 值输入框；渐变模式另给预设渐变按钮与预览条。
- **动态装饰**：启用开关、效果下拉、密度／速度滑块、粒子颜色（跟随主题或自定义）、底部背景 CSS 输入框与预览条。
- 所有修改写入 `settings.desktop.wallpaper.<slot>` 后立即生效，无「保存」按钮；切换来源时用该来源的默认配置替换当前槽位。

## 资源监视器

资源监视器（v0.2 之前叫「任务管理器」，已重命名）是主机资源的只读视图，同时保留窗口与 Job 列表。

- **入口**：任务栏右侧按钮、桌面空白处菜单、任务栏空白处菜单。文案统一为「资源监视器」（英文 Resource monitor），图标 lucide `Activity`（面板标题与「资源」分页用 `Cpu`）。
- **形态**：右侧抽屉，宽 42rem；不是窗口，不进任务栏条目标签，不占地址；打开时盖在桌面和窗口之上，`Esc`/点遮罩/关闭按钮关闭。窗口管理、右键菜单和其他窗口一致。
- **分页**：「资源」（默认）与「任务与窗口」。

### 资源分页

- **时间序列图**：CPU 使用率、内存使用率各一张折线图（0–100% 纵轴，中点有参考线），只画最近 60 个采样点（2 秒一次 = 2 分钟）。内存使用率 = `used_bytes / total_bytes`。
- **摘要行**：已用／总内存、1/5/15 分钟负载、进程总数。
- **进程树**：后端返回平铺进程列表，前端按 `ppid` 建树；父进程不在快照里（内核线程、父进程刚退出）的作为根节点，不丢进程。
  - 字段：`pid`、`ppid`、`name`、`user`、`cpu_percent`、`memory_bytes`、`state`。
  - **可排序**：CPU、内存、PID、名称，排序作用于每一层兄弟节点（树的每一级都按同一键排）。
  - **可搜索**：匹配进程名、用户、PID（不区分大小写）；保留命中节点的祖先以维持树结构，搜索时强制展开，清空搜索恢复折叠状态。
  - **可展开折叠**：有子节点的行显示箭头，折叠状态只在本次打开期间有效，不持久化。
- **采样来源**：服务端 `GET /api/v1/system/resources` 采集 `ps`（或等价读取 `/proc`、cgroup 统计，单位 `systemd-cgtop` 的格式见接口）得到快照；前端每 2 秒轮询一次。v0.2 只做轮询，SSE 推送需要时再加。面板关闭即停止轮询、abort 未完成请求并释放定时器（[web.md](web.md) 约束）；再次打开从空历史开始。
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
| 6 | 桌面 | `/app/settings/desktop` | 壁纸与桌面装饰（见「壁纸与桌面装饰」）：Bing 每日／图片／视频／纯色／渐变／动态装饰，浅色与深色模式分栏配置 |

- **布局**：左侧二级导航（`sticky`，宽约 9rem，图标 + 文案，当前节高亮，`aria-current="page"`），右侧内容区纵向堆叠卡片。每张卡片有标题、可选说明和表格／列表；等待中、失败、空三种状态各自有固定文案。
- **懒加载**：每节一个页面组件，各自一个 chunk，只加载当前节。无 `section` 或节名不认识时重定向到 `/app/settings/overview`。
- **URL 优先**：切换节只改路径（React Router `Link`），不新增窗口；刷新/分享按 URL 复原。
- **网络节不做 DDNS**：动态域名交给专门的工具或在路由器上做。网络节只展示接口、防火墙、证书、代理，不留 DDNS 占位。这是明确决定。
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
- **桌面快捷方式**：每个内置应用和外部应用一行——32px 图标预览、名称、自定义 icon URL 输入框（实时预览）、「恢复默认」、开关。输入即写入 `settings.desktop.customIcons[appId]`，清空或恢复默认即删除该键、图标回落 lucide。外壳内置、没有模块条目的应用（概览）开关恒为开且禁用。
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

公共文案在 `settings.common.*`，节名在 `settings.nav.*`。登录页在 `login.*`，通知在 `notifications.*`，资源监视器在 `resourcemonitor.*`。

### 客户端设置与持久化

界面自己维护的三类值放在客户端设置存储（由设置模块导出、外壳消费）：

- `settings.widgets.enabled[]`：启用的小组件 id。
- `settings.desktop.customIcons[appId] = url`：桌面图标的自定义 URL。
- `settings.desktop.wallpaper.light` / `.dark`：浅色、深色模式下各自的壁纸配置（见「壁纸与桌面装饰」）。默认两栏都是 `{ "type": "bing", "resolution": "1920x1080" }`。

v0.2 存在 localStorage，键 `nastra.settings`，由 zustand persist 包装成 `{ "state": { "widgets": ..., "desktop": ... }, "version": 0 }`；`state` 里的字段名与服务端 `settings.*` 命名空间一致：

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

## 登录

登录页 `/login`，独立于桌面外壳（没有侧边栏、任务栏、顶栏）。中间一张卡片，自上而下三段：

1. **用户名 + 密码**：提交 `POST /api/v1/auth/login`，成功后进 `/app/dashboard`。
2. **2FA 验证码**：只有服务端回答 `two_factor_required`（或 `TWO_FACTOR_REQUIRED`）时才出现；`autocomplete="one-time-code"`，可填 TOTP 6 位码或备用码，随下次登录请求带上 `code`。
3. **使用 Passkey**：浏览器不支持 WebAuthn 时按钮禁用并给出提示。点击走 `navigator.credentials.get`（`/api/v1/auth/passkey/authenticate/start|finish`）；用户取消浏览器弹窗只提示「已取消 Passkey 验证」，不算失败。

Passkey 注册（`navigator.credentials.create`）不在登录页，在「设置 → 用户 → Passkey」；2FA 注册也在同一处。登录成功后如果是 2FA 账号，密码和 passkey 两条路径都要补验证码。

## 通知

- **铃铛**：顶栏右端，未读计数 badge（超过 99 显示 `99+`），无未读时不显示 badge。`aria-expanded` 反映抽屉开合。
- **抽屉**：点铃铛向右上展开，宽 20rem，最大高 70vh；`Esc` 或点外部关闭。列表项：标题、正文、时间、未读圆点；未读项有「标记已读」。抽屉头部：「全部已读」「清空」「关闭」。
- **数据**：`GET /api/v1/notifications?limit=30` 取第一页；`PATCH /api/v1/notifications/{id}/read`、`POST /api/v1/notifications/read-all`、`DELETE /api/v1/notifications` 后重取列表。是否已读和未读计数以服务端为准。
- **实时**：`GET /api/v1/notifications/stream`（SSE），事件名 `notification.new`，`data` 是单条通知 JSON。收到后插入列表顶部并 +1 未读数；SSE 重连成功时重取一次列表补漏。
- **浏览器通知**：首次加载时若 `Notification.permission === "default"` 请求一次权限；已授权时收到 `notification.new` 同时弹系统通知。拒绝或浏览器不支持不影响站内通知。
- **无后端**：铃铛仍在，抽屉里显示「通知暂不可用」。

## 图标库

选 **lucide-react**。理由：MIT；与 shadcn/ui 同生态，风格一致；ESM 按需 tree-shaking；自带 TS 类型。

替代：Tabler Icons（MIT，线条更细）、Phosphor（粗细可调，但生态不齐）、Heroicons（数量少，覆盖不了服务/日志语义）。

全站规范：桌面图标 48px / 描边 1.5；任务栏、标题栏、菜单 16–20px / 默认描边；正文内联 14px。颜色一律 `currentColor`。自定义图标 URL 只替换图片本身（32px 预览、桌面 48px，`object-contain`），尺寸规则不变。

## 窗口

- 停靠式：占满主区域，顶部标题栏。浮动拖拽缩放（react-rnd）后续加。窗口内容区底色不透明，壁纸只在窗口未覆盖的区域可见。
- 标题栏：图标 + 标题 + 最小化 + 关闭。
- 任务栏：运行中窗口列表，点击切换最小化/恢复，`×` 关闭；右侧资源监视器按钮。
- 顶栏右侧通知铃铛（见「通知」）。
- 关闭最后一个窗口回到桌面，URL 不变，刷新时才重开。
