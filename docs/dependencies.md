# 依赖策略

Linux 上已有成熟实现的，直接用。只自己写 Nastra 独有的部分。

## 选择顺序

1. **系统自带的接口**：systemd D-Bus、journald、内核接口。
2. **发行版仓库里的成熟工具**，且有机器可读的输出（JSON 或固定格式）。
3. **维护活跃的 Rust crate 或 npm 包。**
4. **自己写。** 前三项都不合适时才考虑，并在 PR 中说明原因。

## 用现成的

| 能力 | 使用 | 不做 |
|---|---|---|
| 服务管理 | systemd D-Bus（zbus） | 解析 `systemctl` 的文本输出 |
| 日志 | `journalctl -o json` | 自建日志存储和索引 |
| 长任务 | `systemd-run` | 自己写守护进程管理 |
| 磁盘信息 | `lsblk --json`、`findmnt --json`、`smartctl --json` | 自己解析 SMART |
| CPU 调频 | cpufreq sysfs（内核接口，与 `cpupower` 等价） | 自写 MSR 驱动或直接调 cpupower 文本输出 |
| 磁盘休眠 / 唤醒探测 | `smartctl -n standby`（探测不唤醒）、`smartctl -s standby,now`（立即休眠） | 自己发 ATA PASS-THROUGH 命令 |
| 挂载与卸载 | util-linux `mount`/`umount`，`findmnt` 校验 | 自己调用 mount(2) 系统调用 |
| 文件系统 | `btrfs`、`zfs`、`zpool` 命令 | 直接调用 ioctl |
| 定时快照与保留策略 | snapper（Btrfs）、sanoid（ZFS） | 自己写调度和清理 |
| 共享 | Samba、内核 NFS | 自己实现协议 |
| 系统更新 | 各系统自带的包管理器（apt、dnf、pacman、zypper），由 `platform/` 统一 | 自己解析软件源 |
| 备份 | restic | 自定义备份格式 |
| 容器 | Docker API（bollard）、`docker compose` | 自己解析 Compose |
| 虚拟机 | libvirt 或 Incus | 直接管理 QEMU |
| 证书 | 内置设备 CA + 自签叶证书（自动续签）、支持导入证书 | 自己实现 ACME |
| 远程访问 | Tailscale、WireGuard | 自建中继 |

## 自己写

- 桌面外壳与窗口体验
- 模块与 Provider 机制
- `nastra-web` 与 `nastra-agent` 的权限边界
- 统一的 API 和 CLI

## 主要 crate

v0.1 实际使用：axum、tokio、tower、tower-http、turso（锁 0.8.4）、zbus、serde、serde_json、clap、tracing、thiserror、argon2、sha2、uuid、toml、sysinfo、rpassword、cargo-zigbuild（交叉构建）。备份归档用 tar + zstd（`zstd-sys` 自带 C 源码，随工作区一起交叉编译）。

utoipa（OpenAPI 生成）、rustls、rust-embed、bollard 随对应能力引入，见上面各节。

密码哈希、TLS、会话令牌的随机数一律使用现成库，不自己实现。

## 打包

一个二进制，多种打包格式。发行版差异只体现在元数据里。

| 格式 | 覆盖 | 阶段 |
|---|---|---|
| deb | Debian、Ubuntu 及衍生版 | v0.1 |
| 通用安装脚本 | 其他发行版：检测系统与架构、下载官方二进制、校验签名、装到约定目录、写 systemd unit | v0.1 |
| rpm | Fedora、openSUSE、AlmaLinux / Rocky | v0.2 |
| AUR PKGBUILD | Arch（官方提供源码与 PKGBUILD，社区维护上传） | v0.2 |

安装脚本不是第三套实现：它复用同一套目录约定、systemd unit 和升级逻辑，只是不走包管理器。校验 SHA-256 和发布签名，不只看 HTTPS；检测不通过就停下并说明原因，不擅自改系统。

deb 和 rpm 共享同一组二进制、配置、unit 和目录，差别只在打包元数据和依赖声明，不为 rpm 单独维护一套运行时。

不做 Flatpak 和 AppImage：它们把程序关进沙箱，而 Nastra 要管理系统服务和磁盘，沙箱等于自断能力。

## 系统依赖怎么装

只硬依赖 systemd，其余按能力分级，包名按当前发行版写（同一个能力在不同系统名字不同，映射见 `platform/`）：

| 级别 | 内容 |
|---|---|
| Depends | systemd |
| Recommends | smartmontools |
| Suggests | btrfs-progs、zfsutils-linux、samba、nfs-kernel-server、snapper、sanoid、restic、docker |

缺少依赖时，对应模块显示为 `unavailable`，并告诉用户缺哪个包——名字由 `platform/` 按当前系统解析，不把清单里的能力名直接甩给用户。Nastra 不会自动安装依赖。

## 数据库：Turso

使用 [Turso Database](https://github.com/tursodatabase/turso)：纯 Rust、兼容 SQLite 文件格式，免去 C 工具链。它还没到 1.0（2026-12-31 稳定版为 0.8.4，另有 0.9.0 预发布版），官方建议保留独立备份。因此：

1. 锁定精确版本，只用稳定版，升级单独提 PR。
2. 不使用实验性功能和 Turso 专有语法，保证随时能换回 SQLite。
3. SQL 只写在数据访问层，其他代码不直接接触数据库。
4. 同一时间只有一个进程打开数据库：平时是 `nastra-web`，停止后才能用 `nastra admin`。运行时不要用 `sqlite3` 命令打开它，Turso 不支持两者同时访问。
5. 每次迁移前和每天各备份一次，并验证备份能打开。
6. 库里只存 Nastra 自己的配置和任务记录。数据库损坏不影响系统和用户文件。

## 已决定的账号方案

登录使用 **Nastra 独立账号**，不用 PAM：密码用 argon2id 哈希，账号存在 Nastra 数据库里。PAM 会把系统密码暴露给网络登录入口，且各发行版 PAM 栈差异大。PAM 保留为未来可选项，不进入 v0.1 依赖。详见[权限与角色](access.md)。
