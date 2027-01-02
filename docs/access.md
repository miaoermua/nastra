# 权限与角色模型

## 已决定的事项

**v0.1 使用 Nastra 独立账号**：账号存在 Nastra 数据库里，密码用 argon2id 哈希，不依赖 PAM。

理由：PAM 会把系统密码暴露给网络登录入口，而且各发行版的 PAM 栈差异大，违背通用第一。PAM 作为未来可选项保留：接口留扩展位，但不进入 v0.1 依赖，也不承诺时间。

## 账号

- 首次启动生成管理员 `admin` 与一次性初始化码，见[安装](setup.md)。
- 每个 Nastra 用户映射一个已有 Linux 用户，由管理员指定，用于文件访问和终端，映射规则见[安全模型](security.md)。
- 不支持匿名访问，不设默认密码，不支持在 Web 上自助注册。

## 角色

| 角色 | 权限 |
|---|---|
| 管理员 | 全部：用户与角色、模块启停、允许目录、设备令牌管理、审计日志 |
| 普通用户 | 使用已启用模块中被授予的功能，管理自己的会话与设备令牌 |

角色只有两级，v0.1 不做更细的粒度。模块自己的权限（如 `containers.write`）在模块层面细分，核心不代管。

## 会话与认证

| 入口 | 方式 |
|---|---|
| Web | 登录后发 HttpOnly + SameSite Cookie，写操作校验 CSRF |
| CLI 与独立客户端 | 设备令牌，一台设备一个，可单独吊销 |
| 本机 CLI | 走 Unix Socket，用对端 UID 鉴权，免登录 |

规则：

- 会话有效期可配置，默认 7 天；吊销令牌立即生效。
- 登录限速，连续失败锁定；支持 TOTP 二次验证。
- 登录凭证不放浏览器 localStorage。

## agent 特权边界

- `nastra-agent` 只接受代码枚举中定义的操作，见[安全模型](security.md)。
- 模块清单里的权限声明只是界面展示和 API 层的粗筛，**不构成任何特权**，也不能扩展 agent 白名单。
- 每次特权操作写审计日志：谁、什么时间、什么操作、参数摘要、结果。

## 审计日志

目标覆盖：登录成功与失败、角色与用户变更、模块启停、允许目录增删、设备令牌签发与吊销、agent 的每次操作。

登录成功/失败、模块启停等通用审计输出为 `nastra-web` 的结构化日志行（tracing），随 journald 走；权限与角色变更已经落库（`permission_audit` 表），可通过 `GET /api/v1/audit/permissions` 查询。审计记录只追加不修改。

## 权限与角色（RBAC，v0.2）

v0.2 把角色从两级升级为「权限目录 + 角色绑定」：角色是权限集合，用户可绑多个角色取并集，`super_admin` 隐含全部权限。接口与错误码见 [API](api.md) 的「权限与角色（RBAC）」。

### 权限格式

`<domain>.<resource>.<action>`；只有一个资源的域省略 resource，写作 `<domain>.<action>`（如 `logs.read`、`files.write`）。

| 权限 | 说明 |
|---|---|
| `system.services.read` | 查看 systemd 服务列表、状态与详情 |
| `system.services.manage` | 启停、重启、启用或禁用服务 |
| `system.plans.read` | 查看操作计划（步骤、影响、过期时间） |
| `system.plans.execute` | 执行仍在有效期内的计划（含格式化、回滚、升级、恢复等危险操作） |
| `storage.disks.read` | 查看磁盘、SMART、阵列与文件系统 |
| `storage.disks.manage` | 分区、格式化、挂载、建阵列、改文件系统 |
| `network.interfaces.read` | 查看接口、地址、VLAN、证书与代理 |
| `network.interfaces.manage` | 改接口、地址、VLAN、证书与代理 |
| `network.firewall.read` | 查看防火墙规则与端口 |
| `network.firewall.manage` | 改防火墙规则与端口 |
| `logs.read` | 查询与订阅日志 |
| `files.read` | 列目录、下载被允许目录下的文件 |
| `files.write` | 上传、拷贝、移动、修改同步规则 |
| `settings.read` | 查看系统概览、模块列表与设置页只读数据 |
| `settings.manage` | 修改系统设置、模块启停、允许目录 |
| `users.manage` | 用户与角色 CRUD、角色绑定、权限审计 |
| `mcp.tools.invoke` | 调用 MCP 暴露的工具 |

隐含规则：管理类权限自动包含对应读权限（`*.manage` ⊃ `*.read`、`files.write` ⊃ `files.read`、`system.plans.execute` ⊃ `system.plans.read`）。写权限不隐含别的域的权限。

### 预置角色

预置角色 `id` 与 `name` 相同，`is_builtin: true`，不可删除；权限集合也不可改，只能改 `label` 与 `description`。自定义角色的 `id` 为 `custom_<name>`。

| 角色 | 定位 | 权限 |
|---|---|---|
| `super_admin` | 初始化管理员，唯一一个 | 全部（接口返回 `["*"]`，有效权限展开为完整目录；不可分配、不可移除、不受显式拒绝影响） |
| `admin` | 日常管理员 | 除 `users.manage` 外的全部权限 |
| `operator` | 运维操作员 | 只读查看服务、存储、网络、日志、文件、设置，加 `system.plans.execute` |
| `viewer` | 只读观察者 | 各域 `.read`：服务、计划、磁盘、网络、日志、文件、设置 |
| `custom_*` | 管理员创建 | 任意权限组合 |

权限矩阵：

| 权限 | super_admin | admin | operator | viewer |
|---|---|---|---|---|
| `system.services.read` | ✓ | ✓ | ✓ | ✓ |
| `system.services.manage` | ✓ | ✓ | – | – |
| `system.plans.read` | ✓ | ✓ | ✓ | ✓ |
| `system.plans.execute` | ✓ | ✓ | ✓ | – |
| `storage.disks.read` | ✓ | ✓ | ✓ | ✓ |
| `storage.disks.manage` | ✓ | ✓ | – | – |
| `network.interfaces.read` | ✓ | ✓ | ✓ | ✓ |
| `network.interfaces.manage` | ✓ | ✓ | – | – |
| `network.firewall.read` | ✓ | ✓ | ✓ | ✓ |
| `network.firewall.manage` | ✓ | ✓ | – | – |
| `logs.read` | ✓ | ✓ | ✓ | ✓ |
| `files.read` | ✓ | ✓ | ✓ | ✓ |
| `files.write` | ✓ | ✓ | – | – |
| `settings.read` | ✓ | ✓ | ✓ | ✓ |
| `settings.manage` | ✓ | ✓ | – | – |
| `users.manage` | ✓ | – | – | – |
| `mcp.tools.invoke` | ✓ | ✓ | – | – |

### 有效权限计算

1. 取用户绑定的全部角色，权限取并集。
2. 应用隐含规则（`.manage` 补 `.read` 等）。
3. 减去显式拒绝。显式拒绝是用户级扩展，v0.2 只预留字段与计算规则，不提供写入端点，当前恒为空。
4. 用户含 `super_admin` 时直接返回完整权限目录（`wildcard: true`），拒绝列表不生效。
5. 零角色的用户只剩「已认证即可」的基础操作：管理自己的会话、设备令牌、Passkey、2FA、通知，退出登录。

权限变更（角色改权限、给用户加减角色、删角色）对下一个请求立即生效，服务端不跨请求缓存权限。被拒绝时统一返回 `403` + `FORBIDDEN`，响应 `details.required` 告知缺哪一个权限，不区分资源是否存在。

### 端点与权限对应

| 端点 | 权限 |
|---|---|
| `GET /api/v1/system`、`GET /api/v1/modules`、`GET /api/v1/system/resources`、设置页只读端点 | `settings.read` |
| `PATCH /api/v1/modules/{id}`、允许目录增删 | `settings.manage` |
| 服务列表与详情 | `system.services.read` |
| 服务 `start`/`stop`/`restart`/`enable`/`disable` | `system.services.manage` |
| 计划生成、计划详情 | `system.plans.read` |
| `POST /api/v1/plans/{plan_id}/apply` | `system.plans.execute` |
| `GET /api/v1/storage/*` | `storage.disks.read` |
| 存储写操作（需走计划流程） | `storage.disks.manage` |
| `GET /api/v1/network/*` | `network.interfaces.read`、`network.firewall.read` |
| 网络写操作（需走计划流程） | `network.interfaces.manage`、`network.firewall.manage` |
| 日志查询与 SSE 订阅 | `logs.read` |
| 文件 roots、entries、download | `files.read` |
| 文件 upload、copy、move、同步规则增删改与 `plan` | `files.write` |
| `/api/v1/roles*`、`/api/v1/users/{id}/roles*`、`/api/v1/auth/users`、`/api/v1/audit/permissions` | `users.manage` |
| `POST /api/v1/permissions/check` 查自己 | 登录即可 |
| `POST /api/v1/permissions/check` 查他人 | `users.manage` |
| `GET /api/v1/users/{id}/effective-permissions` 查自己 | 登录即可 |
| `GET /api/v1/users/{id}/effective-permissions` 查他人 | `users.manage` |
| MCP 工具调用 | `mcp.tools.invoke` |
| 自己的会话、设备令牌、Passkey、2FA、通知、登出 | 登录即可 |

`nastra-agent` 侧的约束不变：权限只决定 API 层允许发什么请求，agent 仍然只接受代码枚举中定义的操作，模块清单里的权限声明不构成特权。

### 管理界面

- 设置页「用户」节点：用户表格的列显示角色标签，点击某一格展开该用户角色的权限预览；编辑弹窗多选角色，预置角色置顶、自定义角色分组；权限预览模态框以树形展示所选角色含有的权限。
- 角色管理页：预置角色只能改 label 与 description，不出现删除按钮；自定义角色可删可改。新建与编辑用权限树多选，按 domain 分组，带搜索过滤。
- 桌面端权限校验统一走两个 hook，不在组件里硬编码角色名：

```ts
usePermission('system.services.manage'); // boolean，查当前用户
usePermissions(['files.write', 'logs.read'], 'any'); // any 任一即可，all 全部满足
```

数据来自 `GET /api/v1/users/{id}/effective-permissions`（当前用户即 `me`），登录后拉一次并在收到权限相关事件或 403 时失效重取。

### 约束与最佳实践

- 角色变化写权限审计，只追加不修改；谁改了哪个角色、给谁加了什么角色、结果如何都要能查。
- 任何操作者不能修改自己的角色绑定（避免自我提权或把自己锁死），返回 `INVALID_REQUEST`。
- `super_admin` 不可分配、不可移除，初始化管理员始终持有；其余账号拿不到这个角色。
- 没有用户引用的自定义角色才能删除；预置角色不能被删除或改权限（`ROLE_IMMUTABLE`）。
- 按职责建角色，不按人建角色；角色名用职责（`ops_readonly`、`backup_runner`），不要用姓名或日期。
- 最小权限：日常使用 `viewer` 或 `operator`，需要改配置再绑 `admin`，只有初始化管理员保留 `users.manage`。
- 不要把 `files.write`、`system.services.manage` 给只读账号；MCP 调用单独授予 `mcp.tools.invoke`，不随 `admin` 之外的读权限顺带。
- 删角色前先看 `user_count`，把用户迁到别的角色后再删。

