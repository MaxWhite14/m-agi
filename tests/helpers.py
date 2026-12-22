"""Shared test helpers: load kit scripts as modules from their file paths."""
import importlib.util
import sys
from pathlib import Path

# keep scripts/security free of __pycache__ (script content-parity hygiene)
sys.dont_write_bytecode = True

KIT_ROOT = Path(__file__).resolve().parent.parent
CLAUDE_SCRIPTS = KIT_ROOT / "scripts" / "security"
CLAUDE_SETTINGS = KIT_ROOT / "adapters" / "claude_code" / "settings_folder"


def load_module(path, name):
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    sys.modules[name] = mod
    spec.loader.exec_module(mod)
    return mod
