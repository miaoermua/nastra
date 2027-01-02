import { useEffect, useState } from "react";
import { useSettingsStore } from "@nastra/settings/store";
import { useIconColor } from "../hooks/useIconColor";
import { MODULE_ICONS } from "./moduleIcons";

/**
 * App tile (docs/design.md "图标策略"):
 * - custom icon URL from settings.appearance.customIcons[appId] wins when set
 *   and loadable;
 * - otherwise a rounded tile filled with the app's stable palette colour, a
 *   white lucide glyph when the module has one (manifest icon), or white
 *   initials for icon-less apps.
 */
export function AppIcon({
  appId,
  label,
  size,
  strokeWidth = 2,
  className,
  tile = true,
}: {
  appId: string;
  /** Display name, used for the initials of icon-less apps. */
  label?: string;
  size: number;
  strokeWidth?: number;
  className?: string;
  /** false renders just the glyph/initials without the coloured tile. */
  tile?: boolean;
}) {
  const customIcon = useSettingsStore(
    (state) => state.appearance.customIcons[appId],
  );
  const [failed, setFailed] = useState(false);
  const color = useIconColor(appId);

  useEffect(() => setFailed(false), [customIcon]);

  if (customIcon && !failed) {
    return (
      <img
        src={customIcon}
        alt=""
        width={size}
        height={size}
        draggable={false}
        className={
          className ? `object-contain ${className}` : "object-contain"
        }
        onError={() => setFailed(true)}
      />
    );
  }

  const Glyph = (MODULE_ICONS as Record<string, (typeof MODULE_ICONS)[keyof typeof MODULE_ICONS] | undefined>)[
    appId
  ];
  const initials = (label ?? appId)
    .replace(/[^\p{L}\p{N}\s]/gu, "")
    .split(/\s+/)
    .filter(Boolean)
    .slice(0, 2)
    .map((part) => part[0]?.toUpperCase() ?? "")
    .join("") || appId.slice(0, 2).toUpperCase();

  const content = Glyph ? (
    <Glyph
      size={tile ? Math.round(size * 0.54) : size}
      strokeWidth={strokeWidth}
      className={tile ? "text-white" : className}
    />
  ) : (
    <span
      aria-hidden="true"
      className={
        "select-none font-semibold leading-none text-white " + (className ?? "")
      }
      style={{ fontSize: Math.round(size * (tile ? 0.4 : 0.9)) }}
    >
      {initials}
    </span>
  );

  if (!tile) return content;

  return (
    <span
      data-icon-tile={appId}
      data-icon-color={color}
      aria-hidden="true"
      className={
        "inline-flex shrink-0 items-center justify-center shadow-sm " +
        (className ?? "")
      }
      style={{
        width: size,
        height: size,
        background: color,
        borderRadius: Math.max(6, Math.round(size * 0.28)),
      }}
    >
      {content}
    </span>
  );
}
