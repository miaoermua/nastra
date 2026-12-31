# 路线图

每个版本只在上一版可以日常使用后开始。不写日期。

## v0.1 打通链路

- [x] 决定登录方式：独立账号，不用 PAM（见[权限与角色](access.md)）
- [x] Cargo workspace，`nastra-web`、`nastra-agent`、`nastra`
- [x] Turso 数据访问层：迁移、备份、恢复测试
- [x] 登录与初始化码
- [x] 服务：列表、详情、启停
- [x] 日志：查询、实时跟踪、内核日志
- [x] 模块接口：清单、条件检测、进程内与独立进程两种挂载（module-sdk + Unix Socket 代理）
- [x] 一个独立进程的示例模块（nastra-module-hello）
- [x] CI 检查模块依赖方向（scripts/check-dep-direction.py）
- [x] 模块开关与外部服务链接（settings/external-urls）
- [x] Web 桌面外壳：窗口、任务栏、启动器
- [x] 文件：浏览、下载、普通上传（拷贝/移动用 rsync + rename 的方案已定，见[模块与 Provider](modules.md)，实现随存储阶段）
- [x] `platform/` 适配层：系统探测、能力注册表（探针 + 各系统包名）
- [x] deb 包（amd64、arm64）与通用安装脚本
- [x] 官方二进制在 glibc 2.35 基线上构建，CI 检查符号版本（scripts/check-glibc.py + package workflow）
- [x] CI 覆盖正式支持系统，尽力支持系统只做构建检查
- [ ] 性能基线：记录 RSS、CPU、首屏与日志吞吐（脚本已能在真机跑通，首个基线记录在 docs/perf-history.md；固定规格 runner 的正式数字与首屏指标待补）

第一个里程碑：在 Web 和 CLI 里都能重启一个服务，并看到它的日志。

## v0.2 存储

终端、磁盘与 SMART（先只读）、Btrfs 与 ZFS 状态、快照、SMB 与 NFS、同步（rsync 单向，手动触发，见[模块与 Provider](modules.md)）。

同时发布 rpm 包和 Arch 的 PKGBUILD，把“通用第一”兑现到 deb 之外的系统。

## v0.3 维护

系统更新、备份与恢复验证。升级前检查 ZFS 内核模块与新内核是否兼容。

## v0.4 应用

Docker 轻量管理、应用商店（独立仓库）。

## v0.5 虚拟机

libvirt 或 Incus 轻量管理、控制台。

## 不做

- 手机 App 和桌面客户端（独立项目）
- 自建中继或内网穿透服务
- 自己的 Linux 发行版
- 集群与多节点管理
