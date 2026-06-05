"""Tests for the HTML day-list parser (locale-independent slot detection)."""
import frontdesk_watcher as w


def test_all_booked_yields_no_free_days(all_booked_html):
    days = w.parse_days(all_booked_html)
    assert len(days) == 3
    assert all(not d.free for d in days)
    assert all(d.times == [] for d in days)


def test_global_selecttime_definition_does_not_create_false_positive(all_booked_html):
    # The fixture contains a `function selectTime(...)` definition after the
    # day list. The last day must still be detected as booked.
    days = w.parse_days(all_booked_html)
    assert days[-1].title == "Dienstag, 9. Juni 2026"
    assert days[-1].free is False


def test_one_free_day_is_detected_with_times(one_free_html):
    days = w.parse_days(one_free_html)
    assert len(days) == 3
    free = [d for d in days if d.free]
    assert len(free) == 1
    d = free[0]
    assert d.title == "Monday, June 8, 2026"
    assert d.times == ["8:30 AM", "9:00 AM", "1:15 PM"]


def test_booked_days_around_a_free_day_stay_booked(one_free_html):
    days = w.parse_days(one_free_html)
    titles_free = {d.title for d in days if d.free}
    assert "Friday, June 5, 2026" not in titles_free
    assert "Tuesday, June 9, 2026" not in titles_free


def test_empty_html_yields_no_days():
    assert w.parse_days("<html><body>nothing here</body></html>") == []


# --- multi-location layout (per-site accordion nested inside each day) ---------

def test_multi_location_finds_slot_one_level_deeper(multi_location_html):
    days = w.parse_days(multi_location_html)
    assert len(days) == 3  # Mon (booked), Thu (one site free), Fri (booked)
    free = [d for d in days if d.free]
    assert len(free) == 1
    d = free[0]
    assert d.title == "Donnerstag, 11. Juni 2026"
    # The day is free because exactly one of its locations has slots.
    free_locs = [loc for loc in d.locations if loc.free]
    assert [loc.name for loc in free_locs] == [
        "Bürgerbüro Langerfeld. Schwelmer Str. 15, 42389 Wuppertal"
    ]
    assert free_locs[0].times == ["08:45", "09:05"]


def test_multi_location_full_sites_stay_booked(multi_location_html):
    days = w.parse_days(multi_location_html)
    thu = next(d for d in days if d.title.startswith("Donnerstag"))
    booked = {loc.name for loc in thu.locations if not loc.free}
    assert any("Vohwinkel" in n for n in booked)
    assert any("Ronsdorf" in n for n in booked)


def test_multi_location_booked_days_have_no_locations(multi_location_html):
    days = w.parse_days(multi_location_html)
    mon = next(d for d in days if d.title.startswith("Montag"))
    assert mon.free is False
    assert mon.locations == []
    assert mon.times == []


def test_flowstate_detection(flowstate_html, all_booked_html):
    assert w.looks_like_flowstate_error(flowstate_html) is True
    assert w.looks_like_flowstate_error(all_booked_html) is False
