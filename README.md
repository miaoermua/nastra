# Nastra

面向 agent 时代的个人 nas 开源存算方案

用 Rust 编写的模块化 Linux NAS 桌面。装在你已有的 Linux 上，不接管系统，每个模块都可以关掉或换成别的软件。

> **状态：v0.2 开发中。** 已有可运行的程序与 deb 包；已实现的能力见[功能](docs/features.md)，未完成的计划见[计划](docs/plan.md)。

Nastra = NAS + Strata（层）。

## 它是什么

- **桌面，不是面板**：浏览器里是窗口、任务栏和应用，不是一列菜单加表单。
- **核心不含功能**：文件、容器、虚拟机，连服务和日志都是模块，可以单独安装、禁用，或指向 1Panel、DPanel、PVE 等已有服务。
- **通用第一**：大部分主流 Linux 都能装能用，Debian 13 只是参考平台。发行版差异全部隔离在适配层，核心代码不出现发行版名字。非 systemd 系统不支持；不可变发行版不承诺官方安装包，但可以手动部署。
- **系统是唯一事实来源**：你在命令行里改过的东西，Nastra 照实显示；卸载 Nastra 后系统照常运行。

## 本仓库的范围

| 包含 | 不包含 |
|---|---|
| HTTP API、CLI、Web 桌面 | 手机 App、桌面客户端（各自独立实现，只依赖公开 API） |

## 文档

- [架构](docs/architecture.md)
- [功能](docs/features.md)
- [计划](docs/plan.md)
- [依赖策略](docs/dependencies.md)
- [模块与 Provider](docs/modules.md)
- [API 约定](docs/api.md)
- [任务与事件模型](docs/tasks.md)
- [CLI](docs/cli.md)
- [Web 桌面](docs/web.md)
- [安全模型](docs/security.md)
- [权限与角色](docs/access.md)
- [安装、升级与卸载](docs/setup.md)
- [配置布局](docs/config.md)
- [致谢与参考来源](docs/acknowledgments.md)
- [协作方式](CONTRIBUTING.md)

## 许可证

[GPL-3.0](LICENSE)
