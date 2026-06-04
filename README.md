# FrontDeskSuite Appointment Watcher

A tiny, dependency-light Python tool that watches a **FrontDeskSuite** online
booking page and tells you when appointment slots open up for a given
service/location.

FrontDeskSuite (hosted on `reservation.frontdesksuite.com`) is the reservation
system used by many municipalities and public offices — for example the City of
Ottawa and several German *Bürgerbüro* / *Bürgerservice* offices. Slots are
often booked out for weeks, and the site has no notification feature and no
public API. This watcher polls the page for you and alerts you the moment
something frees up.

> **Read-only & polite.** The tool only reads the public booking page. It does
> **not** book anything for you — when a slot appears, you open the link and book
> it yourself. Please use a sensible polling interval (≥ a few minutes) so you
> don't hammer the server.

## How it works

There is no JSON API, but the `TimeSelection` page renders the available days
straight into its HTML: each day is either marked as full or exposes clickable
time buttons that call a `selectTime(...)` handler. Opening that page directly
fails with a *“session expired / FlowState”* error, so the tool reproduces the
booking flow to get a valid session first:

1. `GET /<org>/<service>/` → redirect to the landing page, sets session cookies
2. `GET …/Home/Index?pageId=…` → category/location page (part of the flow)
3. `GET …/ReserveTime/StartReservation?pageId=…&buttonId=…` → rendered `TimeSelection`
4. Parse the day blocks → free days + times

Slot detection is **locale-independent**: it keys off the `selectTime(` buttons,
not on translated strings, so it works for `culture=en`, `culture=de`, etc.

## Installation

```bash
git clone https://github.com/thomashahn623/frontdesksuite-appointment-watcher.git
cd frontdesksuite-appointment-watcher
pip install -r requirements.txt   # just `requests`
```

Requires Python 3.8+.

## Getting your booking URL

1. Open the booking site for your office and click through to the point where it
   shows you the **list of days / time selection** for the service you want.
2. Copy the URL from your browser's address bar. It must contain both a
   `pageId` and a `buttonId` query parameter, e.g.:

   ```
   https://reservation.frontdesksuite.com/<org>/<service>/ReserveTime/TimeSelection?pageId=...&buttonId=...&culture=en
   ```

That URL is the only argument the tool needs.

## Usage

```bash
# One-shot check (exit code 0 = slots free, 1 = none free, 2 = error)
python3 frontdesk_watcher.py "<booking-url>"

# Poll every 5 minutes and alert on new openings
python3 frontdesk_watcher.py "<booking-url>" --watch --interval 300

# Quiet mode: only print on a hit or error (great for cron)
python3 frontdesk_watcher.py "<booking-url>" --watch --quiet

# Machine-readable output
python3 frontdesk_watcher.py "<booking-url>" --json

# Run any command on a new opening (e.g. send a push via ntfy/Telegram)
python3 frontdesk_watcher.py "<booking-url>" --watch \
    --notify-command 'curl -d "Slot free: $FDW_DAYS" ntfy.sh/my-topic'
```

### Options

| Option | Description |
| --- | --- |
| `--watch` | Keep polling in a loop instead of checking once. |
| `--interval N` | Seconds between checks in watch mode (default: `300`). |
| `--quiet` | Only print on a hit or error — handy for cron jobs. |
| `--json` | Emit machine-readable JSON per check. |
| `--notify-command CMD` | Shell command run on a *new* opening. Environment: `FDW_COUNT`, `FDW_DAYS`, `FDW_URL`. |
| `--no-desktop-notify` | Disable the macOS/Linux desktop notification. |

On a new opening the watcher prints an alert banner, sends a best-effort desktop
notification (macOS `osascript` / Linux `notify-send`) and runs your
`--notify-command` if given. It only re-alerts when the set of free days
*changes*, so a slot that stays open won't spam you every cycle.

## Examples

### Example output

```
[2026-06-08 09:12:44] checked 15 day(s), 1 with free slots.
    ✅ Monday, June 8, 2026: 08:30, 09:00, 11:15

============================================================
🚨 FREE SLOTS FOUND!
Monday, June 8, 2026 (08:30, 09:00, 11:15)
Book now: https://reservation.frontdesksuite.com/<org>/<service>/Home/Index?pageId=...&culture=en
============================================================
```

### Run it in the background (Linux, systemd)

`~/.config/systemd/user/frontdesk-watcher.service`:

```ini
[Unit]
Description=FrontDeskSuite appointment watcher

[Service]
ExecStart=/usr/bin/python3 /path/to/frontdesk_watcher.py "<booking-url>" --watch --interval 300 --quiet
Restart=always

[Install]
WantedBy=default.target
```

```bash
systemctl --user enable --now frontdesk-watcher.service
```

### Run it on a schedule (cron, quiet mode)

```cron
*/5 * * * * /usr/bin/python3 /path/to/frontdesk_watcher.py "<booking-url>" --quiet --notify-command 'notify-send "Slot free" "$FDW_DAYS"'
```

## Rust port

A native Rust implementation with identical behaviour and CLI lives in
[`rust/`](rust/). It has no Python runtime dependency and builds to a single
static-ish binary.

```bash
cd rust
cargo build --release
./target/release/frontdesk-watcher "<booking-url>" --watch --interval 300
```

Both versions parse the same HTML fixtures, so they stay behaviourally in sync.
See [rust/README.md](rust/README.md) for details.

## Development & tests

The Python parser, URL handling, HTTP flow (mocked) and CLI exit codes are
covered by a pytest suite; the Rust port runs the same fixtures through
`cargo test`.

```bash
# Python
pip install -r requirements-dev.txt
pytest                      # 23 tests

# Rust
cd rust && cargo test       # 12 tests
```

Both suites run in CI on every push (see
[.github/workflows/ci.yml](.github/workflows/ci.yml)).

## Notes & limitations

- The tool follows the standard FrontDeskSuite flow. Some services add an extra
  step (e.g. choosing the number of people) before the time selection; those may
  need adapting in `fetch_timeselection_html`.
- It parses HTML, so a major redesign of FrontDeskSuite could break the parser.
  The selectors are deliberately minimal to stay robust.
- Be a good citizen: keep intervals reasonable and don't run many watchers at
  once against the same office.

## License

[MIT](LICENSE) © 2026 Thomas Hahn
