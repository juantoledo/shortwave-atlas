//! `swatlas.toml` plus environment overrides (the prototype's variable names still work).

use std::path::{Path, PathBuf};

use atlas_core::api::Qth;
use atlas_core::audio::{default_device, default_tuning, validate_audio, AudioChoice, AudioTuning};
use atlas_core::platform::Os;
use atlas_core::remote::{validate_remote, RemoteChoice};
use atlas_core::setup::RigChoice;
use atlas_core::update::Channel;
use atlas_rig::{BackendKind, RigConfig};
use serde::{Deserialize, Serialize};
use toml_edit::{DocumentMut, Item, Table, Value};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub rig: RigConfig,
    pub server: ServerConfig,
    pub audio: AudioConfig,
    pub update: UpdateConfig,
    pub net: NetConfig,
    /// Starting QTH (`None`: no `[qth]` table, the UI asks for one); a QTH chosen in the UI is
    /// saved separately (see `Atlas`) and wins.
    pub qth: Option<Qth>,
    /// UI language (`en`, `es`); unset = follow the browser/OS.
    pub lang: Option<String>,
    /// `SWATLAS_LANG` forces `lang` (not part of the file).
    #[serde(skip)]
    pub lang_locked: bool,
    /// EiBi files laid out like `data/eibi` (`source/sked-*.csv`, `source/README.TXT`);
    /// unset = the schedule bundled with this build.
    pub eibi_dir: Option<PathBuf>,
    /// No longer used (the old station JSON); a value only logs a warning.
    #[serde(skip_serializing)]
    pub stations: Option<PathBuf>,
    /// `RigChoice` fields forced by environment variables (not part of the file).
    #[serde(skip)]
    pub locked: Vec<String>,
    /// `AudioChoice` fields forced by environment variables.
    #[serde(skip)]
    pub audio_locked: Vec<String>,
    /// `RemoteChoice` fields forced by environment variables.
    #[serde(skip)]
    pub server_locked: Vec<String>,
    /// `UpdateConfig` fields forced by environment variables.
    #[serde(skip)]
    pub update_locked: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    /// Desktop app only: also serve the remote browser UI. The headless server always does.
    pub enabled: bool,
    pub bind: String,
    pub port: u16,
    /// No longer used (the HTTP basic auth is gone); a value, or `WEB_AUTH`, only logs a warning.
    #[serde(skip_serializing)]
    pub auth: Option<String>,
    /// Built UI (`ui/dist`); unset = look next to the working directory and the binary.
    pub ui_dir: Option<PathBuf>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self { enabled: false, bind: "127.0.0.1".into(), port: 8080, auth: None, ui_dir: None }
    }
}

impl ServerConfig {
    pub fn choice(&self) -> RemoteChoice {
        RemoteChoice { enabled: self.enabled, bind: self.bind.clone(), port: self.port }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioConfig {
    /// Capture the rig's audio and offer Listen to every client.
    pub enabled: bool,
    /// Capture device of the rig's USB codec (an ALSA name on Linux, the device name elsewhere).
    pub device: String,
    /// Sample rate sent to listeners (16-bit mono PCM).
    pub rate: u32,
    /// Buffer sizes and timing (see `AudioTuning`), flat in `[audio]`.
    pub block_ms: u32,
    pub queue_ms: u32,
    pub capture_rate: u32,
    pub cushion_ms: u32,
    pub max_ahead_ms: u32,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self::from_choice(&AudioChoice {
            enabled: false,
            device: default_device(Os::CURRENT).into(),
            rate: 16_000,
            tuning: default_tuning(Os::CURRENT),
        })
    }
}

impl AudioConfig {
    pub fn choice(&self) -> AudioChoice {
        AudioChoice {
            enabled: self.enabled,
            device: self.device.clone(),
            rate: self.rate,
            tuning: AudioTuning {
                block_ms: self.block_ms,
                queue_ms: self.queue_ms,
                capture_rate: self.capture_rate,
                cushion_ms: self.cushion_ms,
                max_ahead_ms: self.max_ahead_ms,
            },
        }
    }

    fn from_choice(c: &AudioChoice) -> Self {
        let t = &c.tuning;
        Self {
            enabled: c.enabled,
            device: c.device.clone(),
            rate: c.rate,
            block_ms: t.block_ms,
            queue_ms: t.queue_ms,
            capture_rate: t.capture_rate,
            cushion_ms: t.cushion_ms,
            max_ahead_ms: t.max_ahead_ms,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateConfig {
    /// Check for a new release at start and every few hours (one small file from GitHub
    /// Pages; nothing about you or your rig is sent).
    pub check: bool,
    pub channel: Channel,
    /// Read this manifest instead of the channel's (to test a release candidate).
    pub url: Option<String>,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self { check: true, channel: Channel::Stable, url: None }
    }
}

/// The NET band: internet radio from the radio-browser.info directory.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NetConfig {
    /// Offer the NET band in the station list; its searches go to radio-browser.info. Off until
    /// the listener turns it on (Settings → Sources).
    pub enabled: bool,
    /// Stream audio held ahead, in milliseconds: one of `NET_BUFFER_STEPS_MS`; unset = sized
    /// automatically (it grows each time a stream runs dry). Or the NET faceplate's buffer pick.
    pub buffer_ms: Option<u32>,
}

/// Default config directory: `~/.config/swatlas` on Linux.
pub fn config_dir() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("swatlas")
}

impl AppConfig {
    /// Load `path` (missing file = defaults), then apply environment overrides.
    pub fn load(path: &Path) -> Result<Self, String> {
        let mut cfg = match std::fs::read_to_string(path) {
            Ok(s) => toml::from_str(&s).map_err(|e| format!("{}: {e}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        cfg.apply_env(|k| std::env::var(k).ok())?;
        Ok(cfg)
    }

    /// Environment overrides; `get` is `std::env::var` outside tests.
    pub fn apply_env(&mut self, get: impl Fn(&str) -> Option<String>) -> Result<(), String> {
        fn num<T: std::str::FromStr>(k: &str, v: String) -> Result<T, String> {
            v.parse().map_err(|_| format!("{k}: not a number: {v:?}"))
        }
        // which rig fields the environment forces (the settings page warns about them)
        for (var, field) in [
            ("SWATLAS_RIG", "backend"),
            ("RIGCTLD_HOST", "host"),
            ("RIGCTLD_PORT", "port"),
            ("SWATLAS_RIG_MODEL", "model"),
            ("SWATLAS_RIG_DEVICE", "device"),
            ("SWATLAS_RIG_BAUD", "baud"),
        ] {
            if get(var).is_some() && !self.locked.iter().any(|f| f == field) {
                self.locked.push(field.into());
            }
        }
        for (var, field) in [("WEB_BIND", "bind"), ("WEB_PORT", "port")] {
            if get(var).is_some() && !self.server_locked.iter().any(|f| f == field) {
                self.server_locked.push(field.into());
            }
        }
        for (var, fields) in [("AUDIO_DEVICE", &["enabled", "device"][..]), ("AUDIO_RATE", &["rate"][..])] {
            if get(var).is_some() {
                for f in fields {
                    if !self.audio_locked.iter().any(|x| x == f) {
                        self.audio_locked.push(f.to_string());
                    }
                }
            }
        }
        if let Some(v) = get("SWATLAS_RIG") {
            self.rig.backend = match v.as_str() {
                "sim" => BackendKind::Sim,
                "external" => BackendKind::External,
                "spawn" => BackendKind::Spawn,
                _ => return Err(format!("SWATLAS_RIG must be sim, external or spawn, not {v:?}")),
            };
        }
        if let Some(v) = get("RIGCTLD_HOST") {
            self.rig.host = v;
        }
        if let Some(v) = get("RIGCTLD_PORT") {
            self.rig.port = num("RIGCTLD_PORT", v)?;
        }
        if let Some(v) = get("SWATLAS_RIG_MODEL") {
            self.rig.model = num("SWATLAS_RIG_MODEL", v)?;
        }
        if let Some(v) = get("SWATLAS_RIG_DEVICE") {
            self.rig.device = v;
        }
        if let Some(v) = get("SWATLAS_RIG_BAUD") {
            self.rig.baud = num("SWATLAS_RIG_BAUD", v)?;
        }
        if let Some(v) = get("WEB_BIND") {
            self.server.bind = v;
        }
        if let Some(v) = get("WEB_PORT") {
            self.server.port = num("WEB_PORT", v)?;
        }
        if let Some(v) = get("WEB_AUTH") {
            self.server.auth = Some(v).filter(|s| !s.is_empty());
        }
        if let Some(v) = get("AUDIO_DEVICE") {
            self.audio.device = v;
            self.audio.enabled = true;
        }
        if let Some(v) = get("AUDIO_RATE") {
            self.audio.rate = num("AUDIO_RATE", v)?;
        }
        if let Some(v) = get("SWATLAS_LANG") {
            self.lang = Some(v);
            self.lang_locked = true;
        }
        if let Some(v) = get("SWATLAS_EIBI_DIR") {
            self.eibi_dir = Some(v.into()).filter(|p: &PathBuf| !p.as_os_str().is_empty());
        }
        if let Some(v) = get("SWATLAS_UI_DIR") {
            self.server.ui_dir = Some(v.into());
        }
        if let Some(v) = get("SWATLAS_UPDATE_CHECK") {
            self.update.check = match v.to_ascii_lowercase().as_str() {
                "1" | "true" | "yes" | "on" => true,
                "0" | "false" | "no" | "off" => false,
                _ => return Err(format!("SWATLAS_UPDATE_CHECK must be 1 or 0, not {v:?}")),
            };
            if !self.update_locked.iter().any(|f| f == "check") {
                self.update_locked.push("check".into());
            }
        }
        if let Some(v) = get("SWATLAS_UPDATE_URL") {
            self.update.url = Some(v).filter(|s| !s.is_empty());
        }
        Ok(())
    }

    /// Development builds (`npm run dev`, `npm run server`) don't look for updates unless
    /// `SWATLAS_UPDATE_CHECK` says so.
    pub fn quiet_dev_updates(&mut self, debug_build: bool) {
        if debug_build && !self.update_locked.iter().any(|f| f == "check") {
            self.update.check = false;
        }
    }

    /// Refuse server settings nothing could listen on, before anything listens.
    pub fn validate_server(&self) -> Result<(), String> {
        validate_remote(&self.server.choice())?;
        if self.audio.enabled {
            validate_audio(Os::CURRENT, &self.audio.choice()).map_err(|e| format!("[audio]: {e}"))?;
        }
        Ok(())
    }
}

/// Write `choice` into the `[rig]` table of the TOML at `path`, in place: comments,
/// formatting, other sections and keys like `rigctld` are kept. Creates the file if needed.
pub fn save_rig(path: &Path, choice: &RigChoice) -> Result<(), String> {
    save_table(
        path,
        "rig",
        [
            ("backend", choice.backend.as_str().into()),
            ("host", choice.host.as_str().into()),
            ("port", i64::from(choice.port).into()),
            ("model", i64::from(choice.model).into()),
            ("device", choice.device.as_str().into()),
            ("baud", i64::from(choice.baud).into()),
        ],
        &[],
    )
}

/// Write `choice` into the `[audio]` table, the same way as `save_rig`, dropping the keys of
/// the ffmpeg capture it replaced.
pub fn save_audio(path: &Path, choice: &AudioChoice) -> Result<(), String> {
    let t = &choice.tuning;
    let n = |v: u32| i64::from(v).into();
    save_table(
        path,
        "audio",
        [
            ("enabled", choice.enabled.into()),
            ("device", choice.device.as_str().into()),
            ("rate", n(choice.rate)),
            ("block_ms", n(t.block_ms)),
            ("queue_ms", n(t.queue_ms)),
            ("capture_rate", n(t.capture_rate)),
            ("cushion_ms", n(t.cushion_ms)),
            ("max_ahead_ms", n(t.max_ahead_ms)),
        ],
        &["ffmpeg", "input_queue", "drift_correction", "capture_buffer_ms"],
    )
}

/// Write the update preferences into the `[update]` table, the same way as `save_rig`
/// (`url` is kept).
pub fn save_update(path: &Path, check: bool, channel: Channel) -> Result<(), String> {
    save_table(path, "update", [("check", check.into()), ("channel", channel.as_str().into())], &[])
}

/// Write remote access into the `[server]` table, the same way as `save_rig` (`ui_dir` is kept,
/// the unused `auth` dropped).
pub fn save_server(path: &Path, c: &RemoteChoice) -> Result<(), String> {
    save_table(
        path,
        "server",
        [("enabled", c.enabled.into()), ("bind", c.bind.as_str().into()), ("port", i64::from(c.port).into())],
        &["auth"],
    )
}

/// Write the NET band's switch into the `[net]` table, the same way as `save_rig`.
pub fn save_net(path: &Path, enabled: bool) -> Result<(), String> {
    save_table(path, "net", [("enabled", enabled.into())], &[])
}

/// Write the internet stream's buffer into the `[net]` table, the same way as `save_rig`
/// (automatic: no `buffer_ms`).
pub fn save_net_buffer(path: &Path, ms: Option<u32>) -> Result<(), String> {
    match ms {
        Some(ms) => save_table(path, "net", [("buffer_ms", i64::from(ms).into())], &[]),
        None => save_table(path, "net", [], &["buffer_ms"]),
    }
}

/// Set `keys` in table `name` of the TOML at `path` and remove `obsolete`, keeping everything else.
fn save_table<const N: usize>(
    path: &Path,
    name: &str,
    keys: [(&str, Value); N],
    obsolete: &[&str],
) -> Result<(), String> {
    let mut doc = read_doc(path)?;
    let table = doc.entry(name).or_insert(Item::Table(Table::new()));
    let Some(table) = table.as_table_mut() else {
        return Err(format!("{}: `{name}` is not a table", path.display()));
    };
    for (key, v) in keys {
        match table.get_mut(key).and_then(Item::as_value_mut) {
            // keep the key's decoration, e.g. a trailing `# comment`
            Some(old) => {
                let decor = old.decor().clone();
                *old = v;
                *old.decor_mut() = decor;
            }
            None => {
                table.insert(key, Item::Value(v));
            }
        }
    }
    for key in obsolete {
        table.remove(key);
    }
    write_doc(path, &doc)
}

/// Write the UI language as the top-level `lang` key, the same way as `save_rig` (`None`
/// removes it: follow the browser/OS).
pub fn save_lang(path: &Path, lang: Option<&str>) -> Result<(), String> {
    let mut doc = read_doc(path)?;
    match lang {
        Some(l) => match doc.get_mut("lang").and_then(Item::as_value_mut) {
            Some(old) => {
                let decor = old.decor().clone();
                *old = l.into();
                *old.decor_mut() = decor;
            }
            None => {
                doc.insert("lang", Item::Value(l.into()));
            }
        },
        None => {
            doc.remove("lang");
        }
    }
    write_doc(path, &doc)
}

/// The TOML at `path`, or an empty one if there is no file yet.
fn read_doc(path: &Path) -> Result<DocumentMut, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    text.parse().map_err(|e| format!("{}: {e}", path.display()))
}

fn write_doc(path: &Path, doc: &DocumentMut) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    // write next to the target and rename, so a crash never leaves half a config
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, doc.to_string()).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let m: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        move |k| m.get(k).cloned()
    }

    #[test]
    fn defaults_are_safe() {
        let c = AppConfig::default();
        assert_eq!(c.rig.backend, BackendKind::Sim);
        assert_eq!(c.server.bind, "127.0.0.1");
        assert!(!c.server.enabled && !c.audio.enabled);
        c.validate_server().unwrap();
    }

    #[test]
    fn ftdx10_toml() {
        let c: AppConfig = toml::from_str(
            r#"
            [rig]
            backend = "spawn"
            model = 1042
            device = "/dev/serial/by-id/usb-Silicon_Labs_CP2105-if00-port0"
            baud = 9600
            [audio]
            enabled = true
            "#,
        )
        .unwrap();
        assert_eq!((c.rig.backend, c.rig.model, c.rig.baud, c.rig.port), (BackendKind::Spawn, 1042, 9600, 4532));
        assert_eq!(c.audio.rate, 16_000);
        assert_eq!(c.audio.choice().tuning, default_tuning(Os::CURRENT), "an older [audio] gets the defaults");
    }

    #[test]
    fn prototype_env_names_still_work() {
        let mut c = AppConfig::default();
        c.apply_env(env(&[
            ("SWATLAS_RIG", "external"),
            ("RIGCTLD_PORT", "4533"),
            ("WEB_BIND", "0.0.0.0"),
            ("WEB_AUTH", "me:secret"),
            ("AUDIO_DEVICE", default_device(Os::CURRENT)),
        ]))
        .unwrap();
        assert_eq!((c.rig.backend, c.rig.port), (BackendKind::External, 4533));
        // read only to warn that it no longer protects anything
        assert_eq!(c.server.auth.as_deref(), Some("me:secret"));
        assert_eq!(c.server_locked, ["bind"]);
        assert!(c.audio.enabled);
        c.validate_server().unwrap();
    }

    #[test]
    fn bad_env_is_an_error() {
        let mut c = AppConfig::default();
        assert!(c.apply_env(env(&[("WEB_PORT", "eighty")])).is_err());
        assert!(c.apply_env(env(&[("SWATLAS_RIG", "ftdx10")])).is_err());
    }

    #[test]
    fn env_forced_rig_fields_are_locked() {
        let mut c = AppConfig::default();
        c.apply_env(env(&[("SWATLAS_RIG", "spawn"), ("SWATLAS_RIG_BAUD", "9600"), ("WEB_PORT", "8081")])).unwrap();
        assert_eq!(c.locked, ["backend", "baud"]);
        assert!(c.audio_locked.is_empty());
    }

    #[test]
    fn env_forced_audio_fields_are_locked() {
        let mut c = AppConfig::default();
        c.apply_env(env(&[("AUDIO_RATE", "8000")])).unwrap();
        assert_eq!(c.audio_locked, ["rate"]);
        let mut c = AppConfig::default();
        c.apply_env(env(&[("AUDIO_DEVICE", "hw:1"), ("AUDIO_RATE", "8000")])).unwrap();
        assert_eq!(c.audio_locked, ["enabled", "device", "rate"]);
    }

    #[test]
    fn save_audio_keeps_comments_and_the_rig() {
        let path = tmp("audio");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, include_str!("../../../docs/swatlas.example.toml")).unwrap();
        let tuning = AudioTuning { cushion_ms: 300, capture_rate: 44_100, ..default_tuning(Os::Macos) };
        let choice = AudioChoice { enabled: true, device: "plughw:CARD=CODEC,DEV=0".into(), rate: 8_000, tuning };
        save_audio(&path, &choice).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let rate = text.lines().find(|l| l.starts_with("rate =")).unwrap();
        assert!(
            rate.starts_with("rate = 8000 ") && rate.ends_with("# 16-bit mono PCM: 16 kHz = 256 kbit/s per listener"),
            "{rate}"
        );
        assert!(text.contains("model = 1042                  # FTDX10 (`rigctl -l`)"));
        assert!(text.contains("cushion_ms = 300"), "{text}");
        let c: AppConfig = toml::from_str(&text).unwrap();
        assert_eq!(c.audio.choice(), choice);
        assert_eq!(c.rig.model, 1042);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn ffmpeg_era_audio_keys_are_ignored_then_dropped() {
        let path = tmp("ffmpeg-keys");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let old = "[audio]\nenabled = true\ndevice = \"USB AUDIO  CODEC\"\nrate = 16000\ninput_queue = 512\n\
                   drift_correction = 5000\ncapture_buffer_ms = 50\nffmpeg = \"/opt/homebrew/bin/ffmpeg\"\ncushion_ms = 200\n";
        std::fs::write(&path, old).unwrap();
        let c: AppConfig = toml::from_str(old).unwrap();
        assert_eq!(c.audio.cushion_ms, 200);
        save_audio(&path, &c.audio.choice()).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        for gone in ["ffmpeg", "input_queue", "drift_correction", "capture_buffer_ms"] {
            assert!(!text.contains(gone), "{gone} in {text}");
        }
        assert!(text.contains("cushion_ms = 200") && text.contains("device = \"USB AUDIO  CODEC\""), "{text}");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn bad_audio_is_refused_at_start() {
        let mut c = AppConfig::default();
        c.audio.rate = 4_000;
        c.validate_server().unwrap(); // disabled: not checked
        c.audio.enabled = true;
        assert!(c.validate_server().is_err());
        c.audio.rate = 16_000;
        c.audio.cushion_ms = 5;
        assert!(c.validate_server().is_err());
        c.audio.cushion_ms = 120;
        c.validate_server().unwrap();
        c.audio.device = "-f lavfi".into();
        assert!(c.validate_server().is_err());
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("swatlas-cfg-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d.join("swatlas.toml")
    }

    fn ftdx10() -> RigChoice {
        RigChoice {
            backend: BackendKind::Spawn,
            host: "127.0.0.1".into(),
            port: 4532,
            model: 1042,
            device: "/dev/ttyUSB0".into(),
            baud: 9600,
        }
    }

    #[test]
    fn save_rig_keeps_comments_and_other_sections() {
        let path = tmp("keep");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, include_str!("../../../docs/swatlas.example.toml")).unwrap();
        let mut choice = ftdx10();
        choice.model = 1040;
        choice.baud = 38400;
        save_rig(&path, &choice).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("model = 1040                  # FTDX10 (`rigctl -l`)"), "{text}");
        assert!(text.contains("baud = 38400"));
        assert!(text.contains("# Shortwave Atlas config:"));
        assert!(text.contains("# rigctld = \"rigctld\""));
        let c: AppConfig = toml::from_str(&text).unwrap();
        assert_eq!(c.rig.choice(), choice);
        assert_eq!(c.qth.unwrap().name, "Santiago, Chile");
        assert_eq!(c.audio.rate, 16_000);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn save_rig_creates_the_file() {
        let path = tmp("new");
        save_rig(&path, &ftdx10()).unwrap();
        let c: AppConfig = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(c.rig.choice(), ftdx10());
        assert_eq!(c.rig.rigctld, "rigctld");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn lang_and_qth() {
        let c: AppConfig = toml::from_str("[net]\nenabled = true").unwrap();
        assert_eq!((c.qth, c.lang, c.lang_locked), (None, None, false), "no [qth]: the UI asks");
        let mut c = AppConfig::default();
        c.apply_env(env(&[("SWATLAS_LANG", "es")])).unwrap();
        assert_eq!((c.lang.as_deref(), c.lang_locked), (Some("es"), true));

        let path = tmp("lang");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, include_str!("../../../docs/swatlas.example.toml")).unwrap();
        save_lang(&path, Some("es")).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# Shortwave Atlas config:") && text.contains("# rigctld = \"rigctld\""), "{text}");
        let c: AppConfig = toml::from_str(&text).unwrap();
        assert_eq!((c.lang.as_deref(), c.rig.model), (Some("es"), 1042));
        save_lang(&path, Some("en")).unwrap();
        let c: AppConfig = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(c.lang.as_deref(), Some("en"));
        save_lang(&path, None).unwrap();
        let c: AppConfig = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!((c.lang, c.qth.map(|q| q.name)), (None, Some("Santiago, Chile".into())));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn update_settings() {
        let c: AppConfig = toml::from_str(
            "[update]
channel = \"beta\"",
        )
        .unwrap();
        assert_eq!((c.update.check, c.update.channel), (true, Channel::Beta));

        let mut c = AppConfig::default();
        c.quiet_dev_updates(true);
        assert!(!c.update.check, "dev builds stay quiet");
        let mut c = AppConfig::default();
        c.apply_env(env(&[("SWATLAS_UPDATE_CHECK", "1"), ("SWATLAS_UPDATE_URL", "https://x/beta.json")])).unwrap();
        c.quiet_dev_updates(true);
        assert!(c.update.check, "unless asked to check");
        assert_eq!(
            (c.update_locked.as_slice(), c.update.url.as_deref()),
            (&["check".to_string()][..], Some("https://x/beta.json"))
        );
        assert!(AppConfig::default().apply_env(env(&[("SWATLAS_UPDATE_CHECK", "maybe")])).is_err());

        let path = tmp("update");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, include_str!("../../../docs/swatlas.example.toml")).unwrap();
        save_update(&path, false, Channel::Beta).unwrap();
        let c: AppConfig = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!((c.update.check, c.update.channel, c.rig.model), (false, Channel::Beta, 1042));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn net_buffer_is_saved_and_cleared() {
        let path = tmp("net-buffer");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, include_str!("../../../docs/swatlas.example.toml")).unwrap();
        let c: AppConfig = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(c.net, NetConfig { enabled: false, buffer_ms: None }, "automatic unless set");
        save_net_buffer(&path, Some(8_000)).unwrap();
        save_net(&path, true).unwrap();
        let c: AppConfig = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(c.net, NetConfig { enabled: true, buffer_ms: Some(8_000) });
        save_net_buffer(&path, None).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# buffer_ms = 4000"), "the comment stays: {text}");
        let c: AppConfig = toml::from_str(&text).unwrap();
        assert_eq!(c.net, NetConfig { enabled: true, buffer_ms: None });
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn save_server_keeps_comments_and_drops_the_old_password() {
        let path = tmp("server").join("swatlas.toml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let old = r#"[rig]
model = 1042

[server]
port = 9000   # my port
auth = "me:secret"
ui_dir = "/opt/ui"
"#;
        std::fs::write(&path, old).unwrap();
        let c = RemoteChoice { enabled: true, bind: "0.0.0.0".into(), port: 8081 };
        save_server(&path, &c).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("port = 8081   # my port") && text.contains("model = 1042"), "{text}");
        assert!(!text.contains("auth"), "{text}");
        let cfg: AppConfig = toml::from_str(&text).unwrap();
        assert_eq!(cfg.server.choice(), c);
        assert_eq!(cfg.server.ui_dir, Some("/opt/ui".into()));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn any_bind_is_served_without_a_password() {
        let mut c = AppConfig::default();
        c.server.bind = "0.0.0.0".into();
        c.validate_server().unwrap();
        c.server.port = 0;
        assert!(c.validate_server().is_err());
    }
}
