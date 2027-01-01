import { useEffect, useRef, useState, type CSSProperties } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router-dom";
import { Check, Info, Languages, LogOut, Palette, RotateCcw, User } from "lucide-react";
import { useApiClient } from "@nastra/api";
import { cn } from "@nastra/ui";
import { useAppActions } from "../hooks/useAppActions";
import { useTopBarStore } from "../stores/useTopBarStore";
import { useShellStore } from "../stores/useShellStore";
import type { ThemePreference } from "../stores/persist";

const THEME_OPTIONS: ThemePreference[] = ["light", "dark", "system"];

/**
 * User menu shared by the top bar (dropdown) and the taskbar footer (opens
 * upward): language, theme, wallpaper, reset layout, lock / sign out
 * (docs/design.md "顶栏").
 */
export function UserMenu({
  direction = "down",
  showName = false,
}: {
  direction?: "down" | "up";
  /** Show the account label next to the avatar (taskbar variant). */
  showName?: boolean;
}) {
  const { t, i18n } = useTranslation();
  const api = useApiClient();
  const navigate = useNavigate();
  const { openSettings } = useAppActions();
  const { theme, setTheme } = useTopBarStore();
  const resetLayout = useShellStore((state) => state.resetLayout);
  const [open, setOpen] = useState(false);
  const [about, setAbout] = useState(false);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const [anchor, setAnchor] = useState<{
    left: number;
    right: number;
    top: number;
    bottom: number;
  } | null>(null);

  // The menu is portalled to <body>: the taskbar/top bar use backdrop-filter,
  // which would otherwise become the containing block for fixed children.
  const menuStyle: CSSProperties =
    direction === "up"
      ? {
          position: "fixed",
          left: Math.max(8, anchor?.left ?? 8),
          bottom: Math.max(8, window.innerHeight - (anchor?.top ?? window.innerHeight) + 8),
        }
      : {
          position: "fixed",
          right: Math.max(8, window.innerWidth - (anchor?.right ?? window.innerWidth)),
          top: (anchor?.bottom ?? 40) + 6,
        };

  useEffect(() => {
    if (!open) return;
    function onKey(event: KeyboardEvent): void {
      if (event.key === "Escape") setOpen(false);
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open]);

  async function logout(): Promise<void> {
    setOpen(false);
    try {
      await api.post("/api/v1/auth/logout");
    } catch {
      // Already logged out or offline: still land on the login page.
    }
    navigate("/login");
  }

  return (
    <div className="relative">
      <button
        ref={triggerRef}
        type="button"
        aria-label={t("userMenu.label")}
        aria-expanded={open}
        aria-haspopup="menu"
        onClick={() => {
          if (!open && triggerRef.current) {
            const rect = triggerRef.current.getBoundingClientRect();
            setAnchor({
              left: rect.left,
              right: rect.right,
              top: rect.top,
              bottom: rect.bottom,
            });
          }
          setOpen((value) => !value);
        }}
        className={cn(
          "flex items-center gap-2 rounded-full transition-colors",
          "hover:bg-black/[0.06] dark:hover:bg-white/[0.08]",
          showName ? "h-10 w-full rounded-xl px-2 text-left text-xs" : "h-7 w-7 justify-center",
        )}
      >
        <span className="flex h-7 w-7 shrink-0 items-center justify-center rounded-full bg-gradient-to-br from-indigo-500 to-sky-500 text-white shadow-sm">
          <User size={14} strokeWidth={2} />
        </span>
        {showName && (
          <span className="min-w-0 flex-1">
            <span className="block truncate font-medium">{t("userMenu.account")}</span>
            <span className="block truncate text-[10px] text-zinc-500">{t("userMenu.role")}</span>
          </span>
        )}
      </button>

      {open &&
        createPortal(
          <>
            <div className="fixed inset-0 z-40" onClick={() => setOpen(false)} />
            <div
              role="menu"
              aria-label={t("userMenu.label")}
              style={menuStyle}
              className="z-50 w-60 rounded-xl border border-black/10 bg-white/95 p-1.5 text-xs shadow-2xl backdrop-blur-xl dark:border-white/10 dark:bg-zinc-900/95"
            >
            <button
              type="button"
              role="menuitem"
              onClick={() => void i18n.changeLanguage(i18n.language === "zh" ? "en" : "zh")}
              className="flex w-full items-center gap-2 rounded-lg px-2 py-1.5 hover:bg-black/[0.05] dark:hover:bg-white/[0.08]"
            >
              <Languages size={14} className="text-zinc-500" />
              <span className="flex-1 text-left">{t("userMenu.language")}</span>
              <span className="text-zinc-500">{i18n.language === "zh" ? "English" : "中文"}</span>
            </button>

            <div className="px-2 pb-1 pt-2 text-[10px] font-medium uppercase tracking-wide text-zinc-500">
              {t("userMenu.theme")}
            </div>
            <div role="group" aria-label={t("userMenu.theme")} className="grid grid-cols-3 gap-1 px-1 pb-1">
              {THEME_OPTIONS.map((option) => (
                <button
                  key={option}
                  type="button"
                  role="menuitemradio"
                  aria-checked={theme === option}
                  onClick={() => setTheme(option)}
                  className={cn(
                    "flex items-center justify-center gap-1 rounded-lg px-1.5 py-1.5",
                    theme === option
                      ? "bg-zinc-900 text-zinc-50 dark:bg-zinc-50 dark:text-zinc-900"
                      : "hover:bg-black/[0.05] dark:hover:bg-white/[0.08]",
                  )}
                >
                  {theme === option && <Check size={10} strokeWidth={2.5} />}
                  {t(`userMenu.${option}`)}
                </button>
              ))}
            </div>

            <hr className="my-1 border-black/10 dark:border-white/10" />

            <button
              type="button"
              role="menuitem"
              onClick={() => {
                setOpen(false);
                openSettings("desktop");
              }}
              className="flex w-full items-center gap-2 rounded-lg px-2 py-1.5 hover:bg-black/[0.05] dark:hover:bg-white/[0.08]"
            >
              <Palette size={14} className="text-zinc-500" />
              {t("userMenu.wallpaper")}
            </button>
            <button
              type="button"
              role="menuitem"
              onClick={() => {
                resetLayout();
                setOpen(false);
              }}
              className="flex w-full items-center gap-2 rounded-lg px-2 py-1.5 hover:bg-black/[0.05] dark:hover:bg-white/[0.08]"
            >
              <RotateCcw size={14} className="text-zinc-500" />
              {t("userMenu.resetLayout")}
            </button>

            <hr className="my-1 border-black/10 dark:border-white/10" />

            <button
              type="button"
              role="menuitem"
              aria-expanded={about}
              onClick={() => setAbout((value) => !value)}
              className="flex w-full items-center gap-2 rounded-lg px-2 py-1.5 hover:bg-black/[0.05] dark:hover:bg-white/[0.08]"
            >
              <Info size={14} className="text-zinc-500" />
              {t("userMenu.about")}
            </button>
            {about && (
              <div className="mx-1 mb-1 rounded-lg bg-black/[0.04] p-2 leading-relaxed whitespace-pre-wrap text-[10px] text-zinc-600 dark:bg-white/[0.06] dark:text-zinc-300">
                {t("userMenu.aboutBody")}
              </div>
            )}

            <button
              type="button"
              role="menuitem"
              onClick={() => void logout()}
              className="flex w-full items-center gap-2 rounded-lg px-2 py-1.5 text-red-600 hover:bg-red-50 dark:text-red-400 dark:hover:bg-red-950/50"
            >
              <LogOut size={14} />
              {t("userMenu.logout")}
            </button>
          </div>
        </>,
          document.body,
        )}
    </div>
  );
}
