import { useRef, useState, type CSSProperties, type DragEvent } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { RefreshCw, Upload } from "lucide-react";
import {
  useApiClient,
  type BingWallpaperInfo,
  type UploadedWallpaper,
} from "@nastra/api";
import { Badge, Button, Switch } from "@nastra/ui";
import {
  DECOR_EFFECTS,
  DEFAULT_GRADIENT,
  PRESET_BACKGROUNDS,
  PRESET_FALLBACK_COLOR,
  WALLPAPER_FITS,
  WALLPAPER_PRESETS,
  WALLPAPER_RESOLUTIONS,
  defaultWallpaperFor,
  useSettingsStore,
  type BingWallpaperConfig,
  type ColorWallpaperConfig,
  type DecorWallpaperConfig,
  type ImageWallpaperConfig,
  type PresetWallpaperConfig,
  type ThemeName,
  type VideoWallpaperConfig,
  type WallpaperConfig,
  type WallpaperFit,
  type WallpaperResolution,
} from "../store";
import { Loading, Section, Unavailable } from "../ui";

/** The source radio; 纯色 and 渐变 both store type "color". */
const SOURCE_CHOICES = ["bing", "image", "video", "preset", "color", "gradient", "decor"] as const;
type SourceChoice = (typeof SOURCE_CHOICES)[number];

const COLOR_SWATCHES = [
  "#0f172a",
  "#1e293b",
  "#334155",
  "#64748b",
  "#e2e8f0",
  "#f8fafc",
  "#fef3c7",
  "#fee2e2",
  "#dbeafe",
  "#dcfce7",
  "#ede9fe",
  "#db2777",
];

const GRADIENT_PRESETS = [
  DEFAULT_GRADIENT,
  "linear-gradient(135deg, #0f172a 0%, #334155 100%)",
  "linear-gradient(135deg, #134e4a 0%, #0f172a 100%)",
  "linear-gradient(135deg, #fdf2f8 0%, #dbeafe 100%)",
  "radial-gradient(circle at 30% 30%, #fef9c3 0%, #f59e0b 60%, #78350f 100%)",
];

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

function isGradient(value: string): boolean {
  return /(?:linear|radial|conic)-gradient\(/.test(value);
}

function sourceOf(config: WallpaperConfig): SourceChoice {
  if (config.type === "color") return isGradient(config.value) ? "gradient" : "color";
  return config.type;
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
    onSuccess: (info) => queryClient.setQueryData(queryKey, info),
    onSettled: () => void queryClient.invalidateQueries({ queryKey: ["wallpaper", "bing"] }),
  });

  const info = query.data;

  return (
    <div className="space-y-2 text-xs">
      <label className="flex items-center gap-2">
        <span className="w-16 text-zinc-500">{t("settings.desktop.resolution")}</span>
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
      {query.isError && <Unavailable error={query.error} />}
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
                {t("settings.desktop.bingNoCache")}
              </div>
            )}
          </div>
          <div className="min-w-0 flex-1 space-y-1">
            {info.title && <p className="truncate font-medium">{info.title}</p>}
            <p className="break-words text-zinc-500">
              {info.copyright || t("settings.desktop.bingHint")}
            </p>
            <div className="flex flex-wrap items-center gap-2">
              {info.cached ? (
                <Badge tone="success">
                  {t("settings.desktop.bingCached", { date: info.date })}
                </Badge>
              ) : (
                <Badge tone="muted">{t("settings.desktop.bingUncached")}</Badge>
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
                  ? t("settings.desktop.refreshing")
                  : t("settings.desktop.refresh")}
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
  const spec = kind === "image" ? IMAGE_SPEC : VIDEO_SPEC;

  const upload = useMutation({
    mutationFn: (file: File) => {
      const form = new FormData();
      form.append("file", file, file.name);
      return api.upload<UploadedWallpaper>("/api/v1/settings/desktop/wallpaper", form);
    },
    onSuccess: (stored) => {
      if (stored.kind !== kind) {
        setClientError(t("settings.desktop.wrongKind"));
        return;
      }
      setClientError(null);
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
  });

  function acceptFile(file: File | undefined) {
    if (!file) return;
    const ext = file.name.split(".").pop()?.toLowerCase() ?? "";
    const formatOk =
      spec.extensions.includes(ext) || file.type.toLowerCase().startsWith(spec.mimePrefix);
    if (!formatOk) {
      setClientError(t("settings.desktop.invalidFormat"));
      return;
    }
    if (file.size > spec.maxBytes) {
      setClientError(t("settings.desktop.tooLarge", { limit: spec.maxLabel }));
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
          {t(kind === "image" ? "settings.desktop.dropImage" : "settings.desktop.dropVideo")}
        </p>
        <Button
          size="sm"
          variant="secondary"
          disabled={upload.isPending}
          onClick={() => inputRef.current?.click()}
        >
          {upload.isPending ? t("settings.desktop.uploading") : t("settings.desktop.chooseFile")}
        </Button>
        <input
          ref={inputRef}
          type="file"
          accept={spec.accept}
          className="hidden"
          aria-label={t(kind === "image" ? "settings.desktop.dropImage" : "settings.desktop.dropVideo")}
          onChange={(event) => {
            acceptFile(event.target.files?.[0]);
            event.target.value = "";
          }}
        />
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
                {t("settings.desktop.currentFile", { name: config.name })}
              </p>
            )}
            <label className="flex items-center gap-2">
              <span className="w-16 text-zinc-500">{t("settings.desktop.fit")}</span>
              <select
                value={config.fit}
                aria-label={t("settings.desktop.fit")}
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
                    {t(`settings.desktop.fits.${fit}`)}
                  </option>
                ))}
              </select>
            </label>
            {kind === "video" && (
              <p className="text-zinc-500">{t("settings.desktop.videoHint")}</p>
            )}
          </div>
        </div>
      ) : (
        <p className="text-zinc-500">{t("settings.desktop.noFile")}</p>
      )}
    </div>
  );
}

function ColorPanel({
  config,
  gradient,
  onChange,
}: {
  config: ColorWallpaperConfig;
  gradient: boolean;
  onChange: (config: WallpaperConfig) => void;
}) {
  const { t } = useTranslation();
  const setValue = (value: string) => onChange({ type: "color", value });

  return (
    <div className="space-y-2 text-xs">
      <label className="flex items-center gap-2">
        <span className="w-16 shrink-0 text-zinc-500">
          {t(gradient ? "settings.desktop.gradientLabel" : "settings.desktop.colorLabel")}
        </span>
        <input
          type="text"
          value={config.value}
          onChange={(event) => setValue(event.target.value)}
          aria-label={t("settings.desktop.cssValue")}
          spellCheck={false}
          className={CONTENT_INPUT_CLASS + " min-w-0 flex-1 font-mono"}
        />
        {!gradient && (
          <input
            type="color"
            aria-label={t("settings.desktop.colorLabel")}
            value={HEX_COLOR.test(config.value) ? config.value : "#1e293b"}
            onChange={(event) => setValue(event.target.value)}
            className="h-8 w-10 cursor-pointer rounded-md border border-zinc-200 bg-transparent dark:border-zinc-700"
          />
        )}
      </label>

      {gradient ? (
        <div className="space-y-1">
          <p className="text-zinc-500">{t("settings.desktop.gradients")}</p>
          <div className="flex flex-wrap gap-1.5">
            {GRADIENT_PRESETS.map((preset) => (
              <button
                key={preset}
                type="button"
                aria-label={preset}
                title={preset}
                onClick={() => setValue(preset)}
                style={{ background: preset }}
                className={
                  "h-8 w-12 rounded-md border " +
                  (config.value === preset
                    ? "border-zinc-500 ring-1 ring-zinc-400"
                    : "border-zinc-200 dark:border-zinc-700")
                }
              />
            ))}
          </div>
        </div>
      ) : (
        <div className="space-y-1">
          <p className="text-zinc-500">{t("settings.desktop.swatches")}</p>
          <div className="flex flex-wrap gap-1.5">
            {COLOR_SWATCHES.map((swatch) => (
              <button
                key={swatch}
                type="button"
                aria-label={swatch}
                title={swatch}
                onClick={() => setValue(swatch)}
                style={{ background: swatch }}
                className={
                  "h-6 w-6 rounded-md border " +
                  (config.value.toLowerCase() === swatch
                    ? "border-zinc-500 ring-1 ring-zinc-400"
                    : "border-zinc-200 dark:border-zinc-700")
                }
              />
            ))}
          </div>
        </div>
      )}

      <div
        className="h-12 rounded-md border border-zinc-200 dark:border-zinc-800"
        style={{ background: config.value }}
      />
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
              {t(`settings.desktop.presets.${id}`)}
            </span>
          </button>
        ))}
      </div>
      <label className="flex items-center gap-2">
        <Switch
          checked={config.blur}
          label={t("settings.desktop.blur")}
          onChange={(blur) => onChange({ ...config, blur })}
        />
        <span>{t("settings.desktop.blur")}</span>
      </label>
      <label className="flex items-center gap-2">
        <Switch
          checked={config.vignette}
          label={t("settings.desktop.vignette")}
          onChange={(vignette) => onChange({ ...config, vignette })}
        />
        <span>{t("settings.desktop.vignette")}</span>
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
          label={t("settings.desktop.decorEnabled")}
          onChange={(enabled) => onChange({ ...config, enabled })}
        />
        <span>{t("settings.desktop.decorEnabled")}</span>
      </label>

      <label className="flex items-center gap-2">
        <span className="w-16 shrink-0 text-zinc-500">{t("settings.desktop.effect")}</span>
        <select
          value={config.effect}
          onChange={(event) =>
            onChange({ ...config, effect: event.target.value as DecorWallpaperConfig["effect"] })
          }
          className={CONTENT_INPUT_CLASS}
        >
          {DECOR_EFFECTS.map((effect) => (
            <option key={effect} value={effect}>
              {t(`settings.desktop.effects.${effect}`)}
            </option>
          ))}
        </select>
      </label>

      <label className="flex items-center gap-2">
        <span className="w-16 shrink-0 text-zinc-500">{t("settings.desktop.intensity")}</span>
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
        <span className="w-16 shrink-0 text-zinc-500">{t("settings.desktop.speed")}</span>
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
        <span className="w-16 shrink-0 text-zinc-500">{t("settings.desktop.particleColor")}</span>
        <select
          value={custom ? "custom" : "auto"}
          aria-label={t("settings.desktop.particleColor")}
          onChange={(event) =>
            onChange({
              ...config,
              color: event.target.value === "auto" ? "auto" : customHex,
            })
          }
          className={CONTENT_INPUT_CLASS}
        >
          <option value="auto">{t("settings.desktop.colorAuto")}</option>
          <option value="custom">{t("settings.desktop.colorCustom")}</option>
        </select>
        {custom && (
          <input
            type="color"
            aria-label={t("settings.desktop.particleColor")}
            value={customHex}
            onChange={(event) => onChange({ ...config, color: event.target.value })}
            className="h-8 w-10 cursor-pointer rounded-md border border-zinc-200 bg-transparent dark:border-zinc-700"
          />
        )}
      </div>

      <label className="flex items-center gap-2">
        <span className="w-16 shrink-0 text-zinc-500">{t("settings.desktop.backdrop")}</span>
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

function SlotEditor({ slot }: { slot: ThemeName }) {
  const { t } = useTranslation();
  const config = useSettingsStore((store) => store.desktop.wallpaper[slot]);
  const setWallpaper = useSettingsStore((store) => store.setWallpaper);
  const source = sourceOf(config);

  function choose(next: SourceChoice) {
    if (next === source) return;
    if (next === "gradient") {
      setWallpaper(slot, { type: "color", value: DEFAULT_GRADIENT });
      return;
    }
    if (next === "color") {
      setWallpaper(slot, { type: "color", value: "#1e293b" });
      return;
    }
    setWallpaper(slot, defaultWallpaperFor(next));
  }

  return (
    <Section
      title={t(`settings.desktop.themes.${slot}`)}
      description={t("settings.desktop.slotHint")}
    >
      <fieldset className="space-y-3">
        <legend className="sr-only">{t("settings.desktop.source")}</legend>
        <div className="flex flex-wrap gap-x-4 gap-y-2 text-xs">
          {SOURCE_CHOICES.map((choice) => (
            <label key={choice} className="flex items-center gap-1.5">
              <input
                type="radio"
                name={`wallpaper-source-${slot}`}
                checked={source === choice}
                onChange={() => choose(choice)}
              />
              {t(`settings.desktop.sources.${choice}`)}
            </label>
          ))}
        </div>

        {config.type === "bing" && (
          <BingPanel config={config} onChange={(next) => setWallpaper(slot, next)} />
        )}
        {config.type === "image" && (
          <MediaPanel
            kind="image"
            config={config}
            onChange={(next) => setWallpaper(slot, next)}
          />
        )}
        {config.type === "video" && (
          <MediaPanel
            kind="video"
            config={config}
            onChange={(next) => setWallpaper(slot, next)}
          />
        )}
        {config.type === "preset" && (
          <PresetPanel config={config} onChange={(next) => setWallpaper(slot, next)} />
        )}
        {config.type === "color" && (
          <ColorPanel
            config={config}
            gradient={source === "gradient"}
            onChange={(next) => setWallpaper(slot, next)}
          />
        )}
        {config.type === "decor" && (
          <DecorPanel config={config} onChange={(next) => setWallpaper(slot, next)} />
        )}
      </fieldset>
    </Section>
  );
}

/**
 * Wallpaper settings (设置 → 桌面). Both theme slots sit side by side so light
 * and dark mode can be configured independently; the shell's
 * DesktopWallpaper picks one from the system colour scheme.
 */
export function WallpaperSettings() {
  const { t } = useTranslation();

  return (
    <>
      <h2 className="text-sm font-semibold">{t("settings.desktop.title")}</h2>
      <p className="text-xs text-zinc-500">{t("settings.desktop.hint")}</p>
      <div className="grid gap-4 xl:grid-cols-2">
        <SlotEditor slot="light" />
        <SlotEditor slot="dark" />
      </div>
    </>
  );
}

export default WallpaperSettings;
