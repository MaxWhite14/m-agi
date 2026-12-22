#!/usr/bin/env python3
from pathlib import Path
import json
ROOT = Path.cwd()
signals = {
  "node": ["package.json"], "typescript": ["tsconfig.json"],
  "python": ["pyproject.toml", "requirements.txt"], "go": ["go.mod"],
  "rust": ["Cargo.toml"], "docker": ["Dockerfile", "docker-compose.yml", "compose.yml"]
}
print(json.dumps({k: any((ROOT/f).exists() for f in fs) for k, fs in signals.items()}, indent=2))
