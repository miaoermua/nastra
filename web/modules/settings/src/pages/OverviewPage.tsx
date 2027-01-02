import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Link } from "react-router-dom";
import { ArrowRight } from "lucide-react";
import { useApiClient, type SystemInfo } from "@nastra/api";
import { formatUptime } from "../format";
import { Loading, Section, Unavailable } from "../ui";

const QUICK_LINKS = ["storage", "network", "power", "users", "apps", "appearance"] as const;

/** 概览: system summary, version and shortcuts into the other sections. */
export default function OverviewPage() {
  const { t } = useTranslation();
  const api = useApiClient();
  const system = useQuery({
    queryKey: ["system"],
    queryFn: ({ signal }) => api.get<SystemInfo>("/api/v1/system", undefined, signal),
  });

  const rows: Array<[string, string]> = system.data
    ? [
        [t("settings.overview.hostname"), system.data.hostname],
        [t("settings.overview.distribution"), system.data.distro],
        [t("settings.overview.kernel"), system.data.kernel],
        [t("settings.overview.uptime"), formatUptime(system.data.uptime_seconds)],
        [t("settings.overview.version"), system.data.nastra_version ?? t("settings.common.unknown")],
      ]
    : [];

  return (
    <>
      <Section title={t("settings.overview.system")} description={t("settings.overview.description")}>
        {system.isPending && <Loading />}
        {system.isError && <Unavailable error={system.error} onRetry={() => void system.refetch()} />}
        {system.data && (
          <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5 text-xs">
            {rows.map(([label, value]) => (
              <div key={label} className="contents">
                <dt className="text-zinc-500">{label}</dt>
                <dd className="font-mono">{value}</dd>
              </div>
            ))}
          </dl>
        )}
      </Section>

      <Section title={t("settings.overview.quickLinks")}>
        <ul className="grid gap-2 sm:grid-cols-2">
          {QUICK_LINKS.map((id) => (
            <li key={id}>
              <Link
                to={`/app/settings/${id}`}
                className="flex items-center justify-between gap-2 rounded-md border border-zinc-200 px-3 py-2 text-xs hover:bg-zinc-50 dark:border-zinc-800 dark:hover:bg-zinc-800"
              >
                <span className="min-w-0">
                  <span className="block font-medium">{t(`settings.overview.links.${id}.title`)}</span>
                  <span className="mt-0.5 block truncate text-zinc-500">
                    {t(`settings.overview.links.${id}.description`)}
                  </span>
                </span>
                <ArrowRight size={14} strokeWidth={2} className="shrink-0 text-zinc-400" />
              </Link>
            </li>
          ))}
        </ul>
      </Section>
    </>
  );
}
