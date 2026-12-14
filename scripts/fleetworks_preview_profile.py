"""Locate a checkout family's private macOS Quick Start profile."""

import hashlib
import os
from pathlib import Path


def default_quick_start_profile(repository: Path) -> Path:
    """Return the profile for the canonical main checkout path."""
    checkout_id = hashlib.sha256(os.fsencode(repository)).hexdigest()[:16]
    return Path.home() / "Library" / "Application Support" / "Fleetworks" / "Quick Start" / checkout_id
