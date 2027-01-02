# 安全模型

## 边界

`nastra-web` 面向网络，假设它可能被攻破。`nastra-agent` 是最后一道防线，因此不信任来自 web 的任何输入。

部署身份（deb/systemd）：`nastra-web` 以普通用户 `nastra` 运行（`User=nastra`，systemd-sysusers 创建，UID 不硬编码），`nastra-agent` 以 root 运行；`nastra-web` 通过 `/run/nastra/agent.sock`（目录 0750、socket 0660、root:nastra-agent）与 agent 通信。web 的 `SupplementaryGroups=nastra-agent` 只是让普通用户能连 socket，真正的授权由 agent 的 `SO_PEERCRED` UID 校验决定：`NASTRA_AGENT_WEB_UID` 在安装时写入真实 `nastra` UID（`/etc/nastra/agent.env`），不是默认 0。web 不可达 agent 时所有特权操作失败关闭，绝不本地回退。web unit 带 `NoNewPrivileges` / `ProtectSystem=strict` / `ProtectHome` / `PrivateTmp` 沙箱，只额外给一项窄能力 `AmbientCapabilities=CAP_NET_BIND_SERVICE`，用于可选的 80/443 TLS 跳转（`tls.redirect_enabled`，默认关）绑定低端口；没有其他 capability。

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
    // System: read-only observation + probe
    ListUnits,
    GetUnit { name },
    Capabilities,
    // System: whitelisted unit operations
    StartUnit { name },
    StopUnit { name },
    RestartUnit { name },
    EnableUnit { name },
    DisableUnit { name },
    // Storage (constrained parameters)
    Mount { device, mountpoint, fstype, options },
    Unmount { mountpoint, device },
    Format { device, fstype, label, fingerprint },
    // HostPower (logind + sysfs + device power)
    Reboot,
    Shutdown,
    ApplyCpuPower { governor, min_freq_khz, max_freq_khz, energy_performance_preference, boost },
    SetDiskSleep { enabled, idle_minutes },
    SleepDisk { device },
    // Files (controlled worker launch)
    RunFileWorker { source, target, mode, conflict, run_as_uid },
}
```

后续版本的特权操作（系统更新、快照等）随对应模块加入枚举，包括需要 `systemd-run` 的长任务。

协议握手是强制的：每个请求携带协议 major 版本，major 不一致时 agent 拒绝执行任何操作并关闭连接（失败关闭）。

校验要点（全部在 agent 进程内，web 的输入只作提示）：

- 设备必须是真正的块设备：路径经符号链接解析后仍在 `/dev/` 下，`stat` 确认块设备类型，`lsblk` 类型限定 disk/part/lvm/crypt，sysfs major/minor 固定身份。
- mountpoint 拒绝符号链接目标；挂载后用 mountinfo 复核实际挂载；卸载校验设备对应关系、子挂载，默认普通卸载不 lazy/force。
- format 带设备指纹复核（plan 侧捕获、apply 侧独立重读，序列号仅作辅助），执行前查 mountinfo/holders/swap，format 操作在 agent 内串行化互斥。
- mount options 白名单不含 bind/rbind/remount/move/loop/offset/sizelimit。
- 审计日志记录 op ID、调用方 UID、操作类型、稳定目标、校验结果、执行结果与失败阶段，不记录敏感参数。

## 文件访问

- 每个 Nastra 用户对应一个已有的 Linux 用户，由管理员在“设置”中指定，存入数据库。不允许映射到 root。
- 普通文件操作（同 UID 复制/移动）由 `nastra-web` 直接 spawn `nastra-files`，以 web 自己的普通用户身份运行；跨 UID 或需要特权访问的操作由 `nastra-agent` 受控启动：agent 从自己的受控配置解析目标 UID 并校验（web 不能传任意 `--uid`），helper 在 fork 出的子进程内完成 setgroups→setgid→setuid→清 capabilities→no_new_privs→资源限制后才访问数据，降权后不能再提权。允许目录、openat2/`RESOLVE_BENEATH` 约束保持不变，agent 自己读取 `/etc/nastra/files/allowed-dirs`，不信任 web 传入的目录列表。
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
