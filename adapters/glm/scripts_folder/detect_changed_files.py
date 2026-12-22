#!/usr/bin/env python3
import subprocess
try:
    print(subprocess.check_output(["git", "status", "--short"], text=True))
except Exception as exc:
    print(f"Could not read git status: {exc}")
