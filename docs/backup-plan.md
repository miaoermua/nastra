# 数据库备份与恢复实现计划（草案）

来源：与 ChatGPT 的规划讨论，2027-01-02。[对话](https://chatgpt.com/c/local-chatgpt:c71c333d-9819-46bb-986f-f511e20b150b)。本文件是草案，尚未拍板。

总推荐：导出统一用 `VACUUM INTO`；CLI 负责离线恢复；Web API 负责在线创建和下载备份。**备份不进危险操作框架，恢复必须进 plan→apply + 指纹复核。**

## 导出机制：全部换 VACUUM INTO

- 一致性快照（不依赖 checkpoint→拷贝的时间窗口）、独立单文件（可直接给另一台 Nastra）、紧凑（清 freelist）、不用自己遍历 sqlite_master
- 现有 checkpoint+拷贝有竞争窗口：checkpoint 后仍可能有写入，两者不是原子快照。checkpoint 保留为运行维护功能，不再当正式备份实现
- 日常备份、迁移前备份、手动导出统一 VACUUM INTO；SQL dump 暂不做
- 实现细节：写临时文件 → 重开验证（schema 版本、必要表、完整性检查）→ 原子重命名 → 失败删临时文件

## 手动入口：CLI + API 各司其职

- CLI：`nastra admin backup`（写入 backups/）与 `nastra admin export <path>`（导出到指定位置），语义分开
- API：`POST /api/admin/backups`（创建）、`GET /api/admin/backups`（列表）、`GET /api/admin/backups/{id}/download`（下载）；仅管理员，服务端管 ID 和文件名防路径穿越，只访问 Nastra 管理的备份目录
- 备份/导出/列表/下载都是非破坏性 → 不走 plan→apply；删除备份视入口建议确认

## 恢复：v0.3 只做 CLI 离线恢复

- `nastra admin restore plan <file>` / `restore apply <plan-id>`：plan 预检（文件指纹、有效性、schema 版本、目标库状态），apply 复核后执行
- 不做面板内恢复（v0.3）：Web 自停机会丢掉自己的 HTTP 和数据库连接，Agent 接管引入大量机制，不值得
- 恢复前必须自动备份当前库（`pre-restore-*.db`），且不受普通保留策略立即删除
- 原子替换流程：停 web 并确认退出 → 检查 wal/shm → 备份当前库 → 复制到目标目录临时文件（同一文件系统才能原子 rename）→ 验证 → fsync → 旧库 rename 为 rollback → 新库 rename 为 nastra.db → 处理 wal/shm → 启动 + 健康检查 → 失败停 web 换回旧库
- 只允许恢复当前版本支持的 schema；旧版本备份在 plan 阶段拒绝，不自动向前迁移

## 保留策略：分类保留，不无限增长

- 三类目录：`daily/`（最近 7 份）、`pre-migration/`（最近 10 份）、`pre-restore/`（最近 5 份）
- 清理顺序：创建新备份 → 验证 → 正式入库 → 执行保留；创建失败绝不动旧备份
- 只删验证成功的正式备份；临时文件不计入；清理失败不影响运行

## v0.3 优先级

| 阶段 | 内容 | 优先级 |
|---|---|---|
| Phase 1 | VACUUM INTO 统一（daily/pre-migration/手动）、备份验证、`admin backup`/`export`、`admin restore plan/apply`、恢复前自动备份、原子替换回滚、基础保留 | P0 |
| Phase 2 | 备份列表/创建/下载 API + 面板备份管理界面（不含恢复） | P1 |
| Phase 3 | 面板发起恢复（Agent 独立执行）、跨版本恢复、SQL dump、远程备份目标、加密备份 | P2/P3 |

## 三条设计原则

1. 备份和恢复不对称：备份是非破坏快照，恢复是覆盖数据的维护操作，不强行共用执行框架
2. CLI 是最终救援入口：Web/Agent/界面全坏时用户仍能 SSH 恢复——对 NAS 尤其重要
3. 备份文件是可移植资产：标准 SQLite 兼容文件，不做 Nastra 私有格式

## 验收（Phase 1）

- [ ] daily/pre-migration/手动备份全部走 VACUUM INTO 且验证后入库
- [ ] `nastra admin backup` / `export` 可用（补上 docs/setup.md 的承诺）
- [ ] `nastra admin restore plan/apply`：恢复前自动备份、原子替换、失败回滚
- [ ] 旧 schema 备份在 plan 阶段被拒绝
- [ ] 保留策略生效，创建失败不影响旧备份
- [ ] Web 完全不可用时 CLI 仍能完成备份与恢复