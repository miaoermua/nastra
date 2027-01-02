import { useEffect, useRef, useState, type CSSProperties, type DragEvent } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Link } from "react-router-dom";
import { ArrowRight, Languages, RefreshCw, RotateCcw, Upload } from "lucide-react";
import {
  apiErrorText,
  useApiClient,
  type BingWallpaperInfo,
  type UploadedWallpaper,
} from "@nastra/api";
import { Badge, Button, Switch, cn, toast } from "@nastra/ui";
import {
  DECOR_EFFECTS,
  PRESET_BACKGROUNDS,
  PRESET_FALLBACK_COLOR,
  WALLPAPER_FITS,
  THEME_PREFERENCES,
  WINDOW_MODES,
  WALLPAPER_PRESETS,
  requestLayoutReset,
  WALLPAPER_RESOLUTIONS,
  defaultWallpaperFor,
  useSettingsStore,
  type BingWallpaperConfig,
  type DecorWallpaperConfig,
  type ImageWallpaperConfig,
  type PresetWallpaperConfig,
  type VideoWallpaperConfig,
  type WallpaperConfig,
  type WallpaperFit,
  type WallpaperResolution,
} from "../store";
import { Loading, Section, Unavailable } from "../ui";

/** Wallpaper sources offered in the settings page (colour/gradient removed). */
const SOURCE_CHOICES = ["bing", "image", "video", "preset", "decor"] as const;
type SourceChoice = (typeof SOURCE_CHOICES)[number];

const CONTENT_INPUT_CLASS =
  "h-8 rounded-md border border-zinc-200 bg-transparent px-2 text-xs outline-none focus:border-zinc-400 dark:border-zinc-700";

interface MediaSpec {
  accept: string;
  extensions: string[];
  mimePrefix: string;
  maxBytes: number;
  maxLabel: string;
}

const IMAGE_SPEC: MediaSpec = {
  accept: "image/jpeg,image/png,image/webp,image/avif",
  extensions: ["jpg", "jpeg", "png", "webp", "avif"],
  mimePrefix: "image/",
  maxBytes: 50 * 1024 * 1024,
  maxLabel: "50MB",
};

const VIDEO_SPEC: MediaSpec = {
  accept: "video/mp4,video/webm,video/ogg",
  extensions: ["mp4", "webm", "ogv"],
  mimePrefix: "video/",
  maxBytes: 200 * 1024 * 1024,
  maxLabel: "200MB",
};

/** Prefix an API path returned by nastra-web with the client's base URL. */
function fileUrl(baseUrl: string, path: string | null | undefined): string {
  if (!path) return "";
  if (/^(https?:|blob:|data:)/.test(path)) return path;
  return `${baseUrl}${path}`;
}

const HEX_COLOR = /^#[0-9a-fA-F]{6}$/;

/** Preview style for a fit value (cover/contain/fill use object-fit). */
function fitObjectStyle(fit: WallpaperFit): CSSProperties {
  switch (fit) {
    case "contain":
      return { objectFit: "contain", width: "100%", height: "100%" };
    case "fill":
      return { objectFit: "fill", width: "100%", height: "100%" };
    case "center":
      return { objectFit: "none", maxWidth: "100%", maxHeight: "100%" };
    case "tile":
      return { objectFit: "none", objectPosition: "left top" };
    case "cover":
    default:
      return { objectFit: "cover", width: "100%", height: "100%" };
  }
}

function BingPanel({
  config,
  onChange,
}: {
  config: BingWallpaperConfig;
  onChange: (config: WallpaperConfig) => void;
}) {
  const { t } = useTranslation();
  const api = useApiClient();
  const queryClient = useQueryClient();
  const queryKey = ["wallpaper", "bing", config.resolution] as const;

  const query = useQuery({
    queryKey,
    queryFn: ({ signal }) =>
      api.get<BingWallpaperInfo>(
        "/api/v1/system/wallpaper/bing",
        { resolution: config.resolution },
        signal,
      ),
    retry: 0,
  });

  const refresh = useMutation({
    mutationFn: () =>
      api.post<BingWallpaperInfo>(
        `/api/v1/system/wallpaper/bing/refresh?resolution=${config.resolution}`,
      ),
    onSuccess: (info) => {
      queryClient.setQueryData(queryKey, info);
      toast.success(t("toast.success"));
    },
    onError: (error) => toast.error(apiErrorText(error, t)),
    onSettled: () => void queryClient.invalidateQueries({ queryKey: ["wallpaper", "bing"] }),
  });

  const info = query.data;

  return (
    <div className="space-y-2 text-xs">
      <label className="flex items-center gap-2">
        <span className="w-16 text-zinc-500">{t("settings.appearance.resolution")}</span>
        <select
          value={config.resolution}
          onChange={(event) =>
            onChange({
              type: "bing",
              resolution: event.target.value as WallpaperResolution,
            })
          }
          className={CONTENT_INPUT_CLASS}
        >
          {WALLPAPER_RESOLUTIONS.map((resolution) => (
            <option key={resolution} value={resolution}>
              {resolution}
            </option>
          ))}
        </select>
      </label>

      {query.isPending && <Loading />}
      {query.isError && <Unavailable error={query.error} onRetry={() => void query.refetch()} />}
      {info && (
        <div className="flex gap-3">
          <div className="h-20 w-32 shrink-0 overflow-hidden rounded-md border border-zinc-200 bg-zinc-100 dark:border-zinc-800 dark:bg-zinc-800">
            {info.cached && info.url ? (
              <img
                src={fileUrl(api.baseUrl, info.url)}
                alt=""
                className="h-full w-full object-cover"
              />
            ) : (
              <div className="flex h-full items-center justify-center px-2 text-center text-[10px] text-zinc-500">
                {t("settings.appearance.bingNoCache")}
              </div>
            )}
          </div>
          <div className="min-w-0 flex-1 space-y-1">
            {info.title && <p className="truncate font-medium">{info.title}</p>}
            <p className="break-words text-zinc-500">
              {info.copyright || t("settings.appearance.bingHint")}
            </p>
            <div className="flex flex-wrap items-center gap-2">
              {info.cached ? (
                <Badge tone="success">
                  {t("settings.appearance.bingCached", { date: info.date })}
                </Badge>
              ) : (
                <Badge tone="muted">{t("settings.appearance.bingUncached")}</Badge>
              )}
              <Button
                size="sm"
                variant="secondary"
                disabled={refresh.isPending}
                onClick={() => refresh.mutate()}
              >
                <RefreshCw
                  size={12}
                  className={refresh.isPending ? "animate-spin" : undefined}
                />
                {refresh.isPending
                  ? t("settings.appearance.refreshing")
                  : t("settings.appearance.refresh")}
              </Button>
            </div>
            {refresh.isError && <Unavailable error={refresh.error} />}
          </div>
        </div>
      )}
    </div>
  );
}

function MediaPanel({
  kind,
  config,
  onChange,
}: {
  kind: "image" | "video";
  config: ImageWallpaperConfig | VideoWallpaperConfig;
  onChange: (config: WallpaperConfig) => void;
}) {
  const { t } = useTranslation();
  const api = useApiClient();
  const inputRef = useRef<HTMLInputElement>(null);
  const [dragging, setDragging] = useState(false);
  const [clientError, setClientError] = useState<string | null>(null);
  const [urlDraft, setUrlDraft] = useState(config.url);
  const spec = kind === "image" ? IMAGE_SPEC : VIDEO_SPEC;

  useEffect(() => {
    setUrlDraft(config.url);
  }, [config.url]);

  const trimmedUrl = urlDraft.trim();
  function applyUrl() {
    if (!trimmedUrl || trimmedUrl === config.url) return;
    setClientError(null);
    if (kind === "image") {
      onChange({ type: "image", url: trimmedUrl, fit: config.fit });
    } else {
      onChange({ type: "video", url: trimmedUrl, fit: config.fit, poster: null });
    }
  }

  const upload = useMutation({
    mutationFn: (file: File) => {
      const form = new FormData();
      form.append("file", file, file.name);
      return api.upload<UploadedWallpaper>("/api/v1/settings/desktop/wallpaper", form);
    },
    onSuccess: (stored) => {
      if (stored.kind !== kind) {
        setClientError(t("settings.appearance.wrongKind"));
        toast.error(t("settings.appearance.wrongKind"));
        return;
      }
      setClientError(null);
      toast.success(t("toast.success"));
      if (kind === "image") {
        onChange({ type: "image", url: stored.url, fit: config.fit, name: stored.name });
      } else {
        onChange({
          type: "video",
          url: stored.url,
          fit: config.fit,
          poster: stored.poster_url,
          name: stored.name,
        });
      }
    },
    onError: (error) => toast.error(apiErrorText(error, t)),
  });

  function acceptFile(file: File | undefined) {
    if (!file) return;
    const ext = file.name.split(".").pop()?.toLowerCase() ?? "";
    const formatOk =
      spec.extensions.includes(ext) || file.type.toLowerCase().startsWith(spec.mimePrefix);
    if (!formatOk) {
      setClientError(t("settings.appearance.invalidFormat"));
      return;
    }
    if (file.size > spec.maxBytes) {
      setClientError(t("settings.appearance.tooLarge", { limit: spec.maxLabel }));
      return;
    }
    setClientError(null);
    upload.mutate(file);
  }

  function onDrop(event: DragEvent<HTMLDivElement>) {
    event.preventDefault();
    setDragging(false);
    acceptFile(event.dataTransfer.files[0]);
  }

  const previewUrl = fileUrl(api.baseUrl, config.url);
  const posterUrl = fileUrl(
    api.baseUrl,
    "poster" in config ? config.poster : undefined,
  );

  return (
    <div className="space-y-2 text-xs">
      <div
        onDragOver={(event) => {
          event.preventDefault();
          setDragging(true);
        }}
        onDragLeave={() => setDragging(false)}
        onDrop={onDrop}
        className={
          "flex flex-col items-center justify-center gap-1.5 rounded-md border border-dashed px-3 py-4 text-center transition-colors " +
          (dragging
            ? "border-zinc-400 bg-zinc-100 dark:border-zinc-500 dark:bg-zinc-800"
            : "border-zinc-300 dark:border-zinc-700")
        }
      >
        <Upload size={16} className="text-zinc-400" />
        <p className="text-zinc-500">
          {t(kind === "image" ? "settings.appearance.dropImage" : "settings.appearance.dropVideo")}
        </p>
        <Button
          size="sm"
          variant="secondary"
          disabled={upload.isPending}
          onClick={() => inputRef.current?.click()}
        >
          {upload.isPending ? t("settings.appearance.uploading") : t("settings.appearance.chooseFile")}
        </Button>
        <input
          ref={inputRef}
          type="file"
          accept={spec.accept}
          className="hidden"
          aria-label={t(kind === "image" ? "settings.appearance.dropImage" : "settings.appearance.dropVideo")}
          onChange={(event) => {
            acceptFile(event.target.files?.[0]);
            event.target.value = "";
          }}
        />
      </div>

      <div className="flex flex-wrap items-center gap-2">
        <span className="w-16 shrink-0 text-nui-text-muted">
          {t(kind === "image" ? "settings.appearance.imageUrl" : "settings.appearance.videoUrl")}
        </span>
        <input
          type="url"
          value={urlDraft}
          onChange={(event) => setUrlDraft(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter") {
              event.preventDefault();
              applyUrl();
            }
          }}
          placeholder={t("settings.appearance.urlPlaceholder")}
          aria-label={t(kind === "image" ? "settings.appearance.imageUrl" : "settings.appearance.videoUrl")}
          spellCheck={false}
          className={CONTENT_INPUT_CLASS + " min-w-0 flex-1 font-mono"}
        />
        <Button
          size="sm"
          variant="secondary"
          disabled={!trimmedUrl || trimmedUrl === config.url}
          onClick={applyUrl}
        >
          {t("settings.appearance.applyUrl")}
        </Button>
      </div>

      {clientError && <p className="text-red-600">{clientError}</p>}
      {upload.isError && <Unavailable error={upload.error} />}

      {config.url ? (
        <div className="flex gap-3">
          <div className="h-20 w-32 shrink-0 overflow-hidden rounded-md border border-zinc-200 bg-zinc-900 dark:border-zinc-800">
            {kind === "image" ? (
              <img
                src={previewUrl}
                alt=""
                style={fitObjectStyle(config.fit)}
                className="h-full w-full bg-zinc-900"
              />
            ) : (
              <video
                src={previewUrl}
                poster={posterUrl || undefined}
                muted
                loop
                playsInline
                autoPlay
                style={fitObjectStyle(config.fit)}
                className="h-full w-full bg-zinc-900"
              />
            )}
          </div>
          <div className="min-w-0 flex-1 space-y-1.5">
            {config.name && (
              <p className="truncate font-medium">
                {t("settings.appearance.currentFile", { name: config.name })}
              </p>
            )}
            <label className="flex items-center gap-2">
              <span className="w-16 text-zinc-500">{t("settings.appearance.fit")}</span>
              <select
                value={config.fit}
                aria-label={t("settings.appearance.fit")}
                onChange={(event) => {
                  const fit = event.target.value as WallpaperFit;
                  if (kind === "image") {
                    onChange({ ...(config as ImageWallpaperConfig), fit });
                  } else {
                    onChange({ ...(config as VideoWallpaperConfig), fit });
                  }
                }}
                className={CONTENT_INPUT_CLASS}
              >
                {WALLPAPER_FITS.map((fit) => (
                  <option key={fit} value={fit}>
                    {t(`settings.appearance.fits.${fit}`)}
                  </option>
                ))}
              </select>
            </label>
            {kind === "video" && (
              <p className="text-zinc-500">{t("settings.appearance.videoHint")}</p>
            )}
          </div>
        </div>
      ) : (
        <p className="text-zinc-500">{t("settings.appearance.noFile")}</p>
      )}
    </div>
  );
}

function PresetPanel({
  config,
  onChange,
}: {
  config: PresetWallpaperConfig;
  onChange: (config: WallpaperConfig) => void;
}) {
  const { t } = useTranslation();
  return (
    <div className="space-y-2 text-xs">
      <div className="grid grid-cols-3 gap-2">
        {WALLPAPER_PRESETS.map((id) => (
          <button
            key={id}
            type="button"
            aria-pressed={config.preset === id}
            onClick={() => onChange({ ...config, preset: id })}
            style={{
              backgroundImage: PRESET_BACKGROUNDS[id],
              backgroundColor: PRESET_FALLBACK_COLOR[id],
              backgroundSize: "cover",
              backgroundPosition: "center",
            }}
            className={
              "flex h-16 items-end justify-center rounded-lg border p-1 text-[10px] font-medium text-zinc-700 transition-shadow dark:text-zinc-100 " +
              (config.preset === id
                ? "border-zinc-500 ring-2 ring-primary"
                : "border-zinc-200 dark:border-zinc-700")
            }
          >
            <span className="rounded bg-white/70 px-1 py-0.5 dark:bg-black/50">
              {t(`settings.appearance.presets.${id}`)}
            </span>
          </button>
        ))}
      </div>
      <label className="flex items-center gap-2">
        <Switch
          checked={config.blur}
          label={t("settings.appearance.blur")}
          onChange={(blur) => onChange({ ...config, blur })}
        />
        <span>{t("settings.appearance.blur")}</span>
      </label>
      <label className="flex items-center gap-2">
        <Switch
          checked={config.vignette}
          label={t("settings.appearance.vignette")}
          onChange={(vignette) => onChange({ ...config, vignette })}
        />
        <span>{t("settings.appearance.vignette")}</span>
      </label>
    </div>
  );
}

function DecorPanel({
  config,
  onChange,
}: {
  config: DecorWallpaperConfig;
  onChange: (config: WallpaperConfig) => void;
}) {
  const { t } = useTranslation();
  const custom = config.color !== "auto";
  const customHex = HEX_COLOR.test(config.color) ? config.color : "#ffffff";

  return (
    <div className="space-y-2 text-xs">
      <label className="flex items-center gap-2">
        <Switch
          checked={config.enabled}
          label={t("settings.appearance.decorEnabled")}
          onChange={(enabled) => onChange({ ...config, enabled })}
        />
        <span>{t("settings.appearance.decorEnabled")}</span>
      </label>

      <label className="flex items-center gap-2">
        <span className="w-16 shrink-0 text-zinc-500">{t("settings.appearance.effect")}</span>
        <select
          value={config.effect}
          onChange={(event) =>
            onChange({ ...config, effect: event.target.value as DecorWallpaperConfig["effect"] })
          }
          className={CONTENT_INPUT_CLASS}
        >
          {DECOR_EFFECTS.map((effect) => (
            <option key={effect} value={effect}>
              {t(`settings.appearance.effects.${effect}`)}
            </option>
          ))}
        </select>
      </label>

      <label className="flex items-center gap-2">
        <span className="w-16 shrink-0 text-zinc-500">{t("settings.appearance.intensity")}</span>
        <input
          type="range"
          min={0.2}
          max={3}
          step={0.1}
          value={config.intensity}
          onChange={(event) => onChange({ ...config, intensity: Number(event.target.value) })}
          className="flex-1"
        />
        <span className="w-8 text-right font-mono">{config.intensity.toFixed(1)}</span>
      </label>

      <label className="flex items-center gap-2">
        <span className="w-16 shrink-0 text-zinc-500">{t("settings.appearance.speed")}</span>
        <input
          type="range"
          min={0.2}
          max={3}
          step={0.1}
          value={config.speed}
          onChange={(event) => onChange({ ...config, speed: Number(event.target.value) })}
          className="flex-1"
        />
        <span className="w-8 text-right font-mono">{config.speed.toFixed(1)}</span>
      </label>

      <div className="flex flex-wrap items-center gap-2">
        <span className="w-16 shrink-0 text-zinc-500">{t("settings.appearance.particleColor")}</span>
        <select
          value={custom ? "custom" : "auto"}
          aria-label={t("settings.appearance.particleColor")}
          onChange={(event) =>
            onChange({
              ...config,
              color: event.target.value === "auto" ? "auto" : customHex,
            })
          }
          className={CONTENT_INPUT_CLASS}
        >
          <option value="auto">{t("settings.appearance.colorAuto")}</option>
          <option value="custom">{t("settings.appearance.colorCustom")}</option>
        </select>
        {custom && (
          <input
            type="color"
            aria-label={t("settings.appearance.particleColor")}
            value={customHex}
            onChange={(event) => onChange({ ...config, color: event.target.value })}
            className="h-8 w-10 cursor-pointer rounded-md border border-zinc-200 bg-transparent dark:border-zinc-700"
          />
        )}
      </div>

      <label className="flex items-center gap-2">
        <span className="w-16 shrink-0 text-zinc-500">{t("settings.appearance.backdrop")}</span>
        <input
          type="text"
          value={config.backdrop}
          onChange={(event) => onChange({ ...config, backdrop: event.target.value })}
          spellCheck={false}
          className={CONTENT_INPUT_CLASS + " min-w-0 flex-1 font-mono"}
        />
      </label>
      <div
        className="h-10 rounded-md border border-zinc-200 dark:border-zinc-800"
        style={{ background: config.backdrop }}
      />
    </div>
  );
}

function WallpaperEditor() {
  const { t } = useTranslation();
  const config = useSettingsStore((store) => store.appearance.wallpaper);
  const setWallpaper = useSettingsStore((store) => store.setWallpaper);
  const source: SourceChoice = config.type;

  function choose(next: SourceChoice) {
    if (next === source) return;
    setWallpaper(defaultWallpaperFor(next));
  }

  return (
    <Section
      title={t("settings.appearance.wallpaperTitle")}
      description={t("settings.appearance.wallpaperHint")}
    >
      <fieldset className="space-y-3">
        <legend className="sr-only">{t("settings.appearance.source")}</legend>
        <div className="flex flex-wrap gap-x-4 gap-y-2 text-xs">
          {SOURCE_CHOICES.map((choice) => (
            <label key={choice} className="flex items-center gap-1.5">
              <input
                type="radio"
                name="wallpaper-source"
                checked={source === choice}
                onChange={() => choose(choice)}
              />
              {t(`settings.appearance.sources.${choice}`)}
            </label>
          ))}
        </div>

        {config.type === "bing" && (
          <BingPanel config={config} onChange={(next) => setWallpaper(next)} />
        )}
        {config.type === "image" && (
          <MediaPanel kind="image" config={config} onChange={(next) => setWallpaper(next)} />
        )}
        {config.type === "video" && (
          <MediaPanel kind="video" config={config} onChange={(next) => setWallpaper(next)} />
        )}
        {config.type === "preset" && (
          <PresetPanel config={config} onChange={(next) => setWallpaper(next)} />
        )}
        {config.type === "decor" && (
          <DecorPanel config={config} onChange={(next) => setWallpaper(next)} />
        )}
      </fieldset>
    </Section>
  );
}

/** Tiny titlebar preview for the window-mode picker. */
function WindowModePreview({ mode }: { mode: (typeof WINDOW_MODES)[number] }) {
  return (
    <span
      aria-hidden="true"
      className="flex h-8 w-20 shrink-0 items-center gap-1 rounded-nui-sm border border-nui-border bg-nui-chrome px-1.5"
    >
      {mode === "modern" ? (
        <>
          <span className="flex items-center gap-[3px]">
            <span className="h-1.5 w-1.5 rounded-full bg-[var(--nastra-color-control-close)]" />
            <span className="h-1.5 w-1.5 rounded-full bg-[var(--nastra-color-control-minimize)]" />
            <span className="h-1.5 w-1.5 rounded-full bg-[var(--nastra-color-control-maximize)]" />
          </span>
          <span className="ml-1 h-1 w-6 rounded-full bg-nui-text-muted/70" />
        </>
      ) : (
        <>
          <span className="h-1 w-6 rounded-full bg-nui-text-muted/70" />
          <span className="ml-auto flex items-center gap-[3px]">
            <span className="h-1.5 w-1.5 rounded-[2px] bg-nui-text-subtle" />
            <span className="h-1.5 w-1.5 rounded-[2px] bg-nui-text-subtle" />
            <span className="h-1.5 w-1.5 rounded-[2px] bg-nui-text-subtle" />
          </span>
        </>
      )}
    </span>
  );
}

/**
 * Window mode picker (设置 → 桌面 → 窗口模式). Both options share the same
 * theme; only the titlebar layout changes.
 */
function WindowModeSection() {
  const { t } = useTranslation();
  const mode = useSettingsStore((store) => store.appearance.windowMode);
  const setWindowMode = useSettingsStore((store) => store.setWindowMode);

  return (
    <Section
      title={t("settings.appearance.windowMode.title")}
      description={t("settings.appearance.windowMode.hint")}
    >
      <div
        role="radiogroup"
        aria-label={t("settings.appearance.windowMode.title")}
        className="grid gap-2 sm:grid-cols-2"
      >
        {WINDOW_MODES.map((value) => {
          const active = mode === value;
          return (
            <button
              key={value}
              type="button"
              role="radio"
              aria-checked={active}
              onClick={() => setWindowMode(value)}
              className={cn(
                "nui-interactive flex items-center gap-3 rounded-nui-md border p-3 text-left",
                active
                  ? "border-[var(--nastra-color-accent)] bg-nui-accent-soft"
                  : "border-nui-border hover:bg-[var(--nastra-color-surface-hover)]",
              )}
            >
              <WindowModePreview mode={value} />
              <span className="min-w-0">
                <span className="block text-xs font-medium">
                  {t(`settings.appearance.windowMode.${value}`)}
                </span>
                <span className="mt-0.5 block text-[11px] text-nui-text-muted">
                  {t(`settings.appearance.windowMode.${value}Hint`)}
                </span>
              </span>
            </button>
          );
        })}
      </div>
    </Section>
  );
}

function LanguageSection() {
  const { t, i18n } = useTranslation();
  const language = (i18n.resolvedLanguage ?? i18n.language).startsWith("en") ? "en" : "zh";

  return (
    <Section title={t("settings.appearance.language.title")}>
      <label className="flex items-center gap-2 text-xs">
        <Languages size={14} className="text-nui-text-muted" />
        <span className="sr-only">{t("settings.appearance.language.title")}</span>
        <select
          value={language}
          onChange={(event) => void i18n.changeLanguage(event.target.value)}
          className={CONTENT_INPUT_CLASS}
        >
          <option value="zh">{t("settings.appearance.language.zh")}</option>
          <option value="en">{t("settings.appearance.language.en")}</option>
        </select>
      </label>
    </Section>
  );
}

function ThemePreferenceSection() {
  const { t } = useTranslation();
  const theme = useSettingsStore((state) => state.appearance.theme);
  const setThemePreference = useSettingsStore((state) => state.setThemePreference);

  return (
    <Section
      title={t("settings.appearance.theme.title")}
      description={t("settings.appearance.theme.hint")}
    >
      <div role="radiogroup" aria-label={t("settings.appearance.theme.title")} className="flex flex-wrap gap-2">
        {THEME_PREFERENCES.map((option) => (
          <button
            key={option}
            type="button"
            role="radio"
            aria-checked={theme === option}
            onClick={() => setThemePreference(option)}
            className={cn(
              "nui-interactive rounded-nui-sm border px-3 py-2 text-xs",
              theme === option
                ? "border-[var(--nastra-color-accent)] bg-nui-accent-soft"
                : "border-nui-border hover:bg-[var(--nastra-color-surface-hover)]",
            )}
          >
            {t(`settings.appearance.theme.${option}`)}
          </button>
        ))}
      </div>
    </Section>
  );
}

function LayoutAndPowerSection() {
  const { t } = useTranslation();

  return (
    <Section title={t("settings.appearance.actions.title")}>
      <div className="flex flex-wrap gap-2">
        <Button
          size="sm"
          variant="secondary"
          onClick={() => {
            if (window.confirm(t("settings.appearance.actions.confirmReset"))) {
              requestLayoutReset();
              toast.success(t("settings.appearance.actions.resetDone"));
            }
          }}
        >
          <RotateCcw size={13} />
          {t("settings.appearance.actions.resetLayout")}
        </Button>
        <Link
          to="/app/settings/power"
          className="nui-interactive inline-flex h-7 items-center gap-1.5 rounded-nui-sm border border-nui-border bg-nui-surface px-2 text-xs hover:bg-[var(--nastra-color-surface-hover)]"
        >
          {t("settings.appearance.actions.power")}
          <ArrowRight size={13} />
        </Link>
      </div>
    </Section>
  );
}

/** Appearance settings: language, colour scheme, window chrome and wallpaper. */
export default function AppearancePage() {
  const { t } = useTranslation();

  return (
    <>
      <h2 className="text-sm font-semibold">{t("settings.appearance.title")}</h2>
      <p className="text-xs text-zinc-500">{t("settings.appearance.hint")}</p>
      <LanguageSection />
      <ThemePreferenceSection />
      <WindowModeSection />
      <WallpaperEditor />
      <LayoutAndPowerSection />
    </>
  );
}
