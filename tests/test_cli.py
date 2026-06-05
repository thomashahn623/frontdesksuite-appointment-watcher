"""Tests for the CLI entry point and its exit codes."""
import json

import pytest

import frontdesk_watcher as w


def patch_fetch(monkeypatch, html):
    monkeypatch.setattr(w, "fetch_timeselection_html", lambda target, **k: html)


URL = ("https://reservation.frontdesksuite.com/x/y/"
       "ReserveTime/TimeSelection?pageId=P&buttonId=B&culture=de")


def test_exit_code_1_when_nothing_free(monkeypatch, all_booked_html):
    patch_fetch(monkeypatch, all_booked_html)
    assert w.main([URL]) == 1


def test_exit_code_0_when_slots_free(monkeypatch, one_free_html):
    patch_fetch(monkeypatch, one_free_html)
    assert w.main([URL]) == 0


def test_exit_code_2_on_bad_url():
    assert w.main(["not-a-url"]) == 2


def test_json_output_lists_free_days(monkeypatch, one_free_html, capsys):
    patch_fetch(monkeypatch, one_free_html)
    w.main([URL, "--json"])
    out = capsys.readouterr().out.strip()
    data = json.loads(out)
    assert data["ok"] is True
    assert data["total_days"] == 3
    assert len(data["free_days"]) == 1
    assert data["free_days"][0]["title"] == "Monday, June 8, 2026"


def test_quiet_suppresses_output_when_nothing_free(monkeypatch, all_booked_html, capsys):
    patch_fetch(monkeypatch, all_booked_html)
    rc = w.main([URL, "--quiet"])
    out = capsys.readouterr().out
    assert rc == 1
    assert out.strip() == ""


def test_json_output_includes_locations(monkeypatch, multi_location_html, capsys):
    patch_fetch(monkeypatch, multi_location_html)
    w.main([URL, "--json"])
    data = json.loads(capsys.readouterr().out.strip())
    assert len(data["free_days"]) == 1
    locs = data["free_days"][0]["locations"]
    assert [loc["name"] for loc in locs] == [
        "Bürgerbüro Langerfeld. Schwelmer Str. 15, 42389 Wuppertal"
    ]
    assert locs[0]["times"] == ["08:45", "09:05"]


def test_location_filter_keeps_matching_site(monkeypatch, multi_location_html):
    patch_fetch(monkeypatch, multi_location_html)
    assert w.main([URL, "--location", "langerfeld"]) == 0


def test_location_filter_drops_when_only_full_site_matches(monkeypatch, multi_location_html):
    patch_fetch(monkeypatch, multi_location_html)
    # Vohwinkel exists but is fully booked -> exit code 1 (nothing free).
    assert w.main([URL, "--location", "vohwinkel"]) == 1
