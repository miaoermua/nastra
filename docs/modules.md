# 模块与 Provider

## 核心规则

**核心不包含任何 NAS 功能。** 卸掉所有模块后，Nastra 仍能启动、登录、打开空桌面和设置。

- 核心只负责：登录、权限、任务、事件、模块管理、桌面外壳。
- “服务”“日志”“文件”也是普通模块，用的接口和第三方模块相同，没有特权。
- 模块之间不直接依赖。需要协作时通过核心的事件或能力查询，对方不存在时必须能正常降级。
- 核心代码中不出现具体模块的名字。CI 检查 crate 依赖方向，违反则失败。

## 两个概念

- **模块**：用户看到的一项功能，例如“容器”。可以安装、卸载、启用、禁用。
- **Provider**：模块背后的实现，用户选一个。例如“容器”可以选 `docker`（内置）或 `external`（指向 1Panel、DPanel）。

## 一个模块由什么组成

| 部分 | 内容 |
|---|---|
| 清单 | `manifest.toml`：ID、版本、权限、运行条件、窗口、Provider |
| 后端 | 一个 HTTP 路由，挂载在 `/api/v1/modules/<id>/` |
| 前端 | 一个页面，由桌面外壳放进窗口 |

```toml
id = "containers"
version = "0.1.0"
api_version = 1
name = { zh = "容器", en = "Containers" }
permissions = ["containers.read", "containers.write"]
providers = ["docker", "external"]

[[conditions]]
path_exists = "/run/docker.sock"
requires = ["container.docker-api"]

[window]
width = 960
height = 640
```

外部服务模块在清单里声明默认地址，用户可以在设置里覆盖（见 API 的 `settings/external-urls`）：

```toml
id = "1panel"
version = "0.1.0"
api_version = 1
name = { zh = "1Panel", en = "1Panel" }
permissions = []
providers = ["external"]

[external.urls]
internal = "http://192.168.1.10:8080"
external = "https://panel.example.com"
```

条件不满足时模块显示为 `unavailable`，并提示缺少的软件包。

`requires` 写的是**能力名**，不是发行版包名。能力名带命名空间、发行版无关：`container.docker-api`、`storage.btrfs`、`virtualization.libvirt`、`logging.journald`。

能力怎么检测、各系统装哪些包，全部登记在 `platform/` 的能力注册表里：

```toml
[capabilities."container.docker-api"]
probe = { type = "unix-socket", path = "/run/docker.sock" }
packages.debian = ["docker.io"]
packages.fedora = ["docker-ce", "docker-ce-cli", "containerd.io"]
```

三条规则：

- 检测优先用运行时探针（socket、API、命令输出），包是否安装只作参考——装了 `docker.io` 不等于服务在跑、API 能用。
- 一个能力可以由多个包共同提供，所以映射是列表，不是“任选其一”。
- 用户已经装了 Docker、libvirt 或 SMB，直接用。Nastra 不为了启动模块去装软件、起服务或改系统配置。

`platform/` 认不出的能力按“条件不满足”处理，并在提示里说明该发行版还没有映射，接受补丁。

## 两种运行方式，一套接口

模块后端就是一个 HTTP 路由，因此可以有两种挂载方式：

| 方式 | 用于 | 特点 |
|---|---|---|
| 进程内 | 官方基础模块 | 没有进程间开销，省内存 |
| 独立进程 | 大型模块、第三方模块 | HTTP over Unix Socket，由 systemd 按需启动；崩溃不影响核心，可用任何语言编写 |

核心对两者一视同仁，模块可以从前者改成后者而不改 API。v0.1 必须包含一个独立进程的示例模块，用来证明接口可行。

不做动态库插件：Rust 没有稳定 ABI。

## 安装

```text
/usr/share/nastra/modules/<id>/     清单与静态文件（由软件包提供）
/etc/nastra/modules.d/<id>.toml     启用状态与 Provider 选择
/run/nastra/modules/<id>.sock       独立进程模块的 Socket
```

| 软件包 | 内容 |
|---|---|
| `nastra` | 核心，以及设置、服务、日志模块 |
| `nastra-files`、`nastra-storage`、`nastra-containers` …… | 各功能模块，单独安装和卸载 |
| `nastra-full` | 元包，安装全部官方模块 |

## 模块、crate、软件包与前端的对应

一个模块涉及四处，身份统一用清单里的 `id`，不用 crate 名：

| 位置 | 内容 |
|---|---|
| `crates/modules/<name>/` | 模块后端 crate，由自己的软件包发布 |
| 软件包 `nastra-<name>` | 携带该 crate 编译产物与 `/usr/share/nastra/modules/<id>/` 清单 |
| `web/modules/<id>/` | 官方前端页面，目录名就是模块 id |
| `/etc/nastra/modules.d/<id>.toml` | 启用状态与 Provider 选择 |

crate 名允许和 id 不同（例如 crate 叫 `nastra-file-browser`、id 是 `files`），对应关系写在各自软件包的元数据里。文件模块比较特殊：`nastra-files` 软件包同时携带文件模块和它的受限辅助进程，见[安全模型](security.md)的文件访问一节。

## 特权操作

- 官方模块的特权操作定义在各自的协议模块中，由 `nastra-agent` 执行，规则见[安全模型](security.md)。
- 第三方模块不能扩展 `nastra-agent`。需要特权时自带 systemd 服务，由用户安装时自行决定是否信任。

## 前端

- 官方模块：React 页面，按需加载；后端没有该模块时不加载。
- 第三方模块：沙箱 iframe，通过 `postMessage` 与外壳通信。

## 共享

官方模块，`id = "shares"`，设置页里的一节：SMB 与 NFS 两个协议开关。

- **只切换单元**：启用/禁用协议就是 enable/start 或 stop/disable 发行版对应的服务单元（单元名登记在 `platform/` 的共享描述里，是唯一知道单元名的地方）。Nastra 不装包、不改 `smb.conf` 与 `/etc/exports`，共享目录本身由用户配置。
- **未安装后端 = `unmanaged`（未处理）**：能力探针 `sharing.samba` / `sharing.nfs` 报不可用时，界面显示「未处理」徽标和发行版包提示，用户自行安装；这不是错误，状态接口照常返回 200。
- **危险操作走两步**：切换协议必须 plan → apply（见 [API 约定](api.md)的「共享」），指纹取自实时单元状态。
- 状态以系统为准：从 systemd 单元的 active 态推导，不落库。

## 挂载与卸载

官方模块，设置页存储一节的一部分：把块设备临时挂到 `/mnt/<name>`，或把已挂载的文件系统卸下来。

- **只调用现成命令**：挂载与卸载必然走 util-linux 的 `mount`/`umount`，结果用 `findmnt --json` 校验（实现在 `platform/mounts.rs`，命令通过注入的 `CommandRunner` 运行，便于单测）。Nastra 不自己调用 `mount(2)`。
- **不持久化（已记录的决定）**：不写 `/etc/fstab`，挂载是临时的，卸载或重启后消失；要开机自动挂载由用户自己配置 fstab。
- **挂载点策略**：默认 `/mnt/<label>`（标签清洗后为空则用 UUID，再退到设备名），也允许用户在 `/mnt/` 下指定单层名字；目录必须不存在或为空，否则拒绝。
- **未处理 = `unmanaged`**：能力探针 `storage.mount` 报不可用（缺 util-linux），或进程不是 root 且没有 `CAP_SYS_ADMIN` 时，界面显示「未处理」并给出原因（缺命令时附发行版包提示）；这不是错误，状态接口照常返回 200。
- **危险操作走两步**：挂载/卸载必须 plan → apply（见 [API 约定](api.md)的「挂载与卸载」），指纹取自 payload 与实时挂载状态。
- 状态以系统为准：从 `lsblk` 与 `findmnt` 读取，不落库。

## 模块状态

| 状态 | 含义 |
|---|---|
| `unavailable` | 条件不满足，附原因 |
| `disabled` | 用户关闭：不启动任务、不建立连接、桌面不显示 |
| `active` | 由内置 Provider 提供 |
| `external` | 由外部服务提供 |
| `degraded` | 部分可用，附原因 |

## 外部服务的三个接入级别

1. **链接**：保存地址，在新标签页打开。默认级别。
2. **内嵌**：在桌面窗口中显示。目标服务的响应头允许时才可用。
3. **适配**：通过对方 API 读取状态。需要专门写适配器。

每个外部服务可以分别填写内网地址和外网地址。

## 官方模块

| 模块 | 内置实现 | 可替换为 | 阶段 |
|---|---|---|---|
| 设置 | 用户、证书、模块管理、外部地址 | 属于核心 | v0.1 |
| 服务 | systemd | 可禁用 | v0.1 |
| 日志 | journald（系统与内核） | 外部服务 | v0.1 |
| 文件 | 浏览、下载、普通上传 | File Browser、Nextcloud 等 | v0.1 |
| 同步 | rsync（单向同步） | Syncthing 等 | v0.2 |
| 终端 | 映射用户的 shell，默认禁用 | 外部服务 | v0.2 |
| 存储 | 磁盘、SMART、Btrfs/ZFS 状态 | 外部服务 | v0.2 |
| 快照 | Btrfs、ZFS | 外部服务 | v0.2 |
| 共享 | SMB、NFS | 外部服务 | v0.2 |
| 系统更新 | 各系统自带包管理器 | 可禁用 | v0.3 |
| 备份 | restic | 外部服务 | v0.3 |
| 容器 | Docker 轻量管理 | 1Panel、DPanel、Portainer | v0.4 |
| 应用商店 | Compose 模板，Git 仓库作源 | 外部服务 | v0.4 |
| 虚拟机 | libvirt 或 Incus 轻量管理 | PVE | v0.5 |

模块接口在至少三个真实模块（其中一个为独立进程）使用之前不承诺稳定。

## 文件拷贝与移动

文件模块 v0.1 只做浏览、下载、普通上传。拷贝与移动的规则单独定下，实现在存储模块阶段跟进：

- **拷贝用 rsync**，跨目录、跨盘都走它；**同盘移动用 rename(2)**，不经过拷贝。上传、下载、浏览仍由文件模块自己处理。
- **执行位置**：不由 `nastra-web` 直接 fork 子进程，由文件模块的 `nastra-files` 辅助进程以目标 UID 运行，与现有文件访问边界一致（见[安全模型](security.md)）。受允许目录约束：源和目标都必须落在 allowed-dirs 条目内，路径参数以 `--` 分隔和 `-s` 防护，不默认带 `--delete`。
- **长任务**：拷贝包装成 Job，进度事件走 `job.progress`，百分比从 `rsync --info=progress2` 的输出解析，见[任务与事件模型](tasks.md)。
- **能力**：未装 rsync 时能力探针 `storage.rsync` 报不可用，提示用户自行安装，Nastra 不代装。注册表条目：

```toml
[capabilities."storage.rsync"]
probe = { type = "command", name = "rsync" }
packages.debian = ["rsync"]
packages.fedora = ["rsync"]
```

## 同步

独立官方模块，`id = "sync"`，`requires = ["storage.rsync"]`，复用上面文件拷贝的注册表条目：未装 rsync 时报 `unavailable` 并提示安装，Nastra 不代装。

- **方向**：只做单向同步，source → target。target 可以是本地 allowed-dirs 内的目录，也可以是经 ssh 的远端目标；ssh 密钥由管理员提供和管理，不存明文密码。
- **危险操作走两步**：生成计划时执行 `rsync --dry-run --itemize-changes`，向用户展示哪些文件将新增、覆盖、删除；确认后 apply 才真正执行（流程与[任务与事件模型](tasks.md)的计划一致）。默认**不带** `--delete`，要让 target 删除多余文件必须在界面上显式勾选。
- **执行边界**：与文件拷贝相同——在 `nastra-files` 辅助进程里以目标 UID 运行，受 allowed-dirs 约束，路径参数用 `--` 与 `-s` 防注入。
- **任务与进度**：每次同步包成 Job，进度事件走 `job.progress`，百分比从 `rsync --info=progress2` 解析。
- **触发**：v0.2 只做手动触发。调度模型尚未设计（[任务与事件模型](tasks.md)目前没有定时/调度章节），定时同步留待调度模型定稿后加入。
- **记录**：每条同步规则的上次成功时间和结果存数据库，只作意图和历史，不缓存文件状态——系统状态仍以文件为准。
