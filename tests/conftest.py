"""Shared pytest fixtures and path setup."""
import sys
from pathlib import Path

import pytest

# Make the top-level module importable without installing the package.
ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

FIXTURES = Path(__file__).resolve().parent / "fixtures"


def load_fixture(name: str) -> str:
    return (FIXTURES / name).read_text(encoding="utf-8")


@pytest.fixture
def all_booked_html() -> str:
    return load_fixture("all_booked.html")


@pytest.fixture
def one_free_html() -> str:
    return load_fixture("one_free.html")


@pytest.fixture
def flowstate_html() -> str:
    return load_fixture("flowstate_error.html")


@pytest.fixture
def multi_location_html() -> str:
    return load_fixture("multi_location.html")
