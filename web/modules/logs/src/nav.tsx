import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { SidebarNav, navItemClass } from "@nastra/ui";
import { LOGS_VIEWS, setLogsView, useLogsView, type LogsView } from "./viewState";

function Glyph({ children }: { children: ReactNode }) {
  return (
    <svg
      viewBox="0 0 16 16"
      width="15"
      height="15"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.4}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {children}
    </svg>
  );
}

const VIEW_GLYPHS: Record<LogsView, ReactNode> = {
  all: (
    <Glyph>
      <path d="M3 4.5h10M3 8h10M3 11.5h7" />
    </Glyph>
  ),
  kernel: (
    <Glyph>
      <rect x="3" y="3" width="10" height="10" rx="2" />
      <path d="M6 6h4v4H6z" />
    </Glyph>
  ),
  warning: (
    <Glyph>
      <path d="M8 2.5 14 13H2L8 2.5Z" />
      <path d="M8 6.5v3M8 11.2v.3" />
    </Glyph>
  ),
  error: (
    <Glyph>
      <circle cx="8" cy="8" r="5.5" />
      <path d="M8 5v3.5M8 10.8v.3" />
    </Glyph>
  ),
  critical: (
    <Glyph>
      <path d="M5.2 1.8h5.6l3.4 3.4v5.6l-3.4 3.4H5.2L1.8 10.8V5.2L5.2 1.8Z" />
      <path d="M8 5.2v3.4M8 10.8v.3" />
    </Glyph>
  ),
};

/** Logs sidebar navigation, rendered on the window chrome via AppWindow nav. */
export function LogsNav() {
  const { t } = useTranslation();
  const view = useLogsView();

  return (
    <SidebarNav aria-label={t("logs.title")}>
      {LOGS_VIEWS.map((id) => {
        const active = view === id;
        return (
          <button
            key={id}
            type="button"
            aria-current={active ? "page" : undefined}
            className={navItemClass(active)}
            onClick={() => setLogsView(id)}
          >
            <span className="inline-flex shrink-0 items-center justify-center">
              {VIEW_GLYPHS[id]}
            </span>
            <span className="truncate">{t(`logs.views.${id}`)}</span>
          </button>
        );
      })}
    </SidebarNav>
  );
}
