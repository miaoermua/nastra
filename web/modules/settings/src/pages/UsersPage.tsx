import { useEffect, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Copy, Plus } from "lucide-react";
import QRCode from "qrcode";
import {
  registerPasskey,
  useApiClient,
  webAuthnSupported,
  type DeviceTokenIssued,
  type DeviceTokenList,
  type Passkey,
  type PasskeyList,
  type SessionList,
  type TwoFactorEnrollment,
  type TwoFactorStatus,
} from "@nastra/api";
import { Badge, Button, toast } from "@nastra/ui";
import { formatTimestamp } from "../format";
import type { AccountList } from "../types";
import { Empty, Row, Section, Table, Unavailable } from "../ui";

const ROLES = ["admin", "user"] as const;

const inputClass =
  "h-8 min-w-0 flex-1 rounded-md border border-zinc-200 bg-transparent px-2 text-xs outline-none focus:border-zinc-400 dark:border-zinc-700";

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
    onError: (error) => toast.error(`${t("toast.failed")}: ${error.message}`),
  });

  const rename = useMutation({
    mutationFn: ({ id, newName }: { id: string; newName: string }) =>
      api.patch<Passkey>(`/api/v1/auth/passkeys/${id}`, { name: newName }),
    onSettled: () => void queryClient.invalidateQueries({ queryKey: ["auth", "passkeys"] }),
    onSuccess: () => {
      setEditing(null);
      toast.success(t("toast.success"));
    },
    onError: (error) => toast.error(`${t("toast.failed")}: ${error.message}`),
  });

  const remove = useMutation({
    mutationFn: (id: string) => api.delete<void>(`/api/v1/auth/passkeys/${id}`),
    onSettled: () => void queryClient.invalidateQueries({ queryKey: ["auth", "passkeys"] }),
    onSuccess: () => toast.success(t("toast.success")),
    onError: (error) => toast.error(`${t("toast.failed")}: ${error.message}`),
  });

  const passkeys = query.data?.passkeys ?? [];
  const supported = webAuthnSupported();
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
          disabled={!supported || register.isPending || name.trim().length === 0}
          title={supported ? undefined : t("settings.users.passkeys.unsupported")}
          onClick={() => register.mutate(name.trim())}
        >
          <Plus size={14} strokeWidth={2} />
          {register.isPending
            ? t("settings.users.passkeys.registering")
            : t("settings.users.passkeys.register")}
        </Button>
      </div>

      {query.isPending && <p className="text-xs text-zinc-500">{t("settings.common.loading")}</p>}
      {query.isError && <Unavailable error={query.error} />}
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
    onError: (error) => toast.error(`${t("toast.failed")}: ${error.message}`),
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
    onError: (error) => toast.error(`${t("toast.failed")}: ${error.message}`),
  });

  const disable = useMutation({
    mutationFn: () => api.delete<TwoFactorStatus>("/api/v1/auth/2fa"),
    onSuccess: () => toast.success(t("toast.success")),
    onError: (error) => toast.error(`${t("toast.failed")}: ${error.message}`),
    onSettled: () => void refresh(),
  });

  const error = status.error ?? start.error ?? confirm.error ?? disable.error;

  return (
    <Section title={t("settings.users.twoFactor.title")} description={t("settings.users.twoFactor.hint")}>
      {status.isPending && <p className="text-xs text-zinc-500">{t("settings.common.loading")}</p>}
      {status.isError && <Unavailable error={status.error} />}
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
    onError: (error) => toast.error(`${t("toast.failed")}: ${error.message}`),
    onSettled: () => void queryClient.invalidateQueries({ queryKey: ["auth", "sessions"] }),
  });
  const sessions = query.data?.sessions ?? [];

  return (
    <Section title={t("settings.users.sessions.title")} description={t("settings.users.sessions.hint")}>
      {query.isPending && <p className="text-xs text-zinc-500">{t("settings.common.loading")}</p>}
      {query.isError && <Unavailable error={query.error} />}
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
    onError: (error) => toast.error(`${t("toast.failed")}: ${error.message}`),
  });

  const revoke = useMutation({
    mutationFn: (id: string) => api.delete<void>(`/api/v1/auth/device-tokens/${id}`),
    onSuccess: () => toast.success(t("toast.success")),
    onError: (error) => toast.error(`${t("toast.failed")}: ${error.message}`),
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

      {query.isPending && <p className="text-xs text-zinc-500">{t("settings.common.loading")}</p>}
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

/** 用户: accounts, roles, passkeys, 2FA, sessions and device tokens. */
export default function UsersPage() {
  const { t } = useTranslation();
  const api = useApiClient();
  const accounts = useQuery({
    queryKey: ["auth", "users"],
    queryFn: ({ signal }) => api.get<AccountList>("/api/v1/auth/users", undefined, signal),
  });
  const users = accounts.data?.users ?? [];

  return (
    <>
      <h2 className="text-sm font-semibold">{t("settings.users.title")}</h2>

      <Section title={t("settings.users.accounts")} description={t("settings.users.accountsHint")}>
        {accounts.isPending && <p className="text-xs text-zinc-500">{t("settings.common.loading")}</p>}
        {accounts.isError && <Unavailable error={accounts.error} />}
        {accounts.data && users.length === 0 && <Empty />}
        {users.length > 0 && (
          <Table head={[
            t("settings.users.col.username"),
            t("settings.users.col.role"),
            t("settings.users.col.twoFactor"),
            t("settings.users.col.created"),
          ]}>
            {users.map((user) => (
              <Row key={user.id}>
                <td className="font-mono">{user.username}</td>
                <td>
                  <Badge tone={user.role === "admin" ? "default" : "muted"}>
                    {t(`settings.users.role.${user.role}`, { defaultValue: user.role })}
                  </Badge>
                </td>
                <td>
                  {user.two_factor_enabled
                    ? t("settings.users.enabled")
                    : t("settings.users.disabled")}
                </td>
                <td className="font-mono text-zinc-500">{formatTimestamp(user.created_at)}</td>
              </Row>
            ))}
          </Table>
        )}
      </Section>

      <Section title={t("settings.users.roles")} description={t("settings.users.rolesHint")}>
        <ul className="space-y-2 text-xs">
          {ROLES.map((role) => (
            <li key={role} className="flex gap-3">
              <Badge tone={role === "admin" ? "default" : "muted"}>
                {t(`settings.users.role.${role}`)}
              </Badge>
              <span className="text-zinc-500">{t(`settings.users.roleHint.${role}`)}</span>
            </li>
          ))}
        </ul>
      </Section>

      <PasskeysPanel />
      <TwoFactorPanel />
      <SessionsPanel />
      <DeviceTokensPanel />
    </>
  );
}
