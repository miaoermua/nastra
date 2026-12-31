import {
  Folder,
  LayoutDashboard,
  ScrollText,
  Server,
  Settings,
  type LucideIcon,
} from "lucide-react";
import type { ModuleKey } from "../store";

/** Icon per module, matching docs/design.md (lucide, currentColor). */
export const MODULE_ICONS: Record<ModuleKey, LucideIcon> = {
  dashboard: LayoutDashboard,
  services: Server,
  logs: ScrollText,
  files: Folder,
  settings: Settings,
};

export const ALL_MODULE_KEYS: ModuleKey[] = [
  "dashboard",
  "services",
  "logs",
  "files",
  "settings",
];