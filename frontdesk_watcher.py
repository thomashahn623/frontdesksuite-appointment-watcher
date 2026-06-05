#!/usr/bin/env python3
"""
FrontDeskSuite Appointment Watcher
==================================

Watch a FrontDeskSuite booking page (used by many municipalities, e.g. the
City of Ottawa, the City of Wuppertal and others on
``reservation.frontdesksuite.com``) and get notified when appointment slots
become available for a given service/location.

There is no public JSON API, but the ``TimeSelection`` page renders the
available days directly in its HTML – each day is either marked as full or
exposes clickable time buttons that call a ``selectTime(...)`` handler. This
tool reproduces the booking flow to obtain a valid session and then parses that
HTML. Slot detection is locale-independent: it keys off the ``selectTime(``
buttons, not on translated strings.

Usage
-----
    # Copy the booking URL from your browser AFTER you picked the service
    # (the TimeSelection URL contains both pageId and buttonId).
    python3 frontdesk_watcher.py "https://reservation.frontdesksuite.com/<org>/<service>/ReserveTime/TimeSelection?pageId=...&buttonId=...&culture=en"

    # One-shot check (exit 0 = slots free, 1 = none, 2 = error):
    python3 frontdesk_watcher.py "<url>"

    # Poll every 5 minutes and notify on new openings:
    python3 frontdesk_watcher.py "<url>" --watch --interval 300

    # Machine-readable output:
    python3 frontdesk_watcher.py "<url>" --json

    # Run a custom command on a new opening (env: FDW_COUNT, FDW_DAYS, FDW_URL):
    python3 frontdesk_watcher.py "<url>" --watch --notify-command 'echo "$FDW_DAYS"'

On a new opening the watcher prints an alert, sends a desktop notification
(macOS / Linux, best effort) and optionally runs ``--notify-command``.

Requires: Python 3.8+ and ``requests``.
License: MIT.
"""

from __future__ import annotations

import argparse
import html as html_lib
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import time
from dataclasses import dataclass, field
from datetime import datetime
from typing import List, Optional
from urllib.parse import parse_qs, urlparse

import requests

__version__ = "0.2.0"

USER_AGENT = (
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 "
    "(KHTML, like Gecko) Chrome/124.0 Safari/537.36"
)

# ---------------------------------------------------------------------------
# Target description parsed from the booking URL
# ---------------------------------------------------------------------------


@dataclass
class Target:
    base: str          # e.g. https://reservation.frontdesksuite.com
    tenant_path: str   # e.g. /ottawa/client-service-centre
    page_id: str
    button_id: str
    culture: str = "en"

    @property
    def landing_url(self) -> str:
        return (
            f"{self.base}{self.tenant_path}/Home/Index"
            f"?pageId={self.page_id}&culture={self.culture}"
        )


def parse_target(url: str) -> Target:
    """Extract base host, tenant path, pageId, buttonId and culture from a URL."""
    u = urlparse(url)
    if not u.scheme or not u.netloc:
        raise ValueError(f"Not a valid URL: {url!r}")
    base = f"{u.scheme}://{u.netloc}"

    # The tenant path is everything before the FrontDeskSuite controller segment.
    path = u.path
    tenant_path = path
    for marker in ("/ReserveTime/", "/Home/", "/Appointment/"):
        idx = path.find(marker)
        if idx != -1:
            tenant_path = path[:idx]
            break
    tenant_path = tenant_path.rstrip("/")

    q = parse_qs(u.query)
    # Query keys in these URLs vary in casing (pageId / PageId / pageid).
    def pick(*names: str) -> Optional[str]:
        for k, v in q.items():
            if k.lower() in {n.lower() for n in names} and v:
                return v[0]
        return None

    page_id = pick("pageId")
    button_id = pick("buttonId")
    culture = pick("culture", "uiCulture") or "en"

    if not page_id or not button_id:
        raise ValueError(
            "URL must contain both pageId and buttonId query parameters.\n"
            "Tip: open the booking flow in your browser, pick the service/location,\n"
            "and copy the URL of the time-selection page (it contains both IDs)."
        )
    return Target(base=base, tenant_path=tenant_path, page_id=page_id,
                  button_id=button_id, culture=culture)


# ---------------------------------------------------------------------------
# HTTP flow
# ---------------------------------------------------------------------------


def fetch_timeselection_html(target: Target, timeout: int = 30) -> str:
    """Run the session handshake and return the rendered TimeSelection HTML."""
    s = requests.Session()
    s.headers.update({"User-Agent": USER_AGENT, "Accept-Language": "en,de;q=0.8"})

    # 1) Tenant root -> redirect to landing page, sets session cookies.
    s.get(f"{target.base}{target.tenant_path}/", timeout=timeout)

    # 2) Category / location page (part of the flow).
    s.get(
        f"{target.base}{target.tenant_path}/Home/Index",
        params={"pageId": target.page_id, "culture": target.culture},
        timeout=timeout,
    )

    # 3) Start the reservation -> redirects to the rendered TimeSelection page.
    r = s.get(
        f"{target.base}{target.tenant_path}/ReserveTime/StartReservation",
        params={
            "pageId": target.page_id,
            "buttonId": target.button_id,
            "culture": target.culture,
        },
        timeout=timeout,
        allow_redirects=True,
    )
    r.raise_for_status()
    return r.text


# ---------------------------------------------------------------------------
# Parsing (locale-independent)
# ---------------------------------------------------------------------------

# Isolate the day list so the global selectTime() function definition further
# down the page is never mistaken for an available slot.
_DATE_LIST_START_RE = re.compile(r'class="[^"]*date-list[^"]*"')
# A day block opens with class="date" or class="date one-queue" (but never
# "date-list" / "date-text"). The lookahead requires a quote or space right
# after "date" so the hyphenated helper classes are not split on.
_DAY_SPLIT_RE = re.compile(r'<div class="date(?=[" ])[^"]*">')
# Some tenants nest a per-location accordion inside each day (e.g. one block
# per city office). The bookable times then live one level *deeper* than the
# day, inside these location blocks.
_LOCATION_SPLIT_RE = re.compile(r'<div class="location[\s"]')
_HEADER_RE = re.compile(r'header-text[^>]*>(.*?)</span>', re.S)
# Visible time on a slot button: "08:30", "8:30", "8:30 AM", "8:30 a.m.".
_TIME_TEXT_RE = re.compile(r'>\s*(\d{1,2}:\d{2}(?:\s*[AaPp]\.?\s*[Mm]\.?)?)\s*<')
# Fallback: the 3rd argument of selectTime(queueId, categoryId, 'dateTime', 'hash').
# Some tenants quote that argument with single quotes, others with HTML-escaped
# double quotes (&quot;...&quot;); accept both.
_SELECTTIME_ARG_RE = re.compile(
    r"selectTime\([^,]*,[^,]*,\s*(?:'([^']*)'|&quot;(.*?)&quot;)", re.S
)


def _clean(s: str) -> str:
    return html_lib.unescape(re.sub(r"<[^>]+>", "", s)).strip()


def _extract_times(chunk: str) -> List[str]:
    """Visible HH:MM times in a chunk, falling back to selectTime() arguments."""
    times = _TIME_TEXT_RE.findall(chunk)
    if not times and "selectTime(" in chunk:
        times = [a or b for a, b in _SELECTTIME_ARG_RE.findall(chunk)]
        times = [_clean(t) for t in times]
    return [re.sub(r"\s+", " ", t).strip() for t in times]


@dataclass
class Location:
    name: str
    times: List[str] = field(default_factory=list)
    free: bool = False


@dataclass
class Day:
    title: str
    times: List[str] = field(default_factory=list)
    free: bool = False
    locations: List[Location] = field(default_factory=list)


def parse_days(page_html: str) -> List[Day]:
    """Parse the day blocks into a list of Day(title, times, free, locations).

    Handles two layouts:

    * one-queue   – the times (or "no times" marker) sit directly in the day.
    * multi-location – each day expands into one ``<div class="location">`` per
      site; the times live inside those, one level deeper.
    """
    # Bound the region to the date list to avoid the script section at the end.
    start_m = _DATE_LIST_START_RE.search(page_html)
    start = start_m.start() if start_m else 0
    # The list is followed by the antiforgery token / form close.
    end = page_html.find("__RequestVerificationToken", start)
    if end == -1:
        end = page_html.find("</form>", start)
    region = page_html[start: end if end != -1 else len(page_html)]

    segments = _DAY_SPLIT_RE.split(region)[1:]  # drop preamble before first day
    days: List[Day] = []
    for seg in segments:
        hm = _HEADER_RE.search(seg)
        if not hm:
            continue
        title = _clean(hm.group(1))
        if not title:
            continue

        loc_chunks = _LOCATION_SPLIT_RE.split(seg)
        if len(loc_chunks) > 1:
            # multi-location: the first chunk is the day header, the rest are sites.
            locations: List[Location] = []
            for chunk in loc_chunks[1:]:
                lm = _HEADER_RE.search(chunk)
                if not lm:
                    continue
                name = _clean(lm.group(1))
                if not name:
                    continue
                lfree = "selectTime(" in chunk
                locations.append(
                    Location(name=name, times=_extract_times(chunk), free=lfree)
                )
            free = any(loc.free for loc in locations)
            times = [t for loc in locations if loc.free for t in loc.times]
            days.append(Day(title=title, times=times, free=free, locations=locations))
        else:
            # one-queue: times sit directly in the day block.
            has_buttons = "selectTime(" in seg
            days.append(Day(title=title, times=_extract_times(seg), free=has_buttons))
    return days


def looks_like_flowstate_error(page_html: str) -> bool:
    return ("FlowState" in page_html) or ("session" in page_html.lower()
                                          and "expired" in page_html.lower())


# ---------------------------------------------------------------------------
# Notifications
# ---------------------------------------------------------------------------


def desktop_notify(title: str, message: str) -> None:
    """Best-effort desktop notification on macOS or Linux."""
    msg = message.replace('"', "'")
    ttl = title.replace('"', "'")
    try:
        if platform.system() == "Darwin" and shutil.which("osascript"):
            subprocess.run(
                ["osascript", "-e",
                 f'display notification "{msg}" with title "{ttl}" sound name "Glass"'],
                check=False, timeout=10,
            )
        elif shutil.which("notify-send"):
            subprocess.run(["notify-send", ttl, msg], check=False, timeout=10)
    except Exception:
        pass


def run_notify_command(command: str, days: List[Day], url: str) -> None:
    env = dict(os.environ)
    env["FDW_COUNT"] = str(len(days))
    env["FDW_DAYS"] = "; ".join(_format_day(d) for d in days)
    env["FDW_URL"] = url
    try:
        subprocess.run(command, shell=True, env=env, check=False, timeout=30)
    except Exception as e:
        print(f"notify-command failed: {e}", file=sys.stderr)


# ---------------------------------------------------------------------------
# Checks
# ---------------------------------------------------------------------------


@dataclass
class CheckResult:
    ok: bool
    total_days: int = 0
    free_days: List[Day] = field(default_factory=list)
    error: Optional[str] = None


def _apply_location_filter(day: Day, needle: str) -> Optional[Day]:
    """Restrict a day to locations whose name contains ``needle`` (case-insensitive).

    Returns a new Day with only the matching free locations, or None if nothing
    matches. Days without a location accordion only match if the filter is empty.
    """
    if not day.locations:
        return None  # a filter was requested but this day has no named locations
    keep = [loc for loc in day.locations if loc.free and needle.lower() in loc.name.lower()]
    if not keep:
        return None
    times = [t for loc in keep for t in loc.times]
    return Day(title=day.title, times=times, free=True, locations=keep)


def check_once(target: Target, location_filter: Optional[str] = None) -> CheckResult:
    try:
        page = fetch_timeselection_html(target)
    except Exception as e:
        return CheckResult(ok=False, error=str(e))
    if looks_like_flowstate_error(page) and "date-list" not in page:
        return CheckResult(ok=False, error="FlowState/session error – flow could not be started")
    days = parse_days(page)
    free = [d for d in days if d.free]
    if location_filter:
        free = [fd for fd in (_apply_location_filter(d, location_filter) for d in free) if fd]
    return CheckResult(ok=True, total_days=len(days), free_days=free)


def print_result(res: CheckResult, as_json: bool, quiet: bool) -> None:
    stamp = datetime.now().strftime("%Y-%m-%d %H:%M:%S")
    if as_json:
        print(json.dumps({
            "time": stamp,
            "ok": res.ok,
            "error": res.error,
            "total_days": res.total_days,
            "free_days": [
                {
                    "title": d.title,
                    "times": d.times,
                    "locations": [
                        {"name": loc.name, "times": loc.times}
                        for loc in d.locations if loc.free
                    ],
                }
                for d in res.free_days
            ],
        }, ensure_ascii=False))
        return
    if not res.ok:
        print(f"[{stamp}] Error: {res.error}", file=sys.stderr)
        return
    if quiet and not res.free_days:
        return
    print(f"[{stamp}] checked {res.total_days} day(s), "
          f"{len(res.free_days)} with free slots.")
    for d in res.free_days:
        free_locs = [loc for loc in d.locations if loc.free]
        if free_locs:
            for loc in free_locs:
                times = ", ".join(loc.times) if loc.times else "(times available)"
                print(f"    ✅ {d.title} – {loc.name}: {times}")
        else:
            times = ", ".join(d.times) if d.times else "(times available)"
            print(f"    ✅ {d.title}: {times}")
    if not res.free_days and not quiet:
        print("    No free slots.")


def _format_day(d: Day) -> str:
    """Human-readable one-line summary of a free day, with locations if present."""
    free_locs = [loc for loc in d.locations if loc.free]
    if free_locs:
        return "; ".join(
            f"{d.title} – {loc.name} ({', '.join(loc.times) if loc.times else '?'})"
            for loc in free_locs
        )
    return f"{d.title} ({', '.join(d.times) if d.times else '?'})"


def _signature(free_days: List[Day]) -> tuple:
    """A stable key over (day, location) so a new site opening re-alerts."""
    parts = []
    for d in free_days:
        free_locs = [loc.name for loc in d.locations if loc.free]
        if free_locs:
            parts.extend((d.title, name) for name in free_locs)
        else:
            parts.append((d.title, ""))
    return tuple(sorted(parts))


def watch(target: Target, interval: int, quiet: bool, as_json: bool,
          notify_command: Optional[str], desktop: bool,
          location_filter: Optional[str] = None) -> None:
    if not as_json:
        print(f"Watching every {interval}s. Stop with Ctrl+C.\n"
              f"Booking page: {target.landing_url}\n")
    last_signature: Optional[tuple] = None
    while True:
        res = check_once(target, location_filter=location_filter)
        print_result(res, as_json, quiet)
        if res.ok and res.free_days:
            signature = _signature(res.free_days)
            if signature != last_signature:  # only alert on a *new* opening
                last_signature = signature
                summary = "; ".join(_format_day(d) for d in res.free_days)
                if not as_json:
                    bar = "=" * 60
                    print(f"\n{bar}\n\U0001F6A8 FREE SLOTS FOUND!\n{summary}\n"
                          f"Book now: {target.landing_url}\n{bar}\n")
                if desktop:
                    desktop_notify("Appointment slot free!",
                                   f"{len(res.free_days)} day(s) free - {res.free_days[0].title}")
                if notify_command:
                    run_notify_command(notify_command, res.free_days, target.landing_url)
        elif res.ok:
            last_signature = None  # reset so the next opening alerts again
        try:
            time.sleep(interval)
        except KeyboardInterrupt:
            if not as_json:
                print("\nStopped.")
            return


def main(argv: Optional[List[str]] = None) -> int:
    ap = argparse.ArgumentParser(
        description="Watch a FrontDeskSuite booking page for available appointment slots.",
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    ap.add_argument("--version", action="version",
                    version=f"%(prog)s {__version__}")
    ap.add_argument("url", help="Booking URL containing pageId and buttonId "
                                "(copy it from the time-selection page in your browser)")
    ap.add_argument("--watch", action="store_true", help="keep polling in a loop")
    ap.add_argument("--interval", type=int, default=300,
                    help="seconds between checks in --watch mode (default: 300)")
    ap.add_argument("--quiet", action="store_true",
                    help="only print on a hit or error (useful for cron)")
    ap.add_argument("--json", action="store_true", help="machine-readable JSON output")
    ap.add_argument("--notify-command", metavar="CMD",
                    help="shell command to run on a new opening "
                         "(env: FDW_COUNT, FDW_DAYS, FDW_URL)")
    ap.add_argument("--no-desktop-notify", action="store_true",
                    help="disable macOS/Linux desktop notifications")
    ap.add_argument("--location", metavar="SUBSTR",
                    help="only report locations whose name contains this text "
                         "(case-insensitive; for tenants with a per-site accordion)")
    args = ap.parse_args(argv)

    try:
        target = parse_target(args.url)
    except ValueError as e:
        print(f"Error: {e}", file=sys.stderr)
        return 2

    if args.watch:
        watch(target, args.interval, args.quiet, args.json,
              args.notify_command, desktop=not args.no_desktop_notify,
              location_filter=args.location)
        return 0

    res = check_once(target, location_filter=args.location)
    print_result(res, args.json, args.quiet)
    if not res.ok:
        return 2
    return 0 if res.free_days else 1


if __name__ == "__main__":
    sys.exit(main())
