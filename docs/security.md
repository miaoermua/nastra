# 安全模型

## 边界

`nastra-web` 面向网络，假设它可能被攻破。`nastra-agent` 是最后一道防线，因此不信任来自 web 的任何输入。

## agent 的规则

1. 只监听 Unix Socket，用 `SO_PEERCRED` 验证调用方 UID。
2. 只接受枚举中定义的操作，**没有执行任意命令的接口**。
3. 重新校验所有参数，例如服务名必须是合法的 unit 名。
4. 调用外部程序时参数用数组传递，不经过 shell。
5. 每次操作写入审计日志。
6. 模块清单里的能力声明不构成任何特权。白名单只由代码枚举定义，清单不能扩展它，也不能声明命令。

```rust
#[derive(Serialize, Deserialize)]
#[serde(tag = "op", content = "args")]
pub enum AgentRequest {
    StartUnit { name: UnitName },
    StopUnit { name: UnitName },
    RestartUnit { name: UnitName },
    EnableUnit { name: UnitName },
    DisableUnit { name: UnitName },
}
```

后续版本的特权操作（系统更新、快照等）随对应模块加入枚举，包括需要 `systemd-run` 的长任务。

## 文件访问

- 每个 Nastra 用户对应一个已有的 Linux 用户，由管理员在“设置”中指定，存入数据库。不允许映射到 root。
- `nastra-web` 自己不读写用户文件。agent 启动一个以目标 UID 运行的辅助进程 `nastra-files`，web 通过 Unix Socket 与它通信，空闲后退出。这个辅助进程和文件模块由同一个软件包 `nastra-files` 提供，装了文件模块就有它，卸载即消失。
- 使用 `openat2` 和 `RESOLVE_BENEATH` 防止通过符号链接或 `..` 逃出允许的目录。

允许目录的规则：

- 由管理员在“设置”里逐个添加，默认一条都没有。一条都没有时文件模块显示 `unavailable`，而不是默认开放家目录。
- 每个条目记录绝对路径、显示名和是否可写。请求以该条目为根解析，符号链接指向根外一律拒绝。
- 不允许把 `/` 作为条目，条目之间也不允许互相包含。要开放整盘请用系统层面的共享服务，Nastra 只做受控入口。
- 增删条目和每次拒绝都写审计日志。

## 终端

终端是一个独立模块，等同于该用户的 shell 权限，默认禁用，由管理员启用。它以映射的 Linux 用户运行，不提供 root 终端。

## 网络

- 默认不建议直接暴露到公网。推荐 Tailscale 或 WireGuard。
- 首次启动生成一次性初始化码，写入本机日志，不设默认密码。
- 登录限速；支持 TOTP。

账号体系、角色划分、会话与令牌规则见[权限与角色](access.md)。登录用 Nastra 独立账号，不依赖 PAM。

## 不在防护范围内

- 已经取得 root 的攻击者。
- 用户自行接入的外部服务自身的漏洞。
