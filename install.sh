#!/usr/bin/env bash
set -euo pipefail

# Bootstrap installer for m-agi (macOS + Linux).
# Clones or updates the repo, downloads a SHA-256 verified prebuilt binary
# when available (falling back to cargo build --release), links ~/.local/bin/m-agi,
# and verifies PATH.

M_AGI_REPO="${M_AGI_REPO:-https://github.com/MaxWhite14/m-agi.git}"
M_AGI_DIR="${M_AGI_DIR:-}"
M_AGI_BIN_DIR="${M_AGI_BIN_DIR:-$HOME/.local/bin}"
M_AGI_SKIP_UPDATE="${M_AGI_SKIP_UPDATE:-0}"
M_AGI_RELEASE_BASE="${M_AGI_RELEASE_BASE:-https://github.com/MaxWhite14/m-agi/releases/download/latest}"
M_AGI_BUILD_FROM_SOURCE="${M_AGI_BUILD_FROM_SOURCE:-0}"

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

detect_platform_asset() {
    local os arch
    os="$(uname -s)"
    arch="$(uname -m)"
    case "$os:$arch" in
        Darwin:arm64|Darwin:aarch64)
            printf '%s\n' "m-agi-darwin-arm64.tar.gz"
            ;;
        Darwin:x86_64)
            printf '%s\n' "m-agi-darwin-x86_64.tar.gz"
            ;;
        Linux:x86_64|Linux:amd64)
            printf '%s\n' "m-agi-linux-x86_64.tar.gz"
            ;;
        *)
            return 1
            ;;
    esac
}

sha256_file() {
    local file="$1"
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$file" | awk '{print $1}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$file" | awk '{print $1}'
    else
        return 1
    fi
}

try_install_prebuilt() {
    local install_dir="$1"
    if [ "$M_AGI_BUILD_FROM_SOURCE" = "1" ] \
        || ! command -v curl >/dev/null 2>&1 \
        || ! command -v tar >/dev/null 2>&1; then
        return 1
    fi

    case "$M_AGI_RELEASE_BASE" in
        https://*) ;;
        *) return 1 ;;
    esac

    local asset
    asset="$(detect_platform_asset)" || return 1

    local tmp_dir
    tmp_dir="$(mktemp -d)"

    local base_url="${M_AGI_RELEASE_BASE%/}"
    local local_sha release_sha expected_sha actual_sha

    local_sha="$(git -C "$install_dir" log -n 1 --format=%H -- crates/m-agi Cargo.toml Cargo.lock 2>/dev/null || true)"
    if [ -z "$local_sha" ]; then
        local_sha="$(git -C "$install_dir" rev-parse HEAD 2>/dev/null || true)"
    fi

    if ! curl -fsSL --connect-timeout 5 --max-time 15 "$base_url/COMMIT.txt" -o "$tmp_dir/COMMIT.txt" 2>/dev/null; then
        rm -rf "$tmp_dir"
        return 1
    fi
    release_sha="$(tr -d '[:space:]' < "$tmp_dir/COMMIT.txt")"
    if [ -n "$local_sha" ] && [ "$release_sha" != "$local_sha" ]; then
        rm -rf "$tmp_dir"
        return 1
    fi

    if ! curl -fsSL --connect-timeout 5 --max-time 15 "$base_url/SHA256SUMS.txt" -o "$tmp_dir/SHA256SUMS.txt" 2>/dev/null; then
        rm -rf "$tmp_dir"
        return 1
    fi
    expected_sha="$(awk -v name="$asset" '$2 == name || $2 == "*" name { print $1; exit }' "$tmp_dir/SHA256SUMS.txt" | tr '[:upper:]' '[:lower:]')"
    if ! [[ "$expected_sha" =~ ^[0-9a-f]{64}$ ]]; then
        rm -rf "$tmp_dir"
        return 1
    fi

    if ! curl -fsSL --connect-timeout 5 --max-time 60 "$base_url/$asset" -o "$tmp_dir/$asset" 2>/dev/null; then
        rm -rf "$tmp_dir"
        return 1
    fi
    if ! actual_sha="$(sha256_file "$tmp_dir/$asset")"; then
        rm -rf "$tmp_dir"
        return 1
    fi
    actual_sha="$(printf '%s' "$actual_sha" | tr '[:upper:]' '[:lower:]')"
    if [ "$actual_sha" != "$expected_sha" ]; then
        echo "Warning: SHA-256 mismatch for prebuilt binary ($asset)." >&2
        rm -rf "$tmp_dir"
        return 1
    fi

    if ! tar -xzf "$tmp_dir/$asset" -C "$tmp_dir" m-agi 2>/dev/null || [ ! -f "$tmp_dir/m-agi" ]; then
        rm -rf "$tmp_dir"
        return 1
    fi

    chmod +x "$tmp_dir/m-agi"
    mkdir -p "$install_dir/target/release"
    mv -f "$tmp_dir/m-agi" "$install_dir/target/release/m-agi"
    rm -rf "$tmp_dir"

    echo "Downloaded verified prebuilt m-agi binary ($asset)."
    return 0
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
    if ! try_install_prebuilt "$INSTALL_DIR"; then
        echo "Prebuilt binary unavailable for this commit/platform — building from source..."
        check_c_toolchain
        ensure_rust
        echo "Building native m-agi release binary..."
        cargo build --release --manifest-path "$INSTALL_DIR/Cargo.toml"
    fi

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
