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
| Web | React + TypeScript + Vite | 纯 SPA，构建产物由打包脚本拷到 `/usr/share/nastra/web` 从磁盘服务，运行时不需要 Node |

## 原则

0. **通用第一。** 大部分主流 Linux 都要能用。核心代码不出现发行版和包管理器的名字：`nastra-web` 和模块只声明能力、展示状态，只有 `platform/` 去调 apt、dnf、pacman、zypper 这些具体东西。
1. **能用现成的就不自己写。** 见[依赖策略](dependencies.md)。
2. **核心不含功能。** 所有功能都是模块，见[模块与 Provider](modules.md)。
3. **系统是唯一事实来源。** 数据库只存用户的意图和 Nastra 自己的配置，不缓存系统状态。
4. **不改用户的配置文件。** 只写 drop-in 或独立的 include 文件，文件头注明来源。
5. **危险操作分两步。** 先返回计划，用户确认后凭计划 ID 执行。
6. **长任务脱离面板进程。** 系统升级等用 `systemd-run` 启动，重启 Nastra 不会中断它们。
7. **磁盘只用稳定标识。** 使用 `/dev/disk/by-id`，不用 `/dev/sdX`。
8. **不强行统一 Btrfs 和 ZFS。** 公共操作走统一接口，差异用能力标记暴露。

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
packaging/      deb、rpm、systemd unit
docs/
```

开始时只建用得到的 crate，不提前建空壳。

## 支持的系统

目标是大部分主流 Linux 都能装能用。同一个二进制跑在所有系统上，差异只出现在 `platform/` 和打包元数据里，核心与模块代码不出现发行版名字。

**判定不靠名字，靠条件**：systemd 是 PID 1；glibc ≥ 2.35；systemd 提供 Nastra 需要的接口（unit 启停、D-Bus、journald 读取）。条件满足就能跑，只是不承诺。不按 systemd 的版本号划线，只看接口在不在。

| 级别 | 系统 | 承诺 |
|---|---|---|
| 正式支持 | Debian 13；Ubuntu 24.04 与 26.04 LTS；Fedora 当前稳定版；openSUSE Leap 当前版 | CI 必测：装、升、卸，web 与 agent 通信，服务启停全部通过才发布 |
| 尽力支持 | Ubuntu 22.04 LTS、Arch、openSUSE Tumbleweed、AlmaLinux / Rocky 9+、Linux Mint 及其他 Debian 衍生版 | 有官方产物或通用安装脚本，核心功能可运行，不阻塞发布 |
| 不支持 | 非 systemd 系统（Alpine、Devuan 等） | 见下 |
| 不承诺原生安装 | 不可变发行版（Silverblue、MicroOS 等） | 见下 |

架构上同等对待 amd64 与 arm64 的只有 Debian 和 Ubuntu，两个架构都是发布阻塞项；其余正式支持系统 amd64 必测、arm64 尽力。构建成功不等于该平台已经正式支持。

不支持与不承诺的理由：

- **非 systemd 系统**：Nastra 的服务、日志、长任务建立在 systemd、journald 和 D-Bus 上。抽掉 systemd 只剩空壳。但服务管理和日志读取都抽成接口，第一版只实现 systemd 与 journald，将来支持别的 init 不需要重写模块层和 Web 层。
- **不可变发行版**：系统目录只读，装不进 `/usr/share/nastra`。不承诺官方安装包，但架构上不排除：提供手动部署文档，`nastra-web` 可以独立部署，`nastra-agent` 必须在宿主机运行。不把整个 Nastra 塞进容器冒充支持——它管的就是宿主机。

构建基线：官方二进制只构建 GNU/Linux glibc 版本，最低 glibc 2.35，在 Ubuntu 22.04 容器里构建以保证向后兼容。CI 用 `readelf --version-info` 检查每个发布产物的符号版本。不做 musl 静态链接——要调 D-Bus 和大量外部命令，静态化收益小而坑多。

## 性能预算

“高性能”必须能量出来，否则只是感觉。下列是 v0.1 的目标值，Docker、虚拟机等外部程序自身的资源不计入。

| 指标 | 目标 | 硬上限 |
|---|---|---|
| `nastra-web` 空闲 RSS | ≤ 80 MiB | 100 MiB |
| `nastra-agent` 空闲 RSS | ≤ 40 MiB | — |
| 10 个窗口的服务端额外内存 | ≤ 20 MiB | — |
| 10 个窗口空闲时的 CPU | ≤ 5% 单核 | — |
| 10 个窗口交互负载时的 CPU | ≤ 25% 单核 | — |
| 桌面首屏可交互（局域网冷缓存） | P95 ≤ 1.5 s | — |
| 200 个 unit 的服务列表 | < 300 ms | — |
| 日志持续吞吐 | 1000 行/秒 | 突发 5000 行/秒 |
| 日志显示延迟 | P95 ≤ 250 ms | P99 ≤ 500 ms |

日志延迟从 agent 收到日志事件算到浏览器处理完，不含 journald 自身的产生延迟。CPU 指固定测试环境下的平均使用率，不是瞬时峰值。

守住数字的节奏：

- **v0.1** 建基线：CI 记录 RSS、CPU、首屏和日志吞吐，只有明显泄漏和无限增长阻塞发布。
- **v0.2** 上门禁：超硬上限、首屏 P95 超标、吞吐不达标即失败，并加长时间运行测试。
- **1.0** 起对外承诺指标，固定硬件与数据集，保留性能历史。

共享 CI runner 的 CPU 和内存波动大，严格门禁跑在固定规格的自托管 runner 上，共享 runner 只做功能性检查。

不为了数字加缓存层：缓存系统状态违反“系统是唯一事实来源”。
