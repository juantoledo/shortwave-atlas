// The UI language: automatic (the browser's or the OS's) or one of the catalogs. Saved in the
// config on the computer that runs Shortwave Atlas, so every window follows it.

import { useId } from 'react';
import { useT } from '../../i18n';

/** Each language named in itself. */
const LANGS: [string | null, string][] = [[null, ''], ['en', 'English'], ['es', 'Español']];

interface Props {
  lang: string | null;
  /** `SWATLAS_LANG` sets it: shown, not changed. */
  locked: boolean;
  onLang: (lang: string | null) => void;
}

export function LangField({ lang, locked, onLang }: Props) {
  const t = useT();
  const id = useId();
  return (
    <div className="field">
      <span id={id}>{t.language}</span>
      <div className="seg" role="radiogroup" aria-labelledby={id}>
        {LANGS.map(([code, name]) => (
          <button key={code ?? 'auto'} type="button" role="radio" aria-checked={lang === code} disabled={locked} onClick={() => onLang(code)}>
            {code === null ? t.langAuto : name}
          </button>
        ))}
      </div>
      <small>{locked ? t.langLocked : t.langHelp}</small>
    </div>
  );
}
