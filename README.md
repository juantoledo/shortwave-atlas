# Shortwave Atlas

[![CI](https://github.com/juantoledo/shortwave-atlas/actions/workflows/ci.yml/badge.svg)](https://github.com/juantoledo/shortwave-atlas/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/juantoledo/shortwave-atlas?sort=semver)](https://github.com/juantoledo/shortwave-atlas/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/juantoledo/shortwave-atlas/total)](https://github.com/juantoledo/shortwave-atlas/releases)
[![License: MIT](https://img.shields.io/github/license/juantoledo/shortwave-atlas)](LICENSE)
![Platforms](https://img.shields.io/badge/platform-Linux%20%7C%20Windows%20%7C%20macOS-informational)
![Rust](https://img.shields.io/badge/Rust-000000?logo=rust&logoColor=white)
![Tauri v2](https://img.shields.io/badge/Tauri-v2-24C8DB?logo=tauri&logoColor=white)
![Receive only](https://img.shields.io/badge/receive--only-never%20transmits-success)

[![ko-fi](https://ko-fi.com/img/githubbutton_sm.svg)](https://ko-fi.com/J6F024AKJE)

**See what you're hearing.** Shortwave Atlas connects to your radio and turns every frequency you
tune into a place on the map. Spin the dial and the globe flies to the transmitter, traces the path
from your station across the live day/night line, and tells you who's on the air, how far away
they are, which way to point your antenna and when they broadcast next. Prefer a map? One switch
turns the globe into a flat map of the whole world that does all the same.

![Shortwave Atlas in Spanish, tuned to NHK Radio Japan on 11860 kHz: the station list searched for "nh" with the All, Heard and Favorites lenses, the globe over East Asia with the Yamata transmitter marked, the station card showing it logged by three scans, the 25 m band dial with a scan profile, and the audio waterfall](docs/images/screenshot.png)

<table>
<tr>
<td width="50%" valign="top">
<b>Plug in your radio and go.</b> Pick your model from Hamlib's list of hundreds of rigs, choose
the serial port and press Connect. Shortwave Atlas starts and looks after the CAT link for you,
and tells you in plain words what's wrong if the radio doesn't answer.
</td>
<td width="50%" valign="top">
<b>Listen from anywhere.</b> Turn on Listen and the rig's own audio plays in the app, and in any
browser on your network or Tailscale, with an audio waterfall alongside. Your radio's USB sound
card is found and listed first.
</td>
</tr>
<tr>
<td align="center"><img src="docs/images/connectyourrig.png" width="380" alt="Settings → Rig: My radio selected, the Hamlib model list open on the Yaesu FTDX-10, and the status Connected · 7205.0 kHz AM with rigctld running"></td>
<td align="center"><img src="docs/images/listen.png" width="380" alt="Settings → Audio: Listen to the rig selected, the sound card list open with the rig's USB AUDIO CODEC first, and the status Ready · nobody is listening"></td>
</tr>
</table>

The station data is the [EiBi](http://www.eibispace.de/) shortwave schedule (about 2,000
frequency and station pairs from 170 transmitter sites), bundled with each release. Search it by
station, country, language or kHz, filter by band, language, target area and country, or click a
transmitter on the globe to list what it broadcasts.

**Stats** keeps a history of what you listen to: stay on a station for 30 seconds and the session
is recorded. See when and what you listened to against the period before, by station, country,
language, band and distance, which band comes in best at each hour, and stations on the air now
that are new to you. An optional collection layer adds a passport of countries, badges and a
monthly bingo card. The history stays on your computer, and you can clear it.

The rig is a frequency sensor: Shortwave Atlas only reads and sets frequency and mode, reads the
S-meter and switches power. **It never transmits.**

It runs on Linux, Windows and macOS.

Two ways to use it:
- **Desktop app** (Tauri v2), on the machine wired to the rig. It can play the rig's audio and show
  the audio waterfall too.
- **Remote browser**, over Tailscale or a LAN: press **Start remote access** in the desktop app
  (*Settings → Remote access*), or run `swatlas-server` (headless). It includes low-latency rig
  audio and an audio waterfall.

## Layout
```
crates/atlas-core     pure logic: geo, UTC schedules, station lookup, API types (exported to TS)
crates/atlas-rig      RigBackend trait, Hamlib (rigctld) and simulated backends, poller, rigctld supervisor
crates/atlas-server   config, the Atlas dispatcher, audio hub, HTTP/WebSocket server, swatlas-server binary
src-tauri             desktop shell (per-OS bundle settings in tauri.{linux,windows,macos}.conf.json)
ui                    React + TypeScript + Vite (react-globe.gl)
assets/sidecars       builds the rigctld that the Windows and macOS installers ship
data/eibi             the EiBi schedule bundled into the binary (see data/eibi/README.md)
```

## Install
Releases have installers for each OS: `.deb` or AppImage for Linux, `-setup.exe` for
Windows, and `.dmg` for macOS. There is also a `swatlas-server` archive per OS.

| | Rig (rigctld) | Serial port | Notes |
|---|---|---|---|
| **Linux** | System package: `sudo apt install libhamlib-utils` (the `.deb` pulls it in) | `/dev/serial/by-id/...`; needs the `dialout` group | |
| **Windows** | Included in the installer | `COMn`. For the FTDX10, the CP2105's **Enhanced COM Port**. Windows usually installs the Silicon Labs CP210x driver by itself; if not, get the VCP driver from Silicon Labs | Not signed yet: SmartScreen asks; choose *More info → Run anyway* |
| **macOS** (11+) | Included in the app | `/dev/cu.*` (for example `cu.SLAB_USBtoUART`) | Not notarized yet: the first time, right-click the app → *Open*. On the first **Listen**, macOS asks for microphone access, which is how the radio's USB sound card arrives |

The bundled program and its license are listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

## Setup for development (Linux)
```
# Rust and Node 22
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
nvm install 22
# Tauri system libraries
sudo apt install libwebkit2gtk-4.1-dev build-essential libssl-dev libayatana-appindicator3-dev librsvg2-dev
# ALSA, for the rig audio capture
sudo apt install libasound2-dev
# Hamlib and serial access
sudo apt install libhamlib-utils
sudo usermod -aG dialout $USER      # log out and back in

npm install && npm --prefix ui install
```
On Windows or macOS, install Rust, Node 22 and the [Tauri prerequisites](https://tauri.app/start/prerequisites/).
Then build the sidecar once: `python3 assets/sidecars/build.py universal-apple-darwin` on a Mac, or
`x86_64-pc-windows-msvc` anywhere. Without it, put Hamlib on PATH:
Shortwave Atlas looks next to its executable, then on PATH, then in Homebrew (`/opt/homebrew/bin`,
`/usr/local/bin`) and in Hamlib's Windows install folder.

## Run
| What | Command |
|---|---|
| Desktop app (dev, hot reload) | `npm run dev` |
| Desktop app (bundle .deb/AppImage) | `npm run build` |
| Headless server + remote UI | `npm run server` → http://127.0.0.1:8080 |
| UI only, against a running server | `npm --prefix ui run dev` (proxies `/api` to :8080) |
| All tests | `npm test` (`cargo test` + Vitest) |

With no config it runs a **simulated rig**. Try a real Hamlib without hardware:
```
rigctld -m 1 &                       # Hamlib dummy rig on :4532
SWATLAS_RIG=external npm run dev
rigctl -m 2 -r 127.0.0.1:4532 F 5025000    # the globe flies to Cuba
```

## Configure
The easiest way: press **⚙** in the app (or the "connect your radio" link on a first run). There you
can:
- pick **My radio** (Shortwave Atlas starts and supervises Hamlib `rigctld`) or **Running rigctld**
  (connect to one you already run);
- choose the Hamlib model, serial port and baud rate;
- press **Connect**.

The page shows the live connection status and explains common problems: no `dialout` permission,
port unplugged or busy, the rigctld TCP port taken, the radio not answering, Hamlib missing.
**Connect** saves the choice into `swatlas.toml`, keeping your comments. The rigctld executable path
can only be set in the file, never from the page.

The **Audio** section on the same page turns on **Listen**. It captures the rig's audio from a
sound card through the OS audio system (ALSA, WASAPI or CoreAudio; nothing to install), for the
desktop app and remote browsers alike.
It lists the sound cards that can capture, with the rig's sound card first (the Burr-Brown
"USB AUDIO CODEC" inside Yaesu, Icom and Kenwood rigs and the SignaLink, or a C-Media interface like
the Digirig). It also lets you choose the sample rate: 16 kHz carries audio up to 8 kHz and costs
256 kbit/s per listener. **Advanced** sets the buffers and timing, from the card rate to the
listener's cushion; if Listen cuts out, raise the cushion first. **Apply** switches over live and
saves the choice. The page shows whether the card is capturing, and explains a busy or missing card,
a missing `audio` group or a refused microphone permission (Windows, macOS).

To configure by hand, copy `docs/swatlas.example.toml` to `~/.config/swatlas/swatlas.toml`. The
desktop app and the server share it. The prototype's environment variables (`RIGCTLD_PORT`, `WEB_BIND`, `AUDIO_DEVICE`, ...)
still work as overrides. The QTH is set on the first start, or any time in **Settings → My QTH**
(a country, a Maidenhead grid locator, coordinates or a pick on the map; clicks on the map never move
it on their own). It is saved in `~/.config/swatlas/qth.json`; the callsign, receiver and the QTH's
privacy for remote browsers in `profile.json` beside it. `[qth]` in the TOML is only the starting
point, and `lang` (en, es) can also be set in **Settings → Display**. The theme is there too: light,
dark, or automatic (the default), which follows the system; each device keeps its own.

Rig-specific notes live in `docs/rigs/` (start with `ftdx10.md`; SDR++ as the radio: `sdrpp.md`).

## Updates
When a new version is out, a lamp on the globe says **Update x.y.z available**. Open it for the
release notes and:
- **Windows, macOS and the Linux AppImage:** press **Install and restart**. Shortwave Atlas downloads the
  update, checks its signature, stops the audio and rigctld, installs and starts again. Nothing is
  downloaded until you press it.
- **Linux `.deb` and `swatlas-server`:** the panel links to the release; install it the way you
  installed the first one.
- **A remote browser** sees the notice, but only the window on the computer wired to the radio
  can install.

*Settings → Updates* turns the automatic check off and picks the channel: **Stable**, or **Beta**
for release candidates as well. The check reads one small file from GitHub Pages at start and
every 6 hours; nothing about you or your radio is sent. In the config file it is `[update]`
(`check = false`), or set `SWATLAS_UPDATE_CHECK=0`.

Every release lists `SHA256SUMS`, CycloneDX SBOMs and GitHub build attestations. To check that a
file was built by this repository's release workflow: `gh attestation verify <file> -R
juantoledo/shortwave-atlas`. How releases are made: [docs/releasing.md](docs/releasing.md).

## Remote access
In the desktop app, *Settings → Remote access* serves the same UI to browsers while the app runs.
Choose **This computer only** or **My network and Tailscale** and press **Start remote access**.
The page lists the addresses to open, each with a QR code for a phone, and how many browsers are
connected; a **Remote** lamp in the top bar shows while it is on.

Phones get the **simple remote** (`remote.html`), which the QR codes open: a page for one thumb, with
no globe, so it loads fast. It shows the frequency, the S-meter and who is on the air there. You can
tune with steps, a drag strip, a keypad or band jumps, and change mode. Three lists sit below: this
band's stations, on the air first; your favorites, internet ones too; and a search. **Listen** sits
at the bottom. **Full atlas** opens the whole app on the phone, and the phone remembers that choice. Browsers hear the rig once
**Listen** is on in *Audio*. The choice is saved as `[server]` in `swatlas.toml` and comes back at
the next start. Only the desktop window can change it: browsers see it, but can't turn it off.

**There is no password.** Anyone who can reach the port can tune the radio, change its settings
and listen, and the connection is plain HTTP. Serve beyond this computer only on networks you
trust; away from home, use Tailscale (which encrypts and only lets your own devices in), never a
port forwarded from the internet.

For an always-on server without a window, run `swatlas-server`: the same applies. Release archives
hold the server, the built UI and (Windows, macOS) rigctld side by side; run it from there.

- **Windows:** run `swatlas-server.exe` at logon from Task Scheduler, or as a service with
  [NSSM](https://nssm.cc/), with `WEB_BIND` set as an environment variable. Windows Firewall asks
  the first time it listens beyond loopback.
- **macOS:** a LaunchAgent (`~/Library/LaunchAgents/org.swatlas.server.plist`) with
  `ProgramArguments` set to the server's path, `EnvironmentVariables` for `WEB_BIND`, and
  `KeepAlive` set to true. Load it with `launchctl load`.
- **Linux:** systemd, below. Put the contents of the Linux server archive in `/opt/swatlas` (the
  server finds `ui/` next to it) and add a user for it: `sudo useradd -r -G dialout,audio swatlas` (`audio` is
  for Listen).

`/etc/systemd/system/swatlas.service`
```
[Unit]
Description=Shortwave Atlas server
After=network.target

[Service]
ExecStart=/opt/swatlas/swatlas-server
Environment=WEB_BIND=0.0.0.0
Restart=always
RestartSec=5
User=swatlas
Group=dialout

[Install]
WantedBy=multi-user.target
```
With `rig.backend = "spawn"`, the server starts and supervises its own `rigctld`, so no separate
rigctld service is needed. Don't run another CAT program on the same serial port. The audio
device can only be opened by one program at a time.

## How it's built
Shortwave Atlas is written with [Claude Code](https://claude.com/claude-code), Anthropic's coding
agent. I set the direction and the rules, review every change, and test it on my own radio, a Yaesu
FTDX10 ([docs/rigs/ftdx10.md](docs/rigs/ftdx10.md)). The rules the agent works under are in
[CLAUDE.md](CLAUDE.md): receive only, one API for both clients, logic that doesn't touch IO in
`atlas-core` with unit tests. Commits it helped write carry a `Co-Authored-By: Claude` trailer.

Every change goes through CI: formatting, clippy and the tests on Linux, Windows and macOS, the
TypeScript typecheck and UI tests, `cargo deny` and `npm audit` on the dependencies, and
conventional commit messages. Every release ships with checksums, SBOMs and build attestations.

## Credits
- Coastlines, borders and shaded relief: [Natural Earth](https://www.naturalearthdata.com/) (public
  domain), via [world-atlas](https://github.com/topojson/world-atlas).
- City lights: NASA Earth Observatory, Black Marble 2016 (public domain).
- Station schedules: [EiBi](http://www.eibispace.de/) by Eike Bierwirth, free to use and
  redistribute; mirrored weekly from [radiomap](https://github.com/juantoledo/radiomap).
- Flags: [flag-icons](https://github.com/lipis/flag-icons) (MIT).
- Fonts: Big Shoulders Display, IBM Plex Sans and Mono, and Goldman (SIL Open Font License), via
  [Fontsource](https://fontsource.org/).

The globe rasters in `ui/src/assets/globe/` are built by `assets/make_globe_rasters.py` (relief and
lights), then `npm --prefix ui run globe-base` (the base layer, `base.webp`).

## Status
Early, and in active use. As of 0.6: the EiBi catalog with search and filters, remote access from a
browser, the rig's audio with a waterfall, the band scan with a logbook, favorites, a station list with
three views (the whole schedule, what your scans heard, your favorites), installers for Linux,
Windows and macOS (with signed in-app updates on Windows, macOS and the AppImage), and English and
Spanish.

It is tested on a Yaesu FTDX10. Other Hamlib rigs should work but haven't been tried yet: if you
run it on yours, an issue saying how it went (working or not) helps.

Next: map polish, more rigs, notes, and sharing one rigctld port with other CAT programs.
