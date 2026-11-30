//! `rigctld` client over TCP (port of `rig()` / `get_status()` from the original Python prototype).
//!
//! One persistent connection, serialised by a mutex. Any IO error or timeout drops the
//! connection so a late answer can never be read as the reply to the next command; so does an
//! answer that shows the two sides out of step (see `Hamlib::send`).
//!
//! Also talks to rigctl-compatible servers that are not Hamlib, such as SDR++'s, which runs a
//! token it does not know (like `+\dump_state`) one character at a time.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use atlas_core::rig::{parse_dump_state, rprt_unsupported, CommandError, Link, Mode, Power, RigState, RxRange};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio::time::timeout;

use crate::RigBackend;

const TIMEOUT: Duration = Duration::from_secs(3);
/// A tune across a ham band edge makes some rigs change band first (FTDX-10: ~3.3 s).
const SET_FREQ_TIMEOUT: Duration = Duration::from_secs(10);
/// Hamlib retries for ~6 s when the rig is off.
const POWERSTAT_TIMEOUT: Duration = Duration::from_secs(10);
/// Powering on makes Hamlib wake the rig first.
const SET_POWERSTAT_TIMEOUT: Duration = Duration::from_secs(20);

/// Every command Shortwave Atlas may send. Being a closed enum, it is also the "no TX" whitelist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    GetFreq,
    SetFreq(u32),
    GetMode,
    SetMode(Mode),
    GetStrength,
    GetCwPitch,
    GetPowerstat,
    SetPowerstat(bool),
    /// The rig's capabilities, read for its receive ranges (extended answer, ends in `RPRT`).
    DumpState,
}

impl Cmd {
    pub fn line(self) -> String {
        match self {
            Self::GetFreq => "f".into(),
            Self::SetFreq(hz) => format!("F {hz}"),
            Self::GetMode => "m".into(),
            // passband 0 = the rig's default for that mode
            Self::SetMode(m) => format!("M {} 0", m.as_str()),
            Self::GetStrength => "l STRENGTH".into(),
            Self::GetCwPitch => "l CWPITCH".into(),
            Self::GetPowerstat => "\\get_powerstat".into(),
            Self::SetPowerstat(on) => format!("\\set_powerstat {}", u8::from(on)),
            Self::DumpState => "+\\dump_state".into(),
        }
    }

    /// Lines in a successful answer (an error is always a single `RPRT -n` line); `None` reads
    /// up to the closing `RPRT` line of an extended (`+`) answer.
    fn reply_lines(self) -> Option<usize> {
        match self {
            Self::GetMode => Some(2),
            Self::DumpState => None,
            _ => Some(1),
        }
    }

    /// Commands answered with a single number (or an `RPRT` error).
    fn numeric(self) -> bool {
        matches!(self, Self::GetFreq | Self::GetStrength | Self::GetCwPitch | Self::GetPowerstat)
    }

    fn timeout(self) -> Duration {
        match self {
            Self::SetFreq(_) => SET_FREQ_TIMEOUT,
            Self::GetPowerstat => POWERSTAT_TIMEOUT,
            Self::SetPowerstat(_) => SET_POWERSTAT_TIMEOUT,
            _ => TIMEOUT,
        }
    }
}

#[derive(Debug)]
pub enum CmdError {
    /// Could not talk to rigctld at all.
    Io(io::Error),
    /// rigctld answered `RPRT -n` (or something unparsable).
    Rig(String),
}

impl std::fmt::Display for CmdError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "rigctld: {e}"),
            Self::Rig(r) => write!(f, "rigctld: {r}"),
        }
    }
}

impl From<CmdError> for CommandError {
    fn from(e: CmdError) -> Self {
        CommandError::Rig(e.to_string())
    }
}

struct Conn {
    reader: BufReader<OwnedReadHalf>,
    writer: OwnedWriteHalf,
}

pub struct Hamlib {
    addr: String,
    conn: Mutex<Option<Conn>>,
    /// Last failure, for the settings page; cleared by the next good answer.
    last_error: std::sync::Mutex<Option<String>>,
    /// The rig refused these meters as unsupported: not asked again on this connection.
    no_strength: AtomicBool,
    no_cw_pitch: AtomicBool,
    /// `\get_powerstat` has answered on this connection, so the rig does power control: when
    /// it fails later the rig is off (the FTDX-10 answers nothing while off).
    has_power: AtomicBool,
    /// We switched the rig off: poll its power, not its frequency (which would time out).
    powered_off: AtomicBool,
}

impl Hamlib {
    pub fn new(host: &str, port: u16) -> Self {
        Self {
            addr: format!("{host}:{port}"),
            conn: Mutex::new(None),
            last_error: Default::default(),
            no_strength: AtomicBool::new(false),
            no_cw_pitch: AtomicBool::new(false),
            has_power: AtomicBool::new(false),
            powered_off: AtomicBool::new(false),
        }
    }

    fn note(&self, err: Option<&CmdError>) {
        *self.last_error.lock().expect("last_error lock") = err.map(|e| e.to_string());
    }

    /// Send one command and return its answer lines.
    pub async fn send(&self, cmd: Cmd) -> Result<Vec<String>, CmdError> {
        let mut guard = self.conn.lock().await;
        let reused = guard.is_some();
        let res = timeout(cmd.timeout(), Self::exchange(&self.addr, &mut guard, cmd)).await;
        let mut res = res.unwrap_or_else(|_| Err(io::Error::new(io::ErrorKind::TimedOut, "timed out")));
        // a kept connection that rigctld closed meanwhile (it restarted): once more on a new one,
        // which every command here can take (none of them changes anything twice)
        if reused && res.as_ref().is_err_and(hung_up) {
            *guard = None;
            let again = timeout(cmd.timeout(), Self::exchange(&self.addr, &mut guard, cmd)).await;
            res = again.unwrap_or_else(|_| Err(io::Error::new(io::ErrorKind::TimedOut, "timed out")));
        }
        let res = match res {
            Ok(lines) => {
                if out_of_step(cmd, &lines) {
                    // more lines may follow, or this one belonged to an earlier command:
                    // start over on a clean connection rather than read them as later answers
                    *guard = None;
                }
                match lines.last() {
                    Some(l) if l.starts_with("RPRT") && l != "RPRT 0" => Err(CmdError::Rig(l.clone())),
                    Some(l) if cmd.numeric() && l.parse::<f64>().is_err() => {
                        Err(CmdError::Rig(format!("unexpected answer {l:?}")))
                    }
                    _ => Ok(lines),
                }
            }
            Err(e) => {
                *guard = None;
                Err(CmdError::Io(e))
            }
        };
        self.note(res.as_ref().err());
        res
    }

    async fn exchange(addr: &str, slot: &mut Option<Conn>, cmd: Cmd) -> io::Result<Vec<String>> {
        if slot.is_none() {
            let stream = TcpStream::connect(addr).await?;
            stream.set_nodelay(true)?;
            let (r, w) = stream.into_split();
            *slot = Some(Conn { reader: BufReader::new(r), writer: w });
        }
        let conn = slot.as_mut().expect("connected above");
        conn.writer.write_all(format!("{}\n", cmd.line()).as_bytes()).await?;
        let mut lines = Vec::with_capacity(2);
        while cmd.reply_lines().is_none_or(|n| lines.len() < n) {
            let mut buf = String::new();
            if conn.reader.read_line(&mut buf).await? == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "rigctld closed the connection"));
            }
            let line = buf.trim().to_string();
            let is_error = line.starts_with("RPRT");
            lines.push(line);
            if is_error {
                break;
            }
        }
        Ok(lines)
    }

    /// Send a write command and require `RPRT 0`.
    async fn write(&self, cmd: Cmd) -> Result<(), CmdError> {
        let lines = self.send(cmd).await?;
        match lines.first().map(String::as_str) {
            Some("RPRT 0") => Ok(()),
            other => Err(CmdError::Rig(other.unwrap_or("no answer").to_string())),
        }
    }

    async fn number(&self, cmd: Cmd) -> Result<f64, CmdError> {
        let lines = self.send(cmd).await?;
        let l = lines.first().map(String::as_str).unwrap_or("");
        l.parse::<f64>().map_err(|_| CmdError::Rig(format!("unexpected answer {l:?}")))
    }

    async fn power(&self) -> Result<Power, CmdError> {
        match self.number(Cmd::GetPowerstat).await {
            Ok(v) => {
                self.has_power.store(true, Ordering::Relaxed);
                let p = parse_powerstat(v);
                if p == Power::On {
                    self.powered_off.store(false, Ordering::Relaxed);
                }
                Ok(p)
            }
            // a server without power control (SDR++ before its WSJT-X workaround): take it as
            // on, and let reading the frequency decide
            Err(CmdError::Rig(r)) if rprt_unsupported(&r) => Ok(Power::On),
            // rigctld is there but the rig did not answer in time: no reason to call the link down
            Err(CmdError::Rig(_)) => Ok(self.silent_rig()),
            Err(CmdError::Io(e)) if e.kind() == io::ErrorKind::TimedOut => Ok(self.silent_rig()),
            Err(e) => Err(e),
        }
    }

    /// The power of a rig that did not answer `\get_powerstat`: off if it does power control
    /// (it answered before, or we switched it off), else unknown (off, or the cable is out).
    fn silent_rig(&self) -> Power {
        if self.has_power.load(Ordering::Relaxed) || self.powered_off.load(Ordering::Relaxed) {
            // expected of an off rig: not an error to show
            self.note(None);
            Power::Off
        } else {
            Power::Unknown
        }
    }

    /// A meter read, unless the rig refused it as unsupported before (then remembered in `skip`).
    async fn meter(&self, cmd: Cmd, skip: &AtomicBool) -> Option<f64> {
        if skip.load(Ordering::Relaxed) {
            return None;
        }
        match self.number(cmd).await {
            Ok(v) => Some(v),
            Err(CmdError::Rig(r)) if rprt_unsupported(&r) => {
                skip.store(true, Ordering::Relaxed);
                // not a failure worth showing: the rig just has no such meter
                self.note(None);
                None
            }
            Err(_) => None,
        }
    }

    /// Frequency, mode, S-meter and CW pitch, assuming the rig is on.
    async fn read_on(&self) -> Result<RigState, CmdError> {
        let freq = self.number(Cmd::GetFreq).await?;
        let mode_lines = self.send(Cmd::GetMode).await?;
        let mode = mode_lines.first().cloned();
        let passband = mode_lines.get(1).and_then(|p| p.parse::<f64>().ok());
        // a failed meter or pitch read is not worth failing the whole poll
        let strength = self.meter(Cmd::GetStrength, &self.no_strength).await;
        let cw_pitch = if matches!(mode.as_deref(), Some("CW" | "CWR")) {
            self.meter(Cmd::GetCwPitch, &self.no_cw_pitch).await
        } else {
            None
        };
        Ok(RigState {
            link: Link::Ok,
            power: Power::On,
            freq_hz: Some(freq.round() as u32),
            mode,
            passband_hz: passband.map(|p| p.round() as u32),
            strength_db: strength.map(|s| s.round() as i32),
            cw_pitch_hz: cw_pitch.map(|p| p.round() as u32),
        })
    }
}

/// rigctld closed the connection (rather than being slow or not there at all).
fn hung_up(e: &io::Error) -> bool {
    use io::ErrorKind::*;
    matches!(e.kind(), UnexpectedEof | ConnectionReset | ConnectionAborted | BrokenPipe)
}

/// Whether an answer leaves the connection out of step: an extended (`+`) command answered
/// with an error was not run as one command (SDR++ runs `+\dump_state` a character at a time,
/// answering a dozen lines), and a numeric command answered with something else is reading
/// a line meant for another command.
fn out_of_step(cmd: Cmd, lines: &[String]) -> bool {
    let first = lines.first().map(String::as_str).unwrap_or("");
    let error = first.starts_with("RPRT") && first != "RPRT 0";
    match cmd.reply_lines() {
        None => error,
        Some(_) => cmd.numeric() && !error && first.parse::<f64>().is_err(),
    }
}

/// Hamlib powerstat: 1 = ON, 4 = OPERATE; anything else is off/standby.
fn parse_powerstat(v: f64) -> Power {
    if v == 1.0 || v == 4.0 {
        Power::On
    } else {
        Power::Off
    }
}

#[async_trait]
impl RigBackend for Hamlib {
    fn last_error(&self) -> Option<String> {
        self.last_error.lock().expect("last_error lock").clone()
    }

    async fn get_state(&self, last: &RigState) -> RigState {
        // While the rig is known to be on, skip the slow powerstat query.
        if last.power == Power::On && !self.powered_off.load(Ordering::Relaxed) {
            if let Ok(s) = self.read_on().await {
                return s;
            }
        }
        match self.power().await {
            Ok(Power::On) => self.read_on().await.unwrap_or_else(|_| RigState::without_rig(Link::Ok, Power::Unknown)),
            // don't ask for frequency/mode while off: each would time out
            Ok(p) => RigState::without_rig(Link::Ok, p),
            Err(_) => RigState::down(),
        }
    }

    async fn set_freq(&self, hz: u32) -> Result<(), CommandError> {
        Ok(self.write(Cmd::SetFreq(hz)).await?)
    }

    async fn set_mode(&self, mode: Mode) -> Result<(), CommandError> {
        Ok(self.write(Cmd::SetMode(mode)).await?)
    }

    async fn set_power(&self, on: bool) -> Result<(), CommandError> {
        let res = match self.write(Cmd::SetPowerstat(on)).await {
            Err(CmdError::Rig(r)) if rprt_unsupported(&r) => {
                return Err(CommandError::Rig("This radio cannot be switched on or off from here".into()));
            }
            // Hamlib can report a timeout while the rig is still waking up or shutting down:
            // what counts is where it ended up
            Err(e) => {
                let want = if on { Power::On } else { Power::Off };
                match self.power().await {
                    Ok(p) if p == want => Ok(()),
                    // Hamlib 4.5 does not open a radio that is off, and then passes nothing on
                    _ if on && matches!(e, CmdError::Io(_)) => {
                        return Err(CommandError::Rig(
                            "rigctld did not pass the command on: Hamlib before 4.6 cannot reach a radio that \
                             was off when rigctld started. Start rigctld with --set-conf=auto_power_on=1, or let \
                             Shortwave Atlas start it"
                                .into(),
                        ));
                    }
                    _ => Err(e),
                }
            }
            ok => ok,
        };
        if res.is_ok() {
            self.powered_off.store(!on, Ordering::Relaxed);
            self.note(None);
        }
        Ok(res?)
    }

    async fn strength(&self) -> Option<i32> {
        self.meter(Cmd::GetStrength, &self.no_strength).await.map(|s| s.round() as i32)
    }

    async fn freq(&self) -> Option<u32> {
        self.number(Cmd::GetFreq).await.ok().map(|f| f.round() as u32)
    }

    async fn mode(&self) -> Option<String> {
        self.send(Cmd::GetMode).await.ok().and_then(|l| l.into_iter().next())
    }

    async fn coverage(&self) -> Option<Vec<RxRange>> {
        let ranges = parse_dump_state(&self.send(Cmd::DumpState).await.ok()?);
        (!ranges.is_empty()).then_some(ranges)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeRigctld;

    #[test]
    fn command_lines() {
        assert_eq!(Cmd::SetFreq(13_570_000).line(), "F 13570000");
        assert_eq!(Cmd::SetMode(Mode::AM).line(), "M AM 0");
        assert_eq!(Cmd::SetMode(Mode::AMN).line(), "M AMN 0");
        assert_eq!(Cmd::SetPowerstat(true).line(), "\\set_powerstat 1");
        assert_eq!(Cmd::GetStrength.line(), "l STRENGTH");
        assert_eq!(Cmd::DumpState.line(), "+\\dump_state");
    }

    #[tokio::test]
    async fn reads_coverage() {
        let fake = FakeRigctld::start().await;
        let h = Hamlib::new("127.0.0.1", fake.port);
        assert_eq!(h.coverage().await, Some(vec![RxRange { lo_khz: 30, hi_khz: 470_000 }]));
        // the multi-line answer leaves the connection in step
        assert_eq!(h.send(Cmd::GetMode).await.unwrap(), ["USB", "3000"]);
        fake.fail_next("RPRT -11").await;
        assert_eq!(h.coverage().await, None);
    }

    #[test]
    fn powerstat_values() {
        assert_eq!(parse_powerstat(1.0), Power::On);
        assert_eq!(parse_powerstat(4.0), Power::On);
        assert_eq!(parse_powerstat(0.0), Power::Off);
        assert_eq!(parse_powerstat(2.0), Power::Off);
    }

    #[tokio::test]
    async fn reads_state_from_fake() {
        let fake = FakeRigctld::start().await;
        let h = Hamlib::new("127.0.0.1", fake.port);
        let s = h.get_state(&RigState::down()).await;
        assert_eq!(s.link, Link::Ok);
        assert_eq!(s.power, Power::On);
        assert_eq!(s.freq_hz, Some(14_074_000));
        assert_eq!(s.mode.as_deref(), Some("USB"));
        assert_eq!(s.passband_hz, Some(3000));
        assert_eq!(s.strength_db, Some(-54));
        assert_eq!(s.cw_pitch_hz, None);
    }

    #[tokio::test]
    async fn writes_and_reads_back() {
        let fake = FakeRigctld::start().await;
        let h = Hamlib::new("127.0.0.1", fake.port);
        h.set_freq(13_570_000).await.unwrap();
        h.set_mode(Mode::CW).await.unwrap();
        let s = h.get_state(&RigState::down()).await;
        assert_eq!(s.freq_hz, Some(13_570_000));
        assert_eq!(s.cw_pitch_hz, Some(600));
        assert_eq!(fake.log().await, ["F 13570000", "M CW 0"]);
    }

    #[tokio::test]
    async fn off_rig_skips_frequency() {
        let fake = FakeRigctld::start().await;
        let h = Hamlib::new("127.0.0.1", fake.port);
        h.set_power(false).await.unwrap();
        let s = h.get_state(&RigState::down()).await;
        assert_eq!(s, RigState::without_rig(Link::Ok, Power::Off));
    }

    #[tokio::test]
    async fn rig_error_is_reported() {
        let fake = FakeRigctld::start().await;
        let h = Hamlib::new("127.0.0.1", fake.port);
        fake.fail_next("RPRT -11").await;
        let e = h.set_freq(7_000_000).await.unwrap_err();
        assert_eq!(e, CommandError::Rig("rigctld: RPRT -11".into()));
        assert_eq!(h.last_error().as_deref(), Some("rigctld: RPRT -11"));
        // the connection is still in sync afterwards, and the error clears
        h.set_freq(7_100_000).await.unwrap();
        assert_eq!(h.last_error(), None);
    }

    #[tokio::test]
    async fn mode_error_is_one_line() {
        let fake = FakeRigctld::start().await;
        let h = Hamlib::new("127.0.0.1", fake.port);
        fake.fail_next("RPRT -9").await;
        assert!(matches!(h.send(Cmd::GetMode).await, Err(CmdError::Rig(_))));
        assert_eq!(h.send(Cmd::GetMode).await.unwrap(), ["USB", "3000"]);
    }

    #[tokio::test]
    async fn sdrpp_stays_in_step_after_dump_state() {
        let fake = FakeRigctld::start().await;
        fake.sdrpp().await;
        let h = Hamlib::new("127.0.0.1", fake.port);
        // SDR++ runs `+\dump_state` a character at a time and answers a dozen lines
        assert_eq!(h.coverage().await, None);
        let s = h.get_state(&RigState::down()).await;
        assert_eq!((s.link, s.power), (Link::Ok, Power::On));
        assert_eq!(s.freq_hz, Some(14_074_000));
        assert_eq!(s.mode.as_deref(), Some("USB"));
        assert_eq!(s.strength_db, None);
        h.set_freq(9_505_000).await.unwrap();
        assert_eq!(h.get_state(&s).await.freq_hz, Some(9_505_000));
    }

    #[tokio::test]
    async fn refused_strength_is_not_asked_again() {
        let fake = FakeRigctld::start().await;
        fake.sdrpp().await;
        let h = Hamlib::new("127.0.0.1", fake.port);
        let s = h.get_state(&RigState::down()).await;
        let s = h.get_state(&s).await;
        assert_eq!(s.freq_hz, Some(14_074_000));
        assert_eq!(h.strength().await, None);
        assert_eq!(fake.all().await.iter().filter(|c| *c == "l STRENGTH").count(), 1);
        assert_eq!(h.last_error(), None);
    }

    #[tokio::test]
    async fn busy_strength_is_asked_again() {
        let fake = FakeRigctld::start().await;
        let h = Hamlib::new("127.0.0.1", fake.port);
        fake.fail_next("RPRT -5").await;
        assert_eq!(h.strength().await, None);
        assert_eq!(h.strength().await, Some(-54));
    }

    #[tokio::test]
    async fn garbled_number_reconnects() {
        let fake = FakeRigctld::start().await;
        let h = Hamlib::new("127.0.0.1", fake.port);
        fake.fail_next("garbage").await;
        assert!(matches!(h.send(Cmd::GetFreq).await, Err(CmdError::Rig(_))));
        assert!(h.conn.lock().await.is_none());
        assert_eq!(h.get_state(&RigState::down()).await.freq_hz, Some(14_074_000));
    }

    #[tokio::test]
    async fn switched_off_rig_reads_off() {
        let fake = FakeRigctld::start().await;
        fake.off_fails().await;
        let h = Hamlib::new("127.0.0.1", fake.port);
        let on = h.get_state(&RigState::down()).await;
        assert_eq!(on.power, Power::On);
        h.set_power(false).await.unwrap();
        let before = fake.all().await.len();
        // the FTDX-10 answers nothing while off: that is off, not "not answering"
        assert_eq!(h.get_state(&on).await, RigState::without_rig(Link::Ok, Power::Off));
        // and the poll asked for the power, not for a frequency that would time out
        assert_eq!(fake.all().await[before..], ["\\get_powerstat"]);
        assert_eq!(h.last_error(), None);
        // on again
        h.set_power(true).await.unwrap();
        let s = h.get_state(&RigState::without_rig(Link::Ok, Power::Off)).await;
        assert_eq!((s.power, s.freq_hz), (Power::On, Some(14_074_000)));
    }

    #[tokio::test]
    async fn rig_off_from_its_own_button_reads_off() {
        let fake = FakeRigctld::start().await;
        fake.off_fails().await;
        let h = Hamlib::new("127.0.0.1", fake.port);
        let on = h.get_state(&RigState::down()).await;
        let other = Hamlib::new("127.0.0.1", fake.port);
        other.set_power(false).await.unwrap();
        assert_eq!(h.get_state(&on).await.power, Power::Off);
    }

    #[tokio::test]
    async fn power_on_that_reports_an_error_but_works() {
        let fake = FakeRigctld::start().await;
        fake.off_fails().await;
        let h = Hamlib::new("127.0.0.1", fake.port);
        h.get_state(&RigState::down()).await;
        h.set_power(false).await.unwrap();
        fake.power_answer("RPRT -5").await;
        h.set_power(true).await.unwrap();
        assert_eq!(h.last_error(), None);
        assert_eq!(h.get_state(&RigState::without_rig(Link::Ok, Power::Off)).await.power, Power::On);
    }

    #[tokio::test]
    async fn power_command_that_does_nothing_is_an_error() {
        let fake = FakeRigctld::start().await;
        let h = Hamlib::new("127.0.0.1", fake.port);
        h.get_state(&RigState::down()).await;
        fake.fail_next("RPRT -5").await;
        assert_eq!(h.set_power(false).await, Err(CommandError::Rig("rigctld: RPRT -5".into())));
        assert_eq!(h.get_state(&RigState::down()).await.power, Power::On);
    }

    #[tokio::test]
    async fn sdrpp_cannot_be_switched() {
        let fake = FakeRigctld::start().await;
        fake.sdrpp().await;
        let h = Hamlib::new("127.0.0.1", fake.port);
        let e = h.set_power(false).await.unwrap_err();
        assert_eq!(e, CommandError::Rig("This radio cannot be switched on or off from here".into()));
        assert_eq!(h.get_state(&RigState::down()).await.power, Power::On);
    }

    #[tokio::test]
    async fn server_without_powerstat_reads_by_frequency() {
        let fake = FakeRigctld::start().await;
        let h = Hamlib::new("127.0.0.1", fake.port);
        fake.fail_next("RPRT -11").await;
        let s = h.get_state(&RigState::down()).await;
        assert_eq!((s.power, s.freq_hz), (Power::On, Some(14_074_000)));
    }

    #[tokio::test]
    async fn retries_once_on_a_dropped_connection() {
        let fake = FakeRigctld::start().await;
        let h = Hamlib::new("127.0.0.1", fake.port);
        assert_eq!(h.freq().await, Some(14_074_000));
        // rigctld restarted: the kept connection is gone, a new one answers
        fake.hang_up(1).await;
        assert_eq!(h.freq().await, Some(14_074_000));
        // but only once
        fake.hang_up(2).await;
        assert!(matches!(h.send(Cmd::GetFreq).await, Err(CmdError::Io(_))));
        assert_eq!(h.freq().await, Some(14_074_000));
    }

    #[tokio::test]
    async fn power_on_that_rigctld_never_passes_on_says_why() {
        let fake = FakeRigctld::start().await;
        let h = Hamlib::new("127.0.0.1", fake.port);
        fake.hang_up(2).await;
        let e = h.set_power(true).await.unwrap_err().to_string();
        assert!(e.contains("auto_power_on=1"), "{e}");
    }

    #[test]
    fn out_of_step_answers() {
        let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(out_of_step(Cmd::DumpState, &l(&["RPRT 1"])));
        assert!(!out_of_step(Cmd::DumpState, &l(&["dump_state:", "1", "RPRT 0"])));
        assert!(out_of_step(Cmd::GetFreq, &l(&["RAW"])));
        assert!(!out_of_step(Cmd::GetFreq, &l(&["RPRT -11"])));
        assert!(!out_of_step(Cmd::GetFreq, &l(&["14074000"])));
        assert!(!out_of_step(Cmd::GetMode, &l(&["USB", "3000"])));
        assert!(!out_of_step(Cmd::SetFreq(1), &l(&["RPRT -11"])));
    }

    #[tokio::test]
    async fn unreachable_rigctld_is_down() {
        let h = Hamlib::new("127.0.0.1", 1); // nothing listens on port 1
        assert_eq!(h.get_state(&RigState::down()).await, RigState::down());
    }
}
