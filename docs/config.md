# 配置布局

配置集中在 `/etc/nastra`，数据集中在 `/var/lib/nastra`，运行时状态在 `/run/nastra`。程序目录 `/usr` 下不放任何可变状态。

```text
/etc/nastra/
  nastra.toml                 主配置
  modules.d/<id>.toml         每个模块的启用状态与 Provider 选择
  files/allowed-dirs          文件模块允许目录，见下
/var/lib/nastra/
  nastra.db                   Turso 数据库
  backups/                    备份归档（daily/、pre-migration/、pre-restore/），每份是 .tar.zst
  certs/                      设备 CA、服务器证书与导入的证书（目录 0700，私钥 0600）
  keys/                       密钥（0600，仅 nastra 用户可读）
  wallpapers/                 桌面壁纸缓存与上传（Bing 每日缓存放 7 天，安装脚本创建，属主 nastra:nastra）
/run/nastra/
  agent.sock                  agent 的 Unix Socket
  modules/<id>.sock           独立进程模块的 Socket
  files-helper-<uid>.sock     文件辅助进程的 Socket
```

## 主配置 nastra.toml

```toml
[server]
listen = "0.0.0.0:8088"
session_ttl_days = 7

[server.https]
listen = "0.0.0.0:8443"

[data]
dir = "/var/lib/nastra"

[logging]
level = "info"
```

| 字段 | 默认值 | 说明 |
|---|---|---|
| `server.listen` | `0.0.0.0:8088` | 明文 HTTP 监听地址。建议只在内网或 Tailscale 上监听 |
| `server.https.listen` | `0.0.0.0:8443` | HTTPS 监听地址（是否启用还取决于设置里的 `tls.https_enabled`，默认启用） |
| `server.session_ttl_days` | `7` | Web 会话有效期 |
| `data.dir` | `/var/lib/nastra` | 数据目录 |
| `logging.level` | `info` | `error` / `warn` / `info` / `debug` |

没写的字段用默认值。配置文件不存在时按全默认启动，不自动生成。

### 监听地址的优先级

`nastra-web` 决定监听地址的顺序：

1. 环境变量 `NASTRA_WEB_ADDR`（HTTP）/ `NASTRA_WEB_HTTPS_ADDR`（HTTPS），仅供开发和测试，正式部署不用。
2. `/etc/nastra/nastra.toml` 的 `server.listen` / `[server.https] listen`。
3. 默认值 `0.0.0.0:8088`（HTTP）/ `0.0.0.0:8443`（HTTPS）。

配置文件不存在、字段缺失或文件解析失败时，回落到下一级而不是拒绝启动，并把解析失败写进启动日志。监听地址非法（无法解析为 socket 地址）是唯一让启动失败的情况，此时报错退出；HTTPS 监听与 HTTP 监听地址相同时 HTTPS 监听不会启动，只记录错误。

### 证书目录

默认 `/var/lib/nastra/certs`，可用环境变量 `NASTRA_CERTS_DIR` 覆盖。目录权限 0700，私钥文件 0600：

- `ca.crt` / `ca.key`：设备 CA（ECDSA P-256，10 年），首次启动时生成，用于给自签服务器证书签名；在设置里可下载 `ca.crt` 安装到客户端受信任根证书。
- `server.crt` / `server.key`：设备 CA 签发的服务器证书（825 天，SAN 含主机名、`localhost`、`127.0.0.1`、`::1` 与本机各接口地址），剩余不足 30 天或本机地址变化时自动重签，设备 CA 不变。
- `imported.crt` / `imported.key`：在设置里导入的证书与私钥，存在时优先于自签证书使用；恢复自签时删除。

HTTPS 与 80/443 跳转的开关存在数据库 `settings` 表（`tls.https_enabled` 默认 `true`，`tls.redirect_enabled` 默认 `false`），在设置页改立即生效，不需要重启；80/443 跳转仅在 HTTPS 开启时生效，端口被占用时只让对应跳转失效。

## 模块配置 modules.d

模块的启用状态存两处，含义不同：

- 数据库 `settings` 表（`nastra-web` 在运行时读写）：用户的启用/禁用意图，设置界面改的就是它，立即生效。
- `/etc/nastra/modules.d/<id>.toml`（可选）：管理员预置的启用状态与 Provider 选择，供部署脚本和 `nastra admin` 在 `nastra-web` 停止时使用：

```toml
enabled = true
provider = "docker"
```

文件不存在时按清单默认值处理：默认启用、默认 Provider。

## 文件模块允许目录

`/etc/nastra/files/allowed-dirs`，每行一条，两种写法：

```text
id | 文档 | rw | /home/alma/Documents
id2 | 数据 | ro | /mnt/data
/mnt/quick
```

- 完整格式：`id | 显示名 | rw 或 ro | 绝对路径`，字段用 `|` 分隔。
- 简写：只写绝对路径，`id` 与显示名取目录名，默认可写。

规则与[安全模型](security.md)一致：默认没有条目（文件模块 `unavailable`），不允许 `/`，条目之间不允许互相包含。管理员在“设置”里增删时同步写这个文件，两边以文件为准。

## 修改后如何生效

| 改动 | 生效方式 |
|---|---|
| `nastra.toml` 的 `server.*` | 重启 `nastra-web` |
| 设置页的 HTTPS / 跳转开关 | 立即生效，不需要重启 |
| `logging.level` | 发送 `SIGHUP`，重载不重启 |
| `modules.d/` | `nastra-web` 监听目录变化自动重载；也可以在设置里改，效果相同 |
| `files/allowed-dirs` | 在设置里改立即生效；手改文件后自动重载 |

原则：能通过设置界面改的优先用界面，手改文件是等效路径，不是特权路径。`nastra admin` 在 `nastra-web` 停止时可以直接读改这些文件，见 [CLI](cli.md)。