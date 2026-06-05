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

### Two day layouts (single vs. multiple locations)

FrontDeskSuite renders the day list in one of two shapes, and the watcher
handles both:

- **Single queue** — the times (or a *"no times"* note) sit directly inside each
  day block. Output is one line per free day.
- **Per-location accordion** — some services group several offices under one
  booking flow. Each day then expands into one block **per location**, and the
  bookable times live **one level deeper**, inside the location. The watcher
  parses that nested level, so a day where only *one* office has a slot is still
  detected. Use `--location <text>` to only report offices whose name matches
  (e.g. `--location vohwinkel`).

## Installation

```bash
git clone https://github.com/thomashahn623/frontdesksuite-appointment-watcher.git
cd frontdesksuite-appointment-watcher
pip install -r requirements.txt   # just `requests`
```

Requires Python 3.8+.

## Getting your booking URL

The tool needs exactly **one** thing: the URL of the page that shows you the
**list of days / time slots** for the service you want. That URL contains a
`pageId` and a `buttonId` — and those two IDs are all the watcher needs.

### Step by step

1. Open your city's FrontDeskSuite booking portal in a normal browser. It lives
   at `https://reservation.frontdesksuite.com/<org>/<service>/`. (Cities usually
   link to it from their website as *"Termin online buchen" / "book an
   appointment"*.)
2. Click through the menus — service category, then location, then the concrete
   service — until the page shows you a **list of dates** with either time
   buttons or a *"No available times / Keine freien Termine"* note next to each
   day.
3. **Copy the full URL from your browser's address bar** on that page. It looks
   like this and already contains both IDs:

   ```
   https://reservation.frontdesksuite.com/<org>/<service>/ReserveTime/TimeSelection?pageId=...&buttonId=...&culture=en
   ```

4. Pass that URL (in quotes) as the argument to the tool. Done.

> Tip: if the address bar doesn't update, right-click the location/service
> button that leads to the day list and choose *"Copy link address"* — that link
> is the `StartReservation?pageId=...&buttonId=...` URL and works just as well.

### Worked example — City of Wuppertal (Bürgerbüro)

1. Start page: <https://reservation.frontdesksuite.com/wuppertal/buergerbuero/>
2. Pick the service, then on *"Standortauswahl"* pick your location. You land on
   the day list (*"Freitag, 5. Juni 2026 — Keine freien Termine …"*).
3. The address bar now reads (this is a real example):

   ```
   https://reservation.frontdesksuite.com/wuppertal/buergerbuero/ReserveTime/TimeSelection?pageId=bf0bb16a-b6bf-447f-9fc3-d84d88717193&buttonId=19a21765-ae21-4931-8bc5-6423cfbb9172&culture=de
   ```

4. Run the watcher with that URL:

   ```bash
   python3 frontdesk_watcher.py "https://reservation.frontdesksuite.com/wuppertal/buergerbuero/ReserveTime/TimeSelection?pageId=bf0bb16a-b6bf-447f-9fc3-d84d88717193&buttonId=19a21765-ae21-4931-8bc5-6423cfbb9172&culture=de" --watch
   ```

Different service or city? Just repeat steps 1–3 for that flow and use the URL
you end up on. The `pageId`/`buttonId` change per service+location; everything
else stays the same.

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
| `--location SUBSTR` | Only report locations whose name contains this text (case-insensitive). For services with a per-location accordion. |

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

For a service with a per-location accordion, the office name is shown per day:

```
[2026-06-11 10:00:31] checked 15 day(s), 1 with free slots.
    ✅ Donnerstag, 11. Juni 2026 – Bürgerbüro Langerfeld: 08:45, 08:50, 09:05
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
pytest                      # 29 tests

# Rust
cd rust && cargo test       # 16 tests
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

## Changelog

See [CHANGELOG.md](CHANGELOG.md) for the release history.

## License

[MIT](LICENSE) © 2026 Thomas Hahn
