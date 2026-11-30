# Yaesu FTDX10

Hamlib model **1042** (needs Hamlib 4.5+; this machine has 4.5.5).

## Connection
- USB: CP2105 dual UART. CAT is the first of its two ports (the other one is not CAT):
  - Linux: `/dev/serial/by-id/...CP2105...-if00-port0`
  - Windows: the **Enhanced COM Port** (Device Manager shows it as "Silicon Labs Dual CP2105 USB to
    UART Bridge: Enhanced COM Port (COMn)")
  - macOS: `/dev/cu.SLAB_USBtoUART` with the Silicon Labs driver, else `/dev/cu.usbserial-...`.
    To be confirmed on a Mac.
- Baud: 9600 here (radio menu **CAT RATE** must match `rig.baud`).
- Audio: the rig's USB codec (listed first, as "rig codec", in **⚙ → Audio**):
  - Linux: ALSA `plughw:CARD=CODEC,DEV=0`
  - Windows: "Microphone (USB AUDIO CODEC)", or "(2- USB AUDIO CODEC)" if Windows numbered it
  - macOS: "USB AUDIO CODEC"
- Connect: **⚙ → My radio**, model **1042 · Yaesu FTDX-10**, the `...CP2105...-if00-port0` port,
  **9600**, then **Connect**. To set it by hand instead, see `docs/swatlas.example.toml` (backend `spawn`).

## Known from the FTDX10 prototype
| Feature | Status |
|---|---|
| `f` / `F` frequency | works |
| `m` / `M` mode (USB LSB CW CWR AM FM) | works |
| `l STRENGTH` | works (approximate; fine for a bar) |
| `l CWPITCH` | works |
| `\get_powerstat` | returns `1`/`4` when on; `0` after ~2 s when off, if rigctld opened the radio while it was on (else see below) |
| `\set_powerstat 0/1` | works once rigctld has the radio open; power-on takes several seconds (20 s timeout) |
| Band scope / waterfall over CAT | **not available**: the FTDX10 doesn't send scope data over CAT |

## Power on (Hamlib 4.5)
Hamlib 4.5 (Ubuntu's 4.5.5 here) won't open the radio while it is off: `rig_open: rig power is
off, use --set-conf=auto_power_on`. rigctld then answers nothing, not even `\set_powerstat 1`,
until it is restarted. Started with `--set-conf=auto_power_on=1`, it switches the radio on as it
opens it (about 5 s).
- When Shortwave Atlas starts rigctld, **On** restarts it with that flag, then sends
  `\set_powerstat 1`. **Off** sends `\set_powerstat 0`, then restarts rigctld without the flag.
  rigctld never starts with the flag, so starting the app or clicking Connect leaves the radio as
  it is (`crates/atlas-rig/src/rigctld.rs`, `PowerControl`).
- If you run rigctld yourself with Hamlib < 4.6, add `--set-conf=auto_power_on=1` if you want
  **On** to work. That flag also switches the radio on whenever rigctld starts.
- The Windows and macOS sidecars ship Hamlib 4.7.2. Its `rig_open` only logs that the radio is
  off and lets `\set_powerstat` through. This is read from the source and not yet tested on the
  radio.

## To verify with Shortwave Atlas (plan step 6)
- [ ] connecting from the settings page works; the status shows the frequency
- [ ] spawn mode starts rigctld and the UI follows the VFO knob
- [ ] unplugging the USB cable shows "The serial port is gone"; plugging it back in reconnects by itself
- [ ] tuning from the UI, the dial and the station list
- [ ] mode changes; S-meter moves
- [ ] power off from the UI, off-state shows "Off", power on again
- [ ] rigctld restart after unplugging/replugging the USB cable
- [ ] remote audio + waterfall over Tailscale (buffer ~0.2 s)
