import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router-dom";
import { cn } from "@nastra/ui";
import { useWindowStore, type ModuleKey } from "../store";

const NAV_ITEMS: Array<{ key: ModuleKey; icon: string }> = [
  { key: "dashboard", icon: "▦" },
  { key: "services", icon: "⚙" },
  { key: "logs", icon: "≡" },
  { key: "files", icon: "🗀" },
  { key: "settings", icon: "⚒" },
];

export function Sidebar() {
  const { t, i18n } = useTranslation();
  const navigate = useNavigate();
  const { activeKey, openWindow, setActive } = useWindowStore();

  function open(key: ModuleKey) {
    openWindow(key, t(`nav.${key}`));
    navigate(`/app/${key}`);
    setActive(key);
  }

  return (
    <nav
      aria-label={t("nav.dashboard")}
      className="flex w-14 shrink-0 flex-col items-center gap-1 border-r border-zinc-200 bg-zinc-50 py-3 dark:border-zinc-800 dark:bg-zinc-900"
    >
      {NAV_ITEMS.map((item) => (
        <button
          key={item.key}
          type="button"
          title={t(`nav.${item.key}`)}
          aria-label={t(`nav.${item.key}`)}
          onClick={() => open(item.key)}
          className={cn(
            "flex h-10 w-10 items-center justify-center rounded-md text-lg",
            "hover:bg-zinc-200 dark:hover:bg-zinc-800",
            activeKey === item.key && "bg-zinc-200 dark:bg-zinc-700",
          )}
        >
          {item.icon}
        </button>
      ))}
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