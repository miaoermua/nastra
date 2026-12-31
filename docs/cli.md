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
nastra login <url>                连接远程主机
```

## 约定

- 默认连接本机 Unix Socket；`--host` 指定远程主机。
- 默认输出给人看的表格，`--json` 输出稳定的 JSON，字段与 API 一致。
- 危险操作先打印计划再询问，`--yes` 跳过询问。
- 退出码：`0` 成功，`1` 操作失败，`2` 参数错误，`3` 无法连接，`4` 权限不足。

## 救急命令

Web 无法使用时需要能恢复，以下命令要求 root，在本机直接读写数据库，是“不绕过 API”的唯一例外。`nastra-web` 正在运行时拒绝执行，需要先停止它：

```text
nastra admin reset-password <user>
nastra admin disable-module <id>
```
