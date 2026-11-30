// The QTH form's state, kept apart from the components so it can be tested: where (a country's
// rough spot, a grid or coordinates the core understood, or a pick on the map), the name on the
// pin, and the profile (callsign, receiver, privacy). Grid math is the core's (`parse_location`).

import type { Info } from '../../types/generated/Info';
import type { Location } from '../../types/generated/Location';
import type { Profile } from '../../types/generated/Profile';
import type { Qth } from '../../types/generated/Qth';

export interface QthDraft {
  /** Typed into the place box: a grid locator or coordinates. */
  where: string;
  /** Where the QTH goes; null until something is chosen (a first run). */
  loc: Location | null;
  /** The country picked last (EiBi code), for its name. */
  country: string | null;
  /** As typed; empty: the country's name, else the grid. */
  name: string;
  callsign: string;
  receiver: string;
  private: boolean;
}

/** The form as saved: on a first run, nothing chosen yet (the default QTH is nobody's). */
export function draftFrom(info: Info): QthDraft {
  const p = info.profile;
  return {
    where: info.qth_set ? info.qth_grid : '',
    loc: info.qth_set ? { lat: info.qth.lat, lon: info.qth.lon, grid: info.qth_grid } : null,
    country: null,
    name: info.qth_set ? info.qth.name : '',
    callsign: p.callsign ?? '',
    receiver: p.receiver ?? '',
    private: p.private,
  };
}

/** The pin's name when none is typed: the country's, else the grid. */
export function autoName(d: QthDraft, countryName: (itu: string) => string | null): string {
  return (d.country && countryName(d.country)) || d.loc?.grid || '';
}

export function toQth(d: QthDraft, countryName: (itu: string) => string | null): Qth | null {
  if (!d.loc) return null;
  return { name: d.name.trim() || autoName(d, countryName), lat: d.loc.lat, lon: d.loc.lon };
}

export function toProfile(d: QthDraft): Profile {
  const opt = (s: string) => (s.trim() ? s.trim() : null);
  return { callsign: opt(d.callsign), receiver: opt(d.receiver), private: d.private };
}

/** What `parse_location` gets for a position (a country's spot, a pick on the map). */
export const coordsText = (lat: number, lon: number) => `${lat.toFixed(5)}, ${lon.toFixed(5)}`;

/** `33.45° S 70.67° W` */
export function fmtLatLon(lat: number, lon: number): string {
  const f = (v: number, pos: string, neg: string) => `${Math.abs(v).toFixed(2)}° ${v < 0 ? neg : pos}`;
  return `${f(lat, 'N', 'S')} ${f(lon, 'E', 'W')}`;
}

/** Ask for the QTH on start: the core has none chosen, this window may change it, and the
 *  listener did not put it off this session (nor is the welcome splash still up). */
export function shouldSetup(info: Info | null, later: boolean, welcomeOpen: boolean): boolean {
  return !!info && !info.qth_set && !info.qth_hidden && !later && !welcomeOpen;
}

/** Something differs from what is saved. */
export function changed(d: QthDraft, saved: QthDraft): boolean {
  const k = (x: QthDraft) => [x.loc?.lat, x.loc?.lon, x.name.trim(), x.callsign.trim(), x.receiver.trim(), x.private].join('|');
  return k(d) !== k(saved);
}
