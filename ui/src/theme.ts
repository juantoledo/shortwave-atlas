// The theme: light or dark, or as the system has it (automatic, the default). Kept on this
// device. `data-theme` on <html> picks the colours (tokens.css); each page's <head> sets it from
// the same key before the first paint, and `useTheme` from then on.

import { useEffect, useMemo, useState } from 'react';
import { paintWindow } from './api/window';
import { useMedia } from './hooks/useMedia';
import { keep, loadKept, oneOf } from './hooks/usePersisted';

export type Theme = 'light' | 'dark';
export type ThemeChoice = 'auto' | Theme;

/** Also read by the script in index.html and remote.html. */
export const THEME_KEY = 'swatlas.theme';
export const OS_LIGHT = '(prefers-color-scheme: light)';
export const readTheme = oneOf<ThemeChoice>('auto', 'light', 'dark');

export const resolveTheme = (choice: ThemeChoice, osLight: boolean): Theme =>
  choice === 'auto' ? (osLight ? 'light' : 'dark') : choice;

/** The page's background, for what the page itself doesn't paint: `--ink` in tokens.css. */
export const PAGE_COLOR: Record<Theme, string> = { dark: '#070d15', light: '#e6edf4' };

export interface ThemeApi {
  choice: ThemeChoice;
  setChoice: (c: ThemeChoice) => void;
  /** What shows now. */
  theme: Theme;
}

/** This device's theme, applied to the page. Once per page (App, Remote). */
export function useTheme(): ThemeApi {
  const [choice, setChoice] = useState(() => loadKept<ThemeChoice>(THEME_KEY, 'auto', readTheme));
  const osLight = useMedia(OS_LIGHT);
  const theme = resolveTheme(choice, osLight);
  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    document.querySelector('meta[name="theme-color"]')?.setAttribute('content', PAGE_COLOR[theme]);
    void paintWindow(PAGE_COLOR[theme]);
  }, [theme]);
  // changed in another tab or window (the remote next to the atlas): follow it
  useEffect(() => {
    const f = (e: StorageEvent) => {
      if (e.key === THEME_KEY || e.key === null) setChoice(loadKept<ThemeChoice>(THEME_KEY, 'auto', readTheme));
    };
    window.addEventListener('storage', f);
    return () => window.removeEventListener('storage', f);
  }, []);
  return useMemo(() => ({
    choice,
    setChoice: (c: ThemeChoice) => {
      keep(THEME_KEY, c);
      setChoice(c);
    },
    theme,
  }), [choice, theme]);
}
