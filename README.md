<p align="center">
  <samp>
  ▄▀▀▄ ▄▀▀▀ █▀▀▀ █▄ █ ▀█▀ ▄▀▀▄ █▀▀▄<br>
  █▄▄█ █ ▀█ █▀▀  █ ▀█  █  █  █ █▄▄▀<br>
  █  █ ▀▄▄▀ █▄▄▄ █  █  █  ▀▄▄▀ █
  </samp>
</p>

<h1 align="center">agentop</h1>
<p align="center">btop for your AI coding agents — Claude, Copilot, Codex, Antigravity, OpenCode, Gemini</p>

<p align="center">
  <a href="https://github.com/Ismael-Sallami/agentop/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/Ismael-Sallami/agentop/actions/workflows/ci.yml/badge.svg"></a>
  <a href="https://github.com/Ismael-Sallami/agentop/releases"><img alt="Release" src="https://img.shields.io/github/v/release/Ismael-Sallami/agentop"></a>
  <a href="LICENSE"><img alt="MIT license" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
  <img alt="Rust 2021" src="https://img.shields.io/badge/Rust-2021-orange.svg">
  <img alt="Linux" src="https://img.shields.io/badge/platform-Linux-6c8.svg">
</p>

<p align="center">
  <img src="docs/hero.gif" alt="agentop dashboard with quota tanks, pace advice, and running demo processes" width="100%">
</p>

## Why agentop?

See your coding agents at a glance instead of switching between their separate usage screens:

- **Quota windows:** 5-hour, weekly, and monthly limits when a source provides measured quota data.
- **Pace:** see whether your current usage is on track to last until reset, including an explicit **⛔ NO LLEGA** warning.
- **Autopilot:** get a recommendation from measured Antigravity Gemini quota, Copilot credits, or a Claude quota window.
- **Live processes:** switch to **En vuelo** to inspect matching agent processes, CPU, and memory use.
- **Local-first:** `agentop` reads local files and usage output. It does not send telemetry or run a coding prompt.

## At a glance

| Themes | Quota pace |
| --- | --- |
| ![Mission Control, Synthwave, and Nord themes](docs/themes.gif) | ![Quota detail with ideal and actual usage](docs/pace.gif) |

| One-shot report | |
| --- | --- |
| ![Demo one-shot report](docs/once.png) | |

## Install

### Linux release binary

The Linux x86_64 release archive contains the `agentop` executable:

```sh
curl -fL -o agentop.tar.gz \
  https://github.com/Ismael-Sallami/agentop/releases/download/v0.1.0/agentop-v0.1.0-x86_64-unknown-linux-gnu.tar.gz
tar -xzf agentop.tar.gz
mkdir -p "$HOME/.local/bin"
install -m 755 agentop "$HOME/.local/bin/agentop"
```

### Install from Git

```sh
cargo install --git https://github.com/Ismael-Sallami/agentop
```

### Build from source

```sh
git clone https://github.com/Ismael-Sallami/agentop.git
cd agentop
cargo build --release
```

The executable is written to `target/release/agentop`.

## Usage

```sh
agentop              # interactive dashboard
agentop --once       # one-shot terminal report
agentop --json       # agents, pace, and recommendation as JSON
agentop --procs      # matching agent processes
agentop --demo       # interactive dashboard with fixture data
agentop --demo --once
```

`--demo` uses fixture data rather than collecting your local usage. The interactive dashboard opens on the **Hangar** tab.

### Keyboard shortcuts

| Key | Action |
| --- | --- |
| `←` / `→` or `h` / `l` | Select an agent |
| `Tab` | Switch between Hangar and En vuelo |
| `j` / `k` in En vuelo | Select a process |
| `1`–`9` | Jump to an agent |
| `Enter` | Open the selected agent's detail view |
| `r` | Refresh usage data |
| `s` | Change sort order |
| `t` | Cycle Mission Control, Synthwave, and Nord |
| `?` | Show or close help |
| `q` / `Esc` | Quit, or return from a detail view |

## Supported sources

Each collector reports only fields it can read from its source; unavailable quota windows are not inferred.

| Agent | Reads | Shows |
| --- | --- | --- |
| Claude Code | `~/.claude/projects` session JSONL; optional `~/.cache/claude-usage/latest.json` snapshot | Local token and message totals; 5-hour and weekly windows when the snapshot has them |
| Antigravity (`agy`) | `agy --output-format json -p /usage` | Gemini and other returned quota windows with reset times |
| GitHub Copilot CLI | `~/.copilot/logs`, `session-state`, `command-history-state.json`; configured router job logs | Measured monthly credits and local token usage |
| Codex | `~/.codex/sessions` JSONL | Quota windows and token-count events from local sessions |
| OpenCode | `opencode stats --days 7 --models` | Seven-day input/output tokens, messages, cost, and model totals |
| Gemini CLI | `~/.gemini/tmp` logs and chat JSON | Locally recorded projects, messages, tokens, and last-use information |
| Router | Configured `jobs/*/backends.log` and `cooldown/*` | Job totals, backend status, available backends, and cooldowns |
| Linux processes | `/proc`, filtered by configured process names | PID, task, CPU, memory, uptime, and child-process counts |

### Configuration

The optional configuration file is `~/.config/agentop/config.toml`. Start from [`config.example.toml`](config.example.toml) to set source directories, the OpenCode executable (`opencode_bin`), Copilot's monthly credit limit, router data, or process names. `AGENTOP_CONFIG` can point to another configuration file.

## How pace works

The **rhythm** compares quota used with the fraction of the window that has elapsed:

```text
rhythm = used_percentage / elapsed_percentage
average_rate = used_percentage / elapsed_time
projected_exhaustion = now + (100 - used_percentage) / rate
```

For example, `36%` used at `22%` of a monthly window is about `1.6×` the even pace. The dashboard compares the projected exhaustion time with the reset and marks **NO LLEGA** when the projection is earlier.

For windows of at least one day, the average rate is the default. A recent slope is considered only when history spans at least six hours and at least a quarter of that window; the selected rate is `max(average, 0.5 × average + 0.5 × recent)`. For a five-hour window, a recent slope needs at least 20 minutes of history. Without enough history, pace uses the average rather than extrapolating a short burst.

## Claude Code slash command

Create `.claude/commands/agentop.md` in your project:

````markdown
---
description: Show local agent usage
---
!`agentop --once`
````

Then run `/agentop` in Claude Code to print the one-shot report.

## Privacy

`agentop` reads local session files and usage-reporting commands listed above. It does not send agentop telemetry or create coding prompts. Its process view reads Linux process information locally.

## Roadmap

- macOS support
- More agent sources

## Contributing

Issues and pull requests are welcome. Before opening a pull request, run:

```sh
cargo fmt -- --check
cargo test
cargo clippy -- -D warnings
```

## License

MIT. See [`LICENSE`](LICENSE).

## En español

`agentop` reúne cuotas, ritmo de consumo y procesos de agentes de programación en una TUI. Consulta solo las fuentes configuradas y no inventa cuotas que no estén medidas. Ejecuta `agentop --demo` para ver datos de ejemplo.
