# SDR++ (rigctl server module)

SDR++ (1.3.x nightly) can act as the "radio" through its **Rigctl Server** module. It speaks
a subset of the rigctld protocol and is not Hamlib.

## Connection
- In SDR++: Module Manager → add `rigctl_server`. In its panel, pick the radio VFO, tick
  **Tuning** (otherwise `F` answers OK but does nothing), and **Start** it. It listens on port 4532.
- In Shortwave Atlas: **⚙ → My radio**, backend **Running rigctld**, host `127.0.0.1`,
  port `4532`, **Connect**.
- Check from a shell with Hamlib: `rigctl -m 2 -r localhost:4532 f` prints the frequency.

## What it answers
| Command | Status |
|---|---|
| `f` / `F` frequency | works (`F` needs **Tuning** ticked) |
| `m` / `M` mode | works: FM WFM AM DSB USB CW LSB RAW. AM-N, CWR and the other modes are refused |
| `\get_powerstat` | always `1` (a workaround SDR++ added for WSJT-X) |
| `\set_powerstat` | unknown (`RPRT 1`): the power button says the radio can't be switched |
| `l STRENGTH` | unknown (`RPRT 1`): no S-meter. Asked once per connection, then skipped |
| `+\dump_state` | runs one character at a time (see below). Coverage falls back to the default |

SDR++ runs any command of several characters that doesn't start with `\` one character at a
time, and answers each of those. So `+\dump_state` gets about 14 lines back. The client drops the
connection whenever an answer shows the two sides out of step (`out_of_step` in
`crates/atlas-rig/src/hamlib.rs`). Up to 0.21.0 those lines were read as later answers, and the
status said "the radio is not answering".
