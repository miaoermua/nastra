# Web 桌面

## 形态

浏览器里的桌面：窗口、任务栏、桌面图标、小组件、资源监视器、欢迎中心、通知。小屏幕不缩放桌面，改为“应用列表 + 全屏页面”，复用同一套模块页面。

地址、打开方式、菜单、小组件、资源监视器与欢迎中心的具体规则见[设计规范](design.md)。

手机 App 和桌面客户端不在本仓库实现。

## 技术栈

| 用途 | 选型 |
|---|---|
| 框架 | React + TypeScript + Vite |
| 样式 | Tailwind CSS v4 + `@nastra/ui` 设计系统（token、动效、窗口/面板组件，样式入口 `packages/ui/src/styles.css`） |
| 服务端数据 | TanStack Query |
| 窗口状态 | Zustand |
| 多语言 | i18next（中文、英文） |
| API 客户端 | `@nastra/api`，类型与 `docs/api.md` 对齐，含全量错误码解析（`errors.ts`） |
| 操作反馈 | sonner（成功／失败 toast，由 `@nastra/ui` 导出，外壳挂载 `<Toaster />`） |
| 加载与错误状态 | `@nastra/ui` 的 `LoadingState` / `ErrorState` / `EmptyState`，文案由外壳 `StateTranslatorProvider` 注入 |

sonner 目前保持默认外观，不接设计系统 token 与深浅主题，样式统一以后再考虑。窗口拖拽缩放目前是外壳内置实现，暂未引入 react-rnd；长列表虚拟化（TanStack Virtual）和终端（xterm.js）随对应模块需要再引入。

## 外壳与模块

- 外壳负责窗口、任务栏、桌面图标、小组件、资源监视器、欢迎中心、主题、通知。
- 模块只提供页面，不关心自己在哪个窗口里。
- 模块按需加载；后端禁用的模块不显示也不加载。
- 每个窗口有自己的内部路由，同时支持 `/app/logs` 形式的直达地址；模块内部状态走查询参数。
- 官方模块在窗口内直接渲染；第三方 HTML 模块用沙箱 iframe + `postMessage`，见[设计规范](design.md)。

## 目录

```text
web/
  apps/shell/      桌面与小屏外壳
  packages/ui/     @nastra/ui 设计系统：tokens / motion / 窗口与基础组件
  packages/api/    生成的 API 客户端
  modules/         services、logs、files、settings
```

## 约束

- 日志窗口只保留最近 5000 行。
- 登录凭证不放 localStorage。
- 外部服务默认在新标签页打开。
- 所有操作都能用键盘完成。
- 首屏不等模块初始化：先出桌面框架，再异步取模块列表和状态。单个模块加载失败不阻塞首屏，也不拖垮桌面。
- 窗口关闭时释放订阅、事件监听和定时器，不留后台轮询。
