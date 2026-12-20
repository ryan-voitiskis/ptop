# ptop

A lightweight terminal monitor for Apple Silicon Macs. See the hottest chip sensor alongside macOS thermal pressure, then sort by CPU or memory to find the busiest processes. Runs locally and over SSH without a daemon or elevated privileges.

![Dracula showing the chip hotspot, thermal pressure, processor charts, memory, network and processes sorted by CPU](docs/dracula.png)

*Dracula is the default. All three screenshots use synthetic data in Ghostty.*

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
cargo install --git https://github.com/ryan-voitiskis/ptop --tag v0.1.0 --locked
```

</details>

## Monitor a Mac over SSH

Install ptop on the remote Mac and make it available on the SSH command path. Replace `my-mac` with its hostname or SSH alias.

```sh
ssh -t my-mac ptop             # Interactive dashboard
ssh -Ct my-mac ptop --eco      # Compression and less frequent updates
ssh my-mac ptop                # Single reading for scripts
```

Use a UTF-8 terminal with Braille characters and true colour for the full display. Piped input, piped output and terminals with zero rows or columns select a single reading. Press `q` or Ctrl-C to leave the dashboard. A desktop Mac without a battery shows a dash for that reading.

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
| `/` | Find a program or PID. Enter keeps the filter and Esc clears it. |
| ↑ ↓ / Page Up / Page Down | Scroll the process list |
| Home / End | Jump to the first or last page |
| Space | Pause or resume sampling |
| `?` / `q` | Show shortcuts / quit |

## Reading the numbers

- **Temperature** shows the hottest recognised chip sensor. Avg covers the current chip sensors and Peak covers the recent hotspot history in view. Sensor values refresh every tick. ptop rediscovers sensors once a minute, sooner if chip readings disappear.
- **Thermal pressure** comes from [macOS](https://developer.apple.com/documentation/foundation/processinfo/thermalstate-swift.enum). The coloured label tracks the system’s assessment from Normal through Warm, Serious and Critical. The hotspot reading stays neutral because temperature alone cannot confirm throttling. ptop does not measure clock-speed reductions.
- **Processes** refresh every four seconds by default. CPU is measured between samples and can exceed 100% across cores. A dash indicates a missing baseline or a counter macOS restricts. The MEM column shows resident memory.
- **Network** combines byte rates for interfaces named `en*`. New interfaces need two samples. Loopback and tunnels are excluded.
- **History** holds up to 240 samples. Each reading appears immediately. A Braille cell fills left to right before the history shifts, so alternate ticks can update just the newest column. A long pause or a change in sampling interval starts a new graph.

The private IOKit temperature interfaces and IOAccelerator GPU counter can change with macOS. Missing readings show a dash or Unavailable.

ptop uses native macOS process and network counters. It skips process arguments, environment variables and disk scans. [Ratatui](https://ratatui.rs/concepts/rendering/under-the-hood/) sends changed terminal cells. Pausing waits for input.

The layout takes inspiration from [btop](https://github.com/aristocratos/btop). This Rust implementation runs independently and leaves btop’s configuration alone.

## Performance

One 90-second run of v0.1.0 on two Macs running macOS 27.3. CPU is a percentage of one core.

| Host | View | CPU | Resident memory | Terminal output |
| --- | --- | ---: | ---: | ---: |
| M5 · local | Dracula | 0.189% | 6.44 MiB | 3.51 KiB/s |
| M5 · local | Dracula · `--eco` | 0.089% | 6.47 MiB | 1.54 KiB/s |
| M5 · local | Quiet | 0.167% | 6.36 MiB | 3.07 KiB/s |
| M5 · local | Scope | 0.200% | 6.47 MiB | 2.09 KiB/s |
| M6 mini · SSH | Dracula | 0.367% | 6.08 MiB | 2.31 KiB/s |
| M6 mini · SSH | Dracula · `--eco` | 0.189% | 6.02 MiB | 1.13 KiB/s |
| M6 mini · SSH | Quiet | 0.344% | 6.03 MiB | 2.56 KiB/s |
| M6 mini · SSH | Scope | 0.356% | 6.05 MiB | 1.66 KiB/s |

Four sessions ran together on each Mac in 137 × 52 pseudo-terminals after a six-second warm-up. CPU measures process time over the interval. Resident memory is an end-of-run sample. Output counts bytes before terminal rendering and excludes SSH protocol overhead. Workload and graph activity affect the results.

## Development

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --release
cargo run --locked --release
```

## Licence

[MIT](LICENSE) © 2026 Ryan Voitiskis. The binary archive includes third-party notices.
