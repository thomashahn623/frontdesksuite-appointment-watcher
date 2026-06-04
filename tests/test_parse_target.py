"""Tests for URL -> Target parsing."""
import pytest

import frontdesk_watcher as w


def test_parse_wuppertal_timeselection_url():
    t = w.parse_target(
        "https://reservation.frontdesksuite.com/wuppertal/buergerbuero/"
        "ReserveTime/TimeSelection?pageId=PAGE&buttonId=BTN&culture=de"
    )
    assert t.base == "https://reservation.frontdesksuite.com"
    assert t.tenant_path == "/wuppertal/buergerbuero"
    assert t.page_id == "PAGE"
    assert t.button_id == "BTN"
    assert t.culture == "de"


def test_parse_handles_mixed_case_query_keys():
    # Some deployments use PageId / ButtonId / Culture casing.
    t = w.parse_target(
        "https://reservation.frontdesksuite.com/ottawa/client-service-centre/"
        "Home/Index?PageId=abc&ButtonId=def&Culture=en"
    )
    assert t.tenant_path == "/ottawa/client-service-centre"
    assert t.page_id == "abc"
    assert t.button_id == "def"
    assert t.culture == "en"


def test_culture_defaults_to_en_when_absent():
    t = w.parse_target(
        "https://reservation.frontdesksuite.com/x/y/ReserveTime/TimeSelection"
        "?pageId=a&buttonId=b"
    )
    assert t.culture == "en"


def test_landing_url_is_built_from_parts():
    t = w.parse_target(
        "https://reservation.frontdesksuite.com/wuppertal/buergerbuero/"
        "ReserveTime/TimeSelection?pageId=P&buttonId=B&culture=de"
    )
    assert t.landing_url == (
        "https://reservation.frontdesksuite.com/wuppertal/buergerbuero/"
        "Home/Index?pageId=P&culture=de"
    )


def test_missing_button_id_raises():
    with pytest.raises(ValueError):
        w.parse_target(
            "https://reservation.frontdesksuite.com/x/y/Home/Index?pageId=only"
        )


def test_missing_page_id_raises():
    with pytest.raises(ValueError):
        w.parse_target(
            "https://reservation.frontdesksuite.com/x/y/Home/Index?buttonId=only"
        )


def test_non_url_raises():
    with pytest.raises(ValueError):
        w.parse_target("not-a-url")
