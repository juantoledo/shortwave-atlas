// Settings → My QTH: where the listener is, the callsign, the receiver and the QTH's privacy
// (QthForm, shared with the first-run dialog).

import type { Api } from '../../api/client';
import type { LatLon } from '../../geo/geo';
import { useT } from '../../i18n';
import type { Info } from '../../types/generated/Info';
import { QthForm } from '../qth/QthForm';

interface Props {
  api: Api;
  info: Info;
  onPick: (at: LatLon | null, done: (p: LatLon) => void) => void;
  onSaved: () => void;
}

export function QthSection({ api, info, onPick, onSaved }: Props) {
  const t = useT();
  return (
    <section className="sec form" aria-label={t.qthSection}>
      <h2 className="h"><span>{t.qthSection}</span></h2>
      <p className="note">{t.qthSectionHelp}</p>
      <QthForm api={api} info={info} onPick={onPick} onSaved={onSaved} />
    </section>
  );
}
