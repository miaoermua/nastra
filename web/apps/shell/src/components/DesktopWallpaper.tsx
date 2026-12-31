import { useEffect, useRef, type CSSProperties } from "react";
import { useQuery } from "@tanstack/react-query";
import { useApiClient, type BingWallpaperInfo } from "@nastra/api";
import {
  PRESET_BACKGROUNDS,
  PRESET_FALLBACK_COLOR,
  useWallpaperStore,
  type ColorWallpaperConfig,
  type DecorWallpaperConfig,
  type ImageWallpaperConfig,
  type PresetWallpaperConfig,
  type ThemeName,
  type VideoWallpaperConfig,
  type WallpaperFit,
  type WallpaperResolution,
} from "@nastra/settings/store";
import { useEffectiveTheme } from "../hooks/useTheme";
import { DecorCanvas } from "./DecorCanvas";

/** Solid colour shown when Bing has nothing cached or a media file is missing. */
const FALLBACK_COLOR: Record<ThemeName, string> = {
  light: "#e7e5e4",
  dark: "#1c1917",
};

/** Prefix an API path returned by nastra-web with the client's base URL. */
function fileUrl(baseUrl: string, path: string | null | undefined): string {
  if (!path) return "";
  if (/^(https?:|blob:|data:)/.test(path)) return path;
  return `${baseUrl}${path}`;
}

function Fallback({ theme }: { theme: ThemeName }) {
  return <div className="h-full w-full" style={{ background: FALLBACK_COLOR[theme] }} />;
}

/** Bing daily image; falls back to a solid colour until something is cached. */
function BingWallpaper({
  resolution,
  theme,
}: {
  resolution: WallpaperResolution;
  theme: ThemeName;
}) {
  const api = useApiClient();
  const query = useQuery({
    queryKey: ["wallpaper", "bing", resolution],
    queryFn: ({ signal }) =>
      api.get<BingWallpaperInfo>(
        "/api/v1/system/wallpaper/bing",
        { resolution },
        signal,
      ),
    retry: 0,
    // The daily task warms the cache at startup: poll while it is still
    // missing so the image appears without a manual refresh.
    refetchInterval: (query) => (query.state.data?.cached ? false : 30_000),
  });

  const url = query.data?.cached ? fileUrl(api.baseUrl, query.data.url) : "";
  if (!url) return <Fallback theme={theme} />;

  return (
    <img
      src={url}
      alt=""
      draggable={false}
      className="h-full w-full select-none object-cover"
    />
  );
}

/** object-fit for fits an <img>/<video> supports; tile/center use a background. */
function mediaStyle(fit: WallpaperFit): CSSProperties {
  if (fit === "tile" || fit === "center") return {};
  return { objectFit: fit, width: "100%", height: "100%" };
}

function backgroundStyle(src: string, fit: "tile" | "center"): CSSProperties {
  return {
    backgroundImage: `url("${src}")`,
    backgroundRepeat: fit === "tile" ? "repeat" : "no-repeat",
    backgroundSize: fit === "tile" ? "auto" : "auto",
    backgroundPosition: fit === "tile" ? "left top" : "center",
  };
}

function ImageLayer({ config, theme }: { config: ImageWallpaperConfig; theme: ThemeName }) {
  const api = useApiClient();
  const src = fileUrl(api.baseUrl, config.url);
  if (!src) return <Fallback theme={theme} />;
  if (config.fit === "tile" || config.fit === "center") {
    return <div className="h-full w-full" style={backgroundStyle(src, config.fit)} />;
  }
  return (
    <img
      src={src}
      alt=""
      draggable={false}
      style={mediaStyle(config.fit)}
      className="h-full w-full select-none"
    />
  );
}

/**
 * Muted looping video background. An IntersectionObserver plays it only while
 * it is on screen and pauses it when it leaves (mobile power saving,
 * docs/design.md) — the shell also pauses when the tab is hidden.
 */
function VideoLayer({ config, theme }: { config: VideoWallpaperConfig; theme: ThemeName }) {
  const api = useApiClient();
  const videoRef = useRef<HTMLVideoElement>(null);
  const src = fileUrl(api.baseUrl, config.url);
  const poster = fileUrl(api.baseUrl, config.poster);

  useEffect(() => {
    const video = videoRef.current;
    if (!video || !src) return;
    let onScreen = true;

    const play = () => {
      if (onScreen && document.visibilityState !== "hidden") {
        void video.play().catch(() => {
          // Autoplay can be refused (e.g. strict battery savers); the poster
          // stays visible and the desktop keeps working.
        });
      }
    };
    const pause = () => video.pause();

    const observer =
      typeof IntersectionObserver === "undefined"
        ? null
        : new IntersectionObserver(
            (entries) => {
              const entry = entries[0];
              onScreen = entry?.isIntersecting ?? true;
              if (onScreen) play();
              else pause();
            },
            { threshold: 0.05 },
          );
    observer?.observe(video);

    const onVisibility = () => {
      if (document.visibilityState === "hidden") pause();
      else play();
    };
    document.addEventListener("visibilitychange", onVisibility);

    return () => {
      observer?.disconnect();
      document.removeEventListener("visibilitychange", onVisibility);
      video.pause();
    };
  }, [src]);

  if (!src) return <Fallback theme={theme} />;

  if (config.fit === "tile" || config.fit === "center") {
    // Video elements cannot tile; centre at natural size as the closest fit.
    return (
      <video
        ref={videoRef}
        key={src}
        src={src}
        poster={poster || undefined}
        autoPlay
        loop
        muted
        playsInline
        className="h-full w-full bg-black object-contain"
      />
    );
  }

  return (
    <video
      ref={videoRef}
      key={src}
      src={src}
      poster={poster || undefined}
      autoPlay
      loop
      muted
      playsInline
      style={mediaStyle(config.fit)}
      className="h-full w-full bg-black"
    />
  );
}

function ColorLayer({ config }: { config: ColorWallpaperConfig }) {
  return <div className="h-full w-full" style={{ background: config.value }} />;
}

/** Built-in CSS wallpapers: paper / mist / charcoal, with blur + vignette. */
function PresetLayer({ config }: { config: PresetWallpaperConfig }) {
  return (
    <div
      className="relative h-full w-full overflow-hidden"
      style={{ backgroundColor: PRESET_FALLBACK_COLOR[config.preset] }}
    >
      <div
        className="absolute inset-0"
        style={{
          backgroundImage: PRESET_BACKGROUNDS[config.preset],
          backgroundSize: "cover",
          backgroundPosition: "center",
          filter: config.blur ? "blur(14px)" : undefined,
          transform: config.blur ? "scale(1.08)" : undefined,
        }}
      />
      {config.vignette && (
        <div
          className="absolute inset-0"
          style={{
            background:
              "radial-gradient(ellipse at center, transparent 50%, rgba(0,0,0,0.38) 100%)",
          }}
        />
      )}
    </div>
  );
}

function DecorLayer({ config, theme }: { config: DecorWallpaperConfig; theme: ThemeName }) {
  return (
    <div className="h-full w-full" style={{ background: config.backdrop }}>
      {config.enabled && (
        <DecorCanvas
          effect={config.effect}
          intensity={config.intensity}
          speed={config.speed}
          color={config.color}
          theme={theme}
        />
      )}
    </div>
  );
}

/**
 * Bottom-most layer of the shell: the desktop wallpaper (docs/design.md
 * "壁纸与桌面装饰"). The active config follows the system colour scheme via
 * useWallpaperStore, so switching light/dark swaps wallpapers instantly.
 */
export function DesktopWallpaper() {
  const { light, dark } = useWallpaperStore();
  const theme = useEffectiveTheme();
  const active = theme === "dark" ? dark : light;

  let layer;
  switch (active.type) {
    case "bing":
      layer = <BingWallpaper resolution={active.resolution} theme={theme} />;
      break;
    case "image":
      layer = <ImageLayer config={active} theme={theme} />;
      break;
    case "video":
      layer = <VideoLayer config={active} theme={theme} />;
      break;
    case "color":
      layer = <ColorLayer config={active} />;
      break;
    case "preset":
      layer = <PresetLayer config={active} />;
      break;
    case "decor":
      layer = <DecorLayer config={active} theme={theme} />;
      break;
  }

  return (
    <div
      className="pointer-events-none fixed inset-0 overflow-hidden"
      aria-hidden="true"
      data-wallpaper-type={active.type}
    >
      {layer}
    </div>
  );
}
