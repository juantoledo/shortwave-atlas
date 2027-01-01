import { describe, expect, it } from 'vitest';
import { NO_FILTERS, type Filters } from '../hooks/useCore';
import type { NetNow } from '../types/generated/NetNow';
import { netRings, route, siteColor, siteRings, skyLook, skyRoute, skyStrands, splashRings } from './stage/fx';
import { MAP_PALETTES } from './stage/palette';
import { audioCell, canListen, dimSites, favFilter, isNet, lensFilters, leaveNet, mixesNet, NET_BAND, NET_DOT_ID, netCountryOpts, netPhase, netQuery, netSiteDots, playingUuid, stepChannel, streamLabel } from './net';

const radio: Filters = { ...NO_FILTERS, q: 'radio', langs: ['S'], regions: ['am'], countries: ['ARG'], sources: ['eibi'], site: 7, scan: 's1', lens: 'all' };
const onNet: Filters = { ...radio, bands: [NET_BAND] };

const PAL = MAP_PALETTES.dark;

describe('NET band', () => {
  it('is on only when picked and internet radio is on', () => {
    expect(isNet(onNet, true)).toBe(true);
    expect(isNet(onNet, false)).toBe(false);
    expect(isNet(radio, true)).toBe(false);
    expect(isNet({ ...radio, bands: ['49m'] }, true)).toBe(false);
  });

  it('leaving it brings every other filter back as it was', () => {
    expect(leaveNet(onNet)).toEqual(radio);
    expect(leaveNet(radio)).toBe(radio);
    const banded = { ...radio, bands: ['49m'] };
    expect(leaveNet(banded)).toBe(banded);
  });

  it('searches by text and country only', () => {
    expect(netQuery({ ...onNet, q: '  la 100 ' }, 50, 50)).toEqual({ q: 'la 100', country: 'ARG', offset: 50, limit: 50 });
    expect(netQuery({ ...onNet, countries: [] }, 0, 50).country).toBeNull();
  });

  it('a lens about the schedule leaves NET; All and Favorites keep it', () => {
    expect(lensFilters(onNet, 'all')).toEqual(onNet);
    expect(lensFilters(onNet, 'favorites')).toEqual({ ...onNet, lens: 'favorites' });
    expect(lensFilters(radio, 'favorites')).toEqual({ ...radio, lens: 'favorites' });
    expect(lensFilters(onNet, 'heard').bands).toEqual([]);
    expect(lensFilters(radio, 'listened')).toEqual({ ...radio, lens: 'listened' });
  });

  it('mixes internet stations into a radio search of words, unfiltered by the schedule', () => {
    const words: Filters = { ...NO_FILTERS, q: ' bbc ', countries: ['G'] };
    expect(mixesNet(words)).toBe(true);
    expect(mixesNet(NO_FILTERS)).toBe(false);
    expect(mixesNet({ ...words, q: '9410' })).toBe(false);
    expect(mixesNet({ ...words, lens: 'favorites' })).toBe(false);
    expect(mixesNet({ ...words, bands: ['31m'] })).toBe(false);
    expect(mixesNet({ ...words, langs: ['E'] })).toBe(false);
    expect(mixesNet({ ...words, sources: ['mine'] })).toBe(false);
    expect(mixesNet({ ...words, site: 3 })).toBe(false);
    expect(mixesNet({ ...words, scan: 's1' })).toBe(false);
  });

  it('words the stream', () => {
    expect(streamLabel({ codec: 'MP3', bitrate: 128, hls: false })).toBe('MP3 128k');
    expect(streamLabel({ codec: 'AAC+', bitrate: null, hls: false })).toBe('AAC+');
    expect(streamLabel({ codec: null, bitrate: null, hls: true })).toBe('HLS');
    expect(streamLabel({ codec: null, bitrate: null, hls: false })).toBe('');
  });

  it('keeps the audio panel while there is something to hear', () => {
    expect(audioCell(true, false)).toBe('panel');
    expect(audioCell(false, true)).toBe('panel');
    expect(audioCell(false, false)).toBe('off');
    const station = { uuid: 'u1', name: 'La 100', itu: 'ARG', flag: 'ar', langs: [], tags: [], codec: 'MP3', bitrate: 128, hls: false, homepage: null, ok: true, votes: 0, playable: true, pos: null };
    const playing: NetNow = { station, state: { state: 'playing' }, buffer_ms: 1500, buffer_target_ms: 2000, buffer_max_ms: 5000, buffer_setting_ms: null, place: null, route: null, sun: null, listened_secs: 0 };
    expect(canListen(false, null)).toBe(false);
    expect(canListen(false, playing)).toBe(true);
    expect(canListen(true, null)).toBe(true);
    expect(playingUuid(playing)).toBe('u1');
    expect(playingUuid({ ...playing, state: { state: 'connecting' } })).toBe('u1');
    expect(playingUuid({ ...playing, state: { state: 'buffering' } })).toBe('u1');
    expect(playingUuid({ ...playing, state: { state: 'failed', message: 'gone' } })).toBeNull();
    expect(playingUuid(null)).toBeNull();
  });

  it('steps memory channels round the ends', () => {
    const ch = [{ uuid: 'a' }, { uuid: 'b' }, { uuid: 'c' }];
    expect(stepChannel(ch, 'a', 1)?.uuid).toBe('b');
    expect(stepChannel(ch, 'c', 1)?.uuid).toBe('a');
    expect(stepChannel(ch, 'a', -1)?.uuid).toBe('c');
    expect(stepChannel(ch, 'b', 4)?.uuid).toBe('c');
    expect(stepChannel(ch, null, 1)?.uuid).toBe('a');
    expect(stepChannel(ch, 'zz', -1)?.uuid).toBe('c');
    expect(stepChannel([], 'a', 1)).toBeNull();
  });

  it('says when the stream is connecting or buffering', () => {
    const station = { uuid: 'u1', name: 'La 100', itu: 'ARG', flag: 'ar', langs: [], tags: [], codec: 'MP3', bitrate: 128, hls: false, homepage: null, ok: true, votes: 0, playable: true, pos: null };
    const n: NetNow = { station, state: { state: 'tuned' }, buffer_ms: 0, buffer_target_ms: 4000, buffer_max_ms: 7000, buffer_setting_ms: null, place: null, route: null, sun: null, listened_secs: 0 };
    expect(netPhase(n, false)).toEqual({ kind: 'tuned' });
    // Listen pressed, before the server says so
    expect(netPhase(n, true)).toEqual({ kind: 'connecting' });
    expect(netPhase({ ...n, state: { state: 'connecting' } }, true)).toEqual({ kind: 'connecting' });
    expect(netPhase({ ...n, state: { state: 'connecting' }, buffer_ms: 1000 }, true)).toEqual({ kind: 'buffering', pct: 25 });
    expect(netPhase({ ...n, state: { state: 'buffering' }, buffer_ms: 4000 }, true)).toEqual({ kind: 'buffering', pct: 99 });
    expect(netPhase({ ...n, state: { state: 'buffering' }, buffer_ms: 1 }, true)).toEqual({ kind: 'buffering', pct: 1 });
    expect(netPhase({ ...n, state: { state: 'playing' }, buffer_ms: 4000 }, true)).toEqual({ kind: 'playing' });
    expect(netPhase({ ...n, state: { state: 'failed', message: 'gone' } }, true)).toEqual({ kind: 'failed' });
  });

  it('finds favorites by name or label', () => {
    const f = (uuid: string, name: string, label = '') => ({ id: uuid, uuid, name, label, itu: null, flag: null, codec: null, added: 0 });
    const list = [f('a', 'Radio Mitre', 'Mitre AM'), f('b', 'La 100')];
    expect(favFilter(list, '').length).toBe(2);
    expect(favFilter(list, 'mitre').map((x) => x.uuid)).toEqual(['a']);
    expect(favFilter(list, ' 100 ').map((x) => x.uuid)).toEqual(['b']);
  });

  it('puts countries on the globe and dims the sites', () => {
    const dots = netSiteDots([{ itu: 'ARG', flag: 'ar', lat: -34, lon: -58, stations: 1240 }, { itu: 'AND', flag: 'ad', lat: 42, lon: 1, stations: 3 }], (c) => `<${c}>`);
    expect(dots.map((d) => [d.id, d.name, d.total])).toEqual([[NET_DOT_ID, '<ARG>', 1240], [NET_DOT_ID + 1, '<AND>', 3]]);
    expect(dots[0].on).toBe(13);
    expect(dots[1].on).toBe(3);
    const sites = [{ ...dots[0], id: 1, on: 4 }, { ...dots[1], id: 2, on: 0 }];
    expect(dimSites(sites).map((s) => s.on)).toEqual([0, 0]);
    expect(dimSites(sites)[1]).toBe(sites[1]);
    // pink on the map, like the tuned station's pin; white when picked
    expect(siteColor(PAL, dots[0], false, false)).toBe('rgba(255,122,196,1)');
    expect(siteColor(PAL, dots[1], false, false)).toBe('rgba(255,122,196,0.8)');
    expect(siteColor(PAL, dots[0], true, false)).toBe('#ffffff');
    expect(siteColor(PAL, sites[0], false, false)).not.toContain('255,122,196');
  });

  it('beats while the internet station plays, rests while only tuned', () => {
    const at = { lat: -34.6, lon: -58.4 };
    const tuned = netRings(PAL, at, false), playing = netRings(PAL, at, true);
    expect(tuned).toHaveLength(1);
    expect(playing).toHaveLength(2);
    expect(Math.max(...playing.map((r) => r.maxR))).toBeGreaterThan(tuned[0].maxR);
    expect(Math.min(...playing.map((r) => r.period))).toBeLessThan(tuned[0].period);
    expect([...tuned, ...playing].every((r) => r.rgb === '255,122,196' && r.lat === at.lat && r.lng === at.lon)).toBe(true);
  });

  it('routes an internet station home on a pink arc, a transmitter as a skywave, and beats it in amber', () => {
    const site = { lat: -34.6, lon: -58.4 }, qth = { lat: -33.45, lon: -70.67 };
    const net = route(PAL, site, qth), sw = skyRoute(site, qth);
    expect(net.path).toEqual({ site, rgb: '255,122,196' });
    expect(net.arcs[0].colors[0]).toContain('255,122,196');
    expect(net.sky).toBeNull();
    expect(sw.path).toEqual({ site });
    expect(sw.arcs).toEqual([]);
    expect(sw.sky!.hops).toBe(1);
    expect(siteRings(PAL, site, false)).toHaveLength(1);
    expect(siteRings(PAL, site, true).map((r) => r.rgb)).toEqual(['255,179,63', '255,179,63']);
  });

  it("lays the skywave's strands over its hops, the pulse brighter and quicker with the signal", () => {
    const sky = skyRoute({ lat: 52.5, lon: 13.4 }, { lat: -33.45, lon: -70.67 }).sky!;
    const strands = skyStrands(PAL);
    expect(strands).toHaveLength(2);
    skyLook(PAL, strands, sky, 1);
    const [base, pulse] = strands;
    expect(base.pts).toBe(sky.pts);
    expect(base.colors[0]).toContain('255,179,63');
    expect(base.gap).toBe(0);
    const weak = { ...pulse };
    skyLook(PAL, strands, sky, 3);
    expect(strands[1]).toBe(pulse); // in place: the globe knows a strand by the object
    expect(pulse.anim).toBeLessThan(weak.anim);
    expect(pulse.stroke!).toBeGreaterThan(weak.stroke!);
    // a pulse a third of a hop long, one every two hops
    expect(pulse.dash * sky.hops).toBeCloseTo(0.3, 9);
    expect((pulse.dash + pulse.gap) * sky.hops).toBeCloseTo(2, 9);
  });

  it('splashes where the skywave bounces, each as a pulse gets there', () => {
    const sky = skyRoute({ lat: 52.5, lon: 13.4 }, { lat: -33.45, lon: -70.67 }).sky!;
    const strands = skyStrands(PAL);
    skyLook(PAL, strands, sky, 2);
    const pulse = strands[1], cycle = pulse.dash + pulse.gap, period = cycle * pulse.anim;
    const now = splashRings(PAL, sky, 2, 0), later = splashRings(PAL, sky, 2, 1300);
    expect(now).toHaveLength(2 * sky.hops - 1);
    now.forEach(({ ring, at }, i) => {
      const b = sky.bounces[i];
      expect([ring.lat, ring.lng, ring.alt]).toEqual([b.lat, b.lon, b.alt]);
      expect(ring.period).toBeCloseTo(period, 9);
      expect(at).toBeGreaterThanOrEqual(0);
      expect(at).toBeLessThan(period);
      // a pulse's head (at `dash` when the strand showed) is at the bounce then
      const head = pulse.dash + at / pulse.anim;
      expect((((head - b.along) % cycle) + cycle + 1e-9) % cycle).toBeLessThan(1e-6);
      // not before the strand has grown in, and still in step
      expect(later[i].at).toBeGreaterThanOrEqual(1300);
      expect(Math.abs(((later[i].at - at) / period) - Math.round((later[i].at - at) / period))).toBeLessThan(1e-9);
    });
    // off the ionosphere smaller than off the ground
    expect(now[0].ring.maxR).toBeLessThan(now[1].ring.maxR);
  });

  it('offers countries by name in the UI language', () => {
    const list = [
      { itu: 'D', flag: 'de', en: 'Germany', es: 'Alemania' },
      { itu: 'ARG', flag: 'ar', en: 'Argentina', es: 'Argentina' },
      { itu: 'E', flag: 'es', en: 'Spain', es: 'España' },
    ];
    expect(netCountryOpts(list, 'en').map((o) => o.value)).toEqual(['ARG', 'D', 'E']);
    expect(netCountryOpts(list, 'es').map((o) => o.label)).toEqual(['Alemania', 'Argentina', 'España']);
  });
});
