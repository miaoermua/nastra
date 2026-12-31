import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router-dom";
import { cn } from "@nastra/ui";
import { useWindowStore, type ModuleKey } from "../store";
import { MODULE_ICONS } from "./moduleIcons";

const NAV_ITEMS: ModuleKey[] = ["dashboard", "services", "logs", "files", "settings"];

export function Sidebar() {
  const { t, i18n } = useTranslation();
  const navigate = useNavigate();
  const { activeKey, openModes, openWindow, setActive } = useWindowStore();

  // Sidebar follows the icon's open mode (docs/design.md).
  function open(key: ModuleKey) {
    if ((openModes[key] ?? "window") === "tab") {
      window.open(`/app/${key}`, "_blank");
      return;
    }
    openWindow(key, t(`nav.${key}`));
    navigate(`/app/${key}`);
    setActive(key);
  }

  return (
    <nav
      aria-label={t("nav.dashboard")}
      className="flex w-14 shrink-0 flex-col items-center gap-1 border-r border-zinc-200 bg-zinc-50 py-3 dark:border-zinc-800 dark:bg-zinc-900"
    >
      {NAV_ITEMS.map((key) => {
        const Icon = MODULE_ICONS[key];
        return (
          <button
            key={key}
            type="button"
            title={t(`nav.${key}`)}
            aria-label={t(`nav.${key}`)}
            onClick={() => open(key)}
            className={cn(
              "flex h-10 w-10 items-center justify-center rounded-md",
              "hover:bg-zinc-200 dark:hover:bg-zinc-800",
              activeKey === key && "bg-zinc-200 dark:bg-zinc-700",
            )}
          >
            <Icon size={20} strokeWidth={2} />
          </button>
        );
      })}
      <div className="mt-auto">
        <button
          type="button"
          onClick={() => void i18n.changeLanguage(i18n.language === "zh" ? "en" : "zh")}
          className="h-8 w-10 rounded-md text-xs text-zinc-500 hover:bg-zinc-200 dark:hover:bg-zinc-800"
        >
          {i18n.language === "zh" ? "EN" : "中"}
        </button>
      </div>
    </nav>
  );
}