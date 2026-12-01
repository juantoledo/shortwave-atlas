//! Rig access for Shortwave Atlas: backends (Hamlib `rigctld`, simulator), the poller that
//! publishes `RigState` changes, and the `rigctld` supervisor.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use atlas_core::api::{Qth, RigDiagnostics};
use atlas_core::rig::{default_coverage, CommandError, Link, Mode, Power, RigCommand, RigState, RxRange};
use atlas_core::setup::diagnose;
pub use atlas_core::setup::{BackendKind, RigConfig};
use atlas_core::stations::CatalogCell;
use tokio::sync::{watch, Notify};
use tokio::task::JoinHandle;

pub mod discover;
pub mod hamlib;
pub mod process;
pub mod rigctld;
pub mod sim;

#[cfg(test)]
mod fake;

/// Poll interval while the rig is on.
const POLL_ON: Duration = Duration::from_millis(200);
/// Poll interval while it is off or unreachable (each poll can take seconds then).
const POLL_OFF: Duration = Duration::from_secs(2);
/// How long a command waits for a scan it stopped to let go of the rig (one step at most).
const SCAN_RELEASE: Duration = Duration::from_secs(5);
/// Some rigs move the frequency when the mode changes (the FTDX-10 can show CW with its pitch
/// offset): after setting a station's mode, read the frequency this often until it holds, for
/// this long at most, then put it back on the station.
const SETTLE_POLL: Duration = Duration::from_millis(50);
const SETTLE_MAX: Duration = Duration::from_millis(500);

#[async_trait]
pub trait RigBackend: Send + Sync {
    /// Current state; `last` lets a backend skip queries (e.g. powerstat while on).
    async fn get_state(&self, last: &RigState) -> RigState;
    async fn set_freq(&self, hz: u32) -> Result<(), CommandError>;
    async fn set_mode(&self, mode: Mode) -> Result<(), CommandError>;
    async fn set_power(&self, on: bool) -> Result<(), CommandError>;
    /// The S-meter alone, in dB relative to S9 (a scan reads it at every step).
    async fn strength(&self) -> Option<i32> {
        self.get_state(&RigState::without_rig(Link::Ok, Power::On)).await.strength_db
    }
    /// The frequency alone (read while a tune settles).
    async fn freq(&self) -> Option<u32> {
        self.get_state(&RigState::without_rig(Link::Ok, Power::On)).await.freq_hz
    }
    /// The mode alone, as the rig reports it (a scan checks it at every step).
    async fn mode(&self) -> Option<String> {
        self.get_state(&RigState::without_rig(Link::Ok, Power::On)).await.mode
    }
    /// What the rig receives, if it can say.
    async fn coverage(&self) -> Option<Vec<RxRange>> {
        None
    }
    /// Last error talking to the rig, for diagnostics.
    fn last_error(&self) -> Option<String> {
        None
    }
}

/// Where the tuning task should take the rig: a frequency, and for a station its mode, set
/// once the rig is there.
#[derive(Clone, Copy, Debug)]
struct Tuning {
    hz: u32,
    mode: Option<Mode>,
}

/// One connected backend with its tasks.
struct Running {
    kind: BackendKind,
    backend: Arc<dyn RigBackend>,
    freq: watch::Sender<Option<Tuning>>,
    wake: Arc<Notify>,
    /// A scan holds the rig: the poller sleeps.
    paused: Arc<AtomicBool>,
    tasks: Vec<JoinHandle<()>>,
    supervisor: Option<rigctld::Supervisor>,
    /// The backend's coverage, once it has answered.
    coverage: Arc<Mutex<Option<Vec<RxRange>>>>,
}

impl Running {
    /// Stop the tasks and any rigctld, waiting until they are gone.
    async fn stop(self) {
        for t in self.tasks {
            t.abort();
            let _ = t.await;
        }
        if let Some(s) = self.supervisor {
            s.stop().await;
        }
    }
}

/// Why a scan stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanStop {
    /// Asked to (`Rig::stop_scan`): the rig goes back where it was.
    User,
    /// Another command took the rig over: it stays where that put it.
    Takeover,
    /// The backend is switching or going away.
    Lost,
}

/// A running scan's controls, shared by the `Rig` and the `ScanLink`.
struct ScanCtl {
    stop: Mutex<Option<ScanStop>>,
    /// Becomes `true` when the `ScanLink` is gone.
    released: watch::Sender<bool>,
}

type ScanSlot = Arc<Mutex<Option<Arc<ScanCtl>>>>;

/// The rig, lent to a scan (`Rig::begin_scan`): the poller sleeps and only the scan talks to
/// the rig, publishing each frequency and reading as the state. Dropping it hands the rig back.
pub struct ScanLink {
    backend: Arc<dyn RigBackend>,
    /// The mode the scan began in, kept at every step: a step into another band can make the rig
    /// recall that band's mode (Hamlib changes band first on the FTDX-10 and other Yaesus), and
    /// the readings would mix AM with SSB. `None` if the rig was in a mode the UI cannot set.
    hold: Option<Mode>,
    state: Arc<watch::Sender<RigState>>,
    paused: Arc<AtomicBool>,
    wake: Arc<Notify>,
    ctl: Arc<ScanCtl>,
    slot: ScanSlot,
}

impl ScanLink {
    /// Set once something stops the scan; check it before each step.
    pub fn stopped(&self) -> Option<ScanStop> {
        *self.ctl.stop.lock().expect("scan lock")
    }

    /// Tune to `hz`, wait `dwell` for the AGC, then read the meter `reads` times `gap` apart:
    /// the strongest reading (`None` if the rig gave none).
    pub async fn measure(
        &self,
        hz: u32,
        dwell: Duration,
        reads: u32,
        gap: Duration,
    ) -> Result<Option<i32>, CommandError> {
        self.backend.set_freq(hz).await?;
        self.keep_mode(hz).await;
        tokio::time::sleep(dwell).await;
        let mut best: Option<i32> = None;
        for k in 0..reads {
            if k > 0 {
                tokio::time::sleep(gap).await;
            }
            if let Some(db) = self.backend.strength().await {
                best = Some(best.map_or(db, |b| b.max(db)));
            }
        }
        self.state.send_if_modified(|s| {
            let changed = (s.freq_hz, s.strength_db) != (Some(hz), best);
            (s.freq_hz, s.strength_db) = (Some(hz), best);
            changed
        });
        Ok(best)
    }

    /// Tune without reading (back where the scan started, in the mode it started in).
    pub async fn tune(&self, hz: u32) -> Result<(), CommandError> {
        self.backend.set_freq(hz).await?;
        self.keep_mode(hz).await;
        Ok(())
    }

    /// Put the rig back in `hold` if tuning to `hz` changed its mode, then back on `hz` (some
    /// rigs move the frequency with the mode). A rig that will not is left as it is.
    async fn keep_mode(&self, hz: u32) {
        let Some(hold) = self.hold else { return };
        let now = self.backend.mode().await;
        if now.is_none() || hold.satisfied_by(now.as_deref()) {
            return;
        }
        if let Err(e) = self.backend.set_mode(hold).await {
            tracing::warn!("scan: set_mode {}: {e}", hold.as_str());
            return;
        }
        if let Err(e) = self.backend.set_freq(hz).await {
            tracing::warn!("scan: set_freq {hz} after the mode: {e}");
        }
    }
}

impl Drop for ScanLink {
    fn drop(&mut self) {
        {
            let mut slot = self.slot.lock().expect("scan lock");
            if slot.as_ref().is_some_and(|c| Arc::ptr_eq(c, &self.ctl)) {
                *slot = None;
            }
        }
        self.paused.store(false, Ordering::SeqCst);
        self.wake.notify_one();
        self.ctl.released.send_replace(true);
    }
}

/// Handle to the rig: latest state, change notifications and commands.
///
/// The state channel lives as long as the `Rig`, so subscribers keep working when the
/// settings page switches backends. Dropping it stops everything, rigctld included.
pub struct Rig {
    state: Arc<watch::Sender<RigState>>,
    running: Mutex<Option<Running>>,
    /// Serialises reconfigure/disconnect.
    switching: tokio::sync::Mutex<()>,
    stations: Option<Arc<CatalogCell>>,
    qth: Option<Arc<RwLock<Qth>>>,
    /// The running scan, if any.
    scan: ScanSlot,
}

impl Rig {
    /// Build the backend from config and start it. Needs a tokio runtime.
    pub fn from_config(cfg: &RigConfig, stations: Arc<CatalogCell>, qth: Arc<RwLock<Qth>>) -> Self {
        let rig = Self::empty(Some(stations), Some(qth));
        let r = rig.launch(cfg);
        *rig.running.lock().expect("rig lock") = Some(r);
        rig
    }

    /// Start with a ready-made backend (tests).
    pub fn start(backend: Arc<dyn RigBackend>) -> Self {
        let rig = Self::empty(None, None);
        let r = rig.run(BackendKind::External, backend, None);
        *rig.running.lock().expect("rig lock") = Some(r);
        rig
    }

    fn empty(stations: Option<Arc<CatalogCell>>, qth: Option<Arc<RwLock<Qth>>>) -> Self {
        Self {
            state: Arc::new(watch::channel(RigState::down()).0),
            running: Mutex::new(None),
            switching: tokio::sync::Mutex::new(()),
            stations,
            qth,
            scan: Default::default(),
        }
    }

    fn launch(&self, cfg: &RigConfig) -> Running {
        match cfg.backend {
            BackendKind::Sim => {
                let stations = self.stations.clone().expect("sim needs stations");
                let qth = self.qth.clone().expect("sim needs a QTH");
                self.run(BackendKind::Sim, Arc::new(sim::Sim::new(stations, qth)), None)
            }
            BackendKind::External => {
                self.run(BackendKind::External, Arc::new(hamlib::Hamlib::new(&cfg.host, cfg.port)), None)
            }
            BackendKind::Spawn => {
                let sup = rigctld::supervise(rigctld::Spec::from(cfg));
                self.run(BackendKind::Spawn, Arc::new(hamlib::Hamlib::new("127.0.0.1", cfg.port)), Some(sup))
            }
        }
    }

    fn run(&self, kind: BackendKind, backend: Arc<dyn RigBackend>, supervisor: Option<rigctld::Supervisor>) -> Running {
        let (freq, freq_rx) = watch::channel(None);
        let wake = Arc::new(Notify::new());
        let paused = Arc::new(AtomicBool::new(false));
        let tasks = vec![
            tokio::spawn(poll(backend.clone(), self.state.clone(), wake.clone(), paused.clone())),
            tokio::spawn(tune(backend.clone(), freq_rx, wake.clone())),
        ];
        Running { kind, backend, freq, wake, paused, tasks, supervisor, coverage: Default::default() }
    }

    /// Stop the current backend (waiting for it), then start the one in `cfg`.
    pub async fn reconfigure(&self, cfg: &RigConfig) {
        self.stop_scan(ScanStop::Lost).await;
        let _g = self.switching.lock().await;
        let old = self.running.lock().expect("rig lock").take();
        if let Some(r) = old {
            r.stop().await;
        }
        self.state.send_replace(RigState::down());
        let r = self.launch(cfg);
        *self.running.lock().expect("rig lock") = Some(r);
    }

    /// Stop talking to the rig (and stop our rigctld) until the next `reconfigure`.
    pub async fn disconnect(&self) {
        self.stop_scan(ScanStop::Lost).await;
        let _g = self.switching.lock().await;
        let old = self.running.lock().expect("rig lock").take();
        if let Some(r) = old {
            r.stop().await;
        }
        self.state.send_replace(RigState::without_rig(Link::Off, Power::Unknown));
    }

    pub fn state(&self) -> RigState {
        self.state.borrow().clone()
    }

    /// Receiver that sees every state change, across backend switches.
    pub fn subscribe(&self) -> watch::Receiver<RigState> {
        self.state.subscribe()
    }

    /// What the settings page shows while connecting.
    pub fn diagnostics(&self) -> RigDiagnostics {
        let state = self.state();
        let guard = self.running.lock().expect("rig lock");
        let Some(r) = guard.as_ref() else {
            return RigDiagnostics { backend: BackendKind::Sim, rigctld: None, last_error: None, hints: vec![] };
        };
        let rigctld = r.supervisor.as_ref().map(rigctld::Supervisor::status);
        RigDiagnostics {
            backend: r.kind,
            hints: diagnose(atlas_core::platform::Os::CURRENT, r.kind, rigctld.as_ref(), &state),
            rigctld,
            last_error: r.backend.last_error(),
        }
    }

    /// What the rig receives: asked once per backend (until it answers), else the default.
    /// Not asked while the link is down: nothing would answer, and each try (a refused connect
    /// takes seconds on Windows) would hold up the tune, Hunt or dial that wanted it.
    pub async fn coverage(&self) -> Vec<RxRange> {
        let (backend, cache) = {
            let guard = self.running.lock().expect("rig lock");
            let Some(r) = guard.as_ref() else { return default_coverage() };
            (r.backend.clone(), r.coverage.clone())
        };
        if let Some(c) = cache.lock().expect("coverage lock").clone() {
            return c;
        }
        if self.state.borrow().link == Link::Down {
            return default_coverage();
        }
        let answer = backend.coverage().await;
        // a reachable rigctld that cannot say keeps the fallback, rather than being asked on every tune
        if answer.is_some() || self.state.borrow().link != Link::Down {
            *cache.lock().expect("coverage lock") = Some(answer.clone().unwrap_or_else(default_coverage));
        }
        answer.unwrap_or_else(default_coverage)
    }

    /// Lend the rig to a scan until the link is dropped (refused while it is off, or while
    /// another scan has it).
    pub fn begin_scan(&self) -> Result<ScanLink, CommandError> {
        let guard = self.running.lock().expect("rig lock");
        let Some(r) = guard.as_ref() else {
            return Err(CommandError::Conflict("Not connected".into()));
        };
        if self.state.borrow().power != Power::On {
            return Err(CommandError::Conflict("The radio is off".into()));
        }
        let mut slot = self.scan.lock().expect("scan lock");
        if slot.is_some() {
            return Err(CommandError::Conflict("A scan is already running".into()));
        }
        let ctl = Arc::new(ScanCtl { stop: Mutex::new(None), released: watch::channel(false).0 });
        *slot = Some(ctl.clone());
        r.paused.store(true, Ordering::SeqCst);
        Ok(ScanLink {
            backend: r.backend.clone(),
            hold: self.state.borrow().mode.as_deref().and_then(Mode::from_rig),
            state: self.state.clone(),
            paused: r.paused.clone(),
            wake: r.wake.clone(),
            ctl,
            slot: self.scan.clone(),
        })
    }

    pub fn scanning(&self) -> bool {
        self.scan.lock().expect("scan lock").is_some()
    }

    /// Stop the running scan, if any, and wait (a few seconds at most) until it lets go of the
    /// rig. The first reason given is the one that counts.
    pub async fn stop_scan(&self, why: ScanStop) {
        let Some(ctl) = self.scan.lock().expect("scan lock").clone() else { return };
        ctl.stop.lock().expect("scan lock").get_or_insert(why);
        let mut released = ctl.released.subscribe();
        let _ = tokio::time::timeout(SCAN_RELEASE, released.wait_for(|r| *r)).await;
    }

    /// Run a command. Any command takes the rig over from a running scan.
    pub async fn execute(&self, cmd: RigCommand) -> Result<(), CommandError> {
        self.stop_scan(ScanStop::Takeover).await;
        if let RigCommand::SetFreq { .. } | RigCommand::Tune { .. } = cmd {
            cmd.validate(&self.coverage().await)?;
        }
        let (backend, wake, power) = {
            let guard = self.running.lock().expect("rig lock");
            let Some(r) = guard.as_ref() else {
                return Err(CommandError::Conflict("Not connected".into()));
            };
            let tuning = match cmd {
                RigCommand::SetFreq { hz } => Some(Tuning { hz, mode: None }),
                RigCommand::Tune { hz, mode } => Some(Tuning { hz, mode: Some(mode) }),
                _ => None,
            };
            if let Some(t) = tuning {
                if self.state.borrow().power != Power::On {
                    return Err(CommandError::Conflict("The radio is off".into()));
                }
                // Coalesced: the tuning task sends only the latest value, so a fast
                // dial drag cannot queue up hundreds of CAT writes.
                r.freq.send_replace(Some(t));
                return Ok(());
            }
            (r.backend.clone(), r.wake.clone(), r.supervisor.as_ref().map(rigctld::Supervisor::power))
        };
        let res = match cmd {
            RigCommand::SetPower { on } => set_power(&*backend, power, on).await,
            _ if self.state.borrow().power != Power::On => Err(CommandError::Conflict("The radio is off".into())),
            RigCommand::SetMode { mode } => backend.set_mode(mode).await,
            RigCommand::SetFreq { .. } | RigCommand::Tune { .. } => unreachable!("handled above"),
        };
        // the rig took it: show it now, as the next power poll of an off rig can take seconds
        if res.is_ok() && cmd == (RigCommand::SetPower { on: false }) {
            self.state.send_if_modified(|s| {
                let off = RigState::without_rig(s.link, Power::Off);
                let changed = *s != off;
                *s = off;
                changed
            });
        }
        wake.notify_one();
        res
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(r) = self.running.get_mut().ok().and_then(Option::take) {
            r.tasks.iter().for_each(JoinHandle::abort);
            // dropping the supervisor kills rigctld
        }
    }
}

/// Switch the radio. With our own rigctld, `auto_power_on` follows (see `rigctld`): set before
/// turning on, since Hamlib 4.5 cannot reach a radio that is off without it; dropped after
/// turning off, so rigctld never wakes the radio on its own.
async fn set_power(
    backend: &dyn RigBackend,
    power: Option<rigctld::PowerControl>,
    on: bool,
) -> Result<(), CommandError> {
    let Some(power) = power else { return backend.set_power(on).await };
    if on {
        power.set_auto_power_on(true).await.map_err(CommandError::Rig)?;
        backend.set_power(true).await
    } else {
        backend.set_power(false).await?;
        // in order, so an "on" right after can't be undone by it (dropping it does not wait)
        power.set_auto_power_on(false).await.map_err(CommandError::Rig)
    }
}

async fn poll(
    backend: Arc<dyn RigBackend>,
    tx: Arc<watch::Sender<RigState>>,
    wake: Arc<Notify>,
    paused: Arc<AtomicBool>,
) {
    let mut last = RigState::down();
    loop {
        // while a scan has the rig, it publishes the state itself
        if !paused.load(Ordering::SeqCst) {
            let s = backend.get_state(&last).await;
            tx.send_if_modified(|cur| {
                let changed = *cur != s;
                if changed {
                    *cur = s.clone();
                }
                changed
            });
            last = s;
        }
        let delay = if last.power == Power::On { POLL_ON } else { POLL_OFF };
        tokio::select! {
            _ = tokio::time::sleep(delay) => {}
            _ = wake.notified() => {}
        }
    }
}

async fn tune(backend: Arc<dyn RigBackend>, mut rx: watch::Receiver<Option<Tuning>>, wake: Arc<Notify>) {
    while rx.changed().await.is_ok() {
        let Some(t) = *rx.borrow_and_update() else { continue };
        tune_to(&*backend, t, || rx.has_changed().unwrap_or(true)).await;
        wake.notify_one();
    }
}

/// Take the rig to `hz`, then for a station to its `mode`: after the frequency, since changing
/// band may recall another mode; and if setting the mode moved the frequency, back to `hz` once.
/// Leaves the rest as soon as a newer tuning waits (`newer`).
async fn tune_to(backend: &dyn RigBackend, Tuning { hz, mode }: Tuning, newer: impl Fn() -> bool) {
    if let Err(e) = backend.set_freq(hz).await {
        tracing::warn!("set_freq {hz}: {e}");
        return;
    }
    let Some(mode) = mode else { return };
    if newer() {
        return;
    }
    let now = backend.get_state(&RigState::without_rig(Link::Ok, Power::On)).await;
    if mode.satisfied_by(now.mode.as_deref()) {
        return;
    }
    if let Err(e) = backend.set_mode(mode).await {
        tracing::warn!("set_mode {}: {e}", mode.as_str());
        return;
    }
    let settled = settle(backend, &newer).await;
    if settled.is_some_and(|f| f != hz) && !newer() {
        if let Err(e) = backend.set_freq(hz).await {
            tracing::warn!("set_freq {hz} after the mode: {e}");
        }
    }
}

/// The frequency once two reads `SETTLE_POLL` apart agree (or the last read after `SETTLE_MAX`);
/// `None` if the rig does not say or a newer tuning waits.
async fn settle(backend: &dyn RigBackend, newer: &impl Fn() -> bool) -> Option<u32> {
    let deadline = tokio::time::Instant::now() + SETTLE_MAX;
    let mut last = backend.freq().await;
    loop {
        if newer() {
            return None;
        }
        if tokio::time::Instant::now() >= deadline {
            return last;
        }
        tokio::time::sleep(SETTLE_POLL).await;
        let f = backend.freq().await;
        if f.is_some() && f == last {
            return f;
        }
        last = f;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeRigctld;

    async fn changed(rx: &mut watch::Receiver<RigState>) -> RigState {
        tokio::time::timeout(Duration::from_secs(5), rx.changed()).await.unwrap().unwrap();
        rx.borrow_and_update().clone()
    }

    async fn until(rx: &mut watch::Receiver<RigState>, f: impl Fn(&RigState) -> bool) -> RigState {
        loop {
            let s = rx.borrow_and_update().clone();
            if f(&s) {
                return s;
            }
            changed(rx).await;
        }
    }

    #[tokio::test]
    async fn poller_publishes_and_commands_apply() {
        let fake = FakeRigctld::start().await;
        let rig = Rig::start(Arc::new(hamlib::Hamlib::new("127.0.0.1", fake.port)));
        let mut rx = rig.subscribe();
        let s = changed(&mut rx).await;
        assert_eq!((s.link, s.freq_hz), (Link::Ok, Some(14_074_000)));

        rig.execute(RigCommand::SetFreq { hz: 5_025_000 }).await.unwrap();
        let s = until(&mut rx, |s| s.freq_hz == Some(5_025_000)).await;
        assert_eq!(s.power, Power::On);
    }

    #[tokio::test]
    async fn fast_tuning_is_coalesced() {
        let fake = FakeRigctld::start().await;
        let rig = Rig::start(Arc::new(hamlib::Hamlib::new("127.0.0.1", fake.port)));
        let mut rx = rig.subscribe();
        changed(&mut rx).await;
        for k in 0..200 {
            rig.execute(RigCommand::SetFreq { hz: 7_000_000 + k * 100 }).await.unwrap();
        }
        until(&mut rx, |s| s.freq_hz == Some(7_019_900)).await;
        let writes = fake.log().await.len();
        assert!(writes < 20, "{writes} writes for 200 dial steps");
    }

    #[tokio::test]
    async fn a_station_keeps_its_mode_across_a_band_change() {
        let fake = FakeRigctld::start().await;
        // the 9 MHz band was last used in USB: the rig recalls it on the way in
        fake.band_mode(9, "USB").await;
        let rig = Rig::start(Arc::new(hamlib::Hamlib::new("127.0.0.1", fake.port)));
        let mut rx = rig.subscribe();
        changed(&mut rx).await;

        // the mode first, then the frequency: the band change undoes it
        rig.execute(RigCommand::SetMode { mode: Mode::AM }).await.unwrap();
        rig.execute(RigCommand::SetFreq { hz: 9_500_000 }).await.unwrap();
        let s = until(&mut rx, |s| s.freq_hz == Some(9_500_000)).await;
        assert_eq!(s.mode.as_deref(), Some("USB"));

        // a station's tune sets its mode once the rig is there
        fake.band_mode(5, "LSB").await;
        rig.execute(RigCommand::Tune { hz: 5_025_000, mode: Mode::AM }).await.unwrap();
        let s = until(&mut rx, |s| s.freq_hz == Some(5_025_000) && s.mode.as_deref() == Some("AM")).await;
        assert_eq!(s.power, Power::On);
        let log = fake.log().await;
        assert_eq!(log[log.len() - 2..], ["F 5025000", "M AM 0"]);

        // already in a mode that serves (narrow AM for AM): nothing more is sent
        rig.execute(RigCommand::SetMode { mode: Mode::AMN }).await.unwrap();
        rig.execute(RigCommand::Tune { hz: 5_030_000, mode: Mode::AM }).await.unwrap();
        let s = until(&mut rx, |s| s.freq_hz == Some(5_030_000)).await;
        assert_eq!(s.mode.as_deref(), Some("AMN"));
        assert_eq!(fake.log().await.last().map(String::as_str), Some("F 5030000"));
    }

    #[tokio::test]
    async fn a_station_stays_on_its_frequency_when_its_mode_moves_it() {
        let fake = FakeRigctld::start().await;
        // entering CW moves this rig 600 Hz (its pitch offset)
        fake.cw_shift(600).await;
        let rig = Rig::start(Arc::new(hamlib::Hamlib::new("127.0.0.1", fake.port)));
        let mut rx = rig.subscribe();
        changed(&mut rx).await;

        // a CW station from USB: the mode moves the rig, the tune puts it back
        rig.execute(RigCommand::Tune { hz: 14_070_000, mode: Mode::CW }).await.unwrap();
        until(&mut rx, |s| s.freq_hz == Some(14_070_000) && s.mode.as_deref() == Some("CW")).await;
        let log = fake.log().await;
        assert_eq!(log[log.len() - 3..], ["F 14070000", "M CW 0", "F 14070000"]);

        // already in CW: the frequency alone
        rig.execute(RigCommand::Tune { hz: 14_060_000, mode: Mode::CW }).await.unwrap();
        until(&mut rx, |s| s.freq_hz == Some(14_060_000)).await;
        tokio::time::sleep(SETTLE_MAX).await;
        assert_eq!(fake.log().await.last().map(String::as_str), Some("F 14060000"));

        // a mode chosen by hand keeps whatever the rig does with it
        rig.execute(RigCommand::SetMode { mode: Mode::USB }).await.unwrap();
        let s = until(&mut rx, |s| s.mode.as_deref() == Some("USB")).await;
        assert_eq!(s.freq_hz, Some(14_059_400));
        tokio::time::sleep(SETTLE_MAX).await;
        assert_eq!(fake.log().await.last().map(String::as_str), Some("M USB 0"));
    }

    #[tokio::test]
    async fn commands_are_refused_while_off() {
        let fake = FakeRigctld::start().await;
        let rig = Rig::start(Arc::new(hamlib::Hamlib::new("127.0.0.1", fake.port)));
        let mut rx = rig.subscribe();
        changed(&mut rx).await;
        rig.execute(RigCommand::SetPower { on: false }).await.unwrap();
        until(&mut rx, |s| s.power == Power::Off).await;
        let e = rig.execute(RigCommand::SetMode { mode: Mode::AM }).await.unwrap_err();
        assert!(matches!(e, CommandError::Conflict(_)));
        let e = rig.execute(RigCommand::SetFreq { hz: 1 }).await.unwrap_err();
        assert!(matches!(e, CommandError::Invalid(_)));
    }

    #[tokio::test]
    async fn tuning_follows_the_rig_coverage() {
        let fake = FakeRigctld::start().await;
        let rig = Rig::start(Arc::new(hamlib::Hamlib::new("127.0.0.1", fake.port)));
        let mut rx = rig.subscribe();
        changed(&mut rx).await;
        // the fake receives up to 470 MHz, past the 56 MHz fallback
        rig.execute(RigCommand::SetFreq { hz: 145_500_000 }).await.unwrap();
        until(&mut rx, |s| s.freq_hz == Some(145_500_000)).await;
        let e = rig.execute(RigCommand::SetFreq { hz: 500_000_000 }).await.unwrap_err();
        assert!(matches!(e, CommandError::Invalid(_)));
    }

    #[tokio::test]
    async fn coverage_is_not_asked_of_a_rig_that_is_down() {
        // a port nothing listens on
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let rig = Rig::start(Arc::new(hamlib::Hamlib::new("127.0.0.1", port)));
        let mut rx = rig.subscribe();
        until(&mut rx, |s| s.link == Link::Down).await;
        let c = tokio::time::timeout(Duration::from_millis(100), rig.coverage()).await;
        assert_eq!(c.ok(), Some(default_coverage()));
    }

    #[tokio::test]
    async fn switching_backends_keeps_subscribers() {
        let rig = Rig::from_config(&RigConfig::default(), sim::tests::catalog(), Arc::new(RwLock::new(Qth::default())));
        let mut rx = rig.subscribe();
        until(&mut rx, |s| s.link == Link::Sim).await;

        let fake = FakeRigctld::start().await;
        let ext = RigConfig { backend: BackendKind::External, port: fake.port, ..RigConfig::default() };
        rig.reconfigure(&ext).await;
        let s = until(&mut rx, |s| s.link == Link::Ok).await;
        assert_eq!(s.freq_hz, Some(14_074_000));
        assert_eq!(rig.diagnostics().backend, BackendKind::External);

        rig.disconnect().await;
        until(&mut rx, |s| s.link == Link::Off).await;
        let e = rig.execute(RigCommand::SetMode { mode: Mode::AM }).await.unwrap_err();
        assert_eq!(e, CommandError::Conflict("Not connected".into()));

        rig.reconfigure(&RigConfig::default()).await;
        until(&mut rx, |s| s.link == Link::Sim).await;
    }

    const MS: Duration = Duration::from_millis(1);

    #[tokio::test]
    async fn a_scan_has_the_rig_to_itself() {
        let fake = FakeRigctld::start().await;
        fake.signal(5_905_000, -12).await;
        let rig = Rig::start(Arc::new(hamlib::Hamlib::new("127.0.0.1", fake.port)));
        let mut rx = rig.subscribe();
        until(&mut rx, |s| s.power == Power::On).await;

        let link = rig.begin_scan().unwrap();
        assert!(rig.scanning());
        assert_eq!(rig.begin_scan().err(), Some(CommandError::Conflict("A scan is already running".into())));
        // a poll already under way finishes; no other starts
        tokio::time::sleep(300 * MS).await;
        let from = fake.all().await.len();
        let mut got = vec![];
        for hz in [5_900_000, 5_905_000, 5_910_000] {
            got.push(link.measure(hz, 30 * MS, 3, MS).await.unwrap());
            // each reading is published as the state
            assert_eq!((rig.state().freq_hz, rig.state().strength_db), (Some(hz), *got.last().unwrap()));
        }
        assert_eq!(got, [Some(-54), Some(-12), Some(-54)]);
        // the poller slept: only tuning, the mode check and meter reads reached the rig
        let during = fake.all().await[from..].to_vec();
        assert_eq!(during.len(), 15, "{during:?}");
        assert!(during.iter().all(|c| c.starts_with("F ") || c == "m" || c == "l STRENGTH"), "{during:?}");

        drop(link);
        assert!(!rig.scanning());
        rig.begin_scan().unwrap();
    }

    #[tokio::test]
    async fn a_scan_keeps_its_mode_across_a_band_change() {
        let fake = FakeRigctld::start().await;
        // the 7 MHz band was last used in LSB: the rig recalls it on the way in
        fake.band_mode(7, "LSB").await;
        let rig = Rig::start(Arc::new(hamlib::Hamlib::new("127.0.0.1", fake.port)));
        let mut rx = rig.subscribe();
        until(&mut rx, |s| s.power == Power::On).await;
        rig.execute(RigCommand::Tune { hz: 9_500_000, mode: Mode::AM }).await.unwrap();
        until(&mut rx, |s| s.freq_hz == Some(9_500_000) && s.mode.as_deref() == Some("AM")).await;

        let link = rig.begin_scan().unwrap();
        let from = fake.log().await.len();
        for hz in [6_995_000, 7_000_000, 7_005_000] {
            link.measure(hz, MS, 1, MS).await.unwrap();
        }
        // and back, to a band last left in USB
        fake.band_mode(9, "USB").await;
        link.tune(9_500_000).await.unwrap();
        let log = fake.log().await[from..].to_vec();
        assert_eq!(
            log,
            ["F 6995000", "F 7000000", "M AM 0", "F 7000000", "F 7005000", "F 9500000", "M AM 0", "F 9500000"]
        );
        drop(link);
        let s = until(&mut rx, |s| s.freq_hz == Some(9_500_000)).await;
        assert_eq!(s.mode.as_deref(), Some("AM"));
    }

    #[tokio::test]
    async fn commands_take_the_rig_from_a_scan() {
        let fake = FakeRigctld::start().await;
        let rig = Arc::new(Rig::start(Arc::new(hamlib::Hamlib::new("127.0.0.1", fake.port))));
        let mut rx = rig.subscribe();
        until(&mut rx, |s| s.power == Power::On).await;

        let link = rig.begin_scan().unwrap();
        // a scan step: stop it when told, then let go of the rig
        let job = tokio::spawn(async move {
            while link.stopped().is_none() {
                link.measure(7_100_000, 5 * MS, 1, MS).await.unwrap();
            }
            link.stopped()
        });
        rig.execute(RigCommand::SetFreq { hz: 9_500_000 }).await.unwrap();
        assert_eq!(job.await.unwrap(), Some(ScanStop::Takeover));
        assert!(!rig.scanning());
        // the command came after the scan's last step
        let s = until(&mut rx, |s| s.freq_hz == Some(9_500_000)).await;
        assert_eq!(s.power, Power::On);
        assert_eq!(fake.log().await.last().map(String::as_str), Some("F 9500000"));

        // stopping by hand says so; a switch says the rig was lost
        let link = rig.begin_scan().unwrap();
        let r = rig.clone();
        let stop = tokio::spawn(async move { r.stop_scan(ScanStop::User).await });
        while link.stopped().is_none() {
            tokio::time::sleep(MS).await;
        }
        assert_eq!(link.stopped(), Some(ScanStop::User));
        drop(link);
        stop.await.unwrap();
        let _link = rig.begin_scan().unwrap();
        rig.disconnect().await;
        assert_eq!(_link.stopped(), Some(ScanStop::Lost));
    }

    #[tokio::test]
    async fn no_scan_while_off() {
        let fake = FakeRigctld::start().await;
        let rig = Rig::start(Arc::new(hamlib::Hamlib::new("127.0.0.1", fake.port)));
        let mut rx = rig.subscribe();
        until(&mut rx, |s| s.power == Power::On).await;
        rig.execute(RigCommand::SetPower { on: false }).await.unwrap();
        until(&mut rx, |s| s.power == Power::Off).await;
        assert!(matches!(rig.begin_scan(), Err(CommandError::Conflict(_))));
    }

    #[tokio::test]
    async fn off_shows_at_once() {
        let fake = FakeRigctld::start().await;
        fake.off_fails().await;
        let rig = Rig::start(Arc::new(hamlib::Hamlib::new("127.0.0.1", fake.port)));
        let mut rx = rig.subscribe();
        until(&mut rx, |s| s.power == Power::On).await;
        rig.execute(RigCommand::SetPower { on: false }).await.unwrap();
        assert_eq!(rig.state(), RigState::without_rig(Link::Ok, Power::Off));
    }

    /// Needs Hamlib: our own rigctld (the dummy rig) is switched off and on, gaining
    /// `auto_power_on` to turn on and losing it again after turning off.
    #[tokio::test]
    async fn spawned_rigctld_powers_off_and_on() {
        if std::process::Command::new("rigctld").arg("--version").output().is_err() {
            eprintln!("rigctld not installed: skipping");
            return;
        }
        let cfg = RigConfig { backend: BackendKind::Spawn, port: 45_406, ..RigConfig::default() };
        let rig = Rig::from_config(&cfg, sim::tests::catalog(), Arc::new(RwLock::new(Qth::default())));
        let mut rx = rig.subscribe();
        let wait = |rx: &mut watch::Receiver<RigState>, p: Power| {
            let mut rx = rx.clone();
            async move { tokio::time::timeout(Duration::from_secs(20), until(&mut rx, |s| s.power == p)).await.unwrap() }
        };
        let starts = |rig: &Rig| -> Vec<String> {
            let log = rig.diagnostics().rigctld.map(|r| r.log).unwrap_or_default();
            log.into_iter().filter(|l| l.starts_with("---")).collect()
        };
        wait(&mut rx, Power::On).await;
        assert!(!starts(&rig)[0].contains("auto_power_on"), "never at start");

        rig.execute(RigCommand::SetPower { on: false }).await.unwrap();
        wait(&mut rx, Power::Off).await;
        rig.execute(RigCommand::SetPower { on: true }).await.unwrap();
        let s = wait(&mut rx, Power::On).await;
        assert!(s.freq_hz.is_some());
        assert!(starts(&rig).last().unwrap().ends_with("--set-conf=auto_power_on=1"), "{:?}", starts(&rig));

        rig.execute(RigCommand::SetPower { on: false }).await.unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while starts(&rig).len() < 3 && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(!starts(&rig).last().unwrap().contains("auto_power_on"), "{:?}", starts(&rig));
    }

    #[tokio::test]
    async fn unreachable_external_rigctld_is_diagnosed() {
        let rig = Rig::start(Arc::new(hamlib::Hamlib::new("127.0.0.1", 1)));
        let mut rx = rig.subscribe();
        // first poll fails to connect: at once on Linux and macOS, but Windows retries a
        // refused connection for ~2 s before reporting it
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while rig.diagnostics().last_error.is_none() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(rx.borrow_and_update().link, Link::Down);
        let d = rig.diagnostics();
        assert!(d.last_error.is_some());
        assert_eq!(d.hints, [atlas_core::setup::Hint::RigctldUnreachable]);
    }
}
