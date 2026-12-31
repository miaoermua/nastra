import { useEffect, useState } from "react";
import { useSettingsStore } from "@nastra/settings/store";
import type { ModuleKey } from "../store";
import { MODULE_ICONS } from "./moduleIcons";

/**
 * App glyph: the custom icon URL from settings.desktop.customIcons[appId]
 * when set and loadable, otherwise the built-in lucide icon
 * (docs/design.md "桌面快捷方式"). Falls back on load error.
 */
export function AppIcon({
  appId,
  size,
  strokeWidth = 2,
  className,
}: {
  appId: ModuleKey;
  size: number;
  strokeWidth?: number;
  className?: string;
}) {
  const customIcon = useSettingsStore((state) => state.desktop.customIcons[appId]);
  const [failed, setFailed] = useState(false);

  useEffect(() => setFailed(false), [customIcon]);

  if (customIcon && !failed) {
    return (
      <img
        src={customIcon}
        alt=""
        width={size}
        height={size}
        draggable={false}
        className={className ? `object-contain ${className}` : "object-contain"}
        onError={() => setFailed(true)}
      />
    );
  }

  const Fallback = MODULE_ICONS[appId];
  return <Fallback size={size} strokeWidth={strokeWidth} className={className} />;
}
