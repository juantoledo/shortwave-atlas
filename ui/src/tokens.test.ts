import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';

const read = (p: string) => readFileSync(new URL(p, import.meta.url), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '');
const block = (css: string, sel: string) => {
  const i = css.indexOf(sel + ' {');
  return Object.fromEntries([...css.slice(i, css.indexOf('}', i)).matchAll(/(--[\w-]+):\s*([^;]+);/g)].map((m) => [m[1], m[2].trim()]));
};
const css = read('./tokens.css');
const dark = block(css, ':root'), light = { ...dark, ...block(css, ":root[data-theme='light']") };
const own = block(css, ":root[data-theme='light']");

/** A literal colour, or a list of channels. */
const COLOR = /#[0-9a-f]{3,8}\b|rgba?\(\d|^\d+, \d+, \d+$/i;
type Rgb = [number, number, number];
function rgb(v: string): { c: Rgb; a: number } {
  const hex = /^#([0-9a-f]{6}|[0-9a-f]{3})$/i.exec(v)?.[1];
  if (hex) {
    const h = hex.length === 3 ? [...hex].map((x) => x + x).join('') : hex;
    return { c: [0, 2, 4].map((i) => parseInt(h.slice(i, i + 2), 16)) as Rgb, a: 1 };
  }
  const n = v.match(/[\d.]+/g)!.map(Number);
  return { c: n.slice(0, 3) as Rgb, a: n[3] ?? 1 };
}
const over = (top: string, under: Rgb): Rgb => {
  const { c, a } = rgb(top);
  return c.map((x, i) => x * a + under[i] * (1 - a)) as Rgb;
};
const lum = (c: Rgb) => c.map((x) => x / 255).map((x) => (x <= 0.04045 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4)).reduce((s, x, i) => s + x * [0.2126, 0.7152, 0.0722][i], 0);
const contrast = (a: Rgb, b: Rgb) => {
  const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p);
  return (x + 0.05) / (y + 0.05);
};

describe('colour tokens', () => {
  it('each has a value of its own in the light theme', () => {
    const colours = Object.keys(dark).filter((k) => COLOR.test(dark[k]) && !k.startsWith('--wf-')); // the waterfall stays dark
    expect(colours.length).toBeGreaterThan(40);
    expect(colours.filter((k) => !(k in own))).toEqual([]);
    expect(Object.keys(own).filter((k) => !(k in dark))).toEqual([]);
  });

  it('words read on what is under them in the light theme (WCAG AA)', () => {
    const low: string[] = [];
    const words = ['--text', '--dim', '--amber', '--cool', '--warn', '--net', '--net-text', '--band-bc-text', '--band-ham-text', '--band-util-text', '--mine', '--freq', '--twilight', '--toast-text', '--net-tag'];
    for (const w of words) for (const s of ['--ink', '--panel', '--panel-bg', '--well']) {
      const c = contrast(rgb(light[w]).c, rgb(light[s]).c);
      if (c < 4.5) low.push(`${w} on ${s}: ${c.toFixed(2)}`);
    }
    for (const [w, tint] of [['--amber', '--amber-soft'], ['--net-text', '--net-soft']]) {
      const c = contrast(rgb(light[w]).c, over(light[tint], rgb(light['--panel-bg']).c));
      if (c < 4.5) low.push(`${w} on ${tint}: ${c.toFixed(2)}`);
    }
    const on = contrast(rgb(light['--on-amber']).c, rgb(light['--amber']).c);
    if (on < 4.5) low.push(`--on-amber: ${on.toFixed(2)}`);
    expect(low).toEqual([]);
  });

  it('are the only colours in the stylesheets', () => {
    // a mask's black, the sheen over a flag, and the red every window's close button turns
    const fixed = /mask-image|#c42b1c|rgba\((255, 255, 255|0, 0, 0), 0(\.5)?\)/;
    for (const f of ['./styles.css', './remote/remote.css']) {
      const loose = read(f).split('\n').filter((l) => /#[0-9a-f]{3,8}\b|rgba?\(\d/i.test(l.replace(/#globe\b/g, '')) && !fixed.test(l));
      expect(loose, f).toEqual([]);
    }
  });

  it('every token used is defined', () => {
    const local = new Set([...read('./styles.css').matchAll(/(--[\w-]+):/g), ...read('./remote/remote.css').matchAll(/(--[\w-]+):/g)].map((m) => m[1]));
    const inline = new Set(['--s', '--a', '--i', '--flag', '--now']); // set by components
    const used = [...(read('./styles.css') + read('./remote/remote.css')).matchAll(/var\((--[\w-]+)/g)].map((m) => m[1]);
    expect([...new Set(used)].filter((k) => !(k in dark) && !local.has(k) && !inline.has(k))).toEqual([]);
  });
});
