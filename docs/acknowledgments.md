# 致谢与参考来源

Nastra 是从零编写的独立项目，没有复制任何第三方项目的代码。按仓库的引用规范：常规的、网上通用的命令（`findmnt`、`lsblk`、`systemctl` 等）不单独标注；凡是在设计或实现上实质性参考了某个项目的公开实践与踩坑经验，都在这里注明来源。

## 实现参考

- **RyNAS**（https://github.com/rylos/rynas ，AGPL-3.0）——同为本体之外的一层、不改写系统配置的模块化 Debian NAS 思路；systemd 单元接入、journald 日志桥接、存储挂载（`findmnt` 校验）、SMB/NFS 按发行版区分单元名（`smbd.service` / `smb.service`）等方面的公开实践对 nastra 的后端实现有参考价值。
- **DebNAS**（https://github.com/kekylin/debnas ，GPL-3.0）——把 Debian 快速配置成 NAS 的脚本方案；其在共享服务依赖、面向家庭场景的功能取舍上有参考价值。
- **OpenMediaVault**、**Synology DSM**、**Cockpit**——块设备格式化的兜底策略（只读/写保护拒绝、USB 额外规则、二次确认、设备身份防漂移）与网络接口探测（`ip -j -d addr show` 的 iproute2 JSON 读取方式）参考了它们的公开实践。

## 设计语言参考

- **CasaOS**（Apache-2.0）、**OS.js**（BSD-2-Clause）——Web 桌面形态（壁纸桌面、应用磁贴、浮动窗口、任务栏/启动器）的公开设计参考。

以上项目均为各自版权方所有。若认为本项目的某处实现与你的权利不符，请提出 issue 协商。
