#!/usr/bin/env bash
# Build and install musshic system-wide.
#
#   ./install.sh                 build, then install to /usr/local/bin via sudo
#   sudo ./install.sh            build as $SUDO_USER, then install
#   ./install.sh --prefix DIR    install under DIR/bin
#   ./install.sh --no-build      install existing target/release binaries
#
# The script checks the OS and CPU architecture, builds both binaries, verifies
# that they match the machine, installs them side by side, and makes sure the
# install directory is on PATH.

set -euo pipefail

SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)
SCRIPT="$SCRIPT_DIR/$(basename "$0")"
PREFIX="/usr/local"
DO_BUILD=1

usage() {
    cat <<EOF
Usage: $(basename "$0") [--prefix DIR] [--no-build]

  --prefix DIR   install into DIR/bin (default: /usr/local/bin)
  --no-build     do not run cargo; install target/release binaries as-is

The script needs root to install system-wide. Run it as your normal user and it
re-executes itself with sudo after building, or run it as: sudo ./install.sh
EOF
}

die() {
    echo "install: $*" >&2
    exit 1
}

while [ $# -gt 0 ]; do
    case "$1" in
        --prefix)
            [ $# -ge 2 ] || die "--prefix needs a directory"
            PREFIX="$2"
            shift 2
            ;;
        --prefix=*)
            PREFIX="${1#*=}"
            shift
            ;;
        --no-build)
            DO_BUILD=0
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            die "unknown option: $1 (try --help)"
            ;;
    esac
done

case "$PREFIX" in
    /*) ;;
    *) PREFIX="$SCRIPT_DIR/$PREFIX" ;;
esac
BIN_DIR="$PREFIX/bin"

[ -f "$SCRIPT_DIR/Cargo.toml" ] ||
    die "Cargo.toml not found in $SCRIPT_DIR; run this script from the musshic repository"

OS=$(uname -s)
case "$OS" in
    Darwin|Linux) ;;
    *) die "unsupported operating system: $OS (musshic needs macOS or Linux)" ;;
esac

RAW_ARCH=$(uname -m)
case "$RAW_ARCH" in
    arm64|aarch64) ARCH="aarch64" ;;
    x86_64|amd64) ARCH="x86_64" ;;
    *) die "unsupported architecture: $RAW_ARCH (supported: arm64/aarch64, x86_64)" ;;
esac

build_as_user() {
    [ "$DO_BUILD" -eq 1 ] || return 0
    command -v cargo >/dev/null 2>&1 ||
        die "cargo not found; install Rust from https://rustup.rs and try again"
    echo "==> Building musshic for $RAW_ARCH ($OS)"
    ( cd "$SCRIPT_DIR" && cargo build --release )
}

# When the script is started with sudo, build as the original user so the
# target/ directory and the cargo registry stay owned by that user.
build_as_sudo_user() {
    [ "$DO_BUILD" -eq 1 ] || return 0
    if [ -n "${SUDO_USER:-}" ] && [ "$SUDO_USER" != "root" ]; then
        echo "==> Building musshic for $RAW_ARCH ($OS) as $SUDO_USER"
        sudo -u "$SUDO_USER" -H bash -c '
            set -e
            cd "$1"
            if ! command -v cargo >/dev/null 2>&1 && [ -f "$HOME/.cargo/env" ]; then
                . "$HOME/.cargo/env"
            fi
            command -v cargo >/dev/null 2>&1 ||
                { echo "install: cargo not found for ${USER:-$1}; install Rust from https://rustup.rs" >&2; exit 1; }
            cargo build --release
        ' bash "$SCRIPT_DIR"
    else
        command -v cargo >/dev/null 2>&1 ||
            die "cargo not found; build first as your normal user or install Rust"
        echo "==> Building musshic for $RAW_ARCH ($OS)"
        ( cd "$SCRIPT_DIR" && cargo build --release )
    fi
}

check_binary_arch() {
    local path="$1" desc
    [ -f "$path" ] || die "missing $path (run without --no-build)"
    [ -x "$path" ] || die "$path is not executable"
    command -v file >/dev/null 2>&1 || return 0
    desc=$(file -b "$path")
    case "$ARCH" in
        aarch64)
            echo "$desc" | grep -Eiq 'arm64|aarch64' ||
                die "$path is not an $ARCH binary: $desc"
            ;;
        x86_64)
            echo "$desc" | grep -Eiq 'x86_64|x86-64' ||
                die "$path is not an $ARCH binary: $desc"
            ;;
    esac
}

install_binaries() {
    echo "==> Installing into $BIN_DIR"
    mkdir -p "$BIN_DIR"
    local name src
    for name in musshic musshic-remote; do
        src="$SCRIPT_DIR/target/release/$name"
        check_binary_arch "$src"
        install -m 0755 "$src" "$BIN_DIR/$name"
    done
}

# PATH is per-user, so ask the invoking user's login shell rather than root's.
user_path() {
    if [ -n "${SUDO_USER:-}" ] && [ "$SUDO_USER" != "root" ]; then
        sudo -u "$SUDO_USER" -H bash -lc 'printf "%s\n" "$PATH"' 2>/dev/null || true
    else
        printf "%s\n" "$PATH"
    fi
}

ensure_path() {
    if printf '%s' "$(user_path)" | tr ':' '\n' | grep -qxF "$BIN_DIR"; then
        return 0
    fi
    echo "==> Adding $BIN_DIR to PATH"
    case "$OS" in
        Darwin)
            mkdir -p /etc/paths.d
            printf '%s\n' "$BIN_DIR" > /etc/paths.d/musshic
            ;;
        Linux)
            mkdir -p /etc/profile.d
            printf '# added by the musshic installer\nexport PATH="%s:$PATH"\n' "$BIN_DIR" \
                > /etc/profile.d/musshic.sh
            chmod 0644 /etc/profile.d/musshic.sh
            ;;
    esac
    echo "    open a new terminal (or source your shell profile) to use musshic"
}

user_has_tool() {
    if [ -n "${SUDO_USER:-}" ] && [ "$SUDO_USER" != "root" ]; then
        sudo -u "$SUDO_USER" -H bash -lc "command -v $1" >/dev/null 2>&1
    else
        command -v "$1" >/dev/null 2>&1
    fi
}

warn_missing_media_tools() {
    if user_has_tool ffmpeg && user_has_tool ffprobe; then
        return 0
    fi
    # Homebrew paths are not always on a login shell's PATH.
    [ -x /opt/homebrew/bin/ffmpeg ] && [ -x /opt/homebrew/bin/ffprobe ] && return 0
    [ -x /usr/local/bin/ffmpeg ] && [ -x /usr/local/bin/ffprobe ] && return 0

    echo
    echo "warning: ffmpeg/ffprobe not found; local playback needs both."
    case "$OS" in
        Darwin) echo "         install them with: brew install ffmpeg" ;;
        Linux)
            echo "         install them with your package manager, for example:"
            echo "           sudo apt install ffmpeg   (Debian/Ubuntu)"
            echo "           sudo dnf install ffmpeg   (Fedora)"
            echo "           sudo pacman -S ffmpeg     (Arch)"
            ;;
    esac
}

# Build unprivileged, then re-run under sudo for the install steps.
if [ "$(id -u)" -ne 0 ]; then
    build_as_user
    exec sudo "$SCRIPT" --no-build --prefix "$PREFIX"
fi

build_as_sudo_user
install_binaries
ensure_path
warn_missing_media_tools

echo
echo "Installed:"
echo "  $BIN_DIR/musshic"
echo "  $BIN_DIR/musshic-remote"
"$BIN_DIR/musshic" --version || true
echo
echo "Run 'musshic selftest' as your normal user to check audio and tools."
