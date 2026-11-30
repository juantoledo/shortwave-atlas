// On start, until a QTH is chosen: the language, then where the listener is (QthForm). Later
// puts it off until the next start; Settings → My QTH has the same form any time. Like the
// welcome splash, only its buttons close it. While the map is being picked on it steps aside
// (`hidden`), keeping what was filled in.

import { useEffect, useId, useRef, type KeyboardEvent } from 'react';
import type { Api } from '../../api/client';
import type { LatLon } from '../../geo/geo';
import { useT } from '../../i18n';
import type { Info } from '../../types/generated/Info';
import { LangField } from '../settings/LangField';
import { QthForm } from './QthForm';

interface Props {
  api: Api;
  info: Info;
  hidden: boolean;
  onLang: (lang: string | null) => void;
  onPick: (at: LatLon | null, done: (p: LatLon) => void) => void;
  onSaved: () => void;
  onLater: () => void;
}

export function QthSetup({ api, info, hidden, onLang, onPick, onSaved, onLater }: Props) {
  const t = useT();
  const id = useId();
  const box = useRef<HTMLElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => { heading.current?.focus(); }, []);

  // Tab stays inside; Escape does nothing here nor behind
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); return; }
    if (e.key !== 'Tab' || !box.current) return;
    const items = [...box.current.querySelectorAll<HTMLElement>('input:not(:disabled), button:not(:disabled)')];
    const first = items[0];
    const last = items[items.length - 1];
    if (e.shiftKey && document.activeElement === first) { e.preventDefault(); last.focus(); }
    else if (!e.shiftKey && document.activeElement === last) { e.preventDefault(); first.focus(); }
  };

  return (
    <div className="welcome-layer" onKeyDown={onKeyDown} hidden={hidden}>
      <div className="sheet-backdrop" />
      <section className="welcome qth-setup" role="dialog" aria-modal="true" aria-labelledby={id} ref={box}>
        <div className="welcome-body form">
          <h1 id={id} ref={heading} tabIndex={-1}>{t.qthSetupTitle}</h1>
          <p>{t.qthSetupBody}</p>
          <LangField lang={info.lang} locked={info.lang_locked} onLang={onLang} />
          <QthForm
            api={api}
            info={info}
            onPick={onPick}
            onSaved={onSaved}
            extra={<button className="btn" type="button" onClick={onLater}>{t.qthLater}</button>}
          />
        </div>
      </section>
    </div>
  );
}
