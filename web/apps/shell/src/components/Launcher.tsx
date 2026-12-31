import { useEffect, useMemo, useRef, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { useAppActions } from "../hooks/useAppActions";
import { useApps } from "../hooks/useApps";
import { useBreakpoint } from "../hooks/useBreakpoint";
import { useLauncherStore } from "../stores/useLauncherStore";
import { APP_CATEGORIES, type ModuleKey } from "../stores/persist";
import { LauncherSearch, type LauncherItem } from "./LauncherSearch";

/**
 * macOS Launchpad-style App drawer (docs/design.md "启动台 Launcher"):
 * centered overlay with a breathing margin, full keyboard control (arrows,
 * Enter, Esc, Tab trap) and a search / category / grid body in
 * LauncherSearch. Opened from the top bar launcher button or search pill,
 * the taskbar's launcher button, or the global ⌘K / Ctrl+K hotkey.
 */
export function Launcher() {
  const { t } = useTranslation();
  const open = useLauncherStore((state) => state.open);
  const query = useLauncherStore((state) => state.query);
  const category = useLauncherStore((state) => state.category);
  const selectedIndex = useLauncherStore((state) => state.selectedIndex);
  const closeLauncher = useLauncherStore((state) => state.closeLauncher);
  const setQuery = useLauncherStore((state) => state.setQuery);
  const setCategory = useLauncherStore((state) => state.setCategory);
  const setSelectedIndex = useLauncherStore((state) => state.setSelectedIndex);
  const { apps } = useApps();
  const { openApp } = useAppActions();
  const breakpoint = useBreakpoint();
  const mobile = breakpoint === "mobile";
  const cols = mobile ? 4 : 5;

  const panelRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!open) return;
    const frame = requestAnimationFrame(() => inputRef.current?.focus());
    return () => cancelAnimationFrame(frame);
  }, [open]);

  const items = useMemo<LauncherItem[]>(() => {
    const needle = query.trim().toLowerCase();
    return apps
      .filter((key) => category === "all" || APP_CATEGORIES[key] === category)
      .filter((key) => {
        if (!needle) return true;
        return (
          key.toLowerCase().includes(needle) ||
          t(`nav.${key}`).toLowerCase().includes(needle)
        );
      })
      .map((key) => ({ key, label: t(`nav.${key}`) }));
  }, [apps, category, query, t]);

  if (!open) return null;

  function launch(key: ModuleKey): void {
    closeLauncher();
    openApp(key);
  }

  function onKeyDown(event: ReactKeyboardEvent<HTMLDivElement>): void {
    if (event.key === "Escape") {
      event.preventDefault();
      closeLauncher();
      return;
    }
    if (
      event.key === "ArrowRight" ||
      event.key === "ArrowLeft" ||
      event.key === "ArrowDown" ||
      event.key === "ArrowUp"
    ) {
      event.preventDefault();
      if (items.length === 0) return;
      let next = selectedIndex;
      switch (event.key) {
        case "ArrowRight":
          next = selectedIndex + 1;
          break;
        case "ArrowLeft":
          next = selectedIndex - 1;
          break;
        case "ArrowDown":
          next = selectedIndex + cols;
          break;
        case "ArrowUp":
          next = selectedIndex - cols;
          break;
      }
      if (next < 0) next = items.length + (next % items.length);
      if (next >= items.length) next = next % items.length;
      setSelectedIndex(next);
      return;
    }
    if (event.key === "Enter") {
      event.preventDefault();
      const item = items[selectedIndex] ?? items[0];
      if (item) launch(item.key);
      return;
    }
    if (event.key === "Tab") {
      // Keep keyboard focus cycling inside the dialog.
      const panel = panelRef.current;
      if (!panel) return;
      const focusables = Array.from(
        panel.querySelectorAll<HTMLElement>(
          'button:not([disabled]):not([tabindex="-1"]), input',
        ),
      );
      if (focusables.length === 0) return;
      const current = focusables.indexOf(document.activeElement as HTMLElement);
      const next = event.shiftKey
        ? current <= 0
          ? focusables.length - 1
          : current - 1
        : current === -1 || current === focusables.length - 1
          ? 0
          : current + 1;
      event.preventDefault();
      focusables[next]?.focus();
    }
  }

  return (
    <div
      className={
        "fixed inset-0 z-50 flex items-start justify-center " +
        (mobile ? "px-0 pt-0" : "px-4 pt-20")
      }
    >
      <div
        className="absolute inset-0 bg-black/40 backdrop-blur-sm"
        aria-hidden="true"
        onClick={closeLauncher}
      />
      <div
        ref={panelRef}
        role="dialog"
        aria-modal="true"
        aria-label={t("launcher.title")}
        onKeyDown={onKeyDown}
        className={
          "relative flex w-[720px] max-w-full flex-col overflow-hidden rounded-2xl border border-white/40 bg-white/90 shadow-2xl backdrop-blur-xl dark:border-white/10 dark:bg-zinc-900/90 " +
          (mobile ? "h-full max-h-none w-full rounded-none border-0" : "max-h-[80vh]")
        }
      >
        <LauncherSearch
          inputRef={inputRef}
          items={items}
          selectedIndex={selectedIndex}
          query={query}
          category={category}
          mobile={mobile}
          onQueryChange={setQuery}
          onCategoryChange={setCategory}
          onSelect={setSelectedIndex}
          onLaunch={launch}
          onClose={closeLauncher}
        />

        <div className="flex shrink-0 items-center justify-between border-t border-black/[0.06] px-4 py-2 text-[10px] text-zinc-500 dark:border-white/10">
          <span>{t("launcher.hint")}</span>
          <span className="font-mono">{t("topbar.searchShortcut")}</span>
        </div>
      </div>
    </div>
  );
}
