import {
  Activity,
  Folder,
  ScrollText,
  Server,
  Settings,
  Sparkles,
  type LucideIcon,
} from "lucide-react";
import { MODULE_KEYS, type ModuleKey } from "../stores/persist";

/** Lucide icon per built-in module, matching the manifest `icon` name (docs/design.md). */
export const MODULE_ICONS: Record<ModuleKey, LucideIcon> = {
  quickstart: Sparkles,
  monitor: Activity,
  services: Server,
  logs: ScrollText,
  files: Folder,
  settings: Settings,
};

export const ALL_MODULE_KEYS: ModuleKey[] = MODULE_KEYS;
