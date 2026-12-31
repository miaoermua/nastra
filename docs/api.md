# API 约定

Web、CLI 和独立的客户端都只使用这套 API，没有私有接口。

## 协议

| 类型 | 用途 |
|---|---|
| REST + JSON | 查询与操作，前缀 `/api/v1` |
| SSE | 日志、任务进度、状态变化 |
| WebSocket | 终端、虚拟机控制台 |

## 第一版接口

| 方法 | 路径 | 说明 |
|---|---|---|
| POST | `/api/v1/auth/login` | 登录 |
| POST | `/api/v1/auth/logout` | 退出 |
| GET | `/api/v1/system` | 主机名、发行版、内核、运行时间 |
| GET | `/api/v1/modules` | 模块及状态 |
| PATCH | `/api/v1/modules/{id}` | 启用、禁用、切换 Provider |
| * | `/api/v1/modules/{id}/...` | 转发给对应模块；未启用时返回 `MODULE_DISABLED` |
| GET | `/api/v1/modules/services/units` | systemd 服务列表 |
| GET | `/api/v1/modules/services/units/{name}` | 服务详情 |
| POST | `/api/v1/modules/services/units/{name}/{action}` | `start`、`stop`、`restart`、`enable`、`disable` |
| GET | `/api/v1/modules/logs/entries` | 查询日志，支持 `unit`、`kernel`、`priority`、`since`、`cursor` |
| GET | `/api/v1/modules/logs/stream` | 实时日志（SSE） |
| GET | `/api/v1/jobs/{id}` | 任务状态 |
| GET | `/api/v1/events` | 全局事件（SSE） |

## 长任务

立即返回 `202` 和 `job_id`，进度走 SSE。任务状态存入数据库，断线重连后可以继续查看。

日志订阅在服务端共享：一个 journald 读取分发给多个客户端，缓冲区有界，慢客户端丢弃或降级，客户端断开自动退订。不给每个窗口起一个 `journalctl` 进程。

## 危险操作

以下操作必须走计划流程，其他操作直接执行：

- 格式化、分区、创建或修改存储池
- 回滚或删除快照
- 系统升级
- 从备份恢复

v0.1 没有这类操作。流程：

1. `POST <操作路径>/plan` 返回步骤、影响、`plan_id` 和过期时间（10 分钟）。服务端同时记录受影响资源的指纹，例如磁盘序列号、分区表、快照 ID。
2. `POST /api/v1/plans/{plan_id}/apply` 执行。执行前重新计算指纹，不一致或已过期则返回 `PLAN_STALE`，需要重新生成计划。

直接调用需要计划的操作时返回 `PLAN_REQUIRED`。

## 模块开关

`PATCH /api/v1/modules/{id}` 只接受一个字段：

```json
{ "enabled": true }
```

- `enabled: true` 启用模块：启动后端路由、在桌面显示；`false` 禁用：停止任务、断开连接、桌面不显示。
- Provider 切换 **v0.1 不做**，请求体不接受 `provider` 字段；切换能力随后续模块加入。
- 条件不满足（`unavailable`）的模块拒绝启用，返回 `MODULE_UNAVAILABLE`。
- CLI 的 `nastra module enable/disable <id>` 就是这个接口，见 [CLI](cli.md)。

## 错误

```json
{ "code": "SERVICE_NOT_FOUND", "message": "service foo.service not found", "request_id": "..." }
```

客户端根据 `code` 判断和翻译，不解析 `message`。

| code | 含义 |
|---|---|
| `MODULE_DISABLED` | 模块被禁用或未启用，操作被转发拒绝 |
| `MODULE_UNAVAILABLE` | 模块条件不满足，尝试启用时返回 |
| `PLAN_REQUIRED` | 操作需要走计划流程 |
| `PLAN_STALE` | 计划过期或资源指纹已变化 |
| `SERVICE_NOT_FOUND` | 模块、服务或任务不存在 |
| `UNAUTHORIZED` / `FORBIDDEN` | 未认证 / 权限不足 |
| `INVALID_REQUEST` | 请求体或参数非法 |
| `UNSUPPORTED` | 该主机不具备此能力 |
| `RATE_LIMITED` | 认证尝试过于频繁 |
| `INTERNAL` | 服务端内部错误 |

## 认证

- **Web**：HttpOnly + SameSite Cookie，写操作校验 CSRF。
- **CLI 与其他客户端**：每台设备一个令牌，可单独吊销。
- **本机 CLI**：可走 Unix Socket，用对端 UID 鉴权。

v0.1 的审计输出是 `nastra-web` 的结构化日志行（tracing）：登录成功/失败、模块启停各一条，不落数据库。落库的审计日志见[权限与角色](access.md)。

## 兼容性

`v1` 发布后只新增字段，不改变已有字段的含义。客户端必须忽略不认识的字段。1.0 之前允许破坏性变更，会写入更新日志。
