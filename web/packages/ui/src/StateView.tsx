import { createContext, useContext, type ReactNode } from "react";
import { Button } from "./Button";

/**
 * Translation bridge for the shared state components. @nastra/ui has no
 * i18next dependency; the shell supplies its `t` once at the root so labels
 * follow the active language without adding a package dependency.
 */
const StateTranslatorContext = createContext<(key: string) => string>((key) => key);

export function StateTranslatorProvider({
  translate,
  children,
}: {
  translate: (key: string) => string;
  children: ReactNode;
}) {
  return (
    <StateTranslatorContext.Provider value={translate}>
      {children}
    </StateTranslatorContext.Provider>
  );
}

function useLabel(key: string, fallback: string): string {
  const translate = useContext(StateTranslatorContext);
  const value = translate(key);
  return value === key ? fallback : value;
}

/** Shared loading state for every app and settings section. */
export function LoadingState({
  label,
  compact = false,
}: {
  label?: string;
  compact?: boolean;
}) {
  const fallback = useLabel("error.loading", "Loading…");
  return (
    <div
      role="status"
      aria-busy="true"
      className={`flex items-center gap-2 text-nui-text-muted ${compact ? "text-xs" : "text-sm"}`}
    >
      <span
        aria-hidden="true"
        className="inline-block h-3 w-3 shrink-0 animate-spin rounded-full border-2 border-nui-border border-t-nui-accent"
      />
      <span>{label ?? fallback}</span>
    </div>
  );
}

/** Shared error state. `title` comes from `apiErrorTitle`, `detail` from `apiErrorDetail`. */
export function ErrorState({
  title,
  detail,
  onRetry,
  compact = false,
}: {
  title?: string;
  detail?: string;
  onRetry?: () => void;
  compact?: boolean;
}) {
  const retryLabel = useLabel("error.retry", "Retry");
  const unknownLabel = useLabel("error.unknown", "Request failed");
  return (
    <div
      role="alert"
      className={`flex flex-wrap items-start gap-x-3 gap-y-1.5 ${compact ? "text-xs" : "text-sm"}`}
    >
      <span className="font-medium text-nui-danger">{title ?? unknownLabel}</span>
      {detail && (
        <span className="min-w-0 flex-1 break-words text-nui-text-muted">{detail}</span>
      )}
      {onRetry && (
        <Button size="sm" variant="secondary" onClick={onRetry}>
          {retryLabel}
        </Button>
      )}
    </div>
  );
}

/** Shared empty state, used when a request succeeded with no rows. */
export function EmptyState({
  label,
  children,
}: {
  label?: string;
  children?: ReactNode;
}) {
  const emptyLabel = useLabel("error.empty", "Nothing here yet");
  return (
    <div className="text-xs text-nui-text-muted">
      <span>{label ?? emptyLabel}</span>
      {children}
    </div>
  );
}
