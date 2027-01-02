import { useTranslation } from "react-i18next";
import { Link, useParams } from "react-router-dom";
import { Battery, Blocks, Gauge, HardDrive, Network, Palette, Settings, Share2, Users, type LucideIcon } from "lucide-react";
import { SidebarNav, navItemClass } from "@nastra/ui";

/** Fixed order of the settings navigation (docs/design.md). */
export const SETTINGS_SECTIONS = [
  "overview",
  "system",
  "storage",
  "shares",
  "network",
  "power",
  "users",
  "apps",
  "appearance",
] as const;
export type SettingsSection = (typeof SETTINGS_SECTIONS)[number];

export const SECTION_ICONS: Record<SettingsSection, LucideIcon> = {
  overview: Gauge,
  system: Settings,
  storage: HardDrive,
  shares: Share2,
  network: Network,
  power: Battery,
  users: Users,
  apps: Blocks,
  appearance: Palette,
};

export function isSettingsSection(value: string | undefined): value is SettingsSection {
  return value !== undefined && (SETTINGS_SECTIONS as readonly string[]).includes(value);
}

/**
 * Settings navigation, rendered on the window chrome (the `.nui-window-nav`
 * slot of `AppWindow`) so the nav items and the main panel share one rounded
 * shell. `section` pins the active entry for background windows; the focused
 * window reads it from the URL.
 *
 * Kept in its own module (exported as `@nastra/settings/nav`) so the shell
 * can render the nav without pulling the lazy settings pages into the shell
 * chunk.
 */
export function SettingsNav({ section: pinned }: { section?: string } = {}) {
  const { t } = useTranslation();
  const params = useParams<{ section?: string }>();
  const requested = pinned ?? params.section;
  const active: SettingsSection = isSettingsSection(requested) ? requested : "overview";

  return (
    <SidebarNav aria-label={t("nav.settings")}>
      {SETTINGS_SECTIONS.map((id) => {
        const Icon = SECTION_ICONS[id];
        const current = active === id;
        return (
          <Link
            key={id}
            to={`/app/settings/${id}`}
            aria-current={current ? "page" : undefined}
            className={navItemClass(current)}
          >
            <Icon size={15} strokeWidth={2} className="shrink-0" />
            <span className="truncate">{t(`settings.nav.${id}`)}</span>
          </Link>
        );
      })}
    </SidebarNav>
  );
}
