//! RBAC permission catalog and effective-permission computation
//! (`docs/access.md`, 「权限与角色（RBAC，v0.2）」).
//!
//! The catalog is the single source of truth: the `GET /api/v1/permissions`
//! endpoint, role validation (`UNKNOWN_PERMISSION`), the implicit-rule
//! expansion and the builtin role permission sets all derive from the tables
//! below.

/// One permission in the catalog (`<domain>.<resource>.<action>`; single-resource
/// domains omit the resource).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PermissionDef {
    pub name: &'static str,
    /// `None` for single-resource domains (`logs.read` → resource `logs`).
    pub resource: Option<&'static str>,
    pub action: &'static str,
    pub description: &'static str,
}

/// A domain grouping of permissions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DomainDef {
    pub domain: &'static str,
    pub label: &'static str,
}

/// Domains in catalog order.
pub const DOMAINS: &[DomainDef] = &[
    DomainDef {
        domain: "system",
        label: "系统服务",
    },
    DomainDef {
        domain: "storage",
        label: "存储",
    },
    DomainDef {
        domain: "network",
        label: "网络",
    },
    DomainDef {
        domain: "logs",
        label: "日志",
    },
    DomainDef {
        domain: "files",
        label: "文件",
    },
    DomainDef {
        domain: "settings",
        label: "设置",
    },
    DomainDef {
        domain: "users",
        label: "用户与角色",
    },
    DomainDef {
        domain: "mcp",
        label: "MCP 工具",
    },
];

/// The full permission catalog (17 entries, `docs/access.md`).
pub const PERMISSIONS: &[PermissionDef] = &[
    PermissionDef {
        name: "system.services.read",
        resource: Some("services"),
        action: "read",
        description: "查看 systemd 服务列表、状态与详情",
    },
    PermissionDef {
        name: "system.services.manage",
        resource: Some("services"),
        action: "manage",
        description: "启停、重启、启用或禁用服务",
    },
    PermissionDef {
        name: "system.plans.read",
        resource: Some("plans"),
        action: "read",
        description: "查看操作计划（步骤、影响、过期时间）",
    },
    PermissionDef {
        name: "system.plans.execute",
        resource: Some("plans"),
        action: "execute",
        description: "执行仍在有效期内的计划（含格式化、回滚、升级、恢复等危险操作）",
    },
    PermissionDef {
        name: "storage.disks.read",
        resource: Some("disks"),
        action: "read",
        description: "查看磁盘、SMART、阵列与文件系统",
    },
    PermissionDef {
        name: "storage.disks.manage",
        resource: Some("disks"),
        action: "manage",
        description: "分区、格式化、挂载、建阵列、改文件系统",
    },
    PermissionDef {
        name: "network.interfaces.read",
        resource: Some("interfaces"),
        action: "read",
        description: "查看接口、地址、VLAN、证书与代理",
    },
    PermissionDef {
        name: "network.interfaces.manage",
        resource: Some("interfaces"),
        action: "manage",
        description: "改接口、地址、VLAN、证书与代理",
    },
    PermissionDef {
        name: "network.firewall.read",
        resource: Some("firewall"),
        action: "read",
        description: "查看防火墙规则与端口",
    },
    PermissionDef {
        name: "network.firewall.manage",
        resource: Some("firewall"),
        action: "manage",
        description: "改防火墙规则与端口",
    },
    PermissionDef {
        name: "logs.read",
        resource: None,
        action: "read",
        description: "查询与订阅日志",
    },
    PermissionDef {
        name: "files.read",
        resource: None,
        action: "read",
        description: "列目录、下载被允许目录下的文件",
    },
    PermissionDef {
        name: "files.write",
        resource: None,
        action: "write",
        description: "上传、拷贝、移动、修改同步规则",
    },
    PermissionDef {
        name: "settings.read",
        resource: None,
        action: "read",
        description: "查看系统概览、模块列表与设置页只读数据",
    },
    PermissionDef {
        name: "settings.manage",
        resource: None,
        action: "manage",
        description: "修改系统设置、模块启停、允许目录",
    },
    PermissionDef {
        name: "users.manage",
        resource: None,
        action: "manage",
        description: "用户与角色 CRUD、角色绑定、权限审计",
    },
    PermissionDef {
        name: "mcp.tools.invoke",
        resource: Some("tools"),
        action: "invoke",
        description: "调用 MCP 暴露的工具",
    },
];

/// Every catalog permission name, in catalog order.
pub fn all_permissions() -> Vec<String> {
    PERMISSIONS.iter().map(|p| p.name.to_string()).collect()
}

/// Whether `name` exists in the permission catalog.
pub fn is_known_permission(name: &str) -> bool {
    PERMISSIONS.iter().any(|p| p.name == name)
}

/// Apply the implicit rules (`docs/access.md`): `.manage` implies the matching
/// `.read`, `files.write` implies `files.read`, `system.plans.execute` implies
/// `system.plans.read`. Unknown names pass through unchanged so callers can
/// report them separately; the result is sorted and deduplicated.
pub fn expand_permissions(names: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(names.len());
    for name in names {
        out.push(name.clone());
        // `*.manage` ⊃ `*.read`
        if let Some(base) = name.strip_suffix(".manage") {
            out.push(format!("{base}.read"));
        }
        // `files.write` ⊃ `files.read`
        if name == "files.write" {
            out.push("files.read".to_string());
        }
        // `system.plans.execute` ⊃ `system.plans.read`
        if name == "system.plans.execute" {
            out.push("system.plans.read".to_string());
        }
    }
    out.sort();
    out.dedup();
    out
}

/// A builtin role: fixed permission set, `is_builtin`, cannot be deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltinRole {
    pub id: &'static str,
    pub name: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    /// `["*"]` means the whole catalog (`super_admin`).
    pub permissions: Vec<String>,
}

/// Process-wide builtin role definitions (computed once).
pub fn builtin_roles() -> &'static [BuiltinRole] {
    static ROLES: std::sync::OnceLock<Vec<BuiltinRole>> = std::sync::OnceLock::new();
    ROLES.get_or_init(|| {
        let admin: Vec<String> = all_permissions()
            .into_iter()
            .filter(|p| p != "users.manage")
            .collect();
        let owned =
            |names: &[&str]| -> Vec<String> { names.iter().map(|s| s.to_string()).collect() };
        vec![
            BuiltinRole {
                id: "super_admin",
                name: "super_admin",
                label: "超级管理员",
                description: "初始化管理员，隐含全部权限；不可分配、不可移除。",
                permissions: vec!["*".to_string()],
            },
            BuiltinRole {
                id: "admin",
                name: "admin",
                label: "管理员",
                description: "日常管理员，除用户与角色管理外的全部权限。",
                permissions: admin,
            },
            BuiltinRole {
                id: "operator",
                name: "operator",
                label: "运维操作员",
                description: "只读查看各域，加计划执行权限。",
                permissions: owned(&[
                    "system.services.read",
                    "system.plans.read",
                    "system.plans.execute",
                    "storage.disks.read",
                    "network.interfaces.read",
                    "network.firewall.read",
                    "logs.read",
                    "files.read",
                    "settings.read",
                ]),
            },
            BuiltinRole {
                id: "viewer",
                name: "viewer",
                label: "只读观察者",
                description: "各域只读权限。",
                permissions: owned(&[
                    "system.services.read",
                    "system.plans.read",
                    "storage.disks.read",
                    "network.interfaces.read",
                    "network.firewall.read",
                    "logs.read",
                    "files.read",
                    "settings.read",
                ]),
            },
        ]
    })
}

/// The `super_admin` wildcard: the whole catalog.
pub fn wildcard_permissions() -> Vec<String> {
    all_permissions()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_has_17_unique_known_permissions() {
        let all = all_permissions();
        assert_eq!(all.len(), 17);
        assert!(is_known_permission("logs.read"));
        assert!(is_known_permission("mcp.tools.invoke"));
        assert!(!is_known_permission("files.manage"));
        assert!(!is_known_permission("*"));
    }

    #[test]
    fn implicit_rules_expand_manage_write_execute() {
        let expanded = expand_permissions(&[
            "system.services.manage".to_string(),
            "files.write".to_string(),
            "system.plans.execute".to_string(),
        ]);
        assert!(expanded.contains(&"system.services.read".to_string()));
        assert!(expanded.contains(&"files.read".to_string()));
        assert!(expanded.contains(&"system.plans.read".to_string()));
        // Idempotent and deduplicated.
        let again = expand_permissions(&expanded);
        assert_eq!(again, expanded);
    }

    #[test]
    fn builtin_role_matrix_matches_docs() {
        let roles = builtin_roles();
        let admin = roles.iter().find(|r| r.id == "admin").unwrap();
        assert!(!admin.permissions.contains(&"users.manage".to_string()));
        assert!(admin.permissions.contains(&"mcp.tools.invoke".to_string()));
        let operator = roles.iter().find(|r| r.id == "operator").unwrap();
        assert!(
            operator
                .permissions
                .contains(&"system.plans.execute".to_string())
        );
        assert!(!operator.permissions.contains(&"files.write".to_string()));
        let viewer = roles.iter().find(|r| r.id == "viewer").unwrap();
        assert_eq!(viewer.permissions.len(), 8); // 7 reads + plans.read is one of them
        let super_admin = roles.iter().find(|r| r.id == "super_admin").unwrap();
        assert_eq!(super_admin.permissions, vec!["*"]);
    }
}
