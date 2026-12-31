/**
 * Canvas 2D particle decorations for the dynamic wallpaper (docs/design.md
 * "壁纸与桌面装饰"): snow, blossom, ginkgo, maple and redPaper.
 *
 * The engine only advances particles, recycles ones that fall off-screen and
 * drives requestAnimationFrame; each effect owns its look and motion.
 * Particles are allocated only when the target count changes — never in the
 * frame loop — and the canvas is DPR-aware while coordinates stay in CSS px.
 */

export type DecorTheme = "light" | "dark";

/** Particle state: the engine moves these, effects read and decorate them. */
export interface Particle {
  x: number;
  y: number;
  /** Fall speed in CSS px / s. */
  vy: number;
  /** Horizontal sway phase. */
  sway: number;
  swayAmplitude: number;
  swayFrequency: number;
  opacity: number;
  size: number;
  rotation: number;
  rotationSpeed: number;
  /** Random 0–1 seed so particles get different phases. */
  seed: number;
}

export interface DecorEffect {
  readonly id: string;
  /** Called once when a particle enters the pool. */
  spawn(particle: Particle, width: number): void;
  /** Advance one frame; the engine owns gravity and recycling. */
  update(particle: Particle, dt: number): void;
  /** Draw one particle. `color` overrides the effect's theme default. */
  render(
    ctx: CanvasRenderingContext2D,
    particle: Particle,
    theme: DecorTheme,
    color: string | null,
  ): void;
  /** Target particle count for this viewport. */
  targetCount(width: number, height: number, mobile: boolean): number;
}

/* ── Effects ──────────────────────────────────────────────────────────── */

const snowEffect: DecorEffect = {
  id: "snow",
  spawn(p, width) {
    p.x = Math.random() * width;
    p.vy = 14 + Math.random() * 12;
    p.sway = Math.random() * Math.PI * 2;
    p.swayAmplitude = 4 + p.seed * 8;
    p.swayFrequency = 0.15 + p.seed * 0.1;
    p.size = 2 + p.seed * 2.5;
    p.opacity = 0.18 + p.seed * 0.17;
  },
  update(p, dt) {
    p.sway += p.swayFrequency * dt * Math.PI * 2;
    p.y += p.vy * dt;
    p.x += Math.cos(p.sway) * p.swayAmplitude * dt;
  },
  render(ctx, p, theme, color) {
    const x = p.x + Math.sin(p.sway) * p.swayAmplitude;
    ctx.globalAlpha = p.opacity;
    ctx.fillStyle = color ?? (theme === "dark" ? "rgb(244, 238, 230)" : "rgb(72, 64, 56)");
    ctx.beginPath();
    ctx.arc(x, p.y, p.size / 2, 0, Math.PI * 2);
    ctx.fill();
    ctx.globalAlpha = 1;
  },
  targetCount(width, height, mobile) {
    if (mobile) return 18;
    return Math.min(32, Math.max(8, Math.round((width * height) / 36_000)));
  },
};

function drawPetal(ctx: CanvasRenderingContext2D, s: number): void {
  const notch = 0.18;
  ctx.beginPath();
  ctx.moveTo(0, s * 0.9);
  ctx.quadraticCurveTo(s * 0.95, s * 0.1, s * 0.55, -s * (1 - notch));
  ctx.lineTo(0, -s * (1 - notch * 1.6));
  ctx.lineTo(-s * 0.55, -s * (1 - notch));
  ctx.quadraticCurveTo(-s * 0.95, s * 0.1, 0, s * 0.9);
  ctx.closePath();
  ctx.fill();
}

function drawFullBlossom(ctx: CanvasRenderingContext2D, s: number, particle: Particle): void {
  const petalS = s * 0.8;
  for (let i = 0; i < 5; i++) {
    ctx.save();
    ctx.rotate((i * Math.PI * 2) / 5 + particle.seed * 0.6);
    drawPetal(ctx, petalS);
    ctx.restore();
  }
  const prev = ctx.globalCompositeOperation;
  ctx.globalCompositeOperation = "destination-out";
  ctx.beginPath();
  ctx.arc(0, 0, petalS * 0.16, 0, Math.PI * 2);
  ctx.fill();
  ctx.globalCompositeOperation = prev;
}

const blossomEffect: DecorEffect = {
  id: "blossom",
  spawn(p, width) {
    p.x = Math.random() * width;
    p.vy = 11 + Math.random() * 9;
    p.sway = Math.random() * Math.PI * 2;
    p.swayAmplitude = 9 + p.seed * 12;
    p.swayFrequency = 0.08 + p.seed * 0.07;
    p.size = 6 + p.seed * 4;
    p.opacity = 0.4 + p.seed * 0.2;
    p.rotation = Math.random() * Math.PI * 2;
    p.rotationSpeed = (p.seed - 0.5) * 1.2;
  },
  update(p, dt) {
    p.sway += p.swayFrequency * dt * Math.PI * 2;
    p.y += p.vy * dt;
    p.x += Math.cos(p.sway) * p.swayAmplitude * dt;
    p.rotation += p.rotationSpeed * dt;
  },
  render(ctx, p, theme, color) {
    const x = p.x + Math.sin(p.sway) * p.swayAmplitude;
    ctx.save();
    ctx.translate(x, p.y);
    ctx.rotate(p.rotation);
    const s = p.size / 2;
    ctx.globalAlpha = p.opacity;
    ctx.fillStyle = color ?? (theme === "dark" ? "rgb(236, 178, 190)" : "rgb(216, 150, 162)");
    if (p.seed > 0.8) drawFullBlossom(ctx, s, p);
    else drawPetal(ctx, s);
    ctx.restore();
    ctx.globalAlpha = 1;
  },
  targetCount(width, height, mobile) {
    if (mobile) return 6;
    return Math.min(10, Math.max(3, Math.round((width * height) / 55_000)));
  },
};

const ginkgoEffect: DecorEffect = {
  id: "ginkgo",
  spawn(p, width) {
    p.x = Math.random() * width;
    p.vy = 13 + Math.random() * 11;
    p.sway = Math.random() * Math.PI * 2;
    p.swayAmplitude = 7 + p.seed * 10;
    p.swayFrequency = 0.09 + p.seed * 0.08;
    p.size = 7 + p.seed * 5;
    p.opacity = 0.45 + p.seed * 0.2;
    p.rotation = Math.random() * Math.PI * 2;
    p.rotationSpeed = (p.seed - 0.5) * 0.9;
  },
  update(p, dt) {
    p.sway += p.swayFrequency * dt * Math.PI * 2;
    p.y += p.vy * dt;
    p.x += Math.cos(p.sway) * p.swayAmplitude * dt;
    p.rotation += p.rotationSpeed * dt;
  },
  render(ctx, p, theme, color) {
    const x = p.x + Math.sin(p.sway) * p.swayAmplitude;
    ctx.save();
    ctx.translate(x, p.y);
    ctx.rotate(p.rotation);
    const s = p.size / 2;
    ctx.globalAlpha = p.opacity;
    ctx.fillStyle = color ?? (theme === "dark" ? "rgb(224, 178, 74)" : "rgb(206, 156, 48)");
    const spread = (Math.PI * 2) / 3;
    const start = -Math.PI / 2 - spread / 2;
    const notch = 0.12;
    ctx.beginPath();
    ctx.moveTo(0, s * 0.25);
    ctx.lineTo(Math.cos(start) * s, Math.sin(start) * s);
    ctx.arc(0, 0, s, start, -Math.PI / 2 - notch, false);
    ctx.lineTo(0, -s * (1 - notch * 2.2));
    ctx.lineTo(Math.cos(-Math.PI / 2 + notch) * s, Math.sin(-Math.PI / 2 + notch) * s);
    ctx.arc(0, 0, s, -Math.PI / 2 + notch, start + spread, false);
    ctx.closePath();
    ctx.fill();
    ctx.strokeStyle = ctx.fillStyle;
    ctx.lineWidth = Math.max(0.5, s * 0.1);
    ctx.beginPath();
    ctx.moveTo(0, s * 0.2);
    ctx.lineTo(0, s * 0.65);
    ctx.stroke();
    ctx.restore();
    ctx.globalAlpha = 1;
  },
  targetCount(width, height, mobile) {
    if (mobile) return 6;
    return Math.min(10, Math.max(3, Math.round((width * height) / 55_000)));
  },
};

const MAPLE_LOBE_ANGLES = [
  -Math.PI / 2,
  -Math.PI / 2 + (2 * Math.PI) / 5,
  -Math.PI / 2 + (4 * Math.PI) / 5,
  -Math.PI / 2 + (6 * Math.PI) / 5,
  -Math.PI / 2 + (8 * Math.PI) / 5,
];

const mapleEffect: DecorEffect = {
  id: "maple",
  spawn(p, width) {
    p.x = Math.random() * width;
    p.vy = 16 + Math.random() * 12;
    p.sway = Math.random() * Math.PI * 2;
    p.swayAmplitude = 10 + p.seed * 16;
    p.swayFrequency = 0.08 + p.seed * 0.07;
    p.size = 8 + p.seed * 6;
    p.opacity = 0.5 + p.seed * 0.2;
    p.rotation = Math.random() * Math.PI * 2;
    p.rotationSpeed = (p.seed - 0.5) * 1.2;
  },
  update(p, dt) {
    p.sway += p.swayFrequency * dt * Math.PI * 2;
    p.y += p.vy * dt;
    p.x += Math.cos(p.sway) * p.swayAmplitude * dt;
    p.rotation += p.rotationSpeed * dt;
  },
  render(ctx, p, theme, color) {
    const x = p.x + Math.sin(p.sway) * p.swayAmplitude;
    ctx.save();
    ctx.translate(x, p.y);
    ctx.rotate(p.rotation);
    const s = p.size / 2;
    ctx.globalAlpha = p.opacity;
    ctx.fillStyle = color ?? (theme === "dark" ? "rgb(216, 122, 62)" : "rgb(190, 82, 44)");
    ctx.beginPath();
    ctx.moveTo(0, s * 0.35);
    for (const angle of MAPLE_LOBE_ANGLES) {
      ctx.lineTo(Math.cos(angle) * s, Math.sin(angle) * s);
      const valley = angle + Math.PI / 5;
      ctx.lineTo(Math.cos(valley) * s * 0.45, Math.sin(valley) * s * 0.45);
    }
    ctx.closePath();
    ctx.fill();
    ctx.strokeStyle = ctx.fillStyle;
    ctx.lineWidth = Math.max(0.5, s * 0.12);
    ctx.beginPath();
    ctx.moveTo(0, s * 0.3);
    ctx.lineTo(0, s * 0.75);
    ctx.stroke();
    ctx.restore();
    ctx.globalAlpha = 1;
  },
  targetCount(width, height, mobile) {
    if (mobile) return 6;
    return Math.min(10, Math.max(3, Math.round((width * height) / 55_000)));
  },
};

const redPaperEffect: DecorEffect = {
  id: "redPaper",
  spawn(p, width) {
    p.x = Math.random() * width;
    p.vy = 10 + Math.random() * 10;
    p.sway = Math.random() * Math.PI * 2;
    p.swayAmplitude = 8 + p.seed * 14;
    p.swayFrequency = 0.1 + p.seed * 0.08;
    p.size = 4 + p.seed * 4;
    p.opacity = 0.4 + p.seed * 0.2;
    p.rotation = Math.random() * Math.PI * 2;
    p.rotationSpeed = (p.seed - 0.5) * 1.6;
  },
  update(p, dt) {
    p.sway += p.swayFrequency * dt * Math.PI * 2;
    p.y += p.vy * dt;
    p.x += Math.cos(p.sway) * p.swayAmplitude * dt;
    p.rotation += p.rotationSpeed * dt;
  },
  render(ctx, p, theme, color) {
    const x = p.x + Math.sin(p.sway) * p.swayAmplitude;
    const flip = Math.abs(Math.cos(p.rotation * 1.5));
    const scaleX = 0.35 + 0.65 * flip;
    ctx.save();
    ctx.translate(x, p.y);
    ctx.rotate(p.rotation);
    ctx.scale(scaleX, 1);
    ctx.globalAlpha = p.opacity;
    ctx.fillStyle = color ?? (theme === "dark" ? "rgb(214, 96, 82)" : "rgb(178, 62, 52)");
    const half = p.size / 2;
    ctx.beginPath();
    ctx.roundRect(-half, -half * 0.7, p.size, p.size * 0.7, 1);
    ctx.fill();
    ctx.restore();
    ctx.globalAlpha = 1;
  },
  targetCount(width, height, mobile) {
    if (mobile) return 7;
    return Math.min(12, Math.max(4, Math.round((width * height) / 60_000)));
  },
};

const EFFECTS: Record<string, DecorEffect> = {
  snow: snowEffect,
  blossom: blossomEffect,
  ginkgo: ginkgoEffect,
  maple: mapleEffect,
  redPaper: redPaperEffect,
};

/** Look up an effect by id; unknown ids fall back to snow. */
export function getDecorEffect(id: string): DecorEffect {
  return EFFECTS[id] ?? snowEffect;
}

/* ── Engine ───────────────────────────────────────────────────────────── */

const RECYCLE_MARGIN = 40;
/** Hard ceiling so an extreme intensity can never spawn thousands of particles. */
const MAX_PARTICLES = 240;

export interface DecorEngineOptions {
  effect: DecorEffect;
  getTheme: () => DecorTheme;
  /** Particle count multiplier. */
  intensity: number;
  /** Speed multiplier applied to the frame delta. */
  speed: number;
  /** Particle colour override; null uses the effect's theme default. */
  color: string | null;
}

export class DecorEngine {
  private readonly canvas: HTMLCanvasElement;
  private readonly ctx: CanvasRenderingContext2D | null;
  private readonly particles: Particle[] = [];
  private readonly getTheme: () => DecorTheme;
  private readonly reduceMotion: MediaQueryList | null;
  private effect: DecorEffect;
  private intensity: number;
  private speed: number;
  private color: string | null;
  private width = 0;
  private height = 0;
  private dpr = 1;
  private rafId: number | null = null;
  private running = false;
  private lastTime: number | null = null;

  constructor(canvas: HTMLCanvasElement, options: DecorEngineOptions) {
    this.canvas = canvas;
    this.ctx = canvas.getContext("2d");
    this.effect = options.effect;
    this.getTheme = options.getTheme;
    this.intensity = options.intensity;
    this.speed = options.speed;
    this.color = options.color;
    this.reduceMotion =
      typeof window.matchMedia === "function"
        ? window.matchMedia("(prefers-reduced-motion: reduce)")
        : null;
  }

  /** Users who asked for reduced motion get no animation at all. */
  prefersReducedMotion(): boolean {
    return this.reduceMotion?.matches ?? false;
  }

  /** Resize the canvas (CSS px) and adjust the particle count to area. */
  resize(width: number, height: number): void {
    this.width = Math.max(0, width);
    this.height = Math.max(0, height);
    this.dpr = Math.min(window.devicePixelRatio || 1, 2);

    this.canvas.width = Math.round(this.width * this.dpr);
    this.canvas.height = Math.round(this.height * this.dpr);
    this.ctx?.setTransform(this.dpr, 0, 0, this.dpr, 0, 0);

    for (const particle of this.particles) {
      if (particle.y > this.height + RECYCLE_MARGIN) {
        particle.y = Math.random() * (this.height + RECYCLE_MARGIN) - RECYCLE_MARGIN;
      }
    }
    this.syncParticleCount();
  }

  start(): void {
    if (this.running || this.width === 0 || this.height === 0) return;
    this.running = true;
    this.lastTime = null;
    this.syncParticleCount();
    this.rafId = requestAnimationFrame((time) => this.frame(time));
  }

  stop(): void {
    this.running = false;
    this.lastTime = null;
    if (this.rafId !== null) {
      cancelAnimationFrame(this.rafId);
      this.rafId = null;
    }
  }

  dispose(): void {
    this.stop();
    this.particles.length = 0;
  }

  /** Swap the effect live (settings page changes land here). */
  setEffect(effect: DecorEffect): void {
    if (this.effect === effect) return;
    this.effect = effect;
    this.particles.length = 0;
    this.syncParticleCount();
  }

  setOptions(options: { intensity?: number; speed?: number; color?: string | null }): void {
    if (options.intensity !== undefined) {
      this.intensity = options.intensity;
      this.syncParticleCount();
    }
    if (options.speed !== undefined) this.speed = options.speed;
    if (options.color !== undefined) this.color = options.color;
  }

  onReducedMotionChange(listener: (reduced: boolean) => void): () => void {
    const mql = this.reduceMotion;
    if (!mql) return () => {};
    const handler = (event: MediaQueryListEvent) => listener(event.matches);
    mql.addEventListener("change", handler);
    return () => mql.removeEventListener("change", handler);
  }

  private frame(time: number): void {
    if (!this.running) return;
    // Clamp dt so a background tab resume never jumps half a screen.
    const dt = this.lastTime === null ? 0 : Math.min((time - this.lastTime) / 1000, 0.05);
    this.lastTime = time;
    const ctx = this.ctx;
    if (ctx) {
      ctx.clearRect(0, 0, this.width, this.height);
      const theme = this.getTheme();
      const scaled = dt * this.speed;
      for (const particle of this.particles) {
        this.effect.update(particle, scaled);
        this.recycle(particle);
        this.effect.render(ctx, particle, theme, this.color);
      }
    }
    this.rafId = requestAnimationFrame((next) => this.frame(next));
  }

  private recycle(particle: Particle): void {
    if (particle.y <= this.height + RECYCLE_MARGIN) return;
    particle.y = -RECYCLE_MARGIN;
    const margin = particle.swayAmplitude + particle.size;
    particle.x = margin + Math.random() * Math.max(0, this.width - margin * 2);
    particle.sway = Math.random() * Math.PI * 2;
  }

  private syncParticleCount(): void {
    const mobile = this.width < 640;
    const base = this.effect.targetCount(this.width, this.height, mobile);
    const target = Math.max(
      1,
      Math.min(MAX_PARTICLES, Math.round(base * Math.max(0.1, this.intensity))),
    );
    while (this.particles.length > target) this.particles.pop();
    while (this.particles.length < target) {
      const particle: Particle = {
        x: 0,
        y: 0,
        vy: 0,
        sway: 0,
        swayAmplitude: 0,
        swayFrequency: 0,
        opacity: 0,
        size: 0,
        rotation: 0,
        rotationSpeed: 0,
        seed: Math.random(),
      };
      this.effect.spawn(particle, this.width);
      particle.y = Math.random() * (this.height + RECYCLE_MARGIN) - RECYCLE_MARGIN;
      this.particles.push(particle);
    }
  }
}
