import { describe, expect, it } from 'vitest';
import { toVec } from './geo';
import { NIGHT_LOOKS, nightLayer, nightPixel, shadeAt } from './shade';

const SUN = toVec(0, 0);
const LOOKS = Object.entries(NIGHT_LOOKS);

describe.each(LOOKS)('day and night, %s', (_, look) => {
  it('is day under the sun and night at the antipode', () => {
    const day = shadeAt(look, toVec(0, 0), SUN), night = shadeAt(look, toVec(0, 180), SUN);
    expect(day.night).toBe(0);
    expect(day.lit).toBe(0);
    expect(night.night).toBe(1);
    expect(night.lit).toBe(look.lights);
  });

  it('lights the cities a little after night falls', () => {
    // just past the terminator: darkening, lights not yet full
    const s = shadeAt(look, toVec(0, 95), SUN);
    expect(s.night).toBeGreaterThan(s.lit / look.lights);
  });

  it('draws the grey line on the terminator, dusk to the east of the sun', () => {
    const east = shadeAt(look, toVec(0, 90), SUN), west = shadeAt(look, toVec(0, -90), SUN);
    expect(east.twilight).toBeCloseTo(look.twilight, 9);
    expect(east.dusk).toBe(true);
    expect(west.dusk).toBe(false);
    expect(shadeAt(look, toVec(0, 0), SUN).twilight).toBeLessThan(1e-6);
  });

  it('composes the shade and the tint as the shader mixes them', () => {
    const full = nightLayer(look, 1, 0, true);
    expect(full.a).toBeCloseTo(look.alpha, 9);
    // only the tint: its colour at its strength
    const line = nightLayer(look, 0, look.twilight, true);
    expect(line.a).toBeCloseTo(look.twilight, 9);
    line.rgb.forEach((c, i) => expect(c).toBeCloseTo(look.dusk[i], 9));
    expect(nightLayer(look, 0, look.twilight, false).rgb[2]).toBeCloseTo(look.dawn[2], 9);
    expect(nightLayer(look, 0, 0, true).a).toBe(0);
    // one layer over a colour gives what two mixes give
    const base = 0.6, a1 = 0.5 * look.alpha, a2 = 0.05;
    const two = (base * (1 - a1) + look.rgb[0] * a1) * (1 - a2) + look.dusk[0] * a2;
    const one = nightLayer(look, 0.5, a2, true);
    expect(base * (1 - one.a) + one.rgb[0] * one.a).toBeCloseTo(two, 9);
  });
});

describe.each(LOOKS)('nightPixel, %s', (_, look) => {
  it('paints what shadeAt and nightLayer give, pixel for pixel', () => {
    const n = 360 * 181, want = new Uint8ClampedArray(n * 4), wantLit = new Uint8ClampedArray(n * 4);
    const got = new Uint8ClampedArray(n * 4), gotLit = new Uint8ClampedArray(n * 4);
    let k = 0;
    for (let lat = -90; lat <= 90; lat++) {
      for (let lon = -180; lon < 180; lon++, k++) {
        const p = toVec(lat, lon), s = shadeAt(look, p, SUN), l = nightLayer(look, s.night, s.twilight, s.dusk), o = k * 4;
        want[o] = l.rgb[0] * 255; want[o + 1] = l.rgb[1] * 255; want[o + 2] = l.rgb[2] * 255; want[o + 3] = l.a * 255;
        wantLit[o + 3] = s.lit * 255;
        nightPixel(look, p[0], p[1], p[2], SUN, got, gotLit, o);
      }
    }
    expect(got).toEqual(want);
    expect(gotLit).toEqual(wantLit);
  });
});
