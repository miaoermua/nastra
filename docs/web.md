# Web 桌面

## 形态

浏览器里的桌面：窗口、任务栏、应用启动器、通知。小屏幕不缩放桌面，改为“应用列表 + 全屏页面”，复用同一套模块页面。

手机 App 和桌面客户端不在本仓库实现。

## 技术栈

| 用途 | 选型 |
|---|---|
| 框架 | React + TypeScript + Vite |
| 样式 | Tailwind CSS + shadcn/ui |
| 服务端数据 | TanStack Query |
| 窗口状态 | Zustand |
| 窗口拖拽缩放 | react-rnd |
| 长列表 | TanStack Virtual |
| 终端 | xterm.js |
| 多语言 | i18next（中文、英文） |
| API 类型 | 由 OpenAPI 生成，不手写 |

## 外壳与模块

- 外壳负责窗口、任务栏、主题、通知。
- 模块只提供页面，不关心自己在哪个窗口里。
- 模块按需加载；后端禁用的模块不显示也不加载。
- 每个窗口有自己的内部路由，同时支持 `/app/logs` 形式的直达地址。

## 目录

```text
web/
  apps/shell/      桌面与小屏外壳
  packages/ui/     公共组件与主题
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
