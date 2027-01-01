import { lazy, Suspense, type ComponentType, type LazyExoticComponent } from "react";
import { useTranslation } from "react-i18next";
import { Link, Navigate, useParams } from "react-router-dom";
import { Blocks, Gauge, HardDrive, Image, Network, Share2, Users, type LucideIcon } from "lucide-react";
import { cn } from "@nastra/ui";

export {
  DECOR_EFFECTS,
  DEFAULT_SETTINGS,
  DEFAULT_WALLPAPER,
  PRESET_BACKGROUNDS,
  PRESET_FALLBACK_COLOR,
  SETTINGS_STORAGE_KEY,
  WALLPAPER_FITS,
  WALLPAPER_PRESETS,
  WALLPAPER_RESOLUTIONS,
  WIDGET_IDS,
  useResolvedTheme,
  useSettingsStore,
  useWallpaperStore,
  useWidgetsStore,
  type ClientSettings,
  type DecorEffectId,
  type PresetWallpaperConfig,
  type WallpaperConfig,
  type WallpaperFit,
  type WallpaperPresetId,
  type WallpaperSettings,
} from "./store";

/** Fixed order of the settings sidebar (docs/design.md). */
export const SETTINGS_SECTIONS = [
  "overview",
  "storage",
  "shares",
  "network",
  "users",
  "apps",
  "desktop",
] as const;
export type SettingsSection = (typeof SETTINGS_SECTIONS)[number];

const SECTION_ICONS: Record<SettingsSection, LucideIcon> = {
  overview: Gauge,
  storage: HardDrive,
  shares: Share2,
  network: Network,
  users: Users,
  apps: Blocks,
  desktop: Image,
};

// One lazy page per section so opening settings only loads the visible panel.
const SECTION_PAGES: Record<SettingsSection, LazyExoticComponent<ComponentType>> = {
  overview: lazy(() => import("./pages/OverviewPage")),
  storage: lazy(() => import("./pages/StoragePage")),
  shares: lazy(() => import("./pages/SharesPage")),
  network: lazy(() => import("./pages/NetworkPage")),
  users: lazy(() => import("./pages/UsersPage")),
  apps: lazy(() => import("./pages/AppsPage")),
  desktop: lazy(() => import("./pages/DesktopPage")),
};

function isSettingsSection(value: string | undefined): value is SettingsSection {
  return value !== undefined && (SETTINGS_SECTIONS as readonly string[]).includes(value);
}

/**
 * Settings module: six sections under /app/settings/<section>, each a lazy
 * page. The section lives in the URL so refresh and sharing keep the view
 * (docs/design.md "设置"). `section` pins the section for a background
 * window in the floating window manager; the active window reads the URL.
 */
export function SettingsPage({ section: fixedSection }: { section?: string } = {}) {
  const { t } = useTranslation();
  const params = useParams<{ section?: string }>();
  const requested = fixedSection ?? params.section;

  if (!isSettingsSection(requested)) {
    return <Navigate to="/app/settings/overview" replace />;
  }
  const section = requested;
  const Page = SECTION_PAGES[section];

  return (
    <div className="flex items-start gap-4">
      <nav aria-label={t("nav.settings")} className="sticky top-0 w-36 shrink-0 space-y-1">
        {SETTINGS_SECTIONS.map((id) => {
          const Icon = SECTION_ICONS[id];
          return (
            <Link
              key={id}
              to={`/app/settings/${id}`}
              aria-current={section === id ? "page" : undefined}
              className={cn(
                "flex items-center gap-2 rounded-md px-2 py-1.5 text-xs",
                "hover:bg-zinc-100 dark:hover:bg-zinc-800",
                section === id && "bg-zinc-200 font-medium dark:bg-zinc-700",
              )}
            >
              <Icon size={14} strokeWidth={2} className="text-zinc-500" />
              {t(`settings.nav.${id}`)}
            </Link>
          );
        })}
      </nav>
      <div className="min-w-0 flex-1 space-y-4">
        <Suspense fallback={<p className="text-xs text-zinc-500">{t("settings.common.loading")}</p>}>
          <Page />
        </Suspense>
      </div>
    </div>
  );
}
