# @nastra/ui

Nastra 的设计系统：设计 token、全局动效、窗口外壳与基础组件。独立于外壳代码，后续可整包抽出复用。

## 使用

```ts
// 样式入口（放在 Tailwind v4 的 @import "tailwindcss" 之后）
import "@nastra/ui/styles.css";

// 组件
import { AppWindow, WindowControls, SidebarNav, navItemClass, Button, Card } from "@nastra/ui";
```

样式分三层：

- `src/tokens.css`：颜色、圆角、阴影、布局常量、动效时长与缓动（`:root` 浅色，`.dark` 深色）。纯 CSS 变量，不依赖 Tailwind。
- `src/motion.css`：keyframes、`nui-interactive` / `nui-pressable` / `nui-anim-*` 动效类，以及 `prefers-reduced-motion` 归零规则。
- `src/styles.css`：组件样式（`nui-window*`、`nui-taskbar`、`nui-nav*` 等）与 Tailwind v4 `@theme inline` 映射（`bg-nui-surface`、`rounded-nui-lg`、`shadow-nui-window`、`ease-nui-standard` …）。

## 规则速查

- **同心圆角**：内圆角 = 外圆角 − 间距。窗口 18px，内缩 6px，主面板 12px（`--nastra-radius-window`、`--nastra-window-inset`、`--nastra-radius-panel`）；导航项 / 卡片 10px，控件 8px，小标签 6px。
- **固定任务栏**：`--nastra-taskbar-width: 72px`，任何桌面视口宽度都不变，不随屏幕放大。
- **窗口**：chrome 容器分左右两列——左侧可选 sidebar（通高 168px，顶部窗口控制区 + 导航，可折叠）；右侧 main 列顶部是 40px 应用头部（图标 + 应用名 + 操作按钮，无下边框线），下方是内缩 6px 的圆角 12px 主面板。应用名 / 图标 / 折叠 sidebar 按钮都在 main 头部，不在 sidebar 安全区里。
- **窗口模式**：`classic`（窗口按钮组在应用头部右侧）与 `modern`（红黄绿控制点在左侧：有 sidebar 时在 sidebar 顶部，否则在应用头部）共用同一套 token 和组件，仅窗口控制位置/样式不同；由调用方传入 `AppWindow.mode` / `WindowControls.variant`。
- **动效**：`instant 80ms / fast 120ms / base 180ms / slow 240ms / slower 320ms`；`standard`、`emphasized`、`decelerate`、`accelerate(exit)`。进入用 `nui-anim-*`（`backwards` 填充，不压住后续状态过渡），交互反馈用 `nui-interactive`。

## 组件

- `AppWindow`、`WindowControls`、`SidebarNav`、`navItemClass`
- `Button`、`Card` / `CardHeader` / `CardBody`、`Badge`、`Switch`、`ContextMenu`

更完整的设计决策见仓库 `docs/design.md` 的「设计系统（@nastra/ui）」一节。
