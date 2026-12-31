# 任务与事件模型

长任务和实时反馈都走这一套模型，所有模块共用，模块不自建任务系统。

## 任务 Job

同步请求直接返回结果。耗时操作一律转为任务：立即返回 `202` 和任务信息，进度走 SSE。

```json
{ "job_id": "01J...", "status": "queued" }
```

状态机：

```text
queued → running → succeeded
                 → failed
queued / running → cancelled
```

- 任务记录（状态、进度、结果、错误码）写入数据库，`nastra-web` 重启后可以继续查询历史。
- 取消只对可合作的操作有效；已进入不可中断阶段的操作标记为 `cancelling`，完成后按实际结果落终态。
- `GET /api/v1/jobs/{id}` 查询状态，`GET /api/v1/events` 订阅进度。

## 计划 plan → apply

危险操作（清单见 [API 约定](api.md)）分两步：

1. `POST <操作路径>/plan` 返回步骤、影响、`plan_id` 和过期时间（10 分钟）。服务端同时记录受影响资源的指纹：磁盘序列号、分区表、快照 ID 等。
2. `POST /api/v1/plans/{plan_id}/apply` 执行。执行前重新计算指纹，不一致或已过期返回 `PLAN_STALE`，必须重新生成计划。

直接调用需要计划的操作返回 `PLAN_REQUIRED`。计划一次性使用，apply 后即失效。

## 长任务脱离面板进程

系统升级这类跨越 `nastra-web` 生命周期的任务，由 agent 用 `systemd-run` 启动瞬时 unit：

- unit 名带 `nastra-` 前缀和任务 ID，可用 `systemctl status` 直接查看。
- `nastra-web` 重启不中断任务；重启后通过 unit 状态恢复任务的真实进度。
- 任务结束（成功或失败）由 agent 回报，写入数据库。

## 事件 Event

| 类型 | 内容 |
|---|---|
| `job.progress` | 任务进度与状态变化 |
| `job.finished` | 任务终态 |
| `module.changed` | 模块启用、禁用、状态变化 |
| `unit.changed` | 服务状态变化 |
| `log.entry` | 日志行（仅日志订阅通道，不走全局事件） |
| `heartbeat` | 内部心跳，保活 SSE 连接，客户端不需要处理 |

全局事件通过 `GET /api/v1/events`（SSE）推送。每条事件带自增 ID，客户端重连时带 `Last-Event-ID`，服务端从断点续发；缺口超过保留窗口则返回 `410`，客户端全量重取。

## 日志订阅

日志不走全局事件，单独的订阅通道 `GET /api/v1/modules/logs/stream`。服务端共享读取：

- 一个 journald 读取进程分发给多个客户端，不给每个窗口起一个 `journalctl`。
- 每个客户端一个有界缓冲，满了先丢弃并计数，客户端可在事件里看到丢弃标记。
- 慢客户端持续落后时降级：暂停推送，客户端按 `cursor` 补拉。
- 客户端断开自动退订；没有客户端时读取进程退出，省资源。

## 保留与清理

| 数据 | 策略 |
|---|---|
| 任务记录 | 保留 30 天，之后清理；失败任务永久保留直到用户删除 |
| 事件游标 | 保留 7 天，超过后旧游标返回 `410` |
| 审计日志 | 只追加，不自动清理，见[权限与角色](access.md) |

清理在每天低峰执行一次，删除数量写入日志。