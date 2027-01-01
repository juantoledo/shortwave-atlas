// The settings sheet: My QTH, Rig, Audio, Sources, Remote access, Display and Updates, one tab
// each, so each fits without scrolling.

import type { Api } from '../../api/client';
import type { LatLon } from '../../geo/geo';
import type { DisplayApi } from '../../hooks/useDisplay';
import type { UpdateApi } from '../../hooks/useUpdate';
import type { UserStationsApi } from '../../hooks/useUserStations';
import { useT } from '../../i18n';
import type { ThemeApi } from '../../theme';
import type { CatalogMeta } from '../../types/generated/CatalogMeta';
import type { Info } from '../../types/generated/Info';
import type { Os } from '../../types/generated/Os';
import type { RigState } from '../../types/generated/RigState';
import { Sheet } from '../Sheet';
import { AudioSection } from './AudioSection';
import { DisplaySection } from './DisplaySection';
import { QthSection } from './QthSection';
import { RemoteSection } from './RemoteSection';
import { RigSection } from './RigSection';
import { SourcesSection } from './SourcesSection';
import { UpdatesSection } from './UpdatesSection';

export type SettingsTab = 'qth' | 'rig' | 'audio' | 'sources' | 'remote' | 'display' | 'updates';
const TABS: SettingsTab[] = ['qth', 'rig', 'audio', 'sources', 'remote', 'display', 'updates'];

interface Props {
  api: Api;
  info: Info;
  /** Where the core runs: ports, devices and hints are worded for it. */
  os: Os;
  rig: RigState;
  update: UpdateApi;
  display: DisplayApi;
  theme: ThemeApi;
  meta: CatalogMeta | null;
  mine: UserStationsApi;
  tab: SettingsTab;
  onTab: (t: SettingsTab) => void;
  onClose: () => void;
  onError: (e: unknown) => void;
  onApplied: () => void;
  /** Internet radio (the NET band) is on. */
  net: boolean;
  /** Internet radio was just turned on: the station list goes to the NET band. */
  onNetOn: () => void;
  /** The rig's audio is on (remote browsers can listen). */
  listen: boolean;
  /** Picking the QTH on the map: the sheet steps aside. */
  hidden: boolean;
  onPick: (at: LatLon | null, done: (p: LatLon) => void) => void;
  /** The QTH or profile was saved. */
  onQthSaved: () => void;
  onLang: (lang: string | null) => void;
}

export function Settings({ api, info, os, rig, update, display, theme, meta, mine, tab, onTab, onClose, onError, onApplied, net, onNetOn, listen, hidden, onPick, onQthSaved, onLang }: Props) {
  const t = useT();
  const label = { qth: t.qthSection, rig: t.rigSection, audio: t.audioSection, sources: t.sourcesSection, remote: t.remoteSection, display: t.displaySection, updates: t.updatesSection };
  const tabs = (
    <div className="tabs sheet-tabs" role="tablist" aria-label={t.settings}>
      {TABS.map((k) => (
        <button key={k} type="button" role="tab" aria-selected={tab === k} onClick={() => onTab(k)}>{label[k]}</button>
      ))}
    </div>
  );
  return (
    <Sheet title={t.settings} onClose={onClose} head={tabs} hidden={hidden}>
      {/* all mounted, so a half-filled form survives a tab switch */}
      <div hidden={tab !== 'qth'}><QthSection api={api} info={info} onPick={onPick} onSaved={onQthSaved} /></div>
      <div hidden={tab !== 'rig'}><RigSection api={api} os={os} rig={rig} onError={onError} onApplied={onApplied} /></div>
      <div hidden={tab !== 'audio'}><AudioSection api={api} os={os} onError={onError} onApplied={onApplied} /></div>
      <div hidden={tab !== 'sources'}><SourcesSection api={api} meta={meta} mine={mine} net={net} onError={onError} onApplied={onApplied} onNetOn={onNetOn} /></div>
      {/* only while shown: it polls the server */}
      <div hidden={tab !== 'remote'}>{tab === 'remote' && <RemoteSection api={api} os={os} listen={listen} onAudio={() => onTab('audio')} onError={onError} />}</div>
      <div hidden={tab !== 'display'}><DisplaySection display={display} theme={theme} lang={info.lang} langLocked={info.lang_locked} onLang={onLang} /></div>
      <div hidden={tab !== 'updates'}><UpdatesSection update={update} onError={onError} /></div>
    </Sheet>
  );
}
