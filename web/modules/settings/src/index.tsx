import { lazy, Suspense, type ComponentType, type LazyExoticComponent } from "react";
import { useTranslation } from "react-i18next";
import { Navigate, useParams } from "react-router-dom";
import { isSettingsSection, type SettingsSection } from "./nav";

export {
  DECOR_EFFECTS,
  DEFAULT_SETTINGS,
  DEFAULT_WALLPAPER,
  LAYOUT_RESET_EVENT,
  THEME_PREFERENCES,
  requestLayoutReset,
  PRESET_BACKGROUNDS,
  PRESET_FALLBACK_COLOR,
  SETTINGS_STORAGE_KEY,
  WALLPAPER_FITS,
  WALLPAPER_PRESETS,
  WALLPAPER_RESOLUTIONS,
  WIDGET_IDS,
  WINDOW_MODES,
  useResolvedTheme,
  useSettingsStore,
  useWallpaperStore,
  useWidgetsStore,
  type ClientSettings,
  type DecorEffectId,
  type ThemePreference,
  type PresetWallpaperConfig,
  type WallpaperConfig,
  type WallpaperFit,
  type WallpaperPresetId,
  type WindowMode,
} from "./store";
export { SETTINGS_SECTIONS, SettingsNav, isSettingsSection, type SettingsSection } from "./nav";

// One lazy page per section so opening settings only loads the visible panel.
const SECTION_PAGES: Record<SettingsSection, LazyExoticComponent<ComponentType>> = {
  overview: lazy(() => import("./pages/OverviewPage")),
  system: lazy(() => import("./pages/SystemPage")),
  storage: lazy(() => import("./pages/StoragePage")),
  shares: lazy(() => import("./pages/SharesPage")),
  network: lazy(() => import("./pages/NetworkPage")),
  power: lazy(() => import("./pages/PowerPage")),
  users: lazy(() => import("./pages/UsersPage")),
  apps: lazy(() => import("./pages/AppsPage")),
  appearance: lazy(() => import("./pages/AppearancePage")),
};

/**
 * Settings module: sections under /app/settings/<section>, each a lazy
 * page rendered in the window's main panel. The section lives in the URL so
 * refresh and sharing keep the view (docs/design.md "设置"). `section` pins
 * the section for a background window in the floating window manager; the
 * active window reads the URL. Switching sections replays the panel motion.
 */
export function SettingsPage({ section: fixedSection }: { section?: string } = {}) {
  const { t } = useTranslation();
  const params = useParams<{ section?: string }>();
  const requested = fixedSection ?? params.section;

  if (requested === "desktop") {
    return <Navigate to="/app/settings/appearance" replace />;
  }
  if (!isSettingsSection(requested)) {
    return <Navigate to="/app/settings/overview" replace />;
  }
  const section = requested;
  const Page = SECTION_PAGES[section];

  return (
    <div key={section} className="nui-anim-panel min-w-0 space-y-4">
      <Suspense fallback={<p className="text-xs text-zinc-500">{t("settings.common.loading")}</p>}>
        <Page />
      </Suspense>
    </div>
  );
}
