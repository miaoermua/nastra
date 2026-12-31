import type { KeyboardEvent as ReactKeyboardEvent, ReactNode, RefObject } from "react";
import { useTranslation } from "react-i18next";
import { Search, X } from "lucide-react";
import { cn } from "@nastra/ui";
import type { LauncherCategory } from "../stores/useLauncherStore";
import type { ModuleKey } from "../stores/persist";
import { AppIcon } from "./AppIcon";

export const LAUNCHER_CATEGORIES: LauncherCategory[] = ["all", "system", "storage", "tools"];

export interface LauncherItem {
  key: ModuleKey;
  label: string;
}

/** Wrap the matched substring in a highlight mark. */
export function highlightMatch(label: string, query: string): ReactNode {
  const needle = query.trim();
  if (!needle) return label;
  const index = label.toLowerCase().indexOf(needle.toLowerCase());
  if (index < 0) return label;
  return (
    <>
      {label.slice(0, index)}
      <mark className="rounded bg-amber-200/80 px-0.5 text-inherit dark:bg-amber-400/30">
        {label.slice(index, index + needle.length)}
      </mark>
      {label.slice(index + needle.length)}
    </>
  );
}

export interface LauncherSearchProps {
  inputRef: RefObject<HTMLInputElement | null>;
  items: LauncherItem[];
  selectedIndex: number;
  query: string;
  category: LauncherCategory;
  mobile: boolean;
  onQueryChange: (value: string) => void;
  onCategoryChange: (category: LauncherCategory) => void;
  onSelect: (index: number) => void;
  onLaunch: (key: ModuleKey) => void;
  onClose: () => void;
}

/**
 * Launchpad body (docs/design.md "启动台 Launcher"): auto-focused search box,
 * category tabs and the large icon grid. Keyboard handling lives in Launcher,
 * which owns the filtered `items` and the selected index.
 */
export function LauncherSearch({
  inputRef,
  items,
  selectedIndex,
  query,
  category,
  mobile,
  onQueryChange,
  onCategoryChange,
  onSelect,
  onLaunch,
  onClose,
}: LauncherSearchProps) {
  const { t } = useTranslation();

  return (
    <>
      <div className="flex shrink-0 items-center gap-2 border-b border-black/[0.06] px-4 py-3 dark:border-white/10">
        <Search size={16} strokeWidth={2} className="text-zinc-400" />
        <input
          ref={inputRef}
          type="search"
          value={query}
          onChange={(event) => onQueryChange(event.target.value)}
          placeholder={t("launcher.placeholder")}
          aria-label={t("launcher.placeholder")}
          autoFocus
          className="min-w-0 flex-1 bg-transparent text-sm outline-none placeholder:text-zinc-400"
        />
        <button
          type="button"
          onClick={onClose}
          aria-label={t("launcher.close")}
          className="rounded-md p-1 text-zinc-400 hover:bg-black/[0.06] hover:text-zinc-700 dark:hover:bg-white/10 dark:hover:text-zinc-200"
        >
          <X size={14} strokeWidth={2} />
        </button>
      </div>

      <div
        role="tablist"
        aria-label={t("launcher.title")}
        className="flex shrink-0 gap-1 border-b border-black/[0.06] px-3 py-1.5 dark:border-white/10"
      >
        {LAUNCHER_CATEGORIES.map((id) => (
          <button
            key={id}
            type="button"
            role="tab"
            aria-selected={category === id}
            onClick={() => onCategoryChange(id)}
            className={cn(
              "rounded-full px-3 py-1 text-xs transition-colors",
              category === id
                ? "bg-zinc-900 font-medium text-zinc-50 dark:bg-zinc-50 dark:text-zinc-900"
                : "text-zinc-500 hover:bg-black/[0.05] dark:hover:bg-white/[0.08]",
            )}
          >
            {t(`launcher.categories.${id}`)}
          </button>
        ))}
      </div>

      <div className="min-h-0 flex-1 overflow-auto p-5">
        {items.length === 0 ? (
          <p className="py-10 text-center text-xs text-zinc-500">{t("launcher.empty")}</p>
        ) : (
          <div
            role="listbox"
            aria-label={t("launcher.title")}
            className={cn("grid gap-5", mobile ? "grid-cols-4" : "grid-cols-5")}
          >
            {items.map((item, index) => {
              const selected = index === selectedIndex;
              return (
                <button
                  key={item.key}
                  type="button"
                  role="option"
                  aria-selected={selected}
                  tabIndex={-1}
                  data-launcher-item={item.key}
                  onClick={() => onLaunch(item.key)}
                  onMouseEnter={() => onSelect(index)}
                  className={
                    "flex flex-col items-center gap-1.5 rounded-2xl p-2 transition-all duration-150 " +
                    (selected
                      ? "scale-105 bg-black/[0.06] shadow-lg dark:bg-white/[0.08]"
                      : "hover:scale-105 hover:bg-black/[0.04] hover:shadow-lg dark:hover:bg-white/[0.06]")
                  }
                >
                  <AppIcon appId={item.key} label={item.label} size={56} />
                  <span className="w-full truncate text-center text-[11px]">
                    {highlightMatch(item.label, query)}
                  </span>
                </button>
              );
            })}
          </div>
        )}
      </div>
    </>
  );
}
