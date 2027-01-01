import type { ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { ExternalLink, History, Sparkles, type LucideIcon } from "lucide-react";
import {
  Badge,
  Button,
  Card,
  CardBody,
  CardHeader,
  ErrorState,
  LoadingState,
  SidebarNav,
  Switch,
  navItemClass,
} from "@nastra/ui";
import { apiErrorDetail, apiErrorTitle, useApiClient, type SystemInfo } from "@nastra/api";
import { useAppActions } from "../hooks/useAppActions";
import {
  RELEASES_PAGE_URL,
  useGitHubReleases,
  type GitHubRelease,
} from "../hooks/useGitHubReleases";
import {
  QUICK_START_VIEWS,
  useQuickStartStore,
  type QuickStartView,
} from "../stores/useQuickStartStore";

const VIEW_ICONS: Record<QuickStartView, LucideIcon> = {
  welcome: Sparkles,
  changelog: History,
};

const LINK_CLASS = "text-[var(--nastra-color-accent)] hover:underline";

/** Quick start sidebar navigation, rendered on the window chrome via AppWindow nav. */
export function QuickStartNav() {
  const { t } = useTranslation();
  const view = useQuickStartStore((state) => state.view);
  const setView = useQuickStartStore((state) => state.setView);

  return (
    <SidebarNav aria-label={t("quickstart.title")}>
      {QUICK_START_VIEWS.map((id) => {
        const Icon = VIEW_ICONS[id];
        const active = view === id;
        return (
          <button
            key={id}
            type="button"
            aria-current={active ? "page" : undefined}
            className={navItemClass(active)}
            onClick={() => setView(id)}
          >
            <Icon size={15} strokeWidth={2} className="shrink-0" />
            <span className="truncate">{t(`quickstart.views.${id}`)}</span>
          </button>
        );
      })}
    </SidebarNav>
  );
}

function WelcomeView() {
  const { t } = useTranslation();
  const api = useApiClient();
  const autoOpen = useQuickStartStore((state) => state.autoOpen);
  const setAutoOpen = useQuickStartStore((state) => state.setAutoOpen);
  const setView = useQuickStartStore((state) => state.setView);
  const { openApp, openSettings } = useAppActions();
  const system = useQuery({
    queryKey: ["system"],
    queryFn: ({ signal }) => api.get<SystemInfo>("/api/v1/system", undefined, signal),
    retry: 0,
  });

  const info = system.data;
  const rows: Array<[string, string]> = [
    [t("quickstart.host"), info?.hostname ?? "—"],
    [t("quickstart.version"), info?.nastra_version ?? "—"],
    [t("quickstart.system"), info?.distro ?? "—"],
    [t("quickstart.kernel"), info?.kernel ?? "—"],
  ];
  const links: Array<{ key: string; label: string; onSelect: () => void }> = [
    { key: "monitor", label: t("quickstart.links.monitor"), onSelect: () => openApp("monitor") },
    { key: "files", label: t("quickstart.links.files"), onSelect: () => openApp("files") },
    { key: "logs", label: t("quickstart.links.logs"), onSelect: () => openApp("logs") },
    {
      key: "desktop",
      label: t("quickstart.links.desktop"),
      onSelect: () => openSettings("desktop"),
    },
  ];

  return (
    <div className="flex-1 space-y-3 overflow-auto p-1">
      <Card>
        <CardBody className="space-y-2 p-4">
          <p className="text-sm font-semibold">{t("quickstart.slogan")}</p>
          <p className="text-xs leading-relaxed text-nui-text-muted">{t("quickstart.intro")}</p>
          <div className="pt-1">
            <Button size="sm" variant="secondary" onClick={() => setView("changelog")}>
              <History size={14} strokeWidth={2} />
              {t("quickstart.openChangelog")}
            </Button>
          </div>
        </CardBody>
      </Card>

      <Card>
        <CardHeader>
          <h3 className="text-sm font-semibold">{t("quickstart.host")}</h3>
        </CardHeader>
        <CardBody className="p-3 text-xs">
          {system.isPending && <LoadingState compact />}
          {system.isError && (
            <ErrorState
              compact
              title={apiErrorTitle(system.error, t)}
              detail={apiErrorDetail(system.error)}
              onRetry={() => void system.refetch()}
            />
          )}
          {system.data && (
            <dl className="grid gap-x-6 gap-y-1.5 sm:grid-cols-2">
              {rows.map(([label, value]) => (
                <div key={label} className="flex items-baseline justify-between gap-3">
                  <dt className="text-nui-text-muted">{label}</dt>
                  <dd className="truncate font-mono">{value}</dd>
                </div>
              ))}
            </dl>
          )}
        </CardBody>
      </Card>

      <Card>
        <CardHeader>
          <h3 className="text-sm font-semibold">{t("quickstart.quickLinks")}</h3>
        </CardHeader>
        <CardBody className="flex flex-wrap gap-2 p-3">
          {links.map((link) => (
            <Button key={link.key} size="sm" variant="secondary" onClick={link.onSelect}>
              {link.label}
            </Button>
          ))}
        </CardBody>
      </Card>

      <Card>
        <CardBody className="flex items-start justify-between gap-3 p-3 text-xs">
          <div className="min-w-0">
            <p className="font-medium">{t("quickstart.autoOpen")}</p>
            <p className="text-nui-text-muted">{t("quickstart.autoOpenHint")}</p>
          </div>
          <Switch
            checked={autoOpen}
            onChange={setAutoOpen}
            label={t("quickstart.autoOpen")}
          />
        </CardBody>
      </Card>
    </div>
  );
}

/* ── Release notes ────────────────────────────────────────────────────── */

const INLINE_PATTERN =
  /(\[[^\]]+\]\(https?:\/\/[^\s)]+\))|(https?:\/\/[^\s<>()]+)|(`[^`]+`)|(\*\*[^*]+\*\*)/g;

/**
 * Inline Markdown subset used by GitHub release notes: links, bare URLs,
 * inline code and bold. Rendered as React nodes (never raw HTML), so release
 * text cannot inject markup.
 */
function inlineNodes(text: string, keyPrefix: string): ReactNode[] {
  const nodes: ReactNode[] = [];
  let last = 0;
  let index = 0;
  for (const match of text.matchAll(INLINE_PATTERN)) {
    const start = match.index ?? 0;
    if (start > last) nodes.push(text.slice(last, start));
    const [whole, markdownLink, rawUrl, code, bold] = match;
    const key = `${keyPrefix}-${index}`;
    if (markdownLink) {
      const split = whole.indexOf("](");
      const label = whole.slice(1, split);
      const href = whole.slice(split + 2, -1);
      nodes.push(
        <a key={key} href={href} target="_blank" rel="noreferrer noopener" className={LINK_CLASS}>
          {label}
        </a>,
      );
    } else if (rawUrl) {
      nodes.push(
        <a key={key} href={rawUrl} target="_blank" rel="noreferrer noopener" className={LINK_CLASS}>
          {rawUrl}
        </a>,
      );
    } else if (code) {
      nodes.push(
        <code key={key} className="rounded bg-nui-surface-muted px-1 font-mono text-[11px]">
          {code.slice(1, -1)}
        </code>,
      );
    } else if (bold) {
      nodes.push(<strong key={key}>{bold.slice(2, -2)}</strong>);
    }
    last = start + whole.length;
    index += 1;
  }
  if (last < text.length) nodes.push(text.slice(last));
  return nodes;
}

/**
 * Block-level Markdown subset: headings, bullet lists, fenced code and
 * paragraphs. Enough for release notes without pulling in a Markdown
 * dependency.
 */
function ReleaseNotes({ body }: { body: string }) {
  const lines = body.replace(/\r\n/g, "\n").split("\n");
  const blocks: ReactNode[] = [];
  let index = 0;
  while (index < lines.length) {
    const line = lines[index] ?? "";

    if (line.trimStart().startsWith("```")) {
      const code: string[] = [];
      index += 1;
      while (index < lines.length && !(lines[index] ?? "").trimStart().startsWith("```")) {
        code.push(lines[index] ?? "");
        index += 1;
      }
      index += 1; // closing fence, or past the end when it is missing
      blocks.push(
        <pre
          key={`block-${blocks.length}`}
          className="overflow-x-auto rounded-nui-sm bg-nui-surface-muted p-2 font-mono text-[11px]"
        >
          {code.join("\n")}
        </pre>,
      );
      continue;
    }

    const heading = /^\s*(#{1,6})\s+(.*)$/.exec(line);
    if (heading) {
      const level = heading[1]?.length ?? 1;
      const className =
        level <= 2 ? "text-xs font-semibold" : "text-[11px] font-semibold text-nui-text-muted";
      blocks.push(
        <p key={`block-${blocks.length}`} className={className}>
          {inlineNodes(heading[2] ?? "", `h-${blocks.length}`)}
        </p>,
      );
      index += 1;
      continue;
    }

    if (/^\s*[-*]\s+/.test(line)) {
      const items: string[] = [];
      while (index < lines.length && /^\s*[-*]\s+/.test(lines[index] ?? "")) {
        items.push((lines[index] ?? "").replace(/^\s*[-*]\s+/, ""));
        index += 1;
      }
      const key = `block-${blocks.length}`;
      blocks.push(
        <ul key={key} className="list-disc space-y-0.5 pl-4">
          {items.map((item, itemIndex) => (
            <li key={itemIndex}>{inlineNodes(item, `${key}-li-${itemIndex}`)}</li>
          ))}
        </ul>,
      );
      continue;
    }

    if (line.trim() === "") {
      index += 1;
      continue;
    }

    const paragraph: string[] = [];
    while (index < lines.length) {
      const current = lines[index] ?? "";
      if (
        current.trim() === "" ||
        current.trimStart().startsWith("```") ||
        /^\s*#{1,6}\s+/.test(current) ||
        /^\s*[-*]\s+/.test(current)
      ) {
        break;
      }
      paragraph.push(current.trim());
      index += 1;
    }
    blocks.push(
      <p key={`block-${blocks.length}`}>
        {inlineNodes(paragraph.join(" "), `p-${blocks.length}`)}
      </p>,
    );
  }
  return <div className="space-y-1.5 text-xs leading-relaxed">{blocks}</div>;
}

function ReleaseCard({ release }: { release: GitHubRelease }) {
  const { t, i18n } = useTranslation();
  const published = release.published_at ? new Date(release.published_at) : null;
  const date = published
    ? published.toLocaleDateString(i18n.language === "zh" ? "zh-CN" : "en-US", {
        year: "numeric",
        month: "short",
        day: "numeric",
      })
    : null;
  const title = release.name?.trim() || release.tag_name;

  return (
    <Card>
      <CardHeader>
        <div className="min-w-0">
          <div className="flex flex-wrap items-center gap-2">
            <h3 className="truncate text-sm font-semibold">{title}</h3>
            {release.prerelease && (
              <Badge tone="warning">{t("quickstart.prerelease")}</Badge>
            )}
          </div>
          <p className="mt-0.5 text-[11px] text-nui-text-muted">
            <span className="font-mono">{release.tag_name}</span>
            {date ? ` · ${t("quickstart.published")} ${date}` : ""}
          </p>
        </div>
        <a
          href={release.html_url}
          target="_blank"
          rel="noreferrer noopener"
          className={`inline-flex shrink-0 items-center gap-1 text-[11px] ${LINK_CLASS}`}
        >
          {t("quickstart.viewOnGitHub")}
          <ExternalLink size={12} strokeWidth={2} />
        </a>
      </CardHeader>
      <CardBody className="p-3">
        {release.body?.trim() ? (
          <ReleaseNotes body={release.body} />
        ) : (
          <p className="text-xs text-nui-text-muted">{t("quickstart.noNotes")}</p>
        )}
      </CardBody>
    </Card>
  );
}

function ChangelogView() {
  const { t } = useTranslation();
  const query = useGitHubReleases(true);
  const releases = query.data ?? [];

  if (query.isPending) {
    return (
      <div className="flex-1 overflow-auto p-1">
        <LoadingState compact label={t("quickstart.loading")} />
      </div>
    );
  }

  if (query.isError) {
    return (
      <div className="flex-1 space-y-2 overflow-auto p-1">
        <ErrorState
          compact
          title={apiErrorTitle(query.error, t)}
          detail={apiErrorDetail(query.error)}
          onRetry={() => void query.refetch()}
        />
        <div className="flex flex-wrap items-center gap-2">
          <a
            href={RELEASES_PAGE_URL}
            target="_blank"
            rel="noreferrer noopener"
            className={`inline-flex items-center gap-1 text-xs ${LINK_CLASS}`}
          >
            {t("quickstart.viewOnGitHub")}
            <ExternalLink size={12} strokeWidth={2} />
          </a>
        </div>
      </div>
    );
  }

  if (releases.length === 0) {
    return (
      <div className="flex-1 space-y-2 overflow-auto p-1">
        <p className="py-2 text-xs">{t("quickstart.empty")}</p>
        <p className="text-xs text-nui-text-muted">{t("quickstart.emptyHint")}</p>
        <a
          href={RELEASES_PAGE_URL}
          target="_blank"
          rel="noreferrer noopener"
          className={`inline-flex items-center gap-1 text-xs ${LINK_CLASS}`}
        >
          {t("quickstart.viewOnGitHub")}
          <ExternalLink size={12} strokeWidth={2} />
        </a>
      </div>
    );
  }

  return (
    <div className="flex-1 space-y-3 overflow-auto p-1">
      {releases.map((release) => (
        <ReleaseCard key={release.id} release={release} />
      ))}
    </div>
  );
}

/**
 * Quick start app (`/app/quickstart`): the first window the desktop opens by
 * itself. Two sidebar views — 欢迎 (what Nastra is, this host, quick links,
 * the "open at startup" switch) and 版本变更 (GitHub releases of the Nastra
 * repository). The changelog is only fetched while that view is open.
 */
export function QuickStartPage() {
  const view = useQuickStartStore((state) => state.view);
  return (
    <div className="flex h-full min-h-0 flex-col">
      {view === "welcome" ? <WelcomeView /> : <ChangelogView />}
    </div>
  );
}
