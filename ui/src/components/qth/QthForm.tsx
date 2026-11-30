// Where the listener is, and who: the QTH (a country's rough spot, then a grid locator,
// coordinates or a pick on the map), the name on its pin, the callsign, the receiver and antenna,
// and whether remote browsers see only the grid square. Used by the first-run dialog
// (QthSetup) and Settings → My QTH. Nothing moves the QTH until Save.

import { useEffect, useId, useMemo, useRef, useState, type ReactNode } from 'react';
import type { Api } from '../../api/client';
import type { LatLon } from '../../geo/geo';
import { useT } from '../../i18n';
import type { Info } from '../../types/generated/Info';
import type { QthCountry } from '../../types/generated/QthCountry';
import { Dropdown } from '../Dropdown';
import { autoName, changed, coordsText, draftFrom, fmtLatLon, toProfile, toQth, type QthDraft } from './qthDraft';

/** Typing pauses this long before the core reads the place box. */
const PARSE_MS = 350;

interface Props {
  api: Api;
  info: Info;
  /** Hand the map a click: it flies over `at` first, and `done` gets the spot clicked. */
  onPick: (at: LatLon | null, done: (p: LatLon) => void) => void;
  /** Saved: read the info and the dial again (the QTH's ITU region sets band edges). */
  onSaved: () => void;
  /** Beside Save (the first-run dialog's Later). */
  extra?: ReactNode;
}

export function QthForm({ api, info, onPick, onSaved, extra }: Props) {
  const t = useT();
  const uid = useId();
  const saved = useMemo(() => draftFrom(info), [info]);
  const [draft, setDraft] = useState(saved);
  useEffect(() => setDraft(saved), [saved]);
  const set = (p: Partial<QthDraft>) => setDraft((d) => ({ ...d, ...p }));
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState('');
  const [whereBad, setWhereBad] = useState(false);
  const readOnly = info.qth_hidden;

  const [countries, setCountries] = useState<QthCountry[]>([]);
  useEffect(() => { api.qthCountries().then(setCountries, () => {}); }, [api]);
  const es = t.locale.startsWith('es');
  const countryName = (itu: string) => {
    const c = countries.find((x) => x.itu === itu);
    return c ? (es ? c.es : c.en) : null;
  };
  const countryOpts = useMemo(
    () => countries
      .map((c) => ({ value: c.itu, label: es ? c.es : c.en }))
      .sort((a, b) => a.label.localeCompare(b.label, t.locale)),
    [countries, es, t.locale],
  );

  // the place box, read by the core once typing pauses (only what was typed: the grid shown for a
  // saved QTH, a country or a pick would move it to the middle of its square)
  const typed = useRef(false);

  /** A position the core turns into a location with its grid (a country's spot, a pick). */
  const place = (p: LatLon, extra: Partial<QthDraft> = {}) => {
    api.parseLocation(coordsText(p.lat, p.lon)).then(
      (loc) => { typed.current = false; set({ loc, where: loc.grid, ...extra }); setWhereBad(false); },
      (e) => setErr(e instanceof Error ? e.message : String(e)),
    );
  };

  useEffect(() => {
    if (!typed.current) return;
    const text = draft.where.trim();
    if (!text) { setWhereBad(false); return; }
    const id = setTimeout(() => {
      api.parseLocation(text).then(
        (loc) => { typed.current = false; set({ loc }); setWhereBad(false); },
        () => setWhereBad(true),
      );
    }, PARSE_MS);
    return () => clearTimeout(id);
  }, [api, draft.where]);

  const pick = () => onPick(draft.loc ?? (draft.country ? countrySpot(countries, draft.country) : null), (p) => place(p));

  const qth = toQth(draft, countryName);
  const save = async () => {
    if (!qth) return;
    setBusy(true);
    setErr('');
    try {
      // the profile first: a refused callsign leaves the QTH as it was
      await api.setProfile(toProfile(draft));
      await api.setQth(qth);
      onSaved();
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };
  const dirty = changed(draft, saved) || (!info.qth_set && !!qth);

  return (
    <div className="qth-form">
      {readOnly && <p className="note warn">{t.qthHiddenHere}</p>}

      <div className="field">
        <span id={`${uid}-country`}>{t.qthCountry}</span>
        <Dropdown
          labelledBy={`${uid}-country`}
          value={draft.country ?? ''}
          opts={countryOpts}
          none={t.qthCountryNone}
          disabled={readOnly || countries.length === 0}
          onChange={(itu) => {
            const c = countries.find((x) => x.itu === itu);
            if (c) place(c, { country: itu });
          }}
        />
        <small>{t.qthCountryHelp}</small>
      </div>

      <label className="field">
        <span>{t.qthWhere}</span>
        <input
          type="text"
          value={draft.where}
          placeholder="FF46pn · -33.45, -70.67"
          spellCheck={false}
          autoCapitalize="characters"
          disabled={readOnly}
          aria-invalid={whereBad}
          onChange={(e) => { typed.current = true; set({ where: e.currentTarget.value }); }}
        />
        <small className={whereBad ? 'warn' : undefined} aria-live="polite">
          {whereBad ? t.qthWhereBad : draft.loc ? `${draft.loc.grid} · ${fmtLatLon(draft.loc.lat, draft.loc.lon)}` : t.qthWhereHelp}
        </small>
      </label>
      <div className="actions">
        <button className="btn" type="button" disabled={readOnly} onClick={pick}>{t.qthPick}</button>
      </div>

      <label className="field">
        <span>{t.qthName}</span>
        <input
          type="text"
          value={draft.name}
          placeholder={autoName(draft, countryName) || t.qthNamePlaceholder}
          maxLength={60}
          disabled={readOnly}
          onChange={(e) => set({ name: e.currentTarget.value })}
        />
      </label>

      <label className="field">
        <span>{t.qthCallsign}</span>
        <input
          type="text"
          value={draft.callsign}
          placeholder={t.qthCallsignPlaceholder}
          maxLength={20}
          spellCheck={false}
          autoCapitalize="characters"
          disabled={readOnly}
          onChange={(e) => set({ callsign: e.currentTarget.value })}
        />
        <small>{t.qthCallsignHelp}</small>
      </label>

      <label className="field">
        <span>{t.qthReceiver}</span>
        <input
          type="text"
          value={draft.receiver}
          placeholder={t.qthReceiverPlaceholder}
          maxLength={120}
          disabled={readOnly}
          onChange={(e) => set({ receiver: e.currentTarget.value })}
        />
        <small>{t.qthReceiverHelp}</small>
      </label>

      <label className="check field-check">
        <input type="checkbox" checked={draft.private} disabled={readOnly} onChange={(e) => set({ private: e.currentTarget.checked })} />
        <span>{t.qthPrivate}</span>
      </label>
      <p className="note">{t.qthPrivateHelp}</p>

      {err && <p className="note warn" role="alert">{t.error(err)}</p>}
      <div className="actions">
        <button className="btn primary" type="button" disabled={readOnly || busy || whereBad || !qth || !dirty} onClick={save}>{t.qthSave}</button>
        {extra}
      </div>
    </div>
  );
}

function countrySpot(countries: QthCountry[], itu: string): LatLon | null {
  const c = countries.find((x) => x.itu === itu);
  return c ? { lat: c.lat, lon: c.lon } : null;
}
