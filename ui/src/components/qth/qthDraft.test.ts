import { describe, expect, it } from 'vitest';
import type { Info } from '../../types/generated/Info';
import { autoName, changed, coordsText, draftFrom, fmtLatLon, shouldSetup, toProfile, toQth } from './qthDraft';

const info = (over: Partial<Info> = {}): Info => ({
  version: '0.0.0',
  backend: 'sim',
  rig_model: null,
  rig_host: null,
  qth: { name: 'Santiago, Chile', lat: -33.45, lon: -70.67 },
  qth_set: true,
  qth_grid: 'FF46pn',
  qth_hidden: false,
  profile: { callsign: 'CA3ABC', receiver: null, private: false },
  lang: null,
  lang_locked: false,
  audio: false,
  audio_rate: 16000,
  audio_cushion_ms: 120,
  audio_max_ahead_ms: 500,
  configured: true,
  os: 'linux',
  net: false,
  ...over,
});
const names: Record<string, string> = { CHL: 'Chile' };
const countryName = (itu: string) => names[itu] ?? null;

describe('QTH form', () => {
  it('starts from what is saved, or from nothing on a first run', () => {
    const d = draftFrom(info());
    expect(d).toMatchObject({ where: 'FF46pn', name: 'Santiago, Chile', callsign: 'CA3ABC', receiver: '', private: false });
    expect(d.loc).toEqual({ lat: -33.45, lon: -70.67, grid: 'FF46pn' });
    const first = draftFrom(info({ qth_set: false }));
    expect([first.loc, first.where, first.name]).toEqual([null, '', '']);
    expect(toQth(first, countryName)).toBeNull();
  });

  it('names the pin after the country, else the grid, unless one is typed', () => {
    const loc = { lat: -33, lon: -71, grid: 'FF46mx' };
    const d = { ...draftFrom(info({ qth_set: false })), loc };
    expect(autoName(d, countryName)).toBe('FF46mx');
    expect(toQth({ ...d, country: 'CHL' }, countryName)).toEqual({ name: 'Chile', lat: -33, lon: -71 });
    expect(toQth({ ...d, country: 'CHL', name: '  Home ' }, countryName)?.name).toBe('Home');
  });

  it('sends empty profile fields as null', () => {
    const d = { ...draftFrom(info()), callsign: '  ', receiver: ' FTDX10 ', private: true };
    expect(toProfile(d)).toEqual({ callsign: null, receiver: 'FTDX10', private: true });
  });

  it('knows when something changed', () => {
    const saved = draftFrom(info());
    expect(changed({ ...saved, where: 'ff46' }, saved)).toBe(false);
    expect(changed({ ...saved, callsign: 'CA3ABC ' }, saved)).toBe(false);
    expect(changed({ ...saved, private: true }, saved)).toBe(true);
    expect(changed({ ...saved, loc: { lat: 0, lon: 0, grid: 'JJ00aa' } }, saved)).toBe(true);
  });

  it('asks on start only until a QTH is chosen, and not from a browser that sees just the square', () => {
    expect(shouldSetup(null, false, false)).toBe(false);
    expect(shouldSetup(info({ qth_set: false }), false, false)).toBe(true);
    expect(shouldSetup(info({ qth_set: false }), true, false)).toBe(false);
    expect(shouldSetup(info({ qth_set: false }), false, true)).toBe(false);
    expect(shouldSetup(info({ qth_set: false, qth_hidden: true }), false, false)).toBe(false);
    expect(shouldSetup(info(), false, false)).toBe(false);
  });

  it('formats positions', () => {
    expect(fmtLatLon(-33.45, -70.67)).toBe('33.45° S 70.67° W');
    expect(fmtLatLon(48.1467, 11.6083)).toBe('48.15° N 11.61° E');
    expect(coordsText(-33.45, -70.67)).toBe('-33.45000, -70.67000');
  });
});
