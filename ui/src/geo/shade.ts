// Day and night, as both views draw them: the globe's shader (night.ts) builds its GLSL from these
// numbers and the flat map shades its picture with `nightAt` (geo/flatTexture.ts), so the two
// agree. Colours are sRGB values (0..1), composited as the canvas once drew them.

import type { Theme } from '../theme';
import type { Vec3 } from './geo';

/** How a theme's map shows the night. */
export interface NightLook {
  /** The shade's strength and colour. */
  alpha: number;
  rgb: Vec3;
  /** The grey line: its strength, and its tints at dusk and dawn. */
  twilight: number;
  dusk: Vec3;
  dawn: Vec3;
  /** How bright the city lights are (0..1). */
  lights: number;
}

export const NIGHT_LOOKS: Record<Theme, NightLook> = {
  dark: { alpha: 0.74, rgb: [2 / 255, 6 / 255, 13 / 255], twilight: 0.07, dusk: [1.0, 0.62, 0.32], dawn: [0.5, 0.75, 1.0], lights: 1 },
  // over a pale map: a slate blue that leaves the coasts readable
  light: { alpha: 0.5, rgb: [44 / 255, 72 / 255, 108 / 255], twilight: 0.16, dusk: [1.0, 0.62, 0.32], dawn: [1.0, 0.86, 0.62], lights: 0.7 },
};
/** The grey line's half-width, in the cosine of the solar zenith angle. */
export const TWILIGHT_W = 0.035;
/** Where night falls and where the lights come on (a bit later than dusk), in the cosine of the
 *  solar zenith angle: smoothstep edges. */
export const NIGHT_EDGES = [-0.25, 0.08] as const, LIT_EDGES = [-0.23, 0.02] as const;

export function smoothstep(a: number, b: number, x: number): number {
  const t = Math.min(1, Math.max(0, (x - a) / (b - a)));
  return t * t * (3 - 2 * t);
}

/** The shading at a point whose position is `p` (a unit vector, `toVec`'s frame) with the sun
 *  along `sun`: how dark (`night` 0..1), how lit (`lit`, 0 to `look.lights`), the grey line's strength (`twilight`)
 *  and whether the sun has set there (`dusk`) or is about to rise. */
export function shadeAt(look: NightLook, p: Vec3, sun: Vec3): { night: number; lit: number; twilight: number; dusk: boolean } {
  const cz = p[0] * sun[0] + p[1] * sun[1] + p[2] * sun[2];
  // east at p: (-sin lon, cos lon, 0), up to cos(lat)
  const east = -p[1] * sun[0] + p[0] * sun[1];
  return {
    night: 1 - smoothstep(NIGHT_EDGES[0], NIGHT_EDGES[1], cz),
    lit: (1 - smoothstep(LIT_EDGES[0], LIT_EDGES[1], cz)) * look.lights,
    twilight: look.twilight * Math.exp(-(cz * cz) / (TWILIGHT_W * TWILIGHT_W)),
    dusk: east < 0,
  };
}

/** The night layer over the day map as one colour and opacity (sRGB 0..1): the shade at
 *  `look.alpha` and then the grey line's tint, each mixed over what is under it. */
export function nightLayer(look: NightLook, night: number, twilight: number, dusk: boolean): { rgb: Vec3; a: number } {
  const a1 = night * look.alpha, a2 = twilight, tint = dusk ? look.dusk : look.dawn;
  const a = 1 - (1 - a1) * (1 - a2);
  if (a <= 0) return { rgb: [0, 0, 0], a: 0 };
  const rgb = [0, 1, 2].map((i) => (look.rgb[i] * a1 * (1 - a2) + tint[i] * a2) / a) as Vec3;
  return { rgb, a };
}

/** `shadeAt` then `nightLayer` for the point `x, y, z`, written as pixels at byte `o`: the night
 *  layer's RGBA into `shade`, how lit it is into `mask`'s alpha. The same arithmetic, in the same
 *  order, without allocating: the flat map does it for each of its grid's 259 200 cells. */
export function nightPixel(look: NightLook, x: number, y: number, z: number, sun: Vec3, shade: Uint8ClampedArray, mask: Uint8ClampedArray, o: number): void {
  const cz = x * sun[0] + y * sun[1] + z * sun[2];
  const night = 1 - smoothstep(NIGHT_EDGES[0], NIGHT_EDGES[1], cz);
  mask[o + 3] = (1 - smoothstep(LIT_EDGES[0], LIT_EDGES[1], cz)) * look.lights * 255;
  const a1 = night * look.alpha, a2 = look.twilight * Math.exp(-(cz * cz) / (TWILIGHT_W * TWILIGHT_W));
  const tint = -y * sun[0] + x * sun[1] < 0 ? look.dusk : look.dawn;
  const a = 1 - (1 - a1) * (1 - a2);
  if (a <= 0) {
    shade[o] = shade[o + 1] = shade[o + 2] = shade[o + 3] = 0;
    return;
  }
  shade[o] = ((look.rgb[0] * a1 * (1 - a2) + tint[0] * a2) / a) * 255;
  shade[o + 1] = ((look.rgb[1] * a1 * (1 - a2) + tint[1] * a2) / a) * 255;
  shade[o + 2] = ((look.rgb[2] * a1 * (1 - a2) + tint[2] * a2) / a) * 255;
  shade[o + 3] = a * 255;
}
