# 安装、升级与卸载

与[架构](architecture.md)的支持矩阵、[依赖策略](dependencies.md)的打包计划一致。安装脚本不是第三套实现：它与 deb 共用同一套目录约定、systemd unit 和升级逻辑，只是不走包管理器。

## 安装产物

| 格式 | 覆盖 | 阶段 |
|---|---|---|
| deb | Debian、Ubuntu 及衍生版 | v0.1 |
| 通用安装脚本 | 其他发行版 | v0.1 |
| rpm、AUR PKGBUILD | 见依赖策略 | v0.2 |

同一个二进制跑在所有系统上，差异只在打包元数据。安装前检查支持条件：systemd 是 PID 1、glibc ≥ 2.35；不满足则停下并说明原因，不擅自改系统。

## 通用安装脚本

```bash
curl -fsSL https://<发布地址>/install.sh | sh
```

流程：

1. 检测系统与架构，不满足支持条件就退出。
2. 下载对应平台的官方产物，校验 SHA-256 和发布签名，不只看 HTTPS。校验不通过立即终止。
3. 装到约定目录，写入 systemd unit 并启动。

## 安装布局

```text
/usr/bin/nastra                     CLI
/usr/bin/nastra-web                 主服务
/usr/bin/nastra-agent               特权代理
/usr/bin/nastra-files               文件辅助进程
/usr/share/nastra/modules/<id>/     模块清单与静态文件（由各模块软件包提供）
/usr/share/nastra/web/              Web 桌面静态文件
/etc/nastra/                        配置，见[配置布局](config.md)
/var/lib/nastra/                    数据目录
/run/nastra/                        运行时目录
```

## systemd 服务

| 单元 | 用户 | 说明 |
|---|---|---|
| `nastra-web.service` | root（v0.1） | 主服务，随系统启动；`nastra-files` 要落到目标 UID 操作文件，独立账号在文件模块拿到专用辅助协议后切回 |
| `nastra-agent.service` | root | 特权操作，只听本机 socket，按 UID 白名单放行 |

长任务用 `systemd-run` 启动瞬时 unit，重启 Nastra 不会中断它们。

## 首次启动

`nastra-web` 首次启动时生成管理员账号 `admin` 和一次性初始化码，写入本机日志：

```bash
journalctl -u nastra-web -b | grep nastra
```

用初始化码登录后必须立即设置密码。不设默认密码，初始化码只用一次。登录模型见[权限与角色](access.md)。

## 升级

- deb 走包管理器；其他系统重跑安装脚本，流程相同。
- 保留 `/etc/nastra` 和 `/var/lib/nastra`，不做任何修改或覆盖。
- 升级 `nastra-web` 前会先执行数据库迁移；迁移前自动写一份完整归档（数据库快照 + `/etc/nastra` + 证书），备份位置见[安全模型](security.md)的备份要求。
- 模块软件包可以独立升级，与核心版本解耦，只受清单中 `api_version` 约束。

## 卸载

两档，卸载都不触碰用户文件：

| 档位 | 命令 | 效果 |
|---|---|---|
| 保留数据 | 卸载前执行 `nastra admin backup` | 删除程序与 unit，保留 `/etc/nastra` 与 `/var/lib/nastra` |
| 清除数据 | 卸载后手动删除两个目录 | 彻底清理 |

卸载后系统照常运行，Nastra 改过的服务配置以 drop-in 形式保留，文件头注明来源，可按需手动删除。

## 备份与恢复

Nastra 只备份自己的东西：数据库、`/etc/nastra`、证书目录。系统数据、用户文件和模块管理的对象（快照、容器等）不属于 Nastra 的备份范围，由用户自己负责。

每份备份是一个 `.tar.zst` 归档（tar + zstd），内容固定为：`nastra.db`（`VACUUM INTO` 快照）、`/etc/nastra` 配置目录、证书目录（`NASTRA_CERTS_DIR` 或 `/var/lib/nastra/certs`）、`manifest.json`（格式版本、类别、创建时间、Nastra 版本、schema 版本、数据库 sha256、条目清单）。归档先写到临时文件再原子改名；数据库快照先重开验证再打包。

按类别保留：`backups/daily/` 最近 7 份（每天自动一份，手动备份也写入这里）、`backups/pre-migration/` 最近 10 份（升级迁移前自动）、`backups/pre-restore/` 最近 5 份（恢复前自动）。升级前留下的 `.db` 旧备份同样计入并会被淘汰。

自动备份在「设置 → 系统」里开关，默认开启、每天 `03:00`（本机本地时间）各一份，每天最多一份；到点时 `nastra-web` 没在运行的话，启动后会补做一次。同一页可以「立即备份」、查看归档列表并下载。

手动备份与离线恢复用 [CLI](cli.md) 救急命令：

```bash
nastra admin backup [path]        # 不带参数写入 backups/daily/，带参数导出到指定路径
nastra admin export <path>        # 导出到任意路径
nastra admin restore plan <file>  # 预检备份文件，计划存入数据目录
nastra admin restore apply        # 需先停 nastra-web 并带 --yes；恢复前自动归档当前库与配置，
                                  # 原子替换数据库、写回配置与证书，失败换回旧库，成功后启动 nastra-web
```

归档本身是标准 tar.zst，可以直接拷到另一台 Nastra 恢复；恢复同时接受旧版的纯 `.db` 备份文件（只恢复数据库，不动配置与证书）。旧 schema 版本的备份在 plan 阶段被拒绝，不自动向前迁移。解包只写归档内相对路径的已知根目录（`nastra.db`、`config/`、`certs/`），绝对路径与 `..` 一律拒绝。

恢复 = 停止 `nastra-web` → 放回数据库与配置 → 启动。`nastra-web` 运行时数据库被独占，恢复操作必须在停止后进行。