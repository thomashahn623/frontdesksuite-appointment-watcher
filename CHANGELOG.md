# Changelog

All notable changes to this project are documented here.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.2.0] - 2026-06-05

### Added
- Support for the **per-location accordion** layout: some FrontDeskSuite
  services group several offices under one booking flow, where each day expands
  into one block per location and the bookable times live one level deeper.
  These are now parsed, so a day where only a single office has a free slot is
  detected. Each free day reports the matching office name in the console, JSON
  and notification output.
- `--location SUBSTR` option to report only offices whose name contains the
  given text (case-insensitive).
- `--version` flag (both the Python tool and the Rust port).

### Fixed
- The parser previously only inspected single-queue day blocks and missed slots
  that were free in just one office of a multi-location service (reported by
  Jean Patrick).
- `selectTime`'s date-time argument is now read whether it is wrapped in single
  quotes or HTML-escaped double quotes (`&quot;...&quot;`).

### Changed
- CI actions bumped to `actions/checkout@v6` and `actions/setup-python@v6`
  (Node 20 → Node 24, resolving the runner deprecation warnings).
- Test suites expanded: Python 23 → 29, Rust 12 → 16, sharing a new
  `multi_location.html` fixture.

## [0.1.0] - 2026-06-04

### Added
- Initial release: watch a FrontDeskSuite booking page and get notified when
  appointment slots open up.
- Locale-independent slot detection (keys off `selectTime(` buttons).
- `--watch`, `--interval`, `--quiet`, `--json`, `--notify-command` and
  `--no-desktop-notify` options.
- Native Rust port under `rust/` with identical behaviour and CLI, sharing the
  same HTML test fixtures.
- pytest and `cargo test` suites, run in CI on every push.

[0.2.0]: https://github.com/thomashahn623/frontdesksuite-appointment-watcher/releases/tag/v0.2.0
[0.1.0]: https://github.com/thomashahn623/frontdesksuite-appointment-watcher/releases/tag/v0.1.0
