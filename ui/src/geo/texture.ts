// The globe texture, in detail: the "receiver at night" look, or a pale map in the light theme.
//
// Two static layers, loaded once and uploaded once:
//   base:   ocean, graticule, coastal glow, land, shaded relief, borders and coastlines, one per
//           theme, drawn ahead of time from Natural Earth 50m (baseLayer.ts, ui/scripts/make_globe_base.ts);
//   lights: city lights (NASA Black Marble) tinted amber, here.
// The night shading, the lights it reveals and the grey line are drawn by the globe's shader
// from the sun's direction (night.ts), so the terminator moves continuously at no cost; the flat
// map paints them on a copy (flatTexture.ts). Both views share one load (`shared`).

import type { Theme } from '../theme';
import darkUrl from '../assets/globe/base.webp';
import lightUrl from '../assets/globe/base-light.webp';
import lightsUrl from '../assets/globe/lights.jpg';

const BASE_URLS: Record<Theme, string> = { dark: darkUrl, light: lightUrl };

/** The textures' width for a screen whose shorter side is `screenMin` CSS px: 4096, or 2048 on
 *  a phone (either way up; PHONE's breakpoint), where the globe is a few hundred px across and the
 *  full size would hold ~85 MB of GPU memory. */
export function textureWidthFor(screenMin: number): number {
  return screenMin < 600 ? 2048 : 4096;
}

/** `textureWidthFor` this device: one width for both views, so they share one load. */
export const textureWidth = (): number =>
  typeof screen === 'undefined' ? 4096 : textureWidthFor(Math.min(screen.width, screen.height));

/** The warm tint of the city lights. */
const LIGHT_TINT = 'rgb(255,196,120)';

function canvas(w: number, h: number) {
  const c = document.createElement('canvas');
  c.width = w;
  c.height = h;
  return c;
}

function loadImage(url: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error('could not load ' + url));
    img.src = url;
  });
}

/** The drawn base layer at w×h: the image itself at its own size (no copy to hold), else
 *  scaled onto a canvas (`paintBase`). */
function scaled(img: HTMLImageElement, w: number, h: number): HTMLImageElement | HTMLCanvasElement {
  return img.naturalWidth === w && img.naturalHeight === h ? img : canvas(w, h);
}

function paintBase(c: HTMLCanvasElement, img: HTMLImageElement) {
  const g = c.getContext('2d')!;
  g.imageSmoothingQuality = 'high';
  g.drawImage(img, 0, 0, c.width, c.height);
}

/** City lights tinted amber, on transparent black (added with 'lighter'). */
function paintLights(c: HTMLCanvasElement, lights: HTMLImageElement) {
  const g = c.getContext('2d')!;
  g.globalCompositeOperation = 'copy';
  g.drawImage(lights, 0, 0, c.width, c.height);
  g.globalCompositeOperation = 'multiply';
  g.fillStyle = LIGHT_TINT; g.fillRect(0, 0, c.width, c.height);
  g.globalCompositeOperation = 'source-over';
}

const built = new Map<string, Promise<GlobeTexture>>();

/** The texture's static layers, as canvases for `CanvasTexture`s. */
export class GlobeTexture {
  private readonly restored = new Set<() => void>();

  private constructor(readonly base: HTMLImageElement | HTMLCanvasElement, readonly lights: HTMLCanvasElement, paint: () => void) {
    paint();
    // A GPU reset (its process crashing, a driver update, waking from sleep) empties every canvas
    // the GPU holds, and the browser hands each one back blank: paint ours again, then say so.
    const again = () => {
      paint();
      for (const f of this.restored) f();
    };
    for (const c of [base, lights]) if (c instanceof HTMLCanvasElement) c.addEventListener('contextrestored', again);
  }

  /** `f` runs each time the layers are painted again after a GPU reset; returns its removal. */
  onRestored(f: () => void): () => void {
    this.restored.add(f);
    return () => this.restored.delete(f);
  }

  /** `create`, once per width: switching between the globe and the flat map builds nothing again.
   *  Only one theme's are kept (tens of MB each); going back to the other loads them again. */
  static shared(width: number, theme: Theme): Promise<GlobeTexture> {
    const key = `${theme}:${width}`;
    for (const k of built.keys()) if (!k.startsWith(theme)) built.delete(k);
    let p = built.get(key);
    if (!p) {
      p = GlobeTexture.create(width, theme);
      p.catch(() => built.delete(key));
      built.set(key, p);
    }
    return p;
  }

  /** Load the two rasters (lazily, ~0.8 MB) and make the layers. */
  static async create(width: number, theme: Theme): Promise<GlobeTexture> {
    const [base, lights] = await Promise.all([loadImage(BASE_URLS[theme]), loadImage(lightsUrl)]);
    const w = width, h = width / 2;
    const b = scaled(base, w, h), l = canvas(w, h);
    return new GlobeTexture(b, l, () => {
      if (b instanceof HTMLCanvasElement) paintBase(b, base);
      paintLights(l, lights);
    });
  }
}

/** Tileable star field for the stage background, as a data URL. */
export function makeStars(): string {
  const c = canvas(512, 512);
  const g = c.getContext('2d')!;
  let s = 1234567;
  const rnd = () => (s = (s * 1664525 + 1013904223) >>> 0) / 4294967296;
  for (let i = 0; i < 90; i++) {
    const r = rnd() < 0.12 ? 1.3 : 0.7;
    g.fillStyle = 'rgba(190,215,255,' + (0.25 + rnd() * 0.5).toFixed(2) + ')';
    g.beginPath(); g.arc(rnd() * 512, rnd() * 512, r, 0, 6.2832); g.fill();
  }
  return c.toDataURL('image/png');
}
