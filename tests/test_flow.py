"""Tests for the HTTP flow and check_once, with the network fully mocked."""
import pytest

import frontdesk_watcher as w


class FakeResponse:
    def __init__(self, text="", status=200):
        self.text = text
        self.status_code = status

    def raise_for_status(self):
        if self.status_code >= 400:
            raise w.requests.HTTPError(f"status {self.status_code}")


def make_session_get(timeselection_html, calls):
    """Return a fake Session.get that records calls and serves the flow."""
    def fake_get(self, url, **kwargs):
        calls.append(url)
        if url.endswith("/ReserveTime/StartReservation"):
            return FakeResponse(timeselection_html)
        return FakeResponse("")  # root + Home/Index just establish the session
    return fake_get


def test_fetch_runs_the_three_step_flow(monkeypatch, all_booked_html):
    calls = []
    monkeypatch.setattr(w.requests.Session, "get",
                        make_session_get(all_booked_html, calls))
    target = w.parse_target(
        "https://reservation.frontdesksuite.com/wuppertal/buergerbuero/"
        "ReserveTime/TimeSelection?pageId=P&buttonId=B&culture=de"
    )
    html = w.fetch_timeselection_html(target)
    assert "date-list" in html
    # Three requests: tenant root, Home/Index, StartReservation.
    assert len(calls) == 3
    assert calls[0].endswith("/wuppertal/buergerbuero/")
    assert "/Home/Index" in calls[1]
    assert calls[2].endswith("/ReserveTime/StartReservation")


def test_check_once_all_booked(monkeypatch, all_booked_html):
    monkeypatch.setattr(w.requests.Session, "get",
                        make_session_get(all_booked_html, []))
    target = w.parse_target(
        "https://reservation.frontdesksuite.com/x/y/"
        "ReserveTime/TimeSelection?pageId=P&buttonId=B&culture=de"
    )
    res = w.check_once(target)
    assert res.ok is True
    assert res.total_days == 3
    assert res.free_days == []


def test_check_once_one_free(monkeypatch, one_free_html):
    monkeypatch.setattr(w.requests.Session, "get",
                        make_session_get(one_free_html, []))
    target = w.parse_target(
        "https://reservation.frontdesksuite.com/x/y/"
        "ReserveTime/TimeSelection?pageId=P&buttonId=B&culture=en"
    )
    res = w.check_once(target)
    assert res.ok is True
    assert res.total_days == 3
    assert len(res.free_days) == 1
    assert res.free_days[0].times == ["8:30 AM", "9:00 AM", "1:15 PM"]


def test_check_once_flowstate_error(monkeypatch, flowstate_html):
    monkeypatch.setattr(w.requests.Session, "get",
                        make_session_get(flowstate_html, []))
    target = w.parse_target(
        "https://reservation.frontdesksuite.com/x/y/"
        "ReserveTime/TimeSelection?pageId=P&buttonId=B"
    )
    res = w.check_once(target)
    assert res.ok is False
    assert "FlowState" in (res.error or "")


def test_check_once_network_error(monkeypatch):
    def boom(self, url, **kwargs):
        raise w.requests.ConnectionError("offline")
    monkeypatch.setattr(w.requests.Session, "get", boom)
    target = w.parse_target(
        "https://reservation.frontdesksuite.com/x/y/"
        "ReserveTime/TimeSelection?pageId=P&buttonId=B"
    )
    res = w.check_once(target)
    assert res.ok is False
    assert "offline" in (res.error or "")
