// Display: the language (saved on the computer that runs Shortwave Atlas), and the globe behind
// the whole window (frosted panels) or framed in the middle (kept on this device). Applied at
// once.

import type { DisplayApi } from '../../hooks/useDisplay';
import { useT } from '../../i18n';
import { LangField } from './LangField';

interface Props {
  display: DisplayApi;
  lang: string | null;
  langLocked: boolean;
  onLang: (lang: string | null) => void;
}

export function DisplaySection({ display, lang, langLocked, onLang }: Props) {
  const t = useT();
  return (
    <section className="sec form" aria-label={t.displaySection}>
      <h2 className="h"><span>{t.displaySection}</span></h2>
      <LangField lang={lang} locked={langLocked} onLang={onLang} />
      <div className="field">
        <span>{t.globeLayout}</span>
        <div className="seg" role="radiogroup" aria-label={t.globeLayout}>
          {[true, false].map((on) => (
            <button key={String(on)} type="button" role="radio" aria-checked={display.fullGlobe === on} onClick={() => display.setFullGlobe(on)}>
              {on ? t.globeFull : t.globeFramed}
            </button>
          ))}
        </div>
        <small>{t.globeFullHelp}</small>
      </div>
      <div className="field">
        <span>{t.collectionSetting}</span>
        <div className="seg" role="radiogroup" aria-label={t.collectionSetting}>
          {[true, false].map((on) => (
            <button key={String(on)} type="button" role="radio" aria-checked={display.collection === on} onClick={() => display.setCollection(on)}>
              {on ? t.collectionShow : t.collectionHide}
            </button>
          ))}
        </div>
        <small>{t.collectionHelp}</small>
      </div>
    </section>
  );
}
