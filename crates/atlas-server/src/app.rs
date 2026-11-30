//! `Atlas`: the running app (rig + stations + QTH) and the one dispatcher for every UI
//! `Call`, used by both the Tauri shell and the WebSocket.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock, Weak};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use atlas_core::api::{
    ApiError, AudioDiagnostics, AudioSettings, Call, ErrorKind, Info, Qth, RemoteStatus, RigSettings, UpdatePrefs,
};
use atlas_core::audio::{default_tuning, diagnose_audio, validate_audio, AudioChoice};
use atlas_core::bands::{Dial, ItuRegion};
use atlas_core::hunt::{hunt, usual, ListeningNow};
use atlas_core::lens::{self, Known};
use atlas_core::listening::Ctx;
use atlas_core::maidenhead::{grid_of, parse_location};
use atlas_core::net::{net_buffer_ok, NET_BUFFER_STEPS_MS};
use atlas_core::net_listening::net_stats;
use atlas_core::platform::Os;
use atlas_core::profile::{qth_countries, Profile};
use atlas_core::remote::{validate_remote, RemoteChoice};
use atlas_core::rig::RigCommand;
use atlas_core::scan::{plan, ScanRequest, ScanStatus};
use atlas_core::setup::{validate_choice, BackendKind, RigChoice, RigModel};
use atlas_core::stations::{Catalog, CatalogCell, Lens, StationQuery, LOOKUP_TOLERANCE_HZ};
use atlas_core::stats::{freq_heat, listened_ids, stats, trend_for, NowListening};
use atlas_core::timetable::timetable;
use atlas_rig::{discover, Rig, RigConfig, ScanStop};
use serde_json::Value;
use tokio::sync::OnceCell;

use crate::audio::{backend, sound_cards, AudioHub};
use crate::config::{
    save_audio, save_lang, save_net, save_net_buffer, save_rig, save_server, save_update, AppConfig,
};
use crate::favorites::FavoriteService;
use crate::listening::ListeningService;
use crate::net::NetService;
use crate::net_favorites::NetFavoriteService;
use crate::net_listening::NetListeningService;
use crate::remote::RemoteServer;
use crate::scan::{Context, ScanService};
use crate::update::{InstallRefused, UpdateService, Updater};
use crate::user_stations::UserStationService;

pub struct Atlas {
    pub rig: Rig,
    /// Rig audio, shared by browsers (`GET /api/audio`) and the desktop app.
    pub audio: Arc<AudioHub>,
    /// Config as loaded at startup; the rig and audio parts may since have changed
    /// (see `rig_config` and `audio.choice()`).
    pub config: AppConfig,
    rig_config: RwLock<RigConfig>,
    /// `swatlas.toml`, where the settings page saves the rig choice.
    config_path: Option<PathBuf>,
    /// The running catalog, built from the sources.
    stations: Arc<CatalogCell>,
    qth: Arc<RwLock<Qth>>,
    /// Where a QTH picked in the UI is saved (kept apart from the hand-edited TOML).
    qth_file: Option<PathBuf>,
    /// A QTH was chosen: saved from the UI, or `[qth]` in the config.
    qth_set: AtomicBool,
    /// Callsign, receiver and privacy (`profile.json`).
    profile: RwLock<Profile>,
    profile_file: Option<PathBuf>,
    /// The UI language, as the config set it or `Call::SetLang` since.
    lang: RwLock<Option<String>>,
    models: OnceCell<Vec<RigModel>>,
    /// "Update available": checks, and installs on the desktop.
    pub update: Arc<UpdateService>,
    /// Band scans and the logbook.
    pub scan: Arc<ScanService>,
    pub favorites: Arc<FavoriteService>,
    /// The listener's own stations; they rebuild `stations` when they change.
    pub user_stations: Arc<UserStationService>,
    /// The listening history, recorded from the rig's states.
    pub listening: Arc<ListeningService>,
    /// The NET band: internet stations from radio-browser.info, off until turned on.
    pub net: Arc<NetService>,
    /// What the listener played on the NET band, apart from the rig's history.
    pub net_listening: Arc<NetListeningService>,
    /// The NET band's favorites (its memory channels).
    pub net_favorites: Arc<NetFavoriteService>,
    /// The browser UI's server (Settings → Remote access).
    pub remote: RemoteServer,
    /// Ourselves, for the background install task.
    me: Weak<Atlas>,
    /// `<data_dir>/swatlas.lock`, held while we run (see `lock_data_dir`).
    _lock: Option<File>,
}

/// Hold `<dir>/swatlas.lock` while running: two processes on one data directory (the desktop app
/// and swatlas-server, say) would each record the listening history into it, twice, and overwrite
/// each other's saves. `None`: the filesystem can't lock, so we run without it.
fn lock_data_dir(dir: &Path) -> Result<Option<File>, String> {
    let path = dir.join("swatlas.lock");
    let file = std::fs::create_dir_all(dir)
        .and_then(|()| OpenOptions::new().create(true).truncate(false).write(true).open(&path))
        .map_err(|e| format!("could not open {}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Err(format!(
            "Shortwave Atlas is already running with {} (the desktop app or swatlas-server). Close it, \
             or use Settings → Remote access in the desktop app",
            dir.display()
        )),
        Err(TryLockError::Error(e)) => {
            tracing::warn!("could not lock {}: {e}", path.display());
            Ok(None)
        }
    }
}

fn invalid(message: impl Into<String>) -> ApiError {
    ApiError { kind: ErrorKind::Invalid, message: message.into() }
}

fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

impl Atlas {
    /// Load stations and, from `data_dir`, the listener's own (`user-stations.json`), the saved
    /// QTH (`qth.json`), scans (`scans/`), favorites (`favorites.json`) and the listening history
    /// (`listening.jsonl`); then start the rig, the update checks and the listening tracker. `None` keeps all of them in memory (tests). Needs a tokio runtime. `updater` is the desktop shell's, or a
    /// `ManifestUpdater`. Fails if another process holds `data_dir` (`lock_data_dir`).
    pub fn start(
        config: AppConfig,
        config_path: Option<PathBuf>,
        data_dir: Option<PathBuf>,
        updater: Arc<dyn Updater>,
    ) -> Result<Arc<Self>, String> {
        let lock = match &data_dir {
            Some(d) => lock_data_dir(d)?,
            None => None,
        };
        let qth_file = data_dir.as_ref().map(|d| d.join("qth.json"));
        let profile_file = data_dir.as_ref().map(|d| d.join("profile.json"));
        if let Some(p) = &config.stations {
            tracing::warn!("`stations = {}` is no longer used; see `eibi_dir`", p.display());
        }
        if config.server.auth.is_some() {
            tracing::warn!("server.auth (WEB_AUTH) is no longer used: remote access has no password");
        }
        let eibi = match &config.eibi_dir {
            Some(dir) => crate::sources::load(dir)?,
            None => crate::sources::bundled(),
        };
        let user_stations =
            UserStationService::new(data_dir.as_ref().map(|d| d.join("user-stations.json")), eibi, now_secs());
        let stations = user_stations.cell();
        let saved = qth_file
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str::<Qth>(&s).ok());
        let qth_set = AtomicBool::new(saved.is_some() || config.qth.is_some());
        let qth = Arc::new(RwLock::new(saved.or_else(|| config.qth.clone()).unwrap_or_default()));
        let profile = profile_file
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str::<Profile>(&s).ok())
            .unwrap_or_default();
        let lang = RwLock::new(config.lang.clone());
        let rig = Rig::from_config(&config.rig, stations.clone(), qth.clone());
        let rig_config = RwLock::new(config.rig.clone());
        let audio = AudioHub::new(config.audio.choice());
        match config.net.buffer_ms {
            ms if net_buffer_ok(ms) => audio.set_net_buffer(ms),
            Some(ms) => {
                tracing::warn!("[net] buffer_ms = {ms} is not one of {:?}: sized automatically", NET_BUFFER_STEPS_MS)
            }
            None => {}
        }
        let update = UpdateService::new(updater, &config.update, config.update_locked.clone());
        update.spawn_checks();
        let scan = ScanService::new(data_dir.as_ref().map(|d| d.join("scans")), stations.clone());
        let favorites = FavoriteService::new(data_dir.as_ref().map(|d| d.join("favorites.json")), stations.clone());
        let listening = ListeningService::new(data_dir.as_ref().map(|d| d.join("listening.jsonl")));
        let net = Arc::new(NetService::new(config.net.enabled));
        let net_listening = NetListeningService::new(data_dir.as_ref().map(|d| d.join("net-listening.jsonl")));
        let net_favorites = NetFavoriteService::new(data_dir.as_ref().map(|d| d.join("net-favorites.json")));
        let remote = RemoteServer::new(config.server.choice(), config.server.ui_dir.clone());
        let atlas = Arc::new_cyclic(|me| Self {
            rig,
            audio,
            config,
            rig_config,
            config_path,
            stations,
            qth,
            qth_file,
            qth_set,
            profile: RwLock::new(profile),
            profile_file,
            lang,
            models: OnceCell::new(),
            update,
            scan,
            favorites,
            user_stations,
            listening,
            net,
            net_listening,
            net_favorites,
            remote,
            me: me.clone(),
            _lock: lock,
        });
        Self::spawn_tracker(Arc::downgrade(&atlas));
        Ok(atlas)
    }

    /// Feed the listening tracker every rig state, and a tick every few seconds (for the dwell
    /// and stations going off the air while nothing changes). Ends with the app.
    fn spawn_tracker(me: Weak<Atlas>) {
        tokio::spawn(async move {
            let Some(mut rx) = me.upgrade().map(|a| a.rig.subscribe()) else { return };
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(5));
            loop {
                tokio::select! {
                    r = rx.changed() => if r.is_err() { return },
                    _ = tick.tick() => {}
                }
                let Some(atlas) = me.upgrade() else { return };
                atlas.track(now_secs());
            }
        });
    }

    /// Show the listening trackers the rig and the audio as they are at `now`. While an internet
    /// station plays instead of the rig, the rig is not being listened to (as during a scan).
    pub fn track(&self, now: i64) {
        let cat = self.stations.get();
        let profile = self.profile();
        let ctx = Ctx { cat: &cat, qth: self.qth().pos(), receiver: profile.receiver.as_deref() };
        let away = self.rig.scanning() || self.audio.net_selected();
        self.listening.observe(&self.rig.state(), away, now, &ctx);
        self.net_listening.observe(self.audio.net_playing().as_ref(), now);
    }

    /// The internet station tuned, and where it is.
    fn net_now(&self) -> Option<atlas_core::net::NetNow> {
        let mut now = self.audio.net_now()?;
        let unix = now_secs();
        atlas_core::net::locate(&mut now, self.user_stations.gazetteer(), self.qth().pos(), unix);
        let since = unix - 30 * 86_400;
        now.listened_secs = self
            .net_listening
            .with(|l, open| atlas_core::net_listening::secs_with(l, open, &now.station.uuid, since, unix));
        Some(now)
    }

    /// Back to the rig's audio, ending the internet listening session.
    fn stop_net(&self) {
        if self.audio.stop_net() {
            self.net_listening.close();
        }
    }

    fn listening_now(&self, cat: &Catalog, now: i64) -> ListeningNow {
        let rig = self.listening.with(now, |list, open| match open {
            Some(s) => ListeningNow {
                now: Some(NowListening {
                    session: s.clone(),
                    station_id: s.station.as_ref().and_then(|r| cat.by_key(&r.source, &r.key)).map(|st| st.id),
                }),
                usual: None,
                net: None,
            },
            None => ListeningNow { now: None, usual: usual(cat, &list.iter().collect::<Vec<_>>(), now), net: None },
        });
        ListeningNow { net: self.net_listening.with(|_, open| open.cloned()), ..rig }
    }

    /// Stop the audio capture and the rigctld we started, and wait until they are gone, so the
    /// serial port, rigctld's TCP port and the sound card are free when the app is gone.
    pub async fn shutdown(&self) {
        self.remote.stop().await;
        self.listening.close();
        self.net_listening.close();
        self.audio.shutdown().await;
        self.rig.disconnect().await;
    }

    pub fn rig_config(&self) -> RigConfig {
        self.rig_config.read().expect("rig config lock").clone()
    }

    /// Hamlib models, read once (an empty list, e.g. rigctl missing, is retried next time).
    async fn models(&self) -> Vec<RigModel> {
        if let Some(m) = self.models.get() {
            return m.clone();
        }
        let m = discover::rig_models(&self.rig_config().rigctld).await;
        if !m.is_empty() {
            let _ = self.models.set(m.clone());
        }
        m
    }

    async fn rig_settings(&self) -> RigSettings {
        let cfg = self.rig_config();
        RigSettings {
            choice: cfg.choice(),
            locked: self.config.locked.clone(),
            config_path: self.config_path.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
            rigctld_version: discover::rigctld_version(&cfg.rigctld).await,
        }
    }

    /// Validate, switch the rig over, and save the choice into `swatlas.toml`.
    async fn apply_rig(&self, choice: RigChoice) -> Result<(), ApiError> {
        let models = if choice.backend == atlas_rig::BackendKind::Spawn { self.models().await } else { vec![] };
        validate_choice(Os::CURRENT, &choice, &models, discover::port_exists).map_err(invalid)?;
        let next = self.rig_config().with_choice(&choice);
        self.rig.reconfigure(&next).await;
        *self.rig_config.write().expect("rig config lock") = next;
        if let Some(p) = &self.config_path {
            save_rig(p, &choice).map_err(|e| ApiError::internal(format!("Connected, but could not save: {e}")))?;
        }
        Ok(())
    }

    fn audio_settings(&self) -> AudioSettings {
        AudioSettings {
            choice: self.audio.choice(),
            locked: self.config.audio_locked.clone(),
            config_path: self.config_path.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
            backend: backend(),
            defaults: default_tuning(Os::CURRENT),
        }
    }

    /// Validate, switch the capture over (listeners reconnect), and save the choice.
    fn apply_audio(&self, choice: AudioChoice) -> Result<(), ApiError> {
        validate_audio(Os::CURRENT, &choice).map_err(invalid)?;
        self.audio.reconfigure(choice.clone());
        if let Some(p) = &self.config_path {
            save_audio(p, &choice).map_err(|e| ApiError::internal(format!("Applied, but could not save: {e}")))?;
        }
        Ok(())
    }

    fn audio_diagnostics(&self) -> AudioDiagnostics {
        let status = self.audio.status();
        AudioDiagnostics { hints: diagnose_audio(Os::CURRENT, &status), status }
    }

    async fn remote_status(&self) -> RemoteStatus {
        RemoteStatus {
            locked: self.config.server_locked.clone(),
            config_path: self.config_path.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
            ..self.remote.status().await
        }
    }

    /// Start, restart or stop remote access and save the choice.
    async fn set_remote(&self, choice: RemoteChoice) -> Result<RemoteStatus, ApiError> {
        if self.remote.headless() {
            return Err(invalid("swatlas-server always serves: change [server] in its config and restart it."));
        }
        validate_remote(&choice).map_err(invalid)?;
        let atlas = self.me.upgrade().ok_or_else(|| ApiError::internal("shutting down"))?;
        // a failed start is in the status, and the choice is saved anyway: it's what was asked for
        let _ = self.remote.apply(&atlas, choice.clone()).await;
        if let Some(p) = &self.config_path {
            save_server(p, &choice).map_err(|e| ApiError::internal(format!("Changed, but could not save: {e}")))?;
        }
        Ok(self.remote_status().await)
    }

    /// Start downloading and installing the offered update in the background.
    fn install_update(&self) -> Result<(), ApiError> {
        self.update.begin_install().map_err(|e| match e {
            InstallRefused::Manual => {
                invalid("This copy of Shortwave Atlas is updated by hand: download the new version.")
            }
            InstallRefused::NotNow(why) => ApiError { kind: ErrorKind::Conflict, message: why.into() },
        })?;
        let atlas = self.me.upgrade().ok_or_else(|| ApiError::internal("shutting down"))?;
        tokio::spawn(async move {
            let (a, b) = (atlas.clone(), atlas.clone());
            atlas.update.clone().run_install(async move { a.shutdown().await }, async move { b.resume().await }).await;
        });
        Ok(())
    }

    /// Bring the rig back after an install that failed past `shutdown` (audio restarts with
    /// the next listener).
    async fn resume(&self) {
        self.rig.reconfigure(&self.rig_config()).await;
    }

    fn set_update_prefs(&self, p: UpdatePrefs) -> Result<(), ApiError> {
        self.update.set_prefs(p.check, p.channel);
        if let Some(path) = &self.config_path {
            save_update(path, p.check, p.channel)
                .map_err(|e| ApiError::internal(format!("Changed, but could not save: {e}")))?;
        }
        Ok(())
    }

    fn set_net(&self, enabled: bool) -> Result<(), ApiError> {
        self.net.set_enabled(enabled);
        if !enabled {
            self.stop_net();
        }
        if let Some(path) = &self.config_path {
            save_net(path, enabled).map_err(|e| ApiError::internal(format!("Changed, but could not save: {e}")))?;
        }
        Ok(())
    }

    /// Size the internet stream's buffer (the one playing at once), and save it.
    fn set_net_buffer(&self, ms: Option<u32>) -> Result<(), ApiError> {
        if !net_buffer_ok(ms) {
            return Err(invalid(format!("The stream buffer is automatic or one of {NET_BUFFER_STEPS_MS:?} ms")));
        }
        self.audio.set_net_buffer(ms);
        if let Some(path) = &self.config_path {
            save_net_buffer(path, ms).map_err(|e| ApiError::internal(format!("Changed, but could not save: {e}")))?;
        }
        Ok(())
    }

    /// Check the request against the rig's dial, take the rig from the poller and start sweeping.
    async fn start_scan(&self, req: ScanRequest) -> Result<ScanStatus, ApiError> {
        let coverage = self.rig.coverage().await;
        let dial = Dial::new(ItuRegion::of(self.qth().pos()), coverage.clone());
        let band = dial
            .bands
            .iter()
            .find(|b| b.id == req.band_id)
            .ok_or_else(|| invalid("That band is not on this rig's dial"))?;
        let plan = plan(band, req.step_hz, req.dwell_ms, req.speed, &coverage).map_err(invalid)?;
        let link = self.rig.begin_scan()?;
        let state = self.rig.state();
        let cfg = self.rig_config();
        let rig = match cfg.backend {
            BackendKind::Spawn => format!("spawn, Hamlib model {}", cfg.model),
            b => b.as_str().to_string(),
        };
        let ctx = Context { qth: self.qth(), rig, mode: state.mode, back_hz: state.freq_hz };
        Ok(self.scan.start(link, plan, ctx))
    }

    pub fn qth(&self) -> Qth {
        self.qth.read().expect("qth lock").clone()
    }

    pub fn profile(&self) -> Profile {
        self.profile.read().expect("profile lock").clone()
    }

    async fn info(&self) -> Info {
        let audio = self.audio.choice();
        let cfg = self.rig_config();
        let rig_model = match cfg.backend {
            BackendKind::Spawn => self.models().await.into_iter().find(|m| m.id == cfg.model),
            _ => None,
        };
        let rig_host = (cfg.backend == BackendKind::External).then(|| format!("{}:{}", cfg.host, cfg.port));
        Info {
            version: env!("CARGO_PKG_VERSION").to_string(),
            backend: cfg.backend.as_str().to_string(),
            rig_model,
            rig_host,
            qth_grid: grid_of(self.qth().pos(), 3),
            qth_hidden: false,
            qth: self.qth(),
            qth_set: self.qth_set.load(Ordering::Relaxed),
            profile: self.profile(),
            lang: self.lang.read().expect("lang lock").clone(),
            lang_locked: self.config.lang_locked,
            audio: audio.enabled,
            audio_rate: audio.rate,
            audio_cushion_ms: audio.tuning.cushion_ms,
            audio_max_ahead_ms: audio.tuning.max_ahead_ms,
            configured: self.config_path.as_ref().is_some_and(|p| p.is_file()),
            os: Os::CURRENT,
            net: self.net.enabled(),
        }
    }

    fn set_qth(&self, q: Qth) -> Result<(), ApiError> {
        if !(-90.0..=90.0).contains(&q.lat) || !(-180.0..=180.0).contains(&q.lon) {
            return Err(invalid("QTH out of range"));
        }
        if let Some(p) = &self.qth_file {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let json = serde_json::to_string_pretty(&q).expect("Qth serialises");
            if let Err(e) = std::fs::write(p, json) {
                tracing::warn!("could not save QTH to {}: {e}", p.display());
            }
        }
        *self.qth.write().expect("qth lock") = q;
        self.qth_set.store(true, Ordering::Relaxed);
        Ok(())
    }

    fn set_profile(&self, p: Profile) -> Result<(), ApiError> {
        let p = p.normalized().map_err(invalid)?;
        if let Some(path) = &self.profile_file {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let json = serde_json::to_string_pretty(&p).expect("Profile serialises");
            std::fs::write(path, json).map_err(|e| ApiError::internal(format!("Could not save the profile: {e}")))?;
        }
        *self.profile.write().expect("profile lock") = p;
        Ok(())
    }

    fn set_lang(&self, lang: Option<String>) -> Result<(), ApiError> {
        if self.config.lang_locked {
            return Err(invalid("SWATLAS_LANG sets the language until restart"));
        }
        if lang.as_deref().is_some_and(|l| !matches!(l, "en" | "es")) {
            return Err(invalid("The language is en, es or automatic"));
        }
        if let Some(path) = &self.config_path {
            save_lang(path, lang.as_deref())
                .map_err(|e| ApiError::internal(format!("Could not save the language: {e}")))?;
        }
        *self.lang.write().expect("lang lock") = lang;
        Ok(())
    }

    /// Run one UI call, from the desktop app or a browser (WebSocket). `RUST_LOG=atlas::timing=debug`
    /// logs how long each took.
    pub async fn call(&self, call: Call) -> Result<Value, ApiError> {
        if !tracing::enabled!(target: "atlas::timing", tracing::Level::DEBUG) {
            return self.dispatch(call).await;
        }
        let cmd = serde_json::to_value(&call).ok().and_then(|v| v["cmd"].as_str().map(str::to_owned));
        let t = Instant::now();
        let r = self.dispatch(call).await;
        let ms = t.elapsed().as_secs_f64() * 1e3;
        tracing::debug!(target: "atlas::timing", cmd = cmd.as_deref().unwrap_or("?"), ms, ok = r.is_ok());
        r
    }

    async fn dispatch(&self, call: Call) -> Result<Value, ApiError> {
        let now = now_secs();
        let json = |v: Result<Value, serde_json::Error>| v.map_err(|e| ApiError::internal(e.to_string()));
        match call {
            Call::Info => json(serde_json::to_value(self.info().await)),
            Call::State => json(serde_json::to_value(self.rig.state())),
            Call::Rig(cmd) => {
                // tuning the rig means listening to it again
                let tunes = matches!(cmd, RigCommand::Tune { .. } | RigCommand::SetFreq { .. });
                self.rig.execute(cmd).await?;
                if tunes {
                    self.stop_net();
                }
                Ok(Value::Null)
            }
            Call::Lookup { freq_hz } => {
                let c = self.stations.get().lookup(freq_hz, now, self.qth().pos(), LOOKUP_TOLERANCE_HZ);
                json(serde_json::to_value(c))
            }
            Call::Search(q) => json(
                self.cpu(move |a| a.known(&q, now, |cat, k| serde_json::to_value(lens::search(cat, &q, now, k))))
                    .await?,
            ),
            Call::Timetable(q) => json(
                self.cpu(move |a| a.known(&q, now, |cat, k| serde_json::to_value(timetable(cat, &q, now, k)))).await?,
            ),
            Call::Overview => json(serde_json::to_value(self.stations.get().overview(now))),
            Call::StationsMeta => json(serde_json::to_value(self.stations.get().meta(now))),
            Call::SetQth(q) => {
                self.set_qth(q)?;
                Ok(Value::Null)
            }
            Call::Profile => json(serde_json::to_value(self.profile())),
            Call::SetProfile(p) => {
                self.set_profile(p)?;
                Ok(Value::Null)
            }
            Call::ParseLocation { text } => {
                json(serde_json::to_value(parse_location(&text).map_err(|e| invalid(e.to_string()))?))
            }
            Call::QthCountries => json(serde_json::to_value(qth_countries(self.user_stations.gazetteer()))),
            Call::SetLang { lang } => {
                self.set_lang(lang)?;
                Ok(Value::Null)
            }
            Call::Dial => {
                let region = ItuRegion::of(self.qth().pos());
                json(serde_json::to_value(Dial::new(region, self.rig.coverage().await)))
            }
            Call::RigSettings => json(serde_json::to_value(self.rig_settings().await)),
            Call::RigModels => json(serde_json::to_value(self.models().await)),
            Call::SerialPorts => json(serde_json::to_value(discover::serial_ports())),
            Call::ApplyRig(choice) => {
                self.apply_rig(choice).await?;
                Ok(Value::Null)
            }
            Call::DisconnectRig => {
                self.rig.disconnect().await;
                Ok(Value::Null)
            }
            Call::RigDiagnostics => json(serde_json::to_value(self.rig.diagnostics())),
            Call::AudioSettings => json(serde_json::to_value(self.audio_settings())),
            Call::SoundCards => json(serde_json::to_value(sound_cards().await)),
            Call::ApplyAudio(choice) => {
                self.apply_audio(choice)?;
                Ok(Value::Null)
            }
            Call::AudioDiagnostics => json(serde_json::to_value(self.audio_diagnostics())),
            Call::UpdateStatus => json(serde_json::to_value(self.update.status())),
            Call::ReleaseNotes => json(serde_json::to_value(atlas_core::release_notes::this_version())),
            Call::CheckUpdate => json(serde_json::to_value(self.update.check_now().await)),
            Call::InstallUpdate => {
                self.install_update()?;
                Ok(Value::Null)
            }
            Call::SetUpdatePrefs(p) => {
                self.set_update_prefs(p)?;
                Ok(Value::Null)
            }
            Call::StartScan(req) => {
                let status = self.start_scan(req).await?;
                self.stop_net();
                json(serde_json::to_value(status))
            }
            Call::StopScan => {
                self.rig.stop_scan(ScanStop::User).await;
                Ok(Value::Null)
            }
            Call::ScanStatus => json(serde_json::to_value(self.scan.status())),
            Call::Scans => json(serde_json::to_value(self.scan.summaries())),
            Call::Scan { id } => match self.scan.scan(&id) {
                Some(s) => json(serde_json::to_value(s)),
                None => Err(invalid("No such scan")),
            },
            Call::DeleteScan { id } => match self.scan.delete(&id) {
                Ok(true) => Ok(Value::Null),
                Ok(false) => Err(invalid("No such scan")),
                Err(e) => Err(ApiError::internal(format!("Could not delete the scan: {e}"))),
            },
            Call::DeleteScans => match self.scan.delete_all() {
                Ok(n) => json(serde_json::to_value(n)),
                Err(e) => Err(ApiError::internal(format!("Could not delete the scans: {e}"))),
            },
            Call::Logbook => json(serde_json::to_value(self.scan.logbook().as_slice())),
            Call::Favorites => json(serde_json::to_value(self.favorites.views())),
            Call::AddFavorite(req) => json(serde_json::to_value(self.favorites.add(&req, now)?)),
            Call::RenameFavorite { id, label } => {
                self.favorites.rename(&id, &label)?;
                Ok(Value::Null)
            }
            Call::DeleteFavorite { id } => {
                self.favorites.delete(&id)?;
                Ok(Value::Null)
            }
            Call::UserStations => json(serde_json::to_value(self.user_stations.views())),
            Call::AddUserStation(d) => json(serde_json::to_value(self.mine(move |s| s.add(&d, now)).await?)),
            Call::UpdateUserStation { id, station } => {
                json(serde_json::to_value(self.mine(move |s| s.update(&id, &station, now)).await?))
            }
            Call::DeleteUserStation { id } => {
                self.mine(move |s| s.delete(&id)).await?;
                Ok(Value::Null)
            }
            Call::CodeTables => json(serde_json::to_value(self.user_stations.code_tables())),
            Call::ExportUserStations => json(serde_json::to_value(self.user_stations.export(now))),
            Call::ImportUserStations { json: text, replace } => {
                json(serde_json::to_value(self.mine(move |s| s.import(&text, replace, now)).await?))
            }
            Call::Stats(q) => json(
                self.cpu(move |a| {
                    let cat = a.stations.get();
                    serde_json::to_value(a.listening.with(now, |l, open| stats(l, open, &q, now, &cat)))
                })
                .await?,
            ),
            Call::Listening => {
                json(self.cpu(move |a| serde_json::to_value(a.listening_now(&a.stations.get(), now))).await?)
            }
            Call::Hunt => {
                let coverage = self.rig.coverage().await;
                json(
                    self.cpu(move |a| {
                        let cat = a.stations.get();
                        let (logbook, qth) = (a.scan.logbook_for(&cat), a.qth().pos());
                        serde_json::to_value(a.listening.with(now, |l, open| {
                            let all: Vec<_> = l.iter().chain(open).collect();
                            hunt(&cat, &all, &logbook, now, qth, &coverage)
                        }))
                    })
                    .await?,
                )
            }
            Call::StationTrend(key) => json(
                self.cpu(move |a| {
                    let cat = a.stations.get();
                    serde_json::to_value(a.listening.with(now, |l, _| trend_for(l, &cat, &key, now)))
                })
                .await?,
            ),
            Call::ListenedFreqs => json(
                self.cpu(move |a| {
                    serde_json::to_value(a.listening.with(now, |l, open| freq_heat(l.iter().chain(open))))
                })
                .await?,
            ),
            Call::HearingStation(key) => {
                let cat = self.stations.get();
                let profile = self.profile();
                let ctx = Ctx { cat: &cat, qth: self.qth().pos(), receiver: profile.receiver.as_deref() };
                self.listening.hint(key, &ctx, now);
                Ok(Value::Null)
            }
            Call::ClearListening { before } => {
                match self.listening.clear(before).and_then(|n| Ok(n + self.net_listening.clear(before)?)) {
                    Ok(n) => json(serde_json::to_value(n)),
                    Err(e) => Err(ApiError::internal(format!("Could not clear the listening history: {e}"))),
                }
            }
            Call::NetSearch(q) => json(serde_json::to_value(self.net.search(&q).await?)),
            Call::NetCountries => json(serde_json::to_value(atlas_core::net::countries())),
            Call::SetNet { enabled } => {
                self.set_net(enabled)?;
                Ok(Value::Null)
            }
            Call::NetTune { uuid } => {
                let stream = self.net.resolve(&uuid).await?;
                self.audio.tune_net(stream);
                self.track(now);
                json(serde_json::to_value(self.net_now()))
            }
            Call::NetStop => {
                self.stop_net();
                Ok(Value::Null)
            }
            Call::NetNow => json(serde_json::to_value(self.net_now())),
            Call::SetNetBuffer { ms } => {
                self.set_net_buffer(ms)?;
                Ok(Value::Null)
            }
            Call::NetFavorites => json(serde_json::to_value(self.net_favorites.views())),
            Call::AddNetFavorite { uuid, label } => {
                // the station tuned is known already; another is asked of the directory
                let tuned = self.audio.net_now().map(|n| n.station).filter(|s| s.uuid == uuid);
                let st = match tuned {
                    Some(s) => s,
                    None => self.net.details(&uuid).await?,
                };
                json(serde_json::to_value(self.net_favorites.add(&st, label.as_deref(), now)?))
            }
            Call::RenameNetFavorite { id, label } => {
                self.net_favorites.rename(&id, &label)?;
                Ok(Value::Null)
            }
            Call::DeleteNetFavorite { id } => {
                self.net_favorites.delete(&id)?;
                Ok(Value::Null)
            }
            Call::NetOverview => json(serde_json::to_value(self.net.overview(self.user_stations.gazetteer()).await?)),
            Call::RemoteStatus => json(serde_json::to_value(self.remote_status().await)),
            Call::SetRemote(choice) => json(serde_json::to_value(self.set_remote(choice).await?)),
            Call::NetStats(q) => {
                json(serde_json::to_value(self.net_listening.with(|l, open| net_stats(l, open, &q, now))))
            }
        }
    }

    /// `f` on the running catalog and what the lenses of `q` draw on besides it.
    fn known<T>(&self, q: &StationQuery, now: i64, f: impl FnOnce(&Catalog, &Known) -> T) -> T {
        let cat = self.stations.get();
        let (logbook, signals, favorites) = (self.scan.logbook_for(&cat), self.scan.signals(), self.favorites.list());
        let scan = q.scan.as_deref().and_then(|id| self.scan.summary(id));
        // only the Listened lens needs the history
        let listened = if q.lens == Lens::Listened {
            self.listening.with(now, |l, open| listened_ids(l.iter().chain(open), &cat))
        } else {
            Default::default()
        };
        let known = Known {
            logbook: &logbook,
            signals: &signals,
            favorites: &favorites,
            listened: &listened,
            scan: scan.as_ref(),
        };
        f(&cat, &known)
    }

    /// Run a pass over the catalog or the listening history on the blocking pool: over a long
    /// history it takes tens of ms, which the async threads owe the WebSocket, the rig and the audio.
    async fn cpu<T: Send + 'static>(&self, f: impl FnOnce(&Atlas) -> T + Send + 'static) -> Result<T, ApiError> {
        let me = self.me.upgrade().ok_or_else(|| ApiError::internal("shutting down"))?;
        tokio::task::spawn_blocking(move || f(&me)).await.map_err(|e| ApiError::internal(e.to_string()))
    }

    /// Change the listener's stations off the async threads: it builds the catalog again.
    async fn mine<T: Send + 'static>(
        &self,
        f: impl FnOnce(&UserStationService) -> Result<T, ApiError> + Send + 'static,
    ) -> Result<T, ApiError> {
        let svc = self.user_stations.clone();
        tokio::task::spawn_blocking(move || f(&svc)).await.map_err(|e| ApiError::internal(e.to_string()))?
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use atlas_core::audio::default_device;
    use atlas_core::rig::{Power, RigCommand};
    use atlas_core::stations::StationQuery;
    use atlas_core::update::{Channel, Packaging, UpdateState};

    use crate::update::fake::FakeUpdater;

    /// The server's updater, finding nothing.
    pub(crate) fn no_updates() -> Arc<dyn Updater> {
        FakeUpdater::new(Packaging::Server, None)
    }

    /// Start again on `dir` after dropping an `Atlas`: a background task may hold the last `Arc`
    /// (and so `swatlas.lock`) a moment longer, so wait for it rather than fail.
    async fn restart(dir: &Path) -> Arc<Atlas> {
        for _ in 0..100 {
            match Atlas::start(AppConfig::default(), None, Some(dir.to_path_buf()), no_updates()) {
                Err(e) if e.contains("already running") => {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await
                }
                r => return r.unwrap(),
            }
        }
        panic!("{} stayed locked", dir.display())
    }

    #[tokio::test]
    async fn timetable_through_calls() {
        let atlas = Atlas::start(AppConfig::default(), None, None, no_updates()).unwrap();
        let t = atlas.call(Call::Timetable(StationQuery::default())).await.unwrap();
        let rows = t["rows"].as_array().unwrap();
        assert!(!rows.is_empty() && t["total"].as_u64().unwrap() >= rows.len() as u64);
        assert!(rows.iter().all(|r| !r["windows"].as_array().unwrap().is_empty()), "{}", rows[0]);
        // the list's filters narrow it the same way
        let first = rows[0]["row"]["freq_hz"].as_u64().unwrap();
        let q = StationQuery { q: format!("{}", first as f64 / 1000.0), ..Default::default() };
        let t = atlas.call(Call::Timetable(q)).await.unwrap();
        assert!(t["rows"].as_array().unwrap().iter().all(|r| r["row"]["freq_hz"].as_u64() == Some(first)), "{t}");
    }

    #[tokio::test]
    async fn lookup_and_qth_round_trip() {
        let dir = std::env::temp_dir().join(format!("swatlas-test-{}", std::process::id()));
        let atlas = Atlas::start(AppConfig::default(), None, Some(dir.clone()), no_updates()).unwrap();

        // the first station in the list is found again by its frequency
        let page = atlas.call(Call::Search(StationQuery { limit: 1, ..Default::default() })).await.unwrap();
        let first = &page["items"][0];
        let c = atlas.call(Call::Lookup { freq_hz: first["freq_hz"].as_u64().unwrap() as u32 }).await.unwrap();
        assert!(c.as_array().unwrap().iter().any(|c| c["station"]["id"] == first["id"]), "{c}");

        // no QTH chosen yet: the UI asks for one
        let info = atlas.call(Call::Info).await.unwrap();
        assert_eq!((info["qth_set"].as_bool(), info["qth_grid"].as_str()), (Some(false), Some("FF46pn")));
        let madrid = Qth { name: "Madrid".into(), lat: 40.4, lon: -3.7 };
        atlas.call(Call::SetQth(madrid.clone())).await.unwrap();
        assert_eq!(atlas.qth(), madrid);
        assert!(dir.join("qth.json").is_file());
        let info = atlas.call(Call::Info).await.unwrap();
        assert_eq!((info["qth_set"].as_bool(), info["qth_grid"].as_str()), (Some(true), Some("IN80dj")));

        // the profile is checked, normalized and saved
        let bad = Profile { callsign: Some("EA4 XYZ".into()), ..Profile::default() };
        assert_eq!(atlas.call(Call::SetProfile(bad)).await.unwrap_err().kind, ErrorKind::Invalid);
        let p = Profile { callsign: Some(" ea4xyz ".into()), receiver: Some("IC-7300, dipole".into()), private: true };
        atlas.call(Call::SetProfile(p)).await.unwrap();
        let want = Profile { callsign: Some("EA4XYZ".into()), receiver: Some("IC-7300, dipole".into()), private: true };
        assert_eq!(atlas.profile(), want);
        assert_eq!(atlas.call(Call::Info).await.unwrap()["profile"]["callsign"], "EA4XYZ");

        let loc = atlas.call(Call::ParseLocation { text: "in80dj".into() }).await.unwrap();
        assert_eq!(loc["grid"], "IN80dj");
        let e = atlas.call(Call::ParseLocation { text: "Madrid".into() }).await.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Invalid);
        let countries = atlas.call(Call::QthCountries).await.unwrap();
        let es = countries.as_array().unwrap().iter().find(|c| c["itu"] == "E").expect("Spain has a spot");
        assert!(es["lat"].as_f64().unwrap() > 35.0, "{es}");

        // the dial follows the QTH's ITU region and the sim's coverage
        let dial = atlas.call(Call::Dial).await.unwrap();
        assert_eq!(dial["region"], "R1");
        let forty = dial["bands"].as_array().unwrap().iter().find(|b| b["id"] == "ham-40m").unwrap();
        assert_eq!(forty["hi_khz"], 7_200);
        assert_eq!(dial["spans"].as_array().unwrap().len(), 3);

        let bad = Qth { name: "x".into(), lat: 91.0, lon: 0.0 };
        assert!(atlas.call(Call::SetQth(bad)).await.is_err());

        // one instance per data directory; the next one picks the saved QTH up
        let Err(e) = Atlas::start(AppConfig::default(), None, Some(dir.clone()), no_updates()) else {
            panic!("a second instance started on the same directory")
        };
        assert!(e.contains("already running"), "{e}");
        drop(atlas);
        let again = restart(&dir).await;
        assert_eq!((again.qth(), again.profile()), (madrid, want));
        assert_eq!(again.call(Call::Info).await.unwrap()["qth_set"], true);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn sim_rig_is_driven_through_calls() {
        let atlas = Atlas::start(AppConfig::default(), None, None, no_updates()).unwrap();
        let mut rx = atlas.rig.subscribe();
        while atlas.rig.state().power != Power::On {
            rx.changed().await.unwrap();
        }
        atlas.call(Call::Rig(RigCommand::SetFreq { hz: 5_025_000 })).await.unwrap();
        while atlas.rig.state().freq_hz != Some(5_025_000) {
            rx.changed().await.unwrap();
        }
        let info = atlas.call(Call::Info).await.unwrap();
        assert_eq!(info["backend"], "sim");
        assert_eq!(info["audio"], false);
    }

    /// Poll the scan status until `f` holds (10 s at most).
    async fn scan_until(atlas: &Atlas, f: impl Fn(&ScanStatus) -> bool) -> ScanStatus {
        for _ in 0..1000 {
            let s = atlas.scan.status();
            if f(&s) {
                return s;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("scan status stuck at {:?}", atlas.scan.status());
    }

    async fn tuned(atlas: &Atlas, hz: u32) {
        let mut rx = atlas.rig.subscribe();
        while atlas.rig.state().freq_hz != Some(hz) {
            rx.changed().await.unwrap();
        }
    }

    #[tokio::test]
    async fn scans_run_save_stop_and_delete() {
        let dir = std::env::temp_dir().join(format!("swatlas-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let scans = dir.join("scans");
        let atlas = Atlas::start(AppConfig::default(), None, Some(dir.clone()), no_updates()).unwrap();
        let mut rx = atlas.rig.subscribe();
        while atlas.rig.state().power != Power::On {
            rx.changed().await.unwrap();
        }
        atlas.call(Call::Rig(RigCommand::SetFreq { hz: 5_025_000 })).await.unwrap();
        tuned(&atlas, 5_025_000).await;
        let req = |band: &str, step_hz| ScanRequest { band_id: band.into(), step_hz, dwell_ms: Some(100), speed: None };

        // checked against the dial
        let e = atlas.call(Call::StartScan(req("nope", None))).await.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Invalid);
        let e = atlas.call(Call::StartScan(req("ham-10m", Some(500)))).await.unwrap_err();
        assert!(e.message.contains("too many"), "{}", e.message);

        // 2200 m: three 1 kHz steps, then back to 5025 kHz
        let s = atlas.call(Call::StartScan(req("ham-2200m", None))).await.unwrap();
        assert_eq!((s["state"].as_str(), s["total"].as_u64()), (Some("running"), Some(3)));
        let e = atlas.call(Call::StartScan(req("ham-630m", None))).await.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Conflict);
        // each step measured is a ping, newest last
        let ScanStatus::Running { pings, .. } =
            scan_until(&atlas, |s| matches!(s, ScanStatus::Running { done, .. } if *done >= 2)).await
        else {
            panic!("{:?}", atlas.scan.status())
        };
        let ix: Vec<u32> = pings.iter().map(|p| p.index).collect();
        assert!(ix.len() >= 2 && ix.windows(2).all(|w| w[0] < w[1]), "{ix:?}");
        let ScanStatus::Done { id, sites } = scan_until(&atlas, |s| !matches!(s, ScanStatus::Running { .. })).await
        else {
            panic!("{:?}", atlas.scan.status())
        };
        assert!(sites.is_empty(), "nothing broadcasts on 2200 m");
        tuned(&atlas, 5_025_000).await;
        let list = atlas.call(Call::Scans).await.unwrap();
        assert_eq!(list.as_array().unwrap().len(), 1);
        let first = &list[0];
        assert_eq!((first["id"].as_str(), first["band_id"].as_str()), (Some(id.as_str()), Some("ham-2200m")));
        assert_eq!((first["first_hz"].as_u64(), first["measured"].as_u64()), (Some(136_000), Some(3)));
        assert_eq!((first["outcome"]["kind"].as_str(), first["rig"].as_str()), (Some("complete"), Some("sim")));
        let scan = atlas.call(Call::Scan { id: id.clone() }).await.unwrap();
        assert!(scan["samples"].as_array().unwrap().iter().all(|v| v.is_i64()), "{scan}");
        assert!(scans.join(format!("{id}.json")).is_file());
        assert!(atlas.call(Call::Logbook).await.unwrap().is_array());

        // stopped by hand after a step: kept, and back where it was
        atlas.call(Call::StartScan(req("ham-630m", None))).await.unwrap();
        scan_until(&atlas, |s| matches!(s, ScanStatus::Running { done, .. } if *done >= 1)).await;
        atlas.call(Call::StopScan).await.unwrap();
        scan_until(&atlas, |s| matches!(s, ScanStatus::Done { .. })).await;
        tuned(&atlas, 5_025_000).await;
        let stopped = atlas.scan.summaries()[0].clone();
        assert_eq!(
            (stopped.band_id.as_str(), stopped.outcome.clone()),
            ("ham-630m", atlas_core::scan::ScanOutcome::Stopped)
        );
        assert!(stopped.measured < 8);

        // tuning takes the rig over and it stays there
        atlas.call(Call::StartScan(req("ham-630m", None))).await.unwrap();
        scan_until(&atlas, |s| matches!(s, ScanStatus::Running { done, .. } if *done >= 1)).await;
        atlas.call(Call::Rig(RigCommand::SetFreq { hz: 9_500_000 })).await.unwrap();
        tuned(&atlas, 9_500_000).await;
        scan_until(&atlas, |s| matches!(s, ScanStatus::Done { .. })).await;
        assert_eq!(atlas.rig.state().freq_hz, Some(9_500_000));

        // a new instance reads them back; deleting removes the file
        drop(atlas);
        let again = restart(&dir).await;
        assert_eq!(again.call(Call::Scans).await.unwrap().as_array().unwrap().len(), 3);
        again.call(Call::DeleteScan { id: id.clone() }).await.unwrap();
        assert!(!scans.join(format!("{id}.json")).exists());
        assert_eq!(again.call(Call::DeleteScan { id }).await.unwrap_err().kind, ErrorKind::Invalid);
        assert_eq!(again.call(Call::Scans).await.unwrap().as_array().unwrap().len(), 2);
        assert_eq!(again.call(Call::DeleteScans).await.unwrap(), 2);
        assert!(again.call(Call::Scans).await.unwrap().as_array().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn favorites_and_lenses_through_calls() {
        use atlas_core::favorites::FavoriteRequest;
        use atlas_core::rig::Mode;
        use atlas_core::source::StationKey;
        use atlas_core::stations::{Lens, Sort};

        let dir = std::env::temp_dir().join(format!("swatlas-favs-app-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let atlas = Atlas::start(AppConfig::default(), None, Some(dir.clone()), no_updates()).unwrap();
        let page = atlas.call(Call::Search(StationQuery { limit: 1, ..Default::default() })).await.unwrap();
        let st = &page["items"][0];
        let (id, freq_hz) = (st["id"].as_u64().unwrap() as u32, st["freq_hz"].as_u64().unwrap() as u32);
        let key: StationKey =
            serde_json::from_value(serde_json::json!({ "source": st["source"], "key": st["key"] })).unwrap();
        let req = FavoriteRequest { freq_hz, mode: Mode::AM, label: None, station: Some(key) };
        let fav = atlas.call(Call::AddFavorite(req)).await.unwrap();
        assert_eq!(fav["label"], st["name"]);
        let free = FavoriteRequest { freq_hz: 14_230_000, mode: Mode::USB, label: Some("SSTV".into()), station: None };
        let free = atlas.call(Call::AddFavorite(free)).await.unwrap();
        let fav_id = fav["id"].as_str().unwrap().to_string();
        atlas.call(Call::RenameFavorite { id: fav_id.clone(), label: "Mine".into() }).await.unwrap();

        // the favorites lens: the station's row, and the free frequency off the schedule, whatever
        // the other filters say
        let favs = StationQuery { lens: Lens::Favorites, bands: vec!["13m".into()], ..Default::default() };
        let page = atlas.call(Call::Search(favs.clone())).await.unwrap();
        let rows = page["favorites"].as_array().unwrap();
        assert_eq!(page["total"].as_u64(), Some(2));
        let station = rows.iter().find(|r| r["kind"] == "station").unwrap();
        assert_eq!(
            (station["row"]["id"].as_u64(), station["favorite"]["label"].as_str()),
            (Some(u64::from(id)), Some("Mine"))
        );
        let off = rows.iter().find(|r| r["kind"] == "off").unwrap();
        assert_eq!(off["row"]["label"], "SSTV");
        // nothing heard yet: the Heard list is empty, in any order
        let q = StationQuery { lens: Lens::Heard, sort: Sort::Strongest, ..Default::default() };
        let heard = atlas.call(Call::Search(q)).await.unwrap();
        assert_eq!((heard["total"].as_u64(), heard["heard"].as_array().map(Vec::len)), (Some(0), Some(0)));

        // kept across a restart
        drop(atlas);
        let again = restart(&dir).await;
        let list = again.call(Call::Favorites).await.unwrap();
        let labels: Vec<&str> =
            list.as_array().unwrap().iter().map(|v| v["favorite"]["label"].as_str().unwrap()).collect();
        assert_eq!(labels.len(), 2);
        assert!(labels.contains(&"Mine") && labels.contains(&"SSTV"));
        let mine = list.as_array().unwrap().iter().find(|v| v["favorite"]["label"] == "Mine").unwrap();
        assert_eq!(mine["station_id"].as_u64(), Some(u64::from(id)));
        again.call(Call::DeleteFavorite { id: free["id"].as_str().unwrap().into() }).await.unwrap();
        let e = again.call(Call::DeleteFavorite { id: "nope".into() }).await.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Invalid);
        let page = again.call(Call::Search(favs)).await.unwrap();
        assert!(page["favorites"].as_array().unwrap().iter().all(|r| r["kind"] == "station"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn user_stations_through_calls() {
        use atlas_core::favorites::FavoriteRequest;
        use atlas_core::rig::Mode;
        use atlas_core::source::StationKey;
        use atlas_core::stations::Lens;
        use atlas_core::user_stations::UserStationDraft;

        let dir = std::env::temp_dir().join(format!("swatlas-mine-app-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let atlas = Atlas::start(AppConfig::default(), None, Some(dir.clone()), no_updates()).unwrap();
        let generation = |o: &Value| o["generation"].as_u64().unwrap();
        let gen0 = generation(&atlas.call(Call::Overview).await.unwrap());
        let draft = crate::user_stations::tests::draft(6075, "Radio Local");

        let v = atlas.call(Call::AddUserStation(draft.clone())).await.unwrap();
        let (id, station_id) = (v["station"]["id"].as_str().unwrap().to_string(), v["station_id"].as_u64().unwrap());
        let overview = atlas.call(Call::Overview).await.unwrap();
        assert_eq!(generation(&overview), gen0 + 1);
        let found = atlas.call(Call::Lookup { freq_hz: 6_075_000 }).await.unwrap();
        let mine = found.as_array().unwrap().iter().find(|c| c["station"]["source"] == "mine").unwrap();
        assert_eq!(
            (mine["station"]["id"].as_u64(), mine["station"]["key"].as_str()),
            (Some(station_id), Some(id.as_str()))
        );
        let page = atlas
            .call(Call::Search(StationQuery { sources: vec!["mine".into()], ..Default::default() }))
            .await
            .unwrap();
        assert_eq!((page["total"].as_u64(), page["items"][0]["source"].as_str()), (Some(1), Some("mine")));
        let meta = atlas.call(Call::StationsMeta).await.unwrap();
        assert_eq!((meta["sources"][1]["id"].as_str(), meta["sources"][1]["rows"].as_u64()), (Some("mine"), Some(1)));
        let tables = atlas.call(Call::CodeTables).await.unwrap();
        assert!(tables["countries"].as_array().unwrap().len() > 200);
        let e =
            atlas.call(Call::AddUserStation(UserStationDraft { name: " ".into(), ..draft.clone() })).await.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Invalid);

        // a favorite of it follows it through an edit
        let fav = |key: &str| FavoriteRequest {
            freq_hz: 6_075_000,
            mode: Mode::USB,
            label: None,
            station: Some(StationKey { source: "mine".into(), key: key.into() }),
        };
        let e = atlas.call(Call::AddFavorite(fav("nope"))).await.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Invalid);
        atlas.call(Call::AddFavorite(fav(&id))).await.unwrap();
        let moved = UserStationDraft { freq_hz: 1_000_000, name: "Radio Local AM".into(), ..draft.clone() };
        let v = atlas.call(Call::UpdateUserStation { id: id.clone(), station: moved }).await.unwrap();
        let favs = atlas.call(Call::Favorites).await.unwrap();
        assert_eq!(favs[0]["station_id"], v["station_id"]);
        let page =
            atlas.call(Call::Search(StationQuery { lens: Lens::Favorites, ..Default::default() })).await.unwrap();
        assert_eq!(page["favorites"][0]["row"]["name"], "Radio Local AM");

        // export, then into a fresh instance; deleting leaves the favorite off the schedule
        let exported = atlas.call(Call::ExportUserStations).await.unwrap();
        atlas.call(Call::DeleteUserStation { id: id.clone() }).await.unwrap();
        let page =
            atlas.call(Call::Search(StationQuery { lens: Lens::Favorites, ..Default::default() })).await.unwrap();
        assert_eq!((page["total"].as_u64(), page["favorites"][0]["kind"].as_str()), (Some(1), Some("off")));
        assert_eq!(atlas.call(Call::DeleteUserStation { id }).await.unwrap_err().kind, ErrorKind::Invalid);
        let fresh = Atlas::start(AppConfig::default(), None, None, no_updates()).unwrap();
        let json = exported.as_str().unwrap().to_string();
        let r = fresh.call(Call::ImportUserStations { json: json.clone(), replace: false }).await.unwrap();
        assert_eq!((r["added"].as_u64(), r["skipped"].as_array().unwrap().len()), (Some(1), 0));
        let r = fresh.call(Call::ImportUserStations { json, replace: true }).await.unwrap();
        assert_eq!(r["added"].as_u64(), Some(1));
        assert_eq!(fresh.call(Call::UserStations).await.unwrap().as_array().unwrap().len(), 1);
        let e = fresh.call(Call::ImportUserStations { json: "[]".into(), replace: true }).await.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Invalid);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn listening_through_calls() {
        use atlas_core::stations::Lens;
        use atlas_core::stats::{Period, StatsQuery};

        let dir = std::env::temp_dir().join(format!("swatlas-listen-app-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let atlas = Atlas::start(AppConfig::default(), None, Some(dir.clone()), no_updates()).unwrap();
        atlas.listening.set_dwell(0);
        let mut rx = atlas.rig.subscribe();
        while atlas.rig.state().power != Power::On {
            rx.changed().await.unwrap();
        }
        // a station on the air now, to tune
        let page = atlas.call(Call::Search(StationQuery { limit: 200, ..Default::default() })).await.unwrap();
        let st = page["items"].as_array().unwrap().iter().find(|r| r["on"] == true).unwrap().clone();
        let hz = st["freq_hz"].as_u64().unwrap() as u32;
        atlas.call(Call::Rig(RigCommand::SetFreq { hz })).await.unwrap();
        tuned(&atlas, hz).await;
        // the tracker task runs too, on the real clock: so does the test
        atlas.track(now_secs());
        atlas.track(now_secs());
        tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
        let key = serde_json::json!({ "source": st["source"], "key": st["key"] });
        // on a busy machine the session may open a tick later
        for _ in 0..50 {
            if !atlas.call(Call::Listening).await.unwrap()["now"].is_null() {
                break;
            }
            atlas.track(now_secs());
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        atlas.call(Call::HearingStation(serde_json::from_value(key.clone()).unwrap())).await.unwrap();
        let l = atlas.call(Call::Listening).await.unwrap();
        assert_eq!(l["now"]["session"]["freq_hz"].as_u64(), Some(u64::from(hz)), "{l}");
        assert_eq!(l["now"]["station_id"], st["id"]);
        assert_eq!(l["now"]["session"]["picked"], true);

        let q = StatsQuery { period: Period::Day, tz_offset_min: 0 };
        let s = atlas.call(Call::Stats(q.clone())).await.unwrap();
        assert_eq!(s["now"]["session"]["freq_hz"].as_u64(), Some(u64::from(hz)));
        assert_eq!(s["totals"]["sessions"], 1);
        assert_eq!(s["heat"].as_array().unwrap().len(), 7);
        // the Listened lens has it while it is under way
        let lens = atlas.call(Call::Search(StationQuery { lens: Lens::Listened, ..Default::default() })).await.unwrap();
        assert_eq!(lens["items"][0]["id"], st["id"]);
        assert!(atlas.call(Call::Hunt).await.unwrap()["now"].is_array());
        let trend = atlas.call(Call::StationTrend(serde_json::from_value(key).unwrap())).await.unwrap();
        assert_eq!(trend.as_array().unwrap().len(), 26);
        assert!(atlas.call(Call::ListenedFreqs).await.unwrap().is_array());
        // on a fast machine all this takes less than a second, and a session that ends within
        // the second it began overlaps no period: let it last one
        let start = l["now"]["session"]["start"].as_i64().unwrap();
        while now_secs() <= start {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        atlas.track(now_secs());

        // shutting down saves it; a new instance reads it back, and clearing asks nothing more
        atlas.shutdown().await;
        assert!(dir.join("listening.jsonl").is_file());
        drop(atlas);
        let again = restart(&dir).await;
        let s = again.call(Call::Stats(q)).await.unwrap();
        assert_eq!((s["clear"]["all"].as_u64(), s["recent"].as_array().map(Vec::len)), (Some(1), Some(1)));
        assert_eq!(again.call(Call::ClearListening { before: Some(0) }).await.unwrap(), 0);
        assert_eq!(again.call(Call::ClearListening { before: None }).await.unwrap(), 1);
        let l = again.call(Call::Listening).await.unwrap();
        assert!(l["usual"].is_null());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn apply_audio_validates_switches_and_saves() {
        let dir = std::env::temp_dir().join(format!("swatlas-audio-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("swatlas.toml");
        let atlas = Atlas::start(AppConfig::default(), Some(path.clone()), None, no_updates()).unwrap();

        let tuning = default_tuning(Os::CURRENT);
        let bad = AudioChoice { enabled: true, device: "-f lavfi".into(), rate: 16_000, tuning };
        let e = atlas.call(Call::ApplyAudio(bad)).await.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Invalid);
        assert!(!path.exists(), "a refused choice must not be saved");

        let tuning = atlas_core::audio::AudioTuning { cushion_ms: 250, ..tuning };
        let codec = AudioChoice { enabled: true, device: default_device(Os::CURRENT).into(), rate: 8_000, tuning };
        atlas.call(Call::ApplyAudio(codec.clone())).await.unwrap();
        let info = atlas.call(Call::Info).await.unwrap();
        assert_eq!((info["audio"].as_bool(), info["audio_rate"].as_u64()), (Some(true), Some(8_000)));
        assert_eq!((info["audio_cushion_ms"].as_u64(), info["audio_max_ahead_ms"].as_u64()), (Some(250), Some(500)));
        let settings = atlas.call(Call::AudioSettings).await.unwrap();
        assert_eq!(settings["choice"]["rate"], 8_000);
        let saved: AppConfig = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved.audio.choice(), codec);
        let diag = atlas.call(Call::AudioDiagnostics).await.unwrap();
        assert_eq!(diag["status"]["listeners"], 0);
        assert!(atlas.call(Call::SoundCards).await.unwrap().is_array());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn language_is_saved_unless_locked() {
        let dir = std::env::temp_dir().join(format!("swatlas-lang-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("swatlas.toml");
        let atlas = Atlas::start(AppConfig::default(), Some(path.clone()), None, no_updates()).unwrap();
        assert!(atlas.call(Call::SetLang { lang: Some("fr".into()) }).await.is_err());
        atlas.call(Call::SetLang { lang: Some("es".into()) }).await.unwrap();
        assert_eq!(atlas.call(Call::Info).await.unwrap()["lang"], "es");
        let saved: AppConfig = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved.lang.as_deref(), Some("es"));
        atlas.call(Call::SetLang { lang: None }).await.unwrap();
        assert_eq!(atlas.call(Call::Info).await.unwrap()["lang"], Value::Null);
        drop(atlas);

        let mut config = AppConfig::default();
        config.apply_env(|k| (k == "SWATLAS_LANG").then(|| "en".to_string())).unwrap();
        let locked = Atlas::start(config, Some(path), None, no_updates()).unwrap();
        assert_eq!(locked.call(Call::Info).await.unwrap()["lang_locked"], true);
        assert!(locked.call(Call::SetLang { lang: Some("es".into()) }).await.is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn apply_rig_validates_switches_and_saves() {
        use atlas_core::rig::Link;
        use atlas_core::setup::BackendKind;

        let dir = std::env::temp_dir().join(format!("swatlas-apply-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("swatlas.toml");
        let atlas = Atlas::start(AppConfig::default(), Some(path.clone()), None, no_updates()).unwrap();
        assert_eq!(atlas.call(Call::Info).await.unwrap()["configured"], false);

        let bad = RigChoice {
            backend: BackendKind::Spawn,
            host: "127.0.0.1".into(),
            port: 4532,
            model: 1042,
            device: "/dev/nonexistent-swatlas".into(),
            baud: 9600,
        };
        let e = atlas.call(Call::ApplyRig(bad)).await.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Invalid);
        assert!(!path.exists(), "a refused choice must not be saved");

        // nothing listens on port 1: the external backend comes up down, and it is saved
        let ext = RigChoice {
            backend: BackendKind::External,
            host: "127.0.0.1".into(),
            port: 1024,
            model: 1,
            device: String::new(),
            baud: 0,
        };
        atlas.call(Call::ApplyRig(ext.clone())).await.unwrap();
        let mut rx = atlas.rig.subscribe();
        while atlas.rig.state().link != Link::Down {
            rx.changed().await.unwrap();
        }
        let settings = atlas.call(Call::RigSettings).await.unwrap();
        assert_eq!(settings["choice"]["backend"], "external");
        let saved: AppConfig = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved.rig.choice(), ext);
        let info = atlas.call(Call::Info).await.unwrap();
        assert_eq!((info["configured"].as_bool(), info["backend"].as_str()), (Some(true), Some("external")));

        atlas.call(Call::DisconnectRig).await.unwrap();
        while atlas.rig.state().link != Link::Off {
            rx.changed().await.unwrap();
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn update_calls() {
        let dir = std::env::temp_dir().join(format!("swatlas-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("swatlas.toml");
        let fake = FakeUpdater::new(Packaging::Desktop { appimage: true }, Some("9.0.0"));
        let atlas = Atlas::start(AppConfig::default(), Some(path.clone()), None, fake.clone()).unwrap();

        let s = atlas.call(Call::UpdateStatus).await.unwrap();
        assert_eq!((s["state"]["state"].as_str(), s["install"]["kind"].as_str()), (Some("idle"), Some("auto")));
        let notes = atlas.call(Call::ReleaseNotes).await.unwrap();
        assert_eq!(notes[0]["kind"], "heading");
        let e = atlas.call(Call::InstallUpdate).await.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Conflict, "nothing offered yet");
        let s = atlas.call(Call::CheckUpdate).await.unwrap();
        assert_eq!(s["state"]["release"]["version"], "9.0.0");

        atlas.call(Call::InstallUpdate).await.unwrap();
        // the fake installs but can't restart the app: the failure says so
        while !matches!(atlas.update.status().state, UpdateState::Failed { .. }) {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(fake.installed());

        atlas.call(Call::SetUpdatePrefs(UpdatePrefs { check: false, channel: Channel::Beta })).await.unwrap();
        let saved: AppConfig = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!((saved.update.check, saved.update.channel), (false, Channel::Beta));
        let s = atlas.call(Call::UpdateStatus).await.unwrap();
        assert_eq!((s["check"].as_bool(), s["channel"].as_str()), (Some(false), Some("beta")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn net_playback_pauses_the_rig_history_until_the_rig_is_tuned() {
        use std::sync::Mutex;

        let atlas = Atlas::start(AppConfig::default(), None, None, no_updates()).unwrap();
        atlas.listening.set_dwell(0);
        atlas.net.replace_fetch(crate::net::tests::fake(Arc::new(Mutex::new(vec![]))));
        let mut rx = atlas.rig.subscribe();
        while atlas.rig.state().power != Power::On {
            rx.changed().await.unwrap();
        }
        let page = atlas.call(Call::Search(StationQuery { limit: 200, ..Default::default() })).await.unwrap();
        let st = page["items"].as_array().unwrap().iter().find(|r| r["on"] == true).unwrap().clone();
        let hz = st["freq_hz"].as_u64().unwrap() as u32;
        atlas.call(Call::Rig(RigCommand::SetFreq { hz })).await.unwrap();
        tuned(&atlas, hz).await;

        // refused while internet radio is off
        let e = atlas.call(Call::NetTune { uuid: "0a1b2c3d".into() }).await.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Conflict);
        atlas.call(Call::SetNet { enabled: true }).await.unwrap();
        let now = atlas.call(Call::NetTune { uuid: "0a1b2c3d".into() }).await.unwrap();
        assert_eq!(
            (now["station"]["name"].as_str(), now["state"]["state"].as_str()),
            (Some("La 100 - 99.9 FM"), Some("tuned"))
        );
        assert_eq!(atlas.call(Call::NetNow).await.unwrap()["station"]["uuid"], "u1");

        // the rig stays tuned but is not being listened to: no session opens
        for _ in 0..12 {
            atlas.track(now_secs());
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        assert!(atlas.call(Call::Listening).await.unwrap()["now"].is_null());

        // tuning the rig brings it back, and its history with it
        atlas.call(Call::Rig(RigCommand::SetFreq { hz })).await.unwrap();
        assert!(atlas.call(Call::NetNow).await.unwrap().is_null());
        for _ in 0..50 {
            if !atlas.call(Call::Listening).await.unwrap()["now"].is_null() {
                break;
            }
            atlas.track(now_secs());
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        assert!(!atlas.call(Call::Listening).await.unwrap()["now"].is_null());

        // turning internet radio off stops a station playing
        atlas.call(Call::NetTune { uuid: "0a1b2c3d".into() }).await.unwrap();
        atlas.call(Call::SetNet { enabled: false }).await.unwrap();
        assert!(atlas.call(Call::NetNow).await.unwrap().is_null());
    }

    #[tokio::test]
    async fn net_favorites_and_the_map() {
        use std::sync::Mutex;

        let atlas = Atlas::start(AppConfig::default(), None, None, no_updates()).unwrap();
        let asked = Arc::new(Mutex::new(vec![]));
        atlas.net.replace_fetch(crate::net::tests::fake(asked.clone()));
        assert_eq!(atlas.call(Call::NetOverview).await.unwrap_err().kind, ErrorKind::Conflict);
        atlas.call(Call::SetNet { enabled: true }).await.unwrap();

        // the tuned station is kept without asking the directory again, and placed on the map
        let now = atlas.call(Call::NetTune { uuid: "0a1b2c3d".into() }).await.unwrap();
        assert_eq!(now["place"]["precise"], false, "Argentina's known site: {now}");
        let n = asked.lock().unwrap().len();
        let fav = atlas.call(Call::AddNetFavorite { uuid: "u1".into(), label: None }).await.unwrap();
        assert_eq!((fav["name"].as_str(), asked.lock().unwrap().len()), (Some("La 100 - 99.9 FM"), n));
        // another station is asked of the directory, without counting a click
        atlas.call(Call::AddNetFavorite { uuid: "0a1b2c3d".into(), label: Some("Other".into()) }).await.unwrap();
        assert!(asked.lock().unwrap().iter().any(|u| u.ends_with("/json/stations/byuuid/0a1b2c3d")));
        assert_eq!(
            atlas.call(Call::NetFavorites).await.unwrap().as_array().map(Vec::len),
            Some(1),
            "same uuid u1: updated"
        );
        let id = fav["id"].as_str().unwrap().to_string();
        atlas.call(Call::RenameNetFavorite { id: id.clone(), label: "Mitre".into() }).await.unwrap();
        atlas.call(Call::DeleteNetFavorite { id }).await.unwrap();
        assert_eq!(atlas.call(Call::NetFavorites).await.unwrap().as_array().map(Vec::len), Some(0));

        let dots = atlas.call(Call::NetOverview).await.unwrap();
        assert_eq!(
            (dots[0]["itu"].as_str(), dots[0]["stations"].as_u64(), dots.as_array().map(Vec::len)),
            (Some("ARG"), Some(1240), Some(1))
        );
    }

    #[tokio::test]
    async fn net_history_is_apart_from_the_rigs() {
        use atlas_core::net::NetPlaying;
        use atlas_core::stats::{Period, StatsQuery};

        let atlas = Atlas::start(AppConfig::default(), None, None, no_updates()).unwrap();
        let q = StatsQuery { period: Period::All, tz_offset_min: 0 };
        let rig_stats = || async {
            let s = atlas.call(Call::Stats(q.clone())).await.unwrap();
            (s["totals"].clone(), s["recent"].clone(), atlas.call(Call::ListenedFreqs).await.unwrap())
        };
        let before = rig_stats().await;
        let st = NetPlaying {
            uuid: "u1".into(),
            name: "La 100".into(),
            itu: Some("ARG".into()),
            flag: Some("ar".into()),
            codec: Some("MP3".into()),
            bitrate: Some(128),
        };
        let t = now_secs() - 600;
        atlas.net_listening.observe(Some(&st), t);
        atlas.net_listening.observe(Some(&st), t + 300);
        atlas.net_listening.close();
        let net = atlas.call(Call::NetStats(q.clone())).await.unwrap();
        assert_eq!((net["seconds"].as_u64(), net["sessions"].as_u64()), (Some(300), Some(1)));
        assert_eq!(net["top"][0]["name"], "La 100");
        assert_eq!(rig_stats().await, before, "the rig's Stats don't see internet listening");
        assert_eq!(atlas.call(Call::ClearListening { before: None }).await.unwrap(), 1);
        assert_eq!(atlas.call(Call::NetStats(q)).await.unwrap()["sessions"], 0);
    }

    #[tokio::test]
    async fn net_band_is_opt_in_and_leaves_rig_and_history_alone() {
        use atlas_core::net::NetQuery;
        use atlas_core::stats::{Period, StatsQuery};
        use std::sync::Mutex;

        let dir = std::env::temp_dir().join(format!("swatlas-net-app-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("swatlas.toml");
        let atlas = Atlas::start(AppConfig::default(), Some(path.clone()), Some(dir.clone()), no_updates()).unwrap();
        let asked = Arc::new(Mutex::new(vec![]));
        atlas.net.replace_fetch(crate::net::tests::fake(asked.clone()));

        // off by default: no NET band, and nothing is sent
        assert_eq!(atlas.call(Call::Info).await.unwrap()["net"], false);
        let q = NetQuery { country: Some("ARG".into()), ..Default::default() };
        let e = atlas.call(Call::NetSearch(q.clone())).await.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Conflict);
        assert!(asked.lock().unwrap().is_empty());

        let snapshot = || async {
            let stats = atlas.call(Call::Stats(StatsQuery { period: Period::All, tz_offset_min: 0 })).await.unwrap();
            (
                atlas.call(Call::State).await.unwrap()["freq_hz"].clone(),
                atlas.call(Call::Listening).await.unwrap(),
                atlas.call(Call::ListenedFreqs).await.unwrap(),
                stats["totals"].clone(),
                stats["recent"].clone(),
            )
        };
        let before = snapshot().await;

        // on, and saved
        atlas.call(Call::SetNet { enabled: true }).await.unwrap();
        assert_eq!(atlas.call(Call::Info).await.unwrap()["net"], true);
        let saved: AppConfig = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(saved.net.enabled);
        let page = atlas.call(Call::NetSearch(q)).await.unwrap();
        assert_eq!(
            (page["items"][0]["name"].as_str(), page["items"][0]["itu"].as_str()),
            (Some("La 100 - 99.9 FM"), Some("ARG"))
        );
        atlas.track(now_secs());
        assert_eq!(snapshot().await, before, "a NET search tunes nothing and records nothing");

        // off again: refused, and saved
        atlas.call(Call::SetNet { enabled: false }).await.unwrap();
        assert_eq!(atlas.call(Call::NetSearch(NetQuery::default())).await.unwrap_err().kind, ErrorKind::Conflict);
        let saved: AppConfig = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(!saved.net.enabled);
        let _ = std::fs::remove_dir_all(dir);
    }
    #[tokio::test]
    async fn the_stream_buffer_is_picked_and_saved() {
        let dir = std::env::temp_dir().join(format!("swatlas-net-buffer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("swatlas.toml");
        std::fs::create_dir_all(&dir).unwrap();
        let atlas = Atlas::start(AppConfig::default(), Some(path.clone()), None, no_updates()).unwrap();
        atlas.net.replace_fetch(crate::net::tests::fake(Default::default()));
        atlas.call(Call::SetNet { enabled: true }).await.unwrap();
        let now = atlas.call(Call::NetTune { uuid: "0a1b2c3d".into() }).await.unwrap();
        assert_eq!((now["buffer_setting_ms"].clone(), now["buffer_target_ms"].as_u64()), (Value::Null, Some(2_000)));

        atlas.call(Call::SetNetBuffer { ms: Some(8_000) }).await.unwrap();
        let now = atlas.call(Call::NetNow).await.unwrap();
        assert_eq!((now["buffer_setting_ms"].as_u64(), now["buffer_target_ms"].as_u64()), (Some(8_000), Some(8_000)));
        let saved: AppConfig = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved.net.buffer_ms, Some(8_000));
        let e = atlas.call(Call::SetNetBuffer { ms: Some(1_500) }).await.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Invalid);
        assert_eq!(atlas.call(Call::NetNow).await.unwrap()["buffer_setting_ms"], 8_000, "unchanged");

        // the saved size is the one a new start uses; one that is not offered is automatic
        let started = |ms| {
            Atlas::start(
                AppConfig { net: crate::config::NetConfig { enabled: true, buffer_ms: ms }, ..Default::default() },
                None,
                None,
                no_updates(),
            )
            .unwrap()
        };
        for (ms, setting) in [(Some(16_000), Value::from(16_000)), (Some(3), Value::Null)] {
            let a = started(ms);
            a.net.replace_fetch(crate::net::tests::fake(Default::default()));
            let now = a.call(Call::NetTune { uuid: "0a1b2c3d".into() }).await.unwrap();
            assert_eq!(now["buffer_setting_ms"], setting);
        }

        atlas.call(Call::SetNetBuffer { ms: None }).await.unwrap();
        let saved: AppConfig = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved.net.buffer_ms, None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
