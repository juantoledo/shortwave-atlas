import { readFileSync } from 'node:fs';
import { runInNewContext } from 'node:vm';
import { describe, expect, it } from 'vitest';
import { loadValue } from './hooks/usePersisted';
import { PAGE_COLOR, readTheme, resolveTheme, THEME_KEY, type ThemeChoice } from './theme';

const kept = (v: string | null) => loadValue<ThemeChoice>({ getItem: (k) => (k === THEME_KEY ? v : null) }, THEME_KEY, 'auto', readTheme);

describe('theme', () => {
  it('follows the system until one is chosen', () => {
    expect(resolveTheme('auto', true)).toBe('light');
    expect(resolveTheme('auto', false)).toBe('dark');
    for (const os of [true, false]) {
      expect(resolveTheme('light', os)).toBe('light');
      expect(resolveTheme('dark', os)).toBe('dark');
    }
  });

  it('is automatic when nothing, or junk, is kept', () => {
    for (const v of [null, '', 'light', '"sepia"', '{}', 'null']) expect(kept(v)).toBe('auto');
    expect(kept('"light"')).toBe('light');
  });

  it("each page's head sets, before the first paint, what useTheme will", () => {
    for (const page of ['index.html', 'remote.html']) {
      const html = readFileSync(new URL(`../${page}`, import.meta.url), 'utf8');
      const code = /<script>([\s\S]*?)<\/script>/.exec(html)![1];
      for (const v of [null, '"auto"', '"light"', '"dark"', 'junk', '"sepia"']) {
        for (const osLight of [true, false]) {
          const dataset: { theme?: string } = {};
          runInNewContext(code, {
            localStorage: { getItem: (k: string) => (k === THEME_KEY ? v : null) },
            matchMedia: () => ({ matches: osLight }),
            document: { documentElement: { dataset } },
          });
          expect(dataset.theme, `${page} ${v} ${osLight}`).toBe(resolveTheme(kept(v), osLight));
        }
      }
    }
  });

  it("paints the window the page's own background", () => {
    const css = readFileSync(new URL('./tokens.css', import.meta.url), 'utf8');
    expect([...css.matchAll(/--ink: (#\w+);/g)].map((m) => m[1])).toEqual([PAGE_COLOR.dark, PAGE_COLOR.light]);
  });
});
