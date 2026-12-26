# ptop

A lightweight terminal monitor for Apple Silicon Macs. Check chip temperature, fan speed and GPU activity alongside macOS thermal pressure. Sort by CPU or memory to find the busiest processes. Runs locally and over SSH without a daemon or elevated privileges.

![Dracula showing a 96°C hot chip, nominal macOS pressure, fan RPM and average GPU frequency](docs/dracula.png)

*Dracula is the default. The screenshots use synthetic data in Ghostty and predate the fan percentage. A 96°C hotspot can coexist with nominal macOS pressure.*

## Install

```sh
brew install ryan-voitiskis/ptop/ptop
ptop
```

Press `t` to switch views, `s` to change sort order and `?` for shortcuts.

The [Homebrew tap](https://github.com/ryan-voitiskis/homebrew-ptop) installs the prebuilt arm64 binary. [GitHub Releases](https://github.com/ryan-voitiskis/ptop/releases) also has the archive and SHA-256 checksum. If you already use [Python ptop](https://github.com/darxtrix/ptop), check `command -v ptop` for a name conflict.

<details>
<summary>Build from source</summary>

Use Rust 1.88 or newer and the macOS command line tools on an Apple Silicon Mac.

```sh
cargo install --git https://github.com/ryan-voitiskis/ptop --tag v0.2.3 --locked
```

</details>

## Monitor a Mac over SSH

Install ptop on the remote Mac and make it available on the SSH command path. Replace `my-mac` with its hostname or SSH alias.

```sh
ssh -t my-mac ptop             # Interactive dashboard
ssh -Ct my-mac ptop --eco      # Compression and less frequent updates
ssh my-mac ptop                # Single reading for scripts
```

Use a UTF-8 terminal with Braille characters and true colour for the full display. Piped input, piped output and terminals with zero rows or columns select a single reading. Press `q` or Ctrl-C to leave the dashboard. ptop also exits when its terminal closes, even while paused. A desktop Mac without a battery shows a dash for that reading.

## Dashboard

| Quiet · `ptop --quiet` | Scope · `ptop --scope` |
| --- | --- |
| [![Quiet showing thin traces and processes sorted by memory](docs/quiet.png)](docs/quiet.png) | [![Scope showing an expanded hotspot history and serious thermal pressure](docs/scope.png)](docs/scope.png) |

At 76 × 22 or larger, CPU and GPU span the top. The left column shows temperature above side-by-side memory and network panels. Processes fill the right column. Press `s` to switch between CPU and memory. The bold header and ↓ mark the active column, with the largest values first.

At 36 × 16 and above, narrower splits keep the two processor meters, temperatures, memory and network. In the smallest windows the thermal warning comes first. A split that hides the process panel also stops process scans and leaves filter editing mode.

| Option | View |
| --- | --- |
| `--eco` | Sample every two seconds and refresh processes every eight |
| `--quiet` | Thin traces, fewer borders and more space for processes |
| `--scope` | Larger temperature history with an adaptive scale when six plot rows fit |
| `--no-processes` | Skip process scans and expand the graphs |
| `--once` | Print a single reading and exit |

| Key | Action |
| --- | --- |
| `t` / `e` | Cycle the three views / toggle eco mode |
| `p` / `s` | Toggle the process panel / sort by CPU or memory |
| `/` | Find a program or PID. Enter keeps the filter, Ctrl-U clears the text and Esc clears the filter. |
| ↑ ↓ / Page Up / Page Down | Scroll the process list |
| Home / End | Jump to the first or last page |
| Space | Pause or resume sampling |
| `?` / `q` | Show shortcuts / quit |

## Reading the numbers

The hotspot and macOS pressure have independent indicators. Press `?` for the temperature scale.

| Chip hotspot | ptop label |
| --- | --- |
| Below 70°C | Cool |
| 70–89°C | Warm |
| 90–99°C | Hot |
| 100°C and above | Very hot |

These bands are a visual guide chosen for ptop. They cannot establish Apple’s hardware limits or confirm throttling.

- **Hotspot** is the hottest recognised chip sensor. Avg covers the current chip sensors and Peak covers the hotspot history in view. Readings refresh every tick, except battery temperature, which normally refreshes every four seconds, or eight in eco mode. ptop rediscovers sensors once a minute, sooner if chip readings disappear.
- **Pressure** is the [macOS assessment](https://developer.apple.com/documentation/foundation/processinfo/thermalstate-swift.enum). Nominal, Fair, Serious and Critical are Apple’s four states. Unknown means the state is unavailable.
- **Fan** shows the fastest readable fan’s speed and percentage of its own hardware maximum, e.g. `Fan 2615 RPM (53%)`. The dashboard and `--once` show RPM alone if the maximum is unavailable. ptop reads the maximum once per fan at startup and never changes fan settings.
- **GPU MHz** estimates the average frequency while the GPU was active. ptop weights each frequency by time spent at that frequency and excludes idle time. After the initial sample, it refreshes every four seconds, or eight in eco mode. GPU utilisation still updates every tick. A snapshot uses its short startup interval.

- **Processes** refresh every four seconds by default. CPU is measured between samples and can exceed 100% across cores. A dash indicates a missing baseline or a counter macOS restricts. The MEM column shows resident memory.
- **Network** combines byte rates for interfaces named `en*`. New interfaces need two samples. Loopback and tunnels are excluded.
- **History** holds up to 240 samples. Each reading appears immediately. A Braille cell fills left to right before the history shifts, so alternate ticks can update just the newest column. A long pause or a change in sampling interval starts a new graph.

Temperature sensors, AppleSMC fan readings, the IOAccelerator load counter and IOReport GPU states use private macOS interfaces. Availability varies by hardware and OS version. Missing readings show a dash or Unavailable. Optional fan and frequency labels disappear when unsupported or when no valid sample is available.

ptop uses native macOS process and network counters. It skips process arguments, environment variables and disk scans. [Ratatui](https://ratatui.rs/) draws each frame, and ptop compares it with the last one to send the cells that changed. For small updates, it groups single-column cells by colour to reduce terminal traffic. Large updates and changes with wide characters keep their original draw order. Pausing waits for input.

The layout takes inspiration from [btop](https://github.com/aristocratos/btop). This Rust implementation runs independently and leaves btop’s configuration alone.

## Performance

A two-minute comparison of Dracula on macOS 27.3, before and after optimising the v0.2.0 preview. Both builds showed fan speed and GPU frequency at the same refresh intervals. CPU is a percentage of one core.

| Host | Mode | CPU | Resident memory | Terminal output |
| --- | --- | ---: | ---: | ---: |
| M5 · local | Default | 0.177% → 0.151% | 6.42 → 5.69 MiB | 3.72 → 2.12 KiB/s |
| M5 · local | `--eco` | 0.080% → 0.075% | 6.45 → 5.75 MiB | 1.67 → 0.94 KiB/s |
| M6 mini · SSH | Default | 0.410% → 0.368% | 7.97 → 6.38 MiB | 2.50 → 1.41 KiB/s |
| M6 mini · SSH | `--eco` | 0.195% → 0.194% | 7.97 → 6.41 MiB | 1.17 → 0.67 KiB/s |

Four sessions ran together on each Mac in 137 × 52 pseudo-terminals with a six-second warm-up. CPU measures ptop process time. Resident memory is an end-of-run sample. Output counts bytes before terminal rendering and excludes SSH protocol overhead. Workload and graph activity affect the results.

In a separate test with 16 alternating runs per build on each host, median `ptop --once` time dropped from 271 to 213 ms on the M5 and from 297 to 221 ms on the mini. These timings include the 200 ms CPU sampling interval and exclude SSH connection setup.

## Development

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo test --locked --release
cargo build --locked --release
python3 tests/terminal_hangup.py ./target/release/ptop
cargo run --locked --release
```

## Licence

[MIT](LICENSE) © 2026 Ryan Voitiskis. The binary archive includes third-party notices.
