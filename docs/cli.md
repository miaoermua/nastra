# CLI

命令名为 `nastra`。它是 API 的客户端，不绕过 API 直接改系统。

## 第一版命令

```text
nastra status                     概览
nastra module list
nastra module enable <id>
nastra module disable <id>
nastra service list [--failed]
nastra service restart <name>
nastra logs [--unit <name>] [--kernel] [--follow]
nastra login <url> [--username <name>] [--password <secret>]
                                  连接远程主机：登录后创建设备令牌，
                                  与主机地址一起存在 ~/.config/nastra/
                                  （令牌文件 0600），之后的命令自动带上
```

## 约定

- 默认连接 `nastra login` 保存的主机（未登录过是 `http://127.0.0.1:8088`）；`--host` 指定其他主机，`--token` 显式带设备令牌。
- 默认输出给人看的表格，`--json` 输出稳定的 JSON，字段与 API 一致。
- 危险操作先打印计划再询问，`--yes` 跳过询问。
- 退出码：`0` 成功，`1` 操作失败，`2` 参数错误，`3` 无法连接，`4` 权限不足。

## 救急命令

Web 无法使用时需要能恢复，以下命令要求 root，在本机直接读写数据库，是“不绕过 API”的唯一例外。`nastra-web` 正在运行时拒绝执行，需要先停止它：

```text
nastra admin reset-password <user>
nastra admin disable-module <id>
nastra admin backup [path]
                                  手动创建备份归档（.tar.zst）：数据库快照 + /etc/nastra
                                  + 证书目录 + manifest.json；不带参数写入数据目录的
                                  backups/daily/（保留最近 7 份），带参数导出到指定路径
nastra admin export <path>
                                  把同样内容的归档导出到任意路径，可直接搬到另一台 Nastra
nastra admin restore plan <file>
                                  预检备份文件（指纹、完整性、schema 版本、目标库状态），
                                  计划存入数据目录；旧 schema 的备份在这里被拒绝。
                                  接受 .tar.zst 归档与旧版纯 .db 快照（只恢复数据库）
nastra admin restore apply
                                  需 --yes：复核指纹后把当前库与配置归档为 pre-restore-*，
                                  原子替换数据库、写回归档里的配置与证书并健康检查，
                                  失败换回旧库，成功后启动 nastra-web
```

备份与导出是非破坏操作，不需要 `--yes`；恢复会覆盖数据和配置，`restore apply` 必须带 `--yes`。归档是标准 tar.zst，`manifest.json` 只记录版本、哈希与条目，不做私有格式；解包拒绝绝对路径与 `..`。
