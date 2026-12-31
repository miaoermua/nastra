import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { useApiClient } from "@nastra/api";
import { Badge } from "@nastra/ui";
import { formatTimestamp } from "../format";
import type { AccountList } from "../types";
import { Empty, Row, Section, Table, Unavailable } from "../ui";

const ROLES = ["admin", "user"] as const;

/** 用户: accounts, roles, passkeys/2FA, sessions and device tokens. */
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
    </>
  );
}
