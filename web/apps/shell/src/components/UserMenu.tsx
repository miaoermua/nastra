import { useEffect, useRef, useState, type CSSProperties } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router-dom";
import { LogOut, Palette, User } from "lucide-react";
import { useApiClient } from "@nastra/api";
import { cn } from "@nastra/ui";
import { useAppActions } from "../hooks/useAppActions";

/** User menu shared by the mobile header and taskbar account button. */
export function UserMenu({
  direction = "down",
  showName = false,
}: {
  direction?: "down" | "up";
  /** Show the account label next to the avatar (taskbar variant). */
  showName?: boolean;
}) {
  const { t } = useTranslation();
  const api = useApiClient();
  const navigate = useNavigate();
  const { openSettings } = useAppActions();
  const [open, setOpen] = useState(false);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const [anchor, setAnchor] = useState<{
    left: number;
    right: number;
    top: number;
    bottom: number;
  } | null>(null);

  // Portal the menu to <body> so backdrop-filter ancestors do not affect fixed positioning.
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
            setAnchor({ left: rect.left, right: rect.right, top: rect.top, bottom: rect.bottom });
          }
          setOpen((value) => !value);
        }}
        className={cn(
          "nui-interactive flex items-center gap-2 rounded-full",
          "hover:bg-[var(--nastra-color-surface-hover)]",
          showName ? "h-10 w-full rounded-nui-lg px-2 text-left text-xs" : "h-8 w-8 justify-center",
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
              className="nui-anim-pop nui-glass-strong z-50 w-60 origin-top-right rounded-nui-xl border border-nui-border p-1.5 text-xs text-nui-text shadow-nui-menu"
            >
              <button
                type="button"
                role="menuitem"
                onClick={() => {
                  setOpen(false);
                  openSettings("appearance");
                }}
                className="nui-interactive flex w-full items-center gap-2 rounded-nui-sm px-2 py-1.5 hover:bg-[var(--nastra-color-surface-hover)]"
              >
                <Palette size={14} className="text-zinc-500" />
                {t("userMenu.appearance")}
              </button>

              <hr className="my-1 border-nui-border" />

              <button
                type="button"
                role="menuitem"
                onClick={() => void logout()}
                className="nui-interactive flex w-full items-center gap-2 rounded-nui-sm px-2 py-1.5 text-[var(--nastra-color-danger)] hover:bg-[var(--nastra-color-danger-soft)]"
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
