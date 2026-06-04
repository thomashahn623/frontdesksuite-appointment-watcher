# FrontDeskSuite Appointment Watcher — Rust port

A native Rust implementation of the watcher, behaviourally identical to the
Python version at the repository root. Same CLI, same flow, same
locale-independent slot detection — just no Python runtime required.

## Build

```bash
cargo build --release
# binary: target/release/frontdesk-watcher
```

## Usage

```bash
# One-shot (exit 0 = slots free, 1 = none, 2 = error)
frontdesk-watcher "<booking-url>"

# Poll every 5 minutes and alert on new openings
frontdesk-watcher "<booking-url>" --watch --interval 300

# Quiet / JSON / custom notification command
frontdesk-watcher "<booking-url>" --watch --quiet
frontdesk-watcher "<booking-url>" --json
frontdesk-watcher "<booking-url>" --watch \
    --notify-command 'curl -d "Slot free: $FDW_DAYS" ntfy.sh/my-topic'
```

| Option | Description |
| --- | --- |
| `--watch` | Keep polling in a loop. |
| `--interval N` | Seconds between checks in watch mode (default: `300`). |
| `--quiet` | Only print on a hit or error. |
| `--json` | Machine-readable JSON output. |
| `--notify-command CMD` | Shell command run on a new opening (`FDW_COUNT`, `FDW_DAYS`, `FDW_URL`). |
| `--no-desktop-notify` | Disable the macOS/Linux desktop notification. |

## Tests

```bash
cargo test
```

The tests `include_str!` the shared HTML fixtures from `../tests/fixtures/`, so
the Rust and Python parsers are verified against the exact same input.

## Dependencies

- [`reqwest`](https://crates.io/crates/reqwest) (blocking, cookies, rustls-tls)
- [`regex`](https://crates.io/crates/regex)
- [`url`](https://crates.io/crates/url)
- [`clap`](https://crates.io/crates/clap)
- [`serde_json`](https://crates.io/crates/serde_json)

License: [MIT](../LICENSE).
