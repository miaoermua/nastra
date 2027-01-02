# 功能

当前版本（0.2.x）代码里已经落地的能力。尚未实现或未完成的部分见 [计划](plan.md)；接口细节见 [API](api.md)，界面规则见 [设计规范](design.md)。

## 认证、用户与权限

- 独立账号体系（不依赖 PAM）；空库首次启动生成一次性初始化码，登录页支持填写初始化码创建管理员并立即登录
- 会话登录、退出、会话列表与吊销；登录记录 user agent 与最近活动
- Passkey（WebAuthn）与 2FA（TOTP，含备用码）
- RBAC：权限目录（`<domain>.<resource>.<action>`）、角色 CRUD、多角色绑定、`super_admin`、预置角色（admin / user / viewer）、有效权限查询、权限变更审计落库（`permission_audit` 表 + `/api/v1/audit/permissions`）
- 设备令牌（`/api/v1/auth/tokens`）与 CLI 登录凭据（`~/.config/nastra/`，权限 0600）
- MCP 端点（`/mcp`，内嵌在 `nastra-web` 里，streamable HTTP）：只认设备令牌 Bearer，要求权限 `mcp.tools.invoke`，无 OAuth / 无 Cookie / 不校验 CSRF；工具 `format_plan` / `format_apply` 与 REST 共用同一份实现，`confirmed=true` 不作为授权凭证，服务端仍独立复核权限、计划指纹与二次确认

## 桌面外壳与交互

- Web 桌面：左侧竖向任务栏（窗口列表、固定应用、启动器、通知、用户菜单）+ 右侧桌面画布 + 居中启动台
- 浮动窗口管理器：拖拽、缩放、最大化 / 还原、最小化、窗口级联；移动端（<768px）单窗聚焦与最大化切换
- 桌面图标固定 96×96 网格、多列横向滚动、指针拖拽重排、桌面/任务栏右键菜单、自定义图标 URL
- 桌面小组件：运行状态、网络吞吐、磁盘 IO、存储空间进度、系统信息、模块状态（可在设置里开关）
- 壁纸：Bing 每日（1920x1080 / 3840x2160，每日 04:00 自动更新，手动刷新）、自定义图片 URL 或上传、视频 URL 或上传（静音循环、离开视口暂停）；单一配置同时用于浅色与深色，自动回落纯色
- 通知中心：铃铛抽屉、未读计数、SSE 实时推送、标记已读 / 全部已读 / 清空，带站内链接
- 主题与外观：浅色 / 深色 / 跟随系统、窗口模式（经典 / 现代）、中英文即时切换、布局重置
- `@nastra/ui` 组件库：Button、Card、Badge、Switch、Table、Tabs、Modal、ConfirmDialog、Menu、DropdownMenu、ContextMenu、toast 等，含键盘导航、焦点管理、暗色主题与滚动隔离

## 设置各节

- **概览**：系统摘要卡片、版本与状态信息
- **系统**：备份管理——自动备份开关、每日备份时间（本地时间 `HH:MM`）、立即备份、备份归档列表（类型／创建时间／大小）与下载、删除
- **存储**：
  - 磁盘列表与 SMART 摘要（健康、温度、通电时间）、单盘 SMART 详情子页（属性、自检记录、问题列表）
  - 格式化：plan → apply、二次确认、设备指纹、只读/休眠/系统盘/已挂载/容量保护；经 agent 执行
  - 挂载 / 卸载：临时挂载到 `/mnt/<name>`（不写 fstab），plan → apply + 指纹 + `findmnt` 校验与失败补偿
  - 阵列列表（mdadm / zfs，只读展示）、文件系统列表（已挂载 + 未挂载识别）
  - 同步规则（本地目标）与拷贝 / 移动（见下）
- **网络**：接口列表（IPv4 / IPv6 分栏、环回地址折叠、VLAN 子接口过滤）、防火墙规则、证书与 TLS（设备 CA 自动签发）、代理
- **共享**：SMB / NFS 状态查看与启停（走 systemd 单元 + plan/apply；未安装后端显示「未处理」）
- **电源管理**：CPU 调频策略、磁盘休眠策略（由 agent 侧 watcher 执行）、安全重启 / 关机（计划检查清单 + logind）
- **用户**：账号、角色、Passkey / 2FA、会话、设备令牌
- **应用**：模块清单与开关（`unavailable` 禁用）、桌面快捷方式自定义、小组件开关、外部服务地址
- **外观**：语言、主题、窗口模式、壁纸来源 Bing 每日 / 图片 / 视频、布局重置

## 服务、日志与事件

- systemd 服务列表（含 unit 文件、状态）、详情、启停 / 重启（走 agent 白名单）
- 日志：journald 查询、实时跟踪（SSE）、内核日志、按单元过滤、共享 journald 读取
- 全局事件 SSE 与通知 API
- 资源监视器：CPU / 内存 / 磁盘 / 网络快照，进程与任务窗口列表

## 文件、拷贝与同步

- 文件模块：允许根目录列表、目录浏览（分页 / 排序）、流式下载、上传（表单上传 ≤ 4 GiB）
- 路径边界：`openat2` + `RESOLVE_BENEATH`、`PATH_NOT_ALLOWED`；`nastra-files` 辅助进程以目标用户身份运行
- 拷贝 / 移动：同盘移动用 rename，跨盘用 rsync；`POST /api/v1/files/copy`、`POST /api/v1/files/move`，Job 进度
- 同步规则：规则 CRUD、本地目标、plan 先做 `rsync --dry-run --itemize-changes` 摘要，apply 生成 Job；默认不删除目标端多余文件
- 远程同步目标尚未实现（创建 / 执行返回 `501 NOT_IMPLEMENTED`）；定时触发尚未设计，目前只有手动

## 备份与恢复

- 每份备份是一个 `.tar.zst` 归档（tar + zstd），内容包括：`nastra.db`（`VACUUM INTO` 快照，验证后打包）、`/etc/nastra` 配置目录、证书目录（`NASTRA_CERTS_DIR` 或 `/var/lib/nastra/certs`）、`manifest.json`（格式版本、类别、创建时间、Nastra 版本、schema 版本、数据库 sha256、条目清单）
- 归档先写到目标目录内的临时文件再原子重命名，失败的备份不会动到已有备份；数据库快照先重开验证（schema、完整性）再打包
- 保留策略：`backups/daily/` 最近 7 份（含每天自动与手动备份）、`backups/pre-migration/` 最近 10 份、`backups/pre-restore/` 最近 5 份；升级前留下的 `.db` 旧备份同样计入并会被淘汰
- 自动备份：`nastra-web` 内后台任务每 30 秒检查一次设置表里的 `backup.auto_enabled`（默认开）与 `backup.time`（默认 `03:00`，本地时间）；到达当天设定时间且当天（本地日期）还没有每日备份时写一份，每天最多一份；进程在设定时间没运行时，启动后第一次检查补做
- CLI `nastra admin backup [path]`、`nastra admin export <path>`（写 tar.zst 归档）
- CLI `nastra admin restore plan <file>` / `restore apply --yes`：同时支持 `.tar.zst` 归档与旧版纯 `.db` 快照；预检指纹、schema 精确匹配、恢复前自动备份（现在也是完整归档）、原子替换数据库、恢复配置与证书文件、失败换回旧库、健康检查后重启 web
- Web API 与面板：`GET|PUT /api/v1/system/backup-settings`、`GET|POST /api/v1/system/backups`、`GET /api/v1/system/backups/{name}/download`、`DELETE /api/v1/system/backups/{name}`；设置 → 系统 页面管理自动备份开关／时间、立即备份、列表与下载
- 恢复仍只在 CLI 发起（Web 面板只做备份管理，不含恢复）

## 存储现状与已知限制

- 以上「设置 → 存储」的磁盘 / SMART / 格式化 / 挂载能力已实现并部署
- **阵列接口受限**：`/api/v1/storage/arrays` 目前由 `nastra-web`（普通用户 `nastra`）直接调用 `mdadm --detail --scan`，mdadm 要求 root，非 root 安装上列表为空、`storage.mdraid` 能力探针失败
- **SMART 监控在非 root 安装上失效**：后台监控（30 分钟一次、20 秒初始延迟）和多处 SMART 读取同样由 web 直接调用 `smartctl`，会得到 `Permission denied`，已导致每块盘误报 `smart_read_failed` 警告；详情页与摘要拿不到真实属性
- **没有存储空间对象**：不能创建阵列 / 存储空间，不能导入已有文件系统，没有外接设备区域；磁盘表格的「格式化」是唯一的写入口（对整盘裸设备 `wipefs` + `mkfs`）
- **阵列降级 / 盘故障没有监控**：阵列 `state` 原样显示，不解析 `Failed Devices` / 重建进度，也不发通知
- 所有异常处理与存储空间设计都在 [计划](plan.md)

## 特权架构与安全

- `nastra-web` 以普通用户 `nastra` 运行（systemd-sysusers，UID 不硬编码），`nastra-agent` 以 root 运行，两者经 `/run/nastra/agent.sock`（目录 0750、socket 0660、root:nastra-agent）通信；`NASTRA_AGENT_WEB_UID` 由安装时写入真实 UID
- agent 用 `SO_PEERCRED` 校验调用方 UID，协议握手强制（major 版本不匹配直接断开、不执行任何操作），只接受枚举中定义的操作
- 特权操作全部走 agent：systemd 启停（白名单）、挂载 / 卸载、格式化、重启 / 关机、CPU 调频（B8）、磁盘休眠 watcher（B9）；web 不可达 agent 时失败关闭，不本地回退
- 统一校验层：设备身份（符号链接解析、真实块设备、major/minor、mountinfo、holder / swap）、挂载点（`/mnt` 下真实目录、防符号链接逃逸）、文件系统白名单；plan 指纹 + 执行前复核防 TOCTOU
- `nastra-files` 降权助手：受限目录、`openat2`、`--` 与 `-s` 防注入、按目标 UID 运行，不继承 root
- `nastra-web` systemd 沙箱：`NoNewPrivileges`、`ProtectSystem=strict`、`ProtectHome`、`PrivateTmp`、`ReadWritePaths=/var/lib/nastra`，仅保留 `CAP_NET_BIND_SERVICE` 供可选 80/443 TLS 跳转
- 审计：agent 每次操作记审计日志；登录 / 模块启停写 tracing；权限变更落库并可通过 API 查询

## CLI

- `nastra status`、`module list/enable/disable`、`service list/restart`、`logs`
- `nastra login <url>`：登录并创建设备令牌保存到 `~/.config/nastra/`
- `nastra admin reset-password`、`disable-module`、`backup`、`export`、`restore plan/apply`

## 部署与打包

- deb 包（amd64、arm64）与通用安装脚本 `packaging/install.sh`
- systemd 单元：`nastra-web`（User=nastra）、`nastra-agent`（root）、socket 目录权限、`/etc/nastra/agent.env`
- 前端构建为静态文件随 deb 安装到 `/usr/share/nastra/web`，运行时不依赖 Node
- 交叉编译使用 `cargo zigbuild`；前端构建 `pnpm -r build`
- 尚未提供 rpm 包与 Arch PKGBUILD（见 [计划](plan.md)）

## 已知缺口（见计划）

- 存储空间 / 阵列创建 / 导入 / 外接设备、阵列与 SMART 监控修复：见 [计划](plan.md) §1
- 包管理与系统更新（共享底座）：[计划](plan.md) §2
- 面板发起恢复、跨版本恢复、远程与加密备份：§3
- Sync 独立化与安全加固收尾：§4
- 断线 / 关机 / 网络异常反馈与通知规则：§5
- 终端、快照、Btrfs / ZFS 专有状态、rpm / Arch 打包、软件商店、虚拟机：§6
