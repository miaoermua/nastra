import { useEffect, useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Copy, MoreHorizontal, Plus, Search, UserCog } from "lucide-react";
import QRCode from "qrcode";
import {
  apiErrorText,
  invalidateMyPermissions,
  registerPasskey,
  useApiClient,
  usePermission,
  webAuthnSecureContext,
  webAuthnSupported,
  type DeviceTokenIssued,
  type DeviceTokenList,
  type Passkey,
  type PasskeyList,
  type PermissionCatalog,
  type Role,
  type RoleList,
  type SessionList,
  type TwoFactorEnrollment,
  type TwoFactorStatus,
} from "@nastra/api";
import { Badge, Button, ConfirmDialog, DropdownMenu, Modal, toast } from "@nastra/ui";
import { formatTimestamp } from "../format";
import type { Account, AccountList } from "../types";
import { Empty, Loading, Row, Section, Table, Unavailable } from "../ui";

const inputClass =
  "h-8 min-w-0 flex-1 rounded-md border border-zinc-200 bg-transparent px-2 text-xs outline-none focus:border-zinc-400 dark:border-zinc-700";

/** super_admin can never be assigned, removed, or rebound (docs/access.md). */
const SUPER_ADMIN = "super_admin";

/** Passkey list for the signed-in account: register, rename, delete. */
function PasskeysPanel() {
  const { t } = useTranslation();
  const api = useApiClient();
  const queryClient = useQueryClient();
  const [name, setName] = useState("");
  const [editing, setEditing] = useState<{ id: string; name: string } | null>(null);

  const query = useQuery({
    queryKey: ["auth", "passkeys"],
    queryFn: ({ signal }) => api.get<PasskeyList>("/api/v1/auth/passkeys", undefined, signal),
  });

  const register = useMutation({
    mutationFn: (passkeyName: string) => registerPasskey(api, passkeyName),
    onSuccess: () => {
      setName("");
      toast.success(t("toast.success"));
      void queryClient.invalidateQueries({ queryKey: ["auth", "passkeys"] });
    },
    onError: (error) => toast.error(apiErrorText(error, t)),
  });

  const rename = useMutation({
    mutationFn: ({ id, newName }: { id: string; newName: string }) =>
      api.patch<Passkey>(`/api/v1/auth/passkeys/${id}`, { name: newName }),
    onSettled: () => void queryClient.invalidateQueries({ queryKey: ["auth", "passkeys"] }),
    onSuccess: () => {
      setEditing(null);
      toast.success(t("toast.success"));
    },
    onError: (error) => toast.error(apiErrorText(error, t)),
  });

  const remove = useMutation({
    mutationFn: (id: string) => api.delete<void>(`/api/v1/auth/passkeys/${id}`),
    onSettled: () => void queryClient.invalidateQueries({ queryKey: ["auth", "passkeys"] }),
    onSuccess: () => toast.success(t("toast.success")),
    onError: (error) => toast.error(apiErrorText(error, t)),
  });

  const passkeys = query.data?.passkeys ?? [];
  const supported = webAuthnSupported();
  // WebAuthn needs a secure context: plain-HTTP pages (LAN IP, no TLS)
  // make `navigator.credentials` fail even on capable browsers. Show the
  // real reason instead of a generic failure.
  const insecureContext = supported && !webAuthnSecureContext();
  const unavailableReason = !supported
    ? t("settings.users.passkeys.unsupported")
    : insecureContext
      ? t("settings.users.passkeys.insecureContext")
      : undefined;
  const actionError = register.error ?? rename.error ?? remove.error;

  return (
    <Section title={t("settings.users.passkeys.title")} description={t("settings.users.passkeys.hint")}>
      <div className="mb-3 flex flex-wrap items-center gap-2">
        <input
          type="text"
          value={name}
          onChange={(event) => setName(event.target.value)}
          placeholder={t("settings.users.passkeys.namePlaceholder")}
          aria-label={t("settings.users.passkeys.namePlaceholder")}
          className={inputClass}
        />
        <Button
          size="sm"
          disabled={!supported || insecureContext || register.isPending || name.trim().length === 0}
          title={unavailableReason}
          onClick={() => register.mutate(name.trim())}
        >
          <Plus size={14} strokeWidth={2} />
          {register.isPending
            ? t("settings.users.passkeys.registering")
            : t("settings.users.passkeys.register")}
        </Button>
      </div>

      {insecureContext && (
        <p className="mb-3 text-xs text-red-500">
          {t("settings.users.passkeys.insecureContext")}
        </p>
      )}
      {query.isPending && <Loading />}
      {query.isError && <Unavailable error={query.error} onRetry={() => void query.refetch()} />}
      {actionError && <Unavailable error={actionError} />}
      {query.data && passkeys.length === 0 && <Empty />}
      {passkeys.length > 0 && (
        <ul className="space-y-1.5 text-xs">
          {passkeys.map((passkey) => (
            <li key={passkey.id} className="flex flex-wrap items-center gap-2">
              {editing?.id === passkey.id ? (
                <>
                  <input
                    type="text"
                    value={editing.name}
                    onChange={(event) => setEditing({ id: passkey.id, name: event.target.value })}
                    aria-label={t("settings.users.passkeys.renamePlaceholder")}
                    className={inputClass}
                  />
                  <Button
                    size="sm"
                    disabled={editing.name.trim().length === 0 || rename.isPending}
                    onClick={() =>
                      rename.mutate({ id: passkey.id, newName: editing.name.trim() })
                    }
                  >
                    {t("settings.common.save")}
                  </Button>
                  <Button size="sm" variant="ghost" onClick={() => setEditing(null)}>
                    {t("settings.common.cancel")}
                  </Button>
                </>
              ) : (
                <>
                  <span className="min-w-0 flex-1 truncate font-medium">{passkey.name}</span>
                  <span className="font-mono text-[10px] text-zinc-400">
                    {t("settings.users.passkeys.lastUsed")}{" "}
                    {formatTimestamp(passkey.last_used_at ?? passkey.created_at)}
                  </span>
                  <Button
                    size="sm"
                    variant="ghost"
                    onClick={() => setEditing({ id: passkey.id, name: passkey.name })}
                  >
                    {t("settings.common.rename")}
                  </Button>
                  <Button
                    size="sm"
                    variant="ghost"
                    disabled={remove.isPending}
                    onClick={() => remove.mutate(passkey.id)}
                  >
                    {t("settings.common.delete")}
                  </Button>
                </>
              )}
            </li>
          ))}
        </ul>
      )}
    </Section>
  );
}

/** TOTP QR rendered locally from the otpauth URI; never sent to a third party. */
function TotpQr({ uri }: { uri: string }) {
  const { t } = useTranslation();
  const [dataUrl, setDataUrl] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    QRCode.toDataURL(uri, { width: 160, margin: 1 })
      .then((url) => {
        if (!cancelled) setDataUrl(url);
      })
      .catch(() => {
        if (!cancelled) setDataUrl(null);
      });
    return () => {
      cancelled = true;
    };
  }, [uri]);

  if (!dataUrl) {
    return <p className="text-xs text-zinc-500">{t("settings.users.twoFactor.qrUnavailable")}</p>;
  }
  return <img src={dataUrl} width={160} height={160} alt={t("settings.users.twoFactor.qrAlt")} />;
}

/** 2FA switch: enroll (QR + backup codes + confirm), or disable. */
function TwoFactorPanel() {
  const { t } = useTranslation();
  const api = useApiClient();
  const queryClient = useQueryClient();
  const [enrollment, setEnrollment] = useState<TwoFactorEnrollment | null>(null);
  const [code, setCode] = useState("");

  const status = useQuery({
    queryKey: ["auth", "2fa"],
    queryFn: ({ signal }) => api.get<TwoFactorStatus>("/api/v1/auth/2fa", undefined, signal),
  });

  function refresh() {
    return queryClient.invalidateQueries({ queryKey: ["auth", "2fa"] });
  }

  const start = useMutation({
    mutationFn: () => api.post<TwoFactorEnrollment>("/api/v1/auth/2fa", {}),
    onSuccess: (data) => {
      setEnrollment(data);
      setCode("");
    },
    onError: (error) => toast.error(apiErrorText(error, t)),
  });

  const confirm = useMutation({
    mutationFn: (confirmCode: string) =>
      api.post<TwoFactorStatus>("/api/v1/auth/2fa", { code: confirmCode }),
    onSuccess: () => {
      setEnrollment(null);
      setCode("");
      toast.success(t("toast.success"));
      void refresh();
    },
    onError: (error) => toast.error(apiErrorText(error, t)),
  });

  const disable = useMutation({
    mutationFn: () => api.delete<TwoFactorStatus>("/api/v1/auth/2fa"),
    onSuccess: () => toast.success(t("toast.success")),
    onError: (error) => toast.error(apiErrorText(error, t)),
    onSettled: () => void refresh(),
  });

  const error = status.error ?? start.error ?? confirm.error ?? disable.error;

  return (
    <Section title={t("settings.users.twoFactor.title")} description={t("settings.users.twoFactor.hint")}>
      {status.isPending && <Loading />}
      {status.isError && <Unavailable error={status.error} onRetry={() => void status.refetch()} />}
      {error && error !== status.error && <Unavailable error={error} />}

      {status.data && !enrollment && (
        <div className="flex flex-wrap items-center gap-2 text-xs">
          <Badge tone={status.data.enabled ? "success" : "muted"}>
            {status.data.enabled
              ? t("settings.users.enabled")
              : t("settings.users.disabled")}
          </Badge>
          {status.data.enabled && status.data.backup_codes_left !== undefined && (
            <span className="text-zinc-500">
              {t("settings.users.twoFactor.backupLeft", { count: status.data.backup_codes_left })}
            </span>
          )}
          <span className="flex-1" />
          {status.data.enabled ? (
            <Button
              size="sm"
              variant="ghost"
              disabled={disable.isPending}
              onClick={() => disable.mutate()}
            >
              {t("settings.users.twoFactor.disable")}
            </Button>
          ) : (
            <Button size="sm" disabled={start.isPending} onClick={() => start.mutate()}>
              {t("settings.users.twoFactor.enable")}
            </Button>
          )}
        </div>
      )}

      {enrollment && (
        <div className="space-y-3 text-xs">
          <p className="text-zinc-500">{t("settings.users.twoFactor.scanHint")}</p>
          <div className="flex flex-wrap items-start gap-4">
            <TotpQr uri={enrollment.otpauth_uri} />
            <div className="min-w-0 flex-1 space-y-2">
              <div>
                <span className="text-zinc-500">{t("settings.users.twoFactor.secret")}</span>
                <code className="block break-all font-mono">{enrollment.secret}</code>
              </div>
              <div>
                <span className="text-zinc-500">{t("settings.users.twoFactor.backupCodes")}</span>
                <ul className="mt-1 grid grid-cols-2 gap-1 font-mono">
                  {enrollment.backup_codes.map((backupCode) => (
                    <li key={backupCode}>{backupCode}</li>
                  ))}
                </ul>
                <p className="mt-1 text-[10px] text-zinc-400">
                  {t("settings.users.twoFactor.backupHint")}
                </p>
              </div>
            </div>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <input
              type="text"
              inputMode="numeric"
              autoComplete="one-time-code"
              value={code}
              onChange={(event) => setCode(event.target.value)}
              placeholder={t("settings.users.twoFactor.codePlaceholder")}
              aria-label={t("settings.users.twoFactor.codePlaceholder")}
              className={inputClass}
            />
            <Button
              size="sm"
              disabled={confirm.isPending || code.trim().length === 0}
              onClick={() => confirm.mutate(code.trim())}
            >
              {t("settings.users.twoFactor.confirm")}
            </Button>
            <Button size="sm" variant="ghost" onClick={() => setEnrollment(null)}>
              {t("settings.common.cancel")}
            </Button>
          </div>
        </div>
      )}
    </Section>
  );
}

/** Signed-in browser sessions; revoke any except the current one. */
function SessionsPanel() {
  const { t } = useTranslation();
  const api = useApiClient();
  const queryClient = useQueryClient();
  const query = useQuery({
    queryKey: ["auth", "sessions"],
    queryFn: ({ signal }) => api.get<SessionList>("/api/v1/auth/sessions", undefined, signal),
  });
  const revoke = useMutation({
    mutationFn: (id: string) => api.delete<void>(`/api/v1/auth/sessions/${id}`),
    onSuccess: () => toast.success(t("toast.success")),
    onError: (error) => toast.error(apiErrorText(error, t)),
    onSettled: () => void queryClient.invalidateQueries({ queryKey: ["auth", "sessions"] }),
  });
  const sessions = query.data?.sessions ?? [];

  return (
    <Section title={t("settings.users.sessions.title")} description={t("settings.users.sessions.hint")}>
      {query.isPending && <Loading />}
      {query.isError && <Unavailable error={query.error} onRetry={() => void query.refetch()} />}
      {revoke.error && <Unavailable error={revoke.error} />}
      {query.data && sessions.length === 0 && <Empty />}
      {sessions.length > 0 && (
        <Table head={[
          t("settings.users.sessions.col.client"),
          t("settings.users.sessions.col.created"),
          t("settings.users.sessions.col.lastSeen"),
          "",
        ]}>
          {sessions.map((session) => (
            <Row key={session.id}>
              <td className="max-w-64 truncate" title={session.user_agent}>
                {session.user_agent ?? "—"}
                {session.current && (
                  <Badge tone="default" className="ml-1.5">
                    {t("settings.users.sessions.current")}
                  </Badge>
                )}
              </td>
              <td className="font-mono text-zinc-500">{formatTimestamp(session.created_at)}</td>
              <td className="font-mono text-zinc-500">
                {formatTimestamp(session.last_seen_at ?? session.created_at)}
              </td>
              <td>
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={session.current || revoke.isPending}
                  onClick={() => revoke.mutate(session.id)}
                >
                  {t("settings.users.sessions.revoke")}
                </Button>
              </td>
            </Row>
          ))}
        </Table>
      )}
    </Section>
  );
}

/** Device tokens for CLI and other clients; the secret is shown once. */
function DeviceTokensPanel() {
  const { t } = useTranslation();
  const api = useApiClient();
  const queryClient = useQueryClient();
  const [name, setName] = useState("");
  const [issued, setIssued] = useState<DeviceTokenIssued | null>(null);

  const query = useQuery({
    queryKey: ["auth", "device-tokens"],
    queryFn: ({ signal }) =>
      api.get<DeviceTokenList>("/api/v1/auth/device-tokens", undefined, signal),
  });

  const create = useMutation({
    mutationFn: (tokenName: string) =>
      api.post<DeviceTokenIssued>("/api/v1/auth/device-tokens", { name: tokenName }),
    onSuccess: (data) => {
      setIssued(data);
      setName("");
      toast.success(t("toast.success"));
      void queryClient.invalidateQueries({ queryKey: ["auth", "device-tokens"] });
    },
    onError: (error) => toast.error(apiErrorText(error, t)),
  });

  const revoke = useMutation({
    mutationFn: (id: string) => api.delete<void>(`/api/v1/auth/device-tokens/${id}`),
    onSuccess: () => toast.success(t("toast.success")),
    onError: (error) => toast.error(apiErrorText(error, t)),
    onSettled: () => void queryClient.invalidateQueries({ queryKey: ["auth", "device-tokens"] }),
  });

  const tokens = query.data?.tokens ?? [];
  const error = query.error ?? create.error ?? revoke.error;

  function copySecret() {
    if (issued) void navigator.clipboard?.writeText(issued.secret);
  }

  return (
    <Section
      title={t("settings.users.deviceTokens.title")}
      description={t("settings.users.deviceTokens.hint")}
    >
      <div className="mb-3 flex flex-wrap items-center gap-2">
        <input
          type="text"
          value={name}
          onChange={(event) => setName(event.target.value)}
          placeholder={t("settings.users.deviceTokens.namePlaceholder")}
          aria-label={t("settings.users.deviceTokens.namePlaceholder")}
          className={inputClass}
        />
        <Button
          size="sm"
          disabled={create.isPending || name.trim().length === 0}
          onClick={() => create.mutate(name.trim())}
        >
          <Plus size={14} strokeWidth={2} />
          {t("settings.users.deviceTokens.create")}
        </Button>
      </div>

      {issued && (
        <div className="mb-3 space-y-1.5 rounded-md border border-amber-300 bg-amber-50 p-2.5 text-xs dark:border-amber-800 dark:bg-amber-950">
          <p className="text-amber-800 dark:text-amber-200">
            {t("settings.users.deviceTokens.secretOnce")}
          </p>
          <div className="flex items-center gap-2">
            <code className="min-w-0 flex-1 break-all font-mono">{issued.secret}</code>
            <Button size="sm" variant="secondary" onClick={copySecret}>
              <Copy size={14} strokeWidth={2} />
              {t("settings.users.deviceTokens.copy")}
            </Button>
            <Button size="sm" variant="ghost" onClick={() => setIssued(null)}>
              {t("settings.common.cancel")}
            </Button>
          </div>
        </div>
      )}

      {query.isPending && <Loading />}
      {error && <Unavailable error={error} />}
      {query.data && tokens.length === 0 && <Empty />}
      {tokens.length > 0 && (
        <Table head={[
          t("settings.users.deviceTokens.col.name"),
          t("settings.users.deviceTokens.col.created"),
          t("settings.users.deviceTokens.col.lastUsed"),
          "",
        ]}>
          {tokens.map((token) => (
            <Row key={token.id}>
              <td className="font-medium">{token.name}</td>
              <td className="font-mono text-zinc-500">{formatTimestamp(token.created_at)}</td>
              <td className="font-mono text-zinc-500">{formatTimestamp(token.last_used_at)}</td>
              <td>
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={revoke.isPending}
                  onClick={() => revoke.mutate(token.id)}
                >
                  {t("settings.common.delete")}
                </Button>
              </td>
            </Row>
          ))}
        </Table>
      )}
    </Section>
  );
}

/** Multi-select checkbox group for one role family (builtin or custom). */
function RoleCheckboxGroup({
  label,
  roles,
  selected,
  onToggle,
}: {
  label: string;
  roles: Role[];
  selected: string[];
  onToggle: (roleId: string) => void;
}) {
  const { t } = useTranslation();
  if (roles.length === 0) return null;
  return (
    <fieldset className="space-y-1">
      <legend className="text-[10px] font-medium uppercase tracking-wide text-zinc-400">
        {label}
      </legend>
      {roles.map((role) => {
        const locked = role.id === SUPER_ADMIN;
        return (
          <label
            key={role.id}
            className="flex items-center gap-2 text-xs"
            title={role.description ?? undefined}
          >
            <input
              type="checkbox"
              checked={locked || selected.includes(role.id)}
              disabled={locked}
              onChange={() => onToggle(role.id)}
            />
            <span className="font-medium">{role.label}</span>
            <span className="font-mono text-[10px] text-zinc-400">{role.id}</span>
            {locked && (
              <span className="text-[10px] text-zinc-400">
                {t("settings.users.rolesManage.builtin")} · {SUPER_ADMIN}
              </span>
            )}
          </label>
        );
      })}
    </fieldset>
  );
}

/** Edit one account's role bindings: replace the whole set (docs/api.md). */
function EditUserRolesDialog({
  user,
  roles,
  open,
  onClose,
}: {
  user: Account;
  roles: Role[];
  open: boolean;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const api = useApiClient();
  const queryClient = useQueryClient();
  const [selected, setSelected] = useState<string[]>(user.roles ?? []);

  useEffect(() => {
    if (open) setSelected(user.roles ?? []);
  }, [open, user]);

  const save = useMutation({
    mutationFn: (roleIds: string[]) =>
      api.post<{ user_id: string }>(`/api/v1/users/${user.id}/roles`, { role_ids: roleIds }),
    onSuccess: () => {
      toast.success(t("toast.success"));
      onClose();
      void queryClient.invalidateQueries({ queryKey: ["auth", "users"] });
    },
    onError: (error) => toast.error(apiErrorText(error, t)),
  });

  const builtin = roles.filter((role) => role.is_builtin);
  const custom = roles.filter((role) => !role.is_builtin);

  return (
    <Modal
      open={open}
      onClose={onClose}
      title={t("settings.users.rolesManage.editUserRoles", { username: user.username })}
      description={t("settings.users.rolesManage.userRolesHint")}
      size="md"
      footer={
        <>
          <Button
            size="sm"
            disabled={save.isPending}
            onClick={() => save.mutate(selected)}
          >
            {save.isPending ? t("settings.common.saving") : t("settings.users.rolesManage.saveRoles")}
          </Button>
          <Button size="sm" variant="ghost" onClick={onClose}>
            {t("settings.common.cancel")}
          </Button>
        </>
      }
    >
      <div className="space-y-4">
        <RoleCheckboxGroup
          label={t("settings.users.rolesManage.builtinRoles")}
          roles={builtin}
          selected={selected}
          onToggle={(roleId) =>
            setSelected((current) =>
              current.includes(roleId)
                ? current.filter((id) => id !== roleId)
                : [...current, roleId],
            )
          }
        />
        <RoleCheckboxGroup
          label={t("settings.users.rolesManage.customRoles")}
          roles={custom}
          selected={selected}
          onToggle={(roleId) =>
            setSelected((current) =>
              current.includes(roleId)
                ? current.filter((id) => id !== roleId)
                : [...current, roleId],
            )
          }
        />
      </div>
    </Modal>
  );
}

/** Permission multi-select grouped by domain, with a search filter. */
function PermissionTreePicker({
  catalog,
  selected,
  onChange,
}: {
  catalog: PermissionCatalog | undefined;
  selected: string[];
  onChange: (permissions: string[]) => void;
}) {
  const { t } = useTranslation();
  const [filter, setFilter] = useState("");
  const needle = filter.trim().toLowerCase();
  const domains = (catalog?.domains ?? [])
    .map((domain) => ({
      ...domain,
      permissions: domain.permissions.filter(
        (permission) =>
          needle.length === 0 ||
          permission.name.toLowerCase().includes(needle) ||
          permission.description.toLowerCase().includes(needle),
      ),
    }))
    .filter((domain) => domain.permissions.length > 0);

  return (
    <div className="space-y-2">
      <div className="relative">
        <Search
          size={12}
          strokeWidth={2}
          className="pointer-events-none absolute left-2 top-1/2 -translate-y-1/2 text-zinc-400"
        />
        <input
          type="text"
          value={filter}
          onChange={(event) => setFilter(event.target.value)}
          placeholder={t("settings.users.rolesManage.searchPlaceholder")}
          aria-label={t("settings.users.rolesManage.searchPlaceholder")}
          className={`${inputClass} pl-7`}
        />
      </div>
      <div className="max-h-64 space-y-3 overflow-y-auto pr-1">
        {domains.map((domain) => (
          <fieldset key={domain.domain} className="space-y-1">
            <legend className="text-[10px] font-medium uppercase tracking-wide text-zinc-400">
              {domain.label}
            </legend>
            {domain.permissions.map((permission) => (
              <label key={permission.name} className="flex items-start gap-2 text-xs">
                <input
                  type="checkbox"
                  className="mt-0.5"
                  checked={selected.includes(permission.name)}
                  onChange={() =>
                    onChange(
                      selected.includes(permission.name)
                        ? selected.filter((name) => name !== permission.name)
                        : [...selected, permission.name],
                    )
                  }
                />
                <span className="min-w-0">
                  <span className="font-mono">{permission.name}</span>
                  <span className="block text-[10px] text-zinc-400">{permission.description}</span>
                </span>
              </label>
            ))}
          </fieldset>
        ))}
        {domains.length === 0 && (
          <p className="text-xs text-zinc-500">{t("settings.users.rolesManage.searchPlaceholder")}</p>
        )}
      </div>
    </div>
  );
}

/** Create or edit one role. Builtin roles only expose label/description
 * (docs/api.md: PATCH builtin with name/permissions → ROLE_IMMUTABLE). */
function RoleEditorModal({
  role,
  catalog,
  open,
  onClose,
}: {
  /** null creates a custom role. */
  role: Role | null;
  catalog: PermissionCatalog | undefined;
  open: boolean;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const api = useApiClient();
  const queryClient = useQueryClient();
  const [name, setName] = useState("");
  const [label, setLabel] = useState("");
  const [description, setDescription] = useState("");
  const [permissions, setPermissions] = useState<string[]>([]);

  useEffect(() => {
    if (!open) return;
    setName(role?.name ?? "");
    setLabel(role?.label ?? "");
    setDescription(role?.description ?? "");
    setPermissions(role && role.permissions[0] !== "*" ? role.permissions : []);
  }, [open, role]);

  const builtin = role?.is_builtin ?? false;
  const save = useMutation({
    mutationFn: () =>
      role
        ? api.patch<Role>(
            `/api/v1/roles/${role.id}`,
            builtin
              ? { label: label.trim(), description: description.trim() }
              : { label: label.trim(), description: description.trim(), permissions },
          )
        : api.post<Role>("/api/v1/roles", {
            name: name.trim(),
            label: label.trim(),
            description: description.trim(),
            permissions,
          }),
    onSuccess: () => {
      toast.success(t("toast.success"));
      onClose();
      void queryClient.invalidateQueries({ queryKey: ["rbac", "roles"] });
      invalidateMyPermissions();
    },
    onError: (error) => toast.error(apiErrorText(error, t)),
  });

  return (
    <Modal
      open={open}
      onClose={onClose}
      title={
        role
          ? `${t("settings.users.rolesManage.editRole")}: ${role.label}`
          : t("settings.users.rolesManage.newRole")
      }
      description={t("settings.users.rolesManage.hint")}
      size="md"
      footer={
        <>
          <Button
            size="sm"
            disabled={save.isPending || label.trim().length === 0 || (!role && name.trim().length === 0)}
            onClick={() => save.mutate()}
          >
            {save.isPending ? t("settings.common.saving") : t("settings.common.save")}
          </Button>
          <Button size="sm" variant="ghost" onClick={onClose}>
            {t("settings.common.cancel")}
          </Button>
        </>
      }
    >
      <div className="space-y-3 text-xs">
        {!role && (
          <label className="block space-y-1">
            <span className="text-zinc-500">{t("settings.users.rolesManage.roleName")}</span>
            <input
              type="text"
              value={name}
              onChange={(event) => setName(event.target.value)}
              placeholder="ops_readonly"
              className={inputClass}
            />
          </label>
        )}
        <label className="block space-y-1">
          <span className="text-zinc-500">{t("settings.users.rolesManage.roleLabel")}</span>
          <input
            type="text"
            value={label}
            onChange={(event) => setLabel(event.target.value)}
            className={inputClass}
          />
        </label>
        <label className="block space-y-1">
          <span className="text-zinc-500">{t("settings.users.rolesManage.roleDescription")}</span>
          <input
            type="text"
            value={description}
            onChange={(event) => setDescription(event.target.value)}
            className={inputClass}
          />
        </label>
        {builtin ? (
          role && role.permissions[0] === "*" ? (
            <p className="text-zinc-500">{t("settings.users.rolesManage.superAdminPermissions")}</p>
          ) : (
            <div className="space-y-1">
              <span className="text-zinc-500">{t("settings.users.rolesManage.permissions")}</span>
              {role && role.permissions.length > 0 ? (
                <ul className="flex flex-wrap gap-1">
                  {role.permissions.map((permission) => (
                    <li key={permission}>
                      <Badge tone="muted" className="font-mono">
                        {permission}
                      </Badge>
                    </li>
                  ))}
                </ul>
              ) : (
                <p className="text-zinc-500">{t("settings.users.rolesManage.noPermissions")}</p>
              )}
            </div>
          )
        ) : (
          <div className="space-y-1">
            <span className="text-zinc-500">{t("settings.users.rolesManage.permissions")}</span>
            <PermissionTreePicker catalog={catalog} selected={permissions} onChange={setPermissions} />
          </div>
        )}
      </div>
    </Modal>
  );
}

/** Role management: builtin roles editable in label/description only,
 * custom roles fully editable and deletable (docs/access.md 「管理界面」). */
function RolesPanel() {
  const { t } = useTranslation();
  const api = useApiClient();
  const queryClient = useQueryClient();
  const canManage = usePermission("users.manage");
  const rolesQuery = useQuery({
    queryKey: ["rbac", "roles"],
    queryFn: ({ signal }) => api.get<RoleList>("/api/v1/roles", undefined, signal),
    enabled: canManage,
  });
  const catalogQuery = useQuery({
    queryKey: ["rbac", "permissions"],
    queryFn: ({ signal }) =>
      api.get<PermissionCatalog>("/api/v1/permissions", undefined, signal),
    enabled: canManage,
  });
  const [editor, setEditor] = useState<{ role: Role | null } | null>(null);
  const [deleting, setDeleting] = useState<Role | null>(null);

  const remove = useMutation({
    mutationFn: (roleId: string) => api.delete<void>(`/api/v1/roles/${roleId}`),
    onSuccess: () => {
      toast.success(t("toast.success"));
      setDeleting(null);
      void queryClient.invalidateQueries({ queryKey: ["rbac", "roles"] });
      invalidateMyPermissions();
    },
    onError: (error) => toast.error(apiErrorText(error, t)),
  });

  if (!canManage) return null;
  const roles = rolesQuery.data?.roles ?? [];

  return (
    <Section
      title={t("settings.users.rolesManage.title")}
      description={t("settings.users.rolesManage.hint")}
      actions={
        <Button size="sm" onClick={() => setEditor({ role: null })}>
          <Plus size={14} strokeWidth={2} />
          {t("settings.users.rolesManage.create")}
        </Button>
      }
    >
      {rolesQuery.isPending && <Loading />}
      {rolesQuery.isError && (
        <Unavailable error={rolesQuery.error} onRetry={() => void rolesQuery.refetch()} />
      )}
      {rolesQuery.data && roles.length === 0 && <Empty />}
      {roles.length > 0 && (
        <ul className="space-y-1.5 text-xs">
          {roles.map((role) => (
            <li key={role.id} className="flex flex-wrap items-center gap-2">
              <Badge tone={role.is_builtin ? "default" : "muted"}>
                {role.is_builtin
                  ? t("settings.users.rolesManage.builtin")
                  : t("settings.users.rolesManage.custom")}
              </Badge>
              <span className="font-medium">{role.label}</span>
              <span className="font-mono text-[10px] text-zinc-400">{role.id}</span>
              <span className="text-zinc-500">{role.description}</span>
              <span className="text-[10px] text-zinc-400">
                {t("settings.users.rolesManage.userCount", { count: role.user_count ?? 0 })}
              </span>
              <span className="flex-1" />
              <DropdownMenu
                ariaLabel={t("settings.users.rolesManage.editActions")}
                align="end"
                items={[
                  {
                    type: "action",
                    label: t("settings.users.rolesManage.editRole"),
                    onSelect: () => setEditor({ role }),
                  },
                  ...(role.is_builtin
                    ? []
                    : [
                        {
                          type: "separator" as const,
                        },
                        {
                          type: "action" as const,
                          label: t("settings.users.rolesManage.deleteRole"),
                          danger: true,
                          disabled: (role.user_count ?? 0) > 0,
                          onSelect: () => setDeleting(role),
                        },
                      ]),
                ]}
                trigger={(props) => (
                  <Button size="sm" variant="ghost" {...props}>
                    <MoreHorizontal size={14} strokeWidth={2} />
                  </Button>
                )}
              />
            </li>
          ))}
        </ul>
      )}

      {editor && (
        <RoleEditorModal
          role={editor.role}
          catalog={catalogQuery.data}
          open
          onClose={() => setEditor(null)}
        />
      )}
      {deleting && (
        <ConfirmDialog
          open
          tone="danger"
          title={t("settings.users.rolesManage.deleteRole")}
          description={t("settings.users.rolesManage.deleteConfirm", { name: deleting.label })}
          confirmLabel={t("settings.common.delete")}
          cancelLabel={t("settings.common.cancel")}
          busy={remove.isPending}
          onConfirm={() => remove.mutate(deleting.id)}
          onClose={() => setDeleting(null)}
        />
      )}
    </Section>
  );
}

/** 用户: accounts, roles, passkeys, 2FA, sessions and device tokens. */
export default function UsersPage() {
  const { t } = useTranslation();
  const api = useApiClient();
  const queryClient = useQueryClient();
  // Never hardcode role names in components: gate on the effective permission.
  const canManage = usePermission("users.manage");
  const accounts = useQuery({
    queryKey: ["auth", "users"],
    queryFn: ({ signal }) => api.get<AccountList>("/api/v1/auth/users", undefined, signal),
  });
  const rolesQuery = useQuery({
    queryKey: ["rbac", "roles"],
    queryFn: ({ signal }) => api.get<RoleList>("/api/v1/roles", undefined, signal),
    enabled: canManage,
  });
  const [editingUser, setEditingUser] = useState<Account | null>(null);
  const users = accounts.data?.users ?? [];
  const roles = useMemo(() => rolesQuery.data?.roles ?? [], [rolesQuery.data]);
  const roleLabel = (roleId: string) =>
    roles.find((role) => role.id === roleId)?.label ??
    t(`settings.users.role.${roleId}`, { defaultValue: roleId });

  return (
    <>
      <h2 className="text-sm font-semibold">{t("settings.users.title")}</h2>

      <Section title={t("settings.users.accounts")} description={t("settings.users.accountsHint")}>
        {accounts.isPending && <Loading />}
        {accounts.isError && <Unavailable error={accounts.error} onRetry={() => void accounts.refetch()} />}
        {accounts.data && users.length === 0 && <Empty />}
        {users.length > 0 && (
          <Table head={[
            t("settings.users.col.username"),
            t("settings.users.col.role"),
            t("settings.users.col.twoFactor"),
            t("settings.users.col.created"),
            ...(canManage ? [""] : []),
          ]}>
            {users.map((user) => (
              <Row key={user.id}>
                <td className="font-mono">{user.username}</td>
                <td>
                  <div className="flex flex-wrap items-center gap-1">
                    {(user.roles ?? [user.role]).map((roleId) => (
                      <Badge
                        key={roleId}
                        tone={
                          roleId === SUPER_ADMIN || roleId === "admin" ? "default" : "muted"
                        }
                        title={roleLabel(roleId)}
                      >
                        {roleLabel(roleId)}
                      </Badge>
                    ))}
                  </div>
                </td>
                <td>
                  {user.two_factor_enabled
                    ? t("settings.users.enabled")
                    : t("settings.users.disabled")}
                </td>
                <td className="font-mono text-zinc-500">{formatTimestamp(user.created_at)}</td>
                {canManage && (
                  <td>
                    <Button
                      size="sm"
                      variant="ghost"
                      onClick={() => setEditingUser(user)}
                      aria-label={t("settings.users.rolesManage.editUserRoles", {
                        username: user.username,
                      })}
                    >
                      <UserCog size={14} strokeWidth={2} />
                    </Button>
                  </td>
                )}
              </Row>
            ))}
          </Table>
        )}
      </Section>

      <RolesPanel />

      {editingUser && (
        <EditUserRolesDialog
          user={editingUser}
          roles={roles}
          open
          onClose={() => {
            setEditingUser(null);
            void queryClient.invalidateQueries({ queryKey: ["rbac", "roles"] });
          }}
        />
      )}

      <PasskeysPanel />
      <TwoFactorPanel />
      <SessionsPanel />
      <DeviceTokensPanel />
    </>
  );
}
