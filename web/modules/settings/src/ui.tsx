import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ApiError } from "@nastra/api";
import { Card, CardBody, CardHeader } from "@nastra/ui";

/** Card with a header, used for every block inside a settings section. */
export function Section({
  title,
  description,
  actions,
  children,
}: {
  title: string;
  description?: string;
  actions?: ReactNode;
  children: ReactNode;
}) {
  return (
    <Card>
      <CardHeader className="gap-3">
        <div className="min-w-0">
          <h3 className="text-sm font-semibold">{title}</h3>
          {description && <p className="mt-0.5 text-xs text-zinc-500">{description}</p>}
        </div>
        {actions}
      </CardHeader>
      <CardBody className="overflow-x-auto">{children}</CardBody>
    </Card>
  );
}

export function Loading() {
  const { t } = useTranslation();
  return <p className="text-xs text-zinc-500">{t("settings.common.loading")}</p>;
}

export function Empty() {
  const { t } = useTranslation();
  return <p className="text-xs text-zinc-500">{t("settings.common.empty")}</p>;
}

/** Error state: the code is what clients act on (docs/api.md). */
export function Unavailable({ error }: { error?: unknown }) {
  const { t } = useTranslation();
  const detail =
    error instanceof ApiError
      ? `${error.code}: ${error.message}`
      : error instanceof Error
        ? error.message
        : "";
  return (
    <p className="text-xs text-zinc-500">
      {t("settings.common.unavailable")}
      {detail ? ` — ${detail}` : ""}
    </p>
  );
}

export function Table({ head, children }: { head: string[]; children: ReactNode }) {
  return (
    <table className="w-full text-left text-xs">
      <thead>
        <tr className="text-zinc-500">
          {head.map((label) => (
            <th key={label} scope="col" className="py-1 pr-3 font-medium">
              {label}
            </th>
          ))}
        </tr>
      </thead>
      <tbody>{children}</tbody>
    </table>
  );
}

export function Row({ children }: { children: ReactNode }) {
  return (
    <tr className="border-t border-zinc-100 dark:border-zinc-800 [&>td]:py-1.5 [&>td]:pr-3">
      {children}
    </tr>
  );
}
