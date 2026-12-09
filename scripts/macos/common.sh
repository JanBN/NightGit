# shellcheck shell=bash
# Shared helpers for the macOS scripts. Source it, do not run it.
# Everything here has to work with the bash 3.2 and BSD tools that ship with macOS.

APP_NAME="NightGit"
BIN_NAME="nightgit"
BUNDLE_ID="com.janbn.nightgit"
# Used both for MACOSX_DEPLOYMENT_TARGET and LSMinimumSystemVersion.
MIN_MACOS="11.0"
MIN_RUST="1.96.0"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"

say() { printf '==> %s\n' "$*"; }
warn() { printf 'WARNING: %s\n' "$*" >&2; }
die() {
    printf '\nERROR: %s\n' "$*" >&2
    exit 1
}

# ask "question" -> true only if the user types y. Without a terminal the answer is no.
ask() {
    local reply=""
    [ -t 0 ] || return 1
    read -r -p "$1 [y/N] " reply || return 1
    case "$reply" in
        y | Y | yes | YES) return 0 ;;
        *) return 1 ;;
    esac
}

require_macos() {
    [ "$(uname -s)" = "Darwin" ] || die "This script only works on macOS. On Windows use build.bat."
}

setup_env() {
    local dir
    for dir in /usr/local/bin /opt/homebrew/bin /opt/homebrew/opt/rustup/bin "$HOME/.cargo/bin"; do
        if [ -d "$dir" ]; then
            PATH="$dir:$PATH"
        fi
    done
    export PATH
    export CARGO_TARGET_DIR="$ROOT/target"
    if [ -n "${NIGHTGIT_TARGET_DIR:-}" ]; then
        export CARGO_TARGET_DIR="$NIGHTGIT_TARGET_DIR"
    fi
    export MACOSX_DEPLOYMENT_TARGET="$MIN_MACOS"
}

# version_ge 1.97.0 1.96.0
version_ge() {
    awk -v have="$1" -v want="$2" 'BEGIN {
        split(have, h, "."); split(want, w, ".")
        for (i = 1; i <= 3; i++) {
            if (h[i] + 0 > w[i] + 0) exit 0
            if (h[i] + 0 < w[i] + 0) exit 1
        }
        exit 0
    }'
}

check_command_line_tools() {
    if ! xcode-select -p >/dev/null 2>&1; then
        echo "The Xcode Command Line Tools (compiler, linker, git) are not installed."
        echo "Install them with:  xcode-select --install"
        if ask "Open the installer now?"; then
            xcode-select --install || true
            die "Finish the installation in the window that opened, then run this script again."
        fi
        die "Install the Command Line Tools and run this script again."
    fi
    if ! xcrun clang --version >/dev/null 2>&1; then
        die "The compiler does not start. Usually the Xcode license is not accepted yet:
  sudo xcodebuild -license
or the Command Line Tools are broken after a macOS update:
  sudo rm -rf /Library/Developer/CommandLineTools && xcode-select --install"
    fi
    git --version >/dev/null 2>&1 || die "git does not work. Run: xcode-select --install"
}

rust_version() {
    rustc --version 2>/dev/null | awk '{ sub(/-.*/, "", $2); print $2 }'
}

check_rust() {
    local have
    if ! command -v cargo >/dev/null 2>&1; then
        echo "Rust is not installed. The official installer (https://rustup.rs) is:"
        echo "  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh"
        ask "Install Rust now (into ~/.cargo, no admin password needed)?" ||
            die "Install Rust and run this script again."
        curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal ||
            die "The Rust installation failed."
        PATH="$HOME/.cargo/bin:$PATH"
        export PATH
    fi

    have="$(rust_version || true)"
    if [ -z "$have" ] || ! version_ge "$have" "$MIN_RUST"; then
        echo "Rust ${have:-(no toolchain)} found, NightGit needs $MIN_RUST or newer."
        command -v rustup >/dev/null 2>&1 ||
            die "This Rust was not installed with rustup. Update it (for Homebrew: brew upgrade rust)
or remove it and run this script again to install rustup."
        ask "Install the latest stable Rust with rustup?" ||
            die "Run 'rustup update stable' and then this script again."
        rustup toolchain install stable --profile minimal || die "rustup could not install stable Rust."
        export RUSTUP_TOOLCHAIN=stable
        have="$(rust_version || true)"
        if [ -z "$have" ] || ! version_ge "$have" "$MIN_RUST"; then
            die "Still Rust ${have:-?} after the update. Check 'which rustc' and 'rustup show'."
        fi
    fi
    say "Rust $have"
}

check_prerequisites() {
    check_command_line_tools
    check_rust
}

# --- version and changelog editing (portable, no macOS tools needed) ---------

# Version from the [package] section of a Cargo.toml.
cargo_version() {
    awk '
        { sub(/\r$/, "") }
        /^\[/ { in_package = ($0 == "[package]") }
        in_package && /^version[ \t]*=/ { split($0, part, "\""); print part[2]; exit }
    ' "$1"
}

# next_version 0.1.3 patch|minor|major|nobump
next_version() {
    local major minor patch
    echo "$1" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || return 1
    IFS=. read -r major minor patch <<EOF
$1
EOF
    case "$2" in
        major) echo "$((major + 1)).0.0" ;;
        minor) echo "$major.$((minor + 1)).0" ;;
        patch) echo "$major.$minor.$((patch + 1))" ;;
        nobump) echo "$1" ;;
        *) return 1 ;;
    esac
}

# rewrite FILE AWK_ARGS... : run awk over FILE and put the result back, only if awk succeeds.
rewrite() {
    local file="$1" tmp
    shift
    tmp="$(mktemp "${TMPDIR:-/tmp}/nightgit.XXXXXX")" || return 1
    if awk "$@" "$file" >"$tmp"; then
        cat "$tmp" >"$file"
        rm -f "$tmp"
    else
        rm -f "$tmp"
        return 1
    fi
}

set_cargo_toml_version() {
    rewrite "$1" -v new="$2" '
        /^\[/ { in_package = ($0 ~ /^\[package\]\r?$/) }
        in_package && !done && /^version[ \t]*=/ { sub(/"[^"]*"/, "\"" new "\""); done = 1 }
        { print }
        END { if (!done) exit 1 }
    '
}

set_cargo_lock_version() {
    rewrite "$1" -v new="$2" -v name="$BIN_NAME" '
        ours && /^version = / { sub(/"[^"]*"/, "\"" new "\""); ours = 0; done = 1 }
        /^name = / { ours = (index($0, "\"" name "\"") > 0) }
        { print }
        END { if (!done) exit 1 }
    '
}

# Text under "## <title>" (title is "Unreleased" or a version), without surrounding blank lines.
changelog_section() {
    awk -v title="$2" '
        { sub(/\r$/, "") }
        /^## / {
            if (found) exit
            if ($2 == title) { found = 1; next }
        }
        found {
            if ($0 == "") { blank++; next }
            if (printed) for (i = 0; i < blank; i++) print ""
            blank = 0; printed = 1; print
        }
    ' "$1"
}

changelog_has_section() {
    awk -v title="$2" '/^## / { sub(/\r$/, ""); if ($2 == title) found = 1 } END { exit !found }' "$1"
}

# Move everything under Unreleased below a new "## X.Y.Z - date" heading.
changelog_release() {
    rewrite "$1" -v ver="$2" -v day="$3" '
        !done && /^## Unreleased[ \t\r]*$/ {
            print "## Unreleased"
            print ""
            print "## " ver " - " day
            done = 1
            next
        }
        { print }
        END { if (!done) exit 1 }
    '
}
