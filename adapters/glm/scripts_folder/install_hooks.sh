#!/bin/sh
# Install workflow-kit git hooks into the current repository.
# Uses core.hooksPath so the hook lives in version control (.githooks/).
set -e

ROOT="$(git rev-parse --show-toplevel)"
SRC="$(cd "$(dirname "$0")" && pwd)/hooks"

mkdir -p "$ROOT/.githooks"
cp "$SRC/pre-commit" "$ROOT/.githooks/pre-commit"
chmod +x "$ROOT/.githooks/pre-commit"

git -C "$ROOT" config core.hooksPath .githooks

echo "✔ Installed pre-commit hook (core.hooksPath=.githooks)."
echo "  It runs secret_scan.py on staged changes before each commit."
echo "  Commit .githooks/ so the team shares the hook."
