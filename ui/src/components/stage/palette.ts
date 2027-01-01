// The map's colours by theme, for what is drawn on a canvas or by WebGL, where the CSS tokens
// don't reach (tokens.css has their counterparts: the pins, the legend). The ground is
// geo/baseLayer.ts and the night geo/shade.ts.

import type { Theme } from '../../theme';

/** Colours as 'r,g,b', to be given an opacity; the others are whole. */
export interface MapPalette {
  /** A transmitter on the air; the QTH; an internet station. */
  amber: string;
  cool: string;
  net: string;
  /** The route on the ground, a signal's pulse, and a stream's. */
  route: string;
  pulse: string;
  netPulse: string;
  /** Sites: on the air, quiet, logged by a scan, the listener's own; the active one. */
  siteOn: string;
  siteQuiet: string;
  logged: string;
  mine: string;
  active: string;
  /** How strong the faint lines are drawn (the route, the hairlines over it). */
  line: number;
  /** Before the map has loaded, and the glow around the globe. */
  ocean: string;
  atmosphere: string;
  /** Stars behind the globe. */
  stars: boolean;
}

export const MAP_PALETTES: Record<Theme, MapPalette> = {
  dark: {
    amber: '255,179,63',
    cool: '127,208,255',
    net: '255,122,196',
    route: '255,200,130',
    pulse: '255,228,175',
    netPulse: '255,190,225',
    siteOn: '255,226,160',
    siteQuiet: '150,185,220',
    logged: '79,200,164',
    mine: '190,160,255',
    active: '#ffffff',
    line: 0.4,
    ocean: '#0b1d31',
    atmosphere: '#4d8fd6',
    stars: true,
  },
  light: {
    amber: '196,98,0',
    cool: '11,110,170',
    net: '200,40,130',
    route: '150,75,0',
    pulse: '190,70,0',
    netPulse: '190,20,115',
    siteOn: '205,98,0',
    siteQuiet: '70,100,130',
    logged: '10,135,98',
    mine: '111,69,196',
    active: '#14222f',
    line: 0.7,
    ocean: '#c3d9ea',
    atmosphere: '#8dbbe6',
    stars: false,
  },
};
