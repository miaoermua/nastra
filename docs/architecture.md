# 架构

## 总览

```text
浏览器        nastra (CLI)       手机 App / 桌面客户端（独立仓库）
   │               │                      │
   └── HTTPS ──────┴── HTTPS / 本机 Socket ┘
                   │
        nastra-web（非 root，axum）
        认证 · 权限 · 任务 · 模块管理 · 静态资源
                   │
                   ├── Turso 数据库（只存 Nastra 自己的配置）
                   ├── 外部服务（1Panel、DPanel、PVE……）
                   │
              Unix Socket
                   │
        nastra-agent（root，只接受白名单操作）
                   │
        systemd · journald · 磁盘 · 包管理器
```

## 组件

| 组件 | 权限 | 职责 |
|---|---|---|
| `nastra-web` | 普通用户 `nastra` | 对外 API、登录、任务、模块管理、提供 Web 静态文件 |
| `nastra-agent` | root | 执行有类型的特权操作，不联网、不访问数据库 |
| `nastra` | 调用者 | 命令行客户端，和 Web 用同一套 API |

## 技术选型

| 用途 | 选型 | 原因 |
|---|---|---|
| HTTP | axum + tokio | 生态成熟 |
| 数据库 | Turso | 纯 Rust，单文件，兼容 SQLite 格式。未到 1.0，使用约束见[依赖策略](dependencies.md) |
| systemd | zbus | 直接走 D-Bus，不解析命令输出 |
| 日志 | `journalctl -o json` | 不引入 libsystemd 绑定 |
| OpenAPI | utoipa | 从代码生成，客户端类型由此导出 |
| CLI | clap | 事实标准 |
| Web | React + TypeScript + Vite | 纯 SPA，构建后嵌入二进制，运行时不需要 Node |

## 原则

0. **能用现成的就不自己写。** 见[依赖策略](dependencies.md)。
1. **核心不含功能。** 所有功能都是模块，见[模块与 Provider](modules.md)。
1. **系统是唯一事实来源。** 数据库只存用户的意图和 Nastra 自己的配置，不缓存系统状态。
2. **不改用户的配置文件。** 只写 drop-in 或独立的 include 文件，文件头注明来源。
3. **危险操作分两步。** 先返回计划，用户确认后凭计划 ID 执行。
4. **长任务脱离面板进程。** 系统升级等用 `systemd-run` 启动，重启 Nastra 不会中断它们。
5. **磁盘只用稳定标识。** 使用 `/dev/disk/by-id`，不用 `/dev/sdX`。
6. **不强行统一 Btrfs 和 ZFS。** 公共操作走统一接口，差异用能力标记暴露。

## 目录

```text
crates/
  protocol/     web 与 agent 之间的请求类型
  core/         认证、任务、事件、模块管理
  module-sdk/   模块接口与清单，模块只依赖它
  modules/      每个模块一个 crate，互不依赖
  platform/     发行版与包管理器适配
  web/          nastra-web
  agent/        nastra-agent
  cli/          nastra
web/            Web 桌面（pnpm workspace）
packaging/      deb、systemd unit
docs/
```

开始时只建用得到的 crate，不提前建空壳。

## 支持的系统

| 级别 | 发行版 | 承诺 |
|---|---|---|
| 核心 | Debian 13（amd64、arm64） | CI 必测，问题阻塞发布 |
| 尽力 | Ubuntu LTS、其他 Debian 衍生版 | 用同一个 deb 包，不保证 |
| 社区 | Fedora、Arch、openSUSE | 接受补丁；差异只能放在 `platform/` |
| 暂不支持 | 不可变发行版、非 systemd 系统 | — |
