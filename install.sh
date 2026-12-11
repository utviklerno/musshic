#!/usr/bin/env bash
# Build and install musshic system-wide, or uninstall it.
#
#   ./install.sh                     build, then install to /usr/local/bin via sudo
#   sudo ./install.sh                build as $SUDO_USER, then install
#   ./install.sh --prefix DIR        install under DIR/bin
#   ./install.sh --no-build          install existing target/release binaries
#   sudo ./install.sh --uninstall    remove binaries and PATH entries, keep data
#   sudo ./install.sh --uninstall --purge   also remove local config and cache
#
# The script checks the OS and CPU architecture, builds both binaries, verifies
# that they match the machine, installs them side by side, and makes sure the
# install directory is on PATH.

set -euo pipefail

SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)
SCRIPT="$SCRIPT_DIR/$(basename "$0")"
PREFIX="/usr/local"
DO_BUILD=1
ACTION="install"
PURGE=0
ASSUME_YES=0
FORCE=0
REMOVED=0
LEFT=0

usage() {
    cat <<EOF
Usage: $(basename "$0") [OPTIONS]

  --prefix DIR   install into (or uninstall from) DIR/bin (default: /usr/local)
  --no-build     do not run cargo; install target/release binaries as-is

  --uninstall    remove the musshic binaries and the PATH entries this
                 installer added
  --purge        with --uninstall, also remove local config, cache and
                 ~/.musshic (likes, playlists, resources for the local host)
  -y, --yes      do not ask before removing data
  --force        remove binaries even when they do not identify as musshic

Install needs root system-wide: run it as your normal user and it re-executes
itself with sudo after building, or run it as: sudo ./install.sh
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
        --uninstall)
            ACTION="uninstall"
            shift
            ;;
        --purge)
            PURGE=1
            shift
            ;;
        -y|--yes)
            ASSUME_YES=1
            shift
            ;;
        --force)
            FORCE=1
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

[ "$PURGE" -eq 0 ] || [ "$ACTION" = "uninstall" ] ||
    die "--purge is only valid with --uninstall"

case "$PREFIX" in
    /*) ;;
    *) PREFIX="$SCRIPT_DIR/$PREFIX" ;;
esac
BIN_DIR="$PREFIX/bin"

if [ "$ACTION" = "install" ]; then
    [ -f "$SCRIPT_DIR/Cargo.toml" ] ||
        die "Cargo.toml not found in $SCRIPT_DIR; run this script from the musshic repository"
fi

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

target_user() {
    if [ -n "${SUDO_USER:-}" ] && [ "$SUDO_USER" != "root" ]; then
        printf '%s\n' "$SUDO_USER"
    else
        id -un
    fi
}

# Local client data for the invoking user, respecting XDG when it is set.
user_data_paths() {
    local user
    user=$(target_user)
    if [ "$(id -u)" -eq 0 ] && [ "$user" != "$(id -un)" ]; then
        sudo -u "$user" -H bash -lc '
            printf "%s\n" "${XDG_CONFIG_HOME:-$HOME/.config}/musshic"
            printf "%s\n" "${XDG_CACHE_HOME:-$HOME/.cache}/musshic"
            printf "%s\n" "$HOME/.musshic"
        '
    else
        printf '%s\n' "${XDG_CONFIG_HOME:-$HOME/.config}/musshic"
        printf '%s\n' "${XDG_CACHE_HOME:-$HOME/.cache}/musshic"
        printf '%s\n' "$HOME/.musshic"
    fi
}

path_file_targets_prefix() {
    [ -f "$1" ] || return 1
    if [ "$1" = "/etc/paths.d/musshic" ]; then
        grep -qxF "$BIN_DIR" "$1"
    else
        grep -qF "$BIN_DIR" "$1"
    fi
}

uninstall_needs_root() {
    if [ -d "$BIN_DIR" ] && [ ! -w "$BIN_DIR" ]; then
        return 0
    fi
    if path_file_targets_prefix /etc/paths.d/musshic && [ ! -w /etc/paths.d ]; then
        return 0
    fi
    if path_file_targets_prefix /etc/profile.d/musshic.sh && [ ! -w /etc/profile.d ]; then
        return 0
    fi
    return 1
}

binary_version() {
    local path="$1"
    if [ "$(id -u)" -eq 0 ] && [ -n "${SUDO_USER:-}" ] && [ "$SUDO_USER" != "root" ]; then
        sudo -u "$SUDO_USER" "$path" --version 2>/dev/null
    else
        "$path" --version 2>/dev/null
    fi
}

remove_binaries() {
    local name path verify=1
    if [ -e "$BIN_DIR/musshic" ] && [ ! -L "$BIN_DIR/musshic" ] && [ "$FORCE" -ne 1 ]; then
        if ! binary_version "$BIN_DIR/musshic" | grep -q '^musshic '; then
            verify=0
        fi
    fi
    for name in musshic musshic-remote; do
        path="$BIN_DIR/$name"
        if [ -L "$path" ]; then
            echo "    leaving $path: symlink (use 'brew uninstall musshic' for a Homebrew install)"
            LEFT=$((LEFT + 1))
            continue
        fi
        if [ ! -e "$path" ]; then
            echo "    not installed: $path"
            continue
        fi
        if [ "$verify" -eq 0 ]; then
            echo "    leaving $path: musshic did not identify itself (use --force)"
            LEFT=$((LEFT + 1))
            continue
        fi
        rm -f "$path"
        echo "    removed $path"
        REMOVED=$((REMOVED + 1))
    done
}

remove_path_entries() {
    if [ -f /etc/paths.d/musshic ] && grep -qxF "$BIN_DIR" /etc/paths.d/musshic; then
        rm -f /etc/paths.d/musshic
        echo "    removed /etc/paths.d/musshic"
        REMOVED=$((REMOVED + 1))
    fi
    if [ -f /etc/profile.d/musshic.sh ] && grep -qF "$BIN_DIR" /etc/profile.d/musshic.sh; then
        rm -f /etc/profile.d/musshic.sh
        echo "    removed /etc/profile.d/musshic.sh"
        REMOVED=$((REMOVED + 1))
    fi
}

warn_other_installs() {
    local dir
    local others=()
    local dirs
    IFS=':' read -r -a dirs <<<"${OTHER_BIN_DIRS:-/opt/homebrew/bin:/usr/local/bin:/home/linuxbrew/.linuxbrew/bin}"
    for dir in "${dirs[@]}"; do
        [ -n "$dir" ] || continue
        [ "$dir" = "$BIN_DIR" ] && continue
        if [ -e "$dir/musshic" ] || [ -L "$dir/musshic" ]; then
            others+=("$dir/musshic")
        fi
    done
    if [ "${#others[@]}" -eq 0 ]; then
        return 0
    fi
    echo
    echo "Another musshic install is still present:"
    printf '  %s\n' "${others[@]}"
    echo "  If that is a Homebrew install, remove it with: brew uninstall musshic"
}

remove_data() {
    local path answer
    local paths=()
    while IFS= read -r path; do
        paths+=("$path")
    done < <(user_data_paths)

    if [ "${#paths[@]}" -eq 0 ]; then
        echo "==> Could not determine local data paths; leaving them in place"
        return 0
    fi

    if [ "$PURGE" -ne 1 ]; then
        echo "==> Keeping settings and cache"
        printf '    use --purge to remove:\n'
        printf '      %s\n' "${paths[@]}"
        return 0
    fi

    if [ "$ASSUME_YES" -ne 1 ]; then
        echo "==> These local paths will be removed:"
        printf '    %s\n' "${paths[@]}"
        printf 'Remove them? [y/N] '
        answer=""
        if [ -r /dev/tty ]; then
            read -r answer < /dev/tty || answer=""
        fi
        case "$answer" in
            y|Y|yes|YES) ;;
            *)
                echo "    kept local data"
                return 0
                ;;
        esac
    fi

    for path in "${paths[@]}"; do
        case "$path" in
            /?*) ;;
            *)
                echo "    skipping unusual path: $path"
                continue
                ;;
        esac
        [ "$path" != "/" ] || continue
        if [ -L "$path" ]; then
            echo "    skipped symlink: $path"
            continue
        fi
        if [ -e "$path" ]; then
            rm -rf "$path"
            echo "    removed $path"
            REMOVED=$((REMOVED + 1))
        else
            echo "    not found: $path"
        fi
    done
}

if [ "$ACTION" = "uninstall" ]; then
    # Re-run only when a target we must touch actually needs root, so the
    # script stays testable against a writable --prefix.
    if [ "$(id -u)" -ne 0 ] && uninstall_needs_root; then
        sudo_args=(--uninstall --prefix "$PREFIX")
        if [ "$PURGE" -eq 1 ]; then
            sudo_args+=(--purge)
        fi
        if [ "$ASSUME_YES" -eq 1 ]; then
            sudo_args+=(--yes)
        fi
        if [ "$FORCE" -eq 1 ]; then
            sudo_args+=(--force)
        fi
        exec sudo "$SCRIPT" "${sudo_args[@]}"
    fi

    echo "==> Uninstalling musshic from $BIN_DIR"
    remove_binaries
    remove_path_entries
    remove_data

    echo
    if [ "$REMOVED" -eq 0 ] && [ "$LEFT" -eq 0 ]; then
        echo "Nothing to remove."
    elif [ "$REMOVED" -eq 0 ]; then
        echo "Left $LEFT file(s) in place."
    else
        echo "Uninstalled musshic."
        if [ "$LEFT" -gt 0 ]; then
            echo "    left $LEFT file(s) in place (see above)"
        fi
    fi
    if [ "$REMOVED" -gt 0 ] && [ -d "$BIN_DIR" ] && [ -z "$(ls -A "$BIN_DIR" 2>/dev/null)" ]; then
        rmdir "$BIN_DIR" 2>/dev/null || true
    fi
    warn_other_installs
    echo "    remote SSH hosts keep their own ~/.musshic and musshic-remote"
    exit 0
fi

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
