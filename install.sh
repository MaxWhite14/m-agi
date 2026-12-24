#!/usr/bin/env bash
set -euo pipefail

# Bootstrap installer for m-agi (macOS + Linux).
# Clones or updates the repo, ensures C + Rust toolchains, builds the native
# release binary, links ~/.local/bin/m-agi, and verifies PATH.

M_AGI_REPO="${M_AGI_REPO:-https://github.com/MaxWhite14/m-agi.git}"
M_AGI_DIR="${M_AGI_DIR:-}"
M_AGI_BIN_DIR="${M_AGI_BIN_DIR:-$HOME/.local/bin}"
M_AGI_SKIP_UPDATE="${M_AGI_SKIP_UPDATE:-0}"

die() {
    echo "Error: $*" >&2
    exit 1
}

detect_local_checkout() {
    local src="${BASH_SOURCE[0]:-}"
    if [ -n "$src" ] && [ -f "$src" ]; then
        local dir
        dir="$(cd "$(dirname "$src")" && pwd)"
        if [ -f "$dir/Cargo.toml" ] && [ -f "$dir/bin/m-agi" ]; then
            printf '%s\n' "$dir"
            return 0
        fi
    fi
    return 1
}

sync_repo() {
    local target="$1"
    if [ ! -f "$target/Cargo.toml" ]; then
        command -v git >/dev/null 2>&1 || die "git is required to clone $M_AGI_REPO. Install git and re-run."
        echo "Cloning m-agi into $target..."
        mkdir -p "$(dirname "$target")"
        git clone "$M_AGI_REPO" "$target"
    elif [ -d "$target/.git" ] && [ "$M_AGI_SKIP_UPDATE" != "1" ]; then
        if ! command -v git >/dev/null 2>&1; then
            echo "Warning: git not found; skipping update and building local checkout." >&2
            return 0
        fi
        if git -C "$target" diff --quiet && git -C "$target" diff --cached --quiet; then
            echo "Updating m-agi checkout in $target..."
            git -C "$target" pull --ff-only || echo "Warning: git pull skipped; continuing with local checkout." >&2
        else
            echo "Note: local changes detected in $target; skipping git pull and building local checkout."
        fi
    fi
}

check_c_toolchain() {
    local os
    os="$(uname -s)"
    case "$os" in
        Darwin)
            if command -v xcode-select >/dev/null 2>&1 && ! xcode-select -p >/dev/null 2>&1; then
                die "Xcode Command Line Tools are required to compile m-agi. Run: xcode-select --install, then re-run install.sh."
            fi
            if ! command -v cc >/dev/null 2>&1 && ! command -v clang >/dev/null 2>&1; then
                die "C compiler (cc/clang) not found. Run: xcode-select --install, then re-run install.sh."
            fi
            ;;
        Linux)
            if ! command -v cc >/dev/null 2>&1 && ! command -v gcc >/dev/null 2>&1 && ! command -v clang >/dev/null 2>&1; then
                die "C compiler not found (required by bundled SQLite). Install one (e.g. sudo apt install build-essential or sudo dnf install gcc) and re-run install.sh."
            fi
            ;;
        *)
            if ! command -v cc >/dev/null 2>&1 && ! command -v gcc >/dev/null 2>&1 && ! command -v clang >/dev/null 2>&1; then
                die "C compiler (cc/gcc/clang) not found. Install a C toolchain and re-run install.sh."
            fi
            ;;
    esac
}

load_cargo_env() {
    if [ -f "$HOME/.cargo/env" ]; then
        # shellcheck disable=SC1091
        . "$HOME/.cargo/env"
    fi
    if [ -d "$HOME/.cargo/bin" ]; then
        case ":$PATH:" in
            *":$HOME/.cargo/bin:"*) ;;
            *) PATH="$HOME/.cargo/bin:$PATH"; export PATH ;;
        esac
    fi
}

ensure_rust() {
    load_cargo_env
    if ! command -v cargo >/dev/null 2>&1; then
        command -v curl >/dev/null 2>&1 || die "curl is required to install Rust via rustup. Install curl and re-run."
        echo "Rust (cargo) not found — installing via rustup..."
        curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
        load_cargo_env
        command -v cargo >/dev/null 2>&1 || die "cargo still not found after rustup install. Ensure \$HOME/.cargo/bin is in PATH and re-run."
    fi
}

check_path() {
    local bin_dir="$1"
    case ":$PATH:" in
        *":$bin_dir:"*)
            return 0
            ;;
        *)
            local rc_file="$HOME/.bashrc"
            if [[ "${SHELL:-}" == *zsh ]] || [ "$(uname -s)" = "Darwin" ]; then
                rc_file="$HOME/.zshrc"
            fi
            echo ""
            echo "Note: $bin_dir is not in your PATH."
            echo "Add it to $rc_file:"
            echo "  echo 'export PATH=\"$bin_dir:\$PATH\"' >> $rc_file"
            echo "Then reload your shell or run:"
            echo "  export PATH=\"$bin_dir:\$PATH\""
            ;;
    esac
}

main() {
    local local_checkout=""
    if local_checkout="$(detect_local_checkout)"; then
        :
    fi

    if [ -z "$M_AGI_DIR" ] && [ -n "$local_checkout" ]; then
        INSTALL_DIR="$local_checkout"
    else
        INSTALL_DIR="${M_AGI_DIR:-$HOME/.m-agi}"
    fi

    sync_repo "$INSTALL_DIR"
    check_c_toolchain
    ensure_rust

    echo "Building native m-agi release binary..."
    cargo build --release --manifest-path "$INSTALL_DIR/Cargo.toml"

    local binary_path="$INSTALL_DIR/target/release/m-agi"
    [ -x "$binary_path" ] || die "Expected release binary missing or not executable at $binary_path"

    chmod +x "$INSTALL_DIR/bin/m-agi"
    mkdir -p "$M_AGI_BIN_DIR"
    ln -sf "$INSTALL_DIR/bin/m-agi" "$M_AGI_BIN_DIR/m-agi"

    echo ""
    echo "Installed m-agi"
    echo "  Binary:  $binary_path"
    echo "  Symlink: $M_AGI_BIN_DIR/m-agi"
    check_path "$M_AGI_BIN_DIR"
    echo ""
    echo "Run with:"
    echo "  m-agi"
}

main "$@"
