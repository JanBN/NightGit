#!/usr/bin/env bash
# Checks the prerequisites, builds NightGit.app for this Mac and starts it.
# Usage: scripts/macos/run.sh [--logs] [path/to/repository]
#   --logs  run in this terminal, so error messages and crashes are visible
set -euo pipefail

# shellcheck source=scripts/macos/common.sh
. "$(cd "$(dirname "$0")" && pwd)/common.sh"

LOGS=0
REPO=""
for arg in "$@"; do
    case "$arg" in
        --logs) LOGS=1 ;;
        -*) die "Unknown argument '$arg'. Use: run.sh [--logs] [path/to/repository]" ;;
        *)
            # The app does not start in this folder, so it needs a full path.
            REPO="$(cd "$arg" 2>/dev/null && pwd)" || die "No such folder: $arg"
            ;;
    esac
done

require_macos
setup_env
check_prerequisites

say "The first build takes several minutes, later ones are quick."
bash "$SCRIPT_DIR/build.sh" --native --no-dmg

APP="$ROOT/dist/$APP_NAME.app"
if pgrep -x "$BIN_NAME" >/dev/null 2>&1; then
    warn "NightGit is already running. This opens a second one; quit the old one to avoid confusion."
fi

if [ "$LOGS" = 1 ]; then
    say "Running in the terminal (Ctrl+C stops it)"
    export RUST_BACKTRACE=1
    if [ -n "$REPO" ]; then
        exec "$APP/Contents/MacOS/$BIN_NAME" "$REPO"
    fi
    exec "$APP/Contents/MacOS/$BIN_NAME"
fi

say "Starting $APP"
if [ -n "$REPO" ]; then
    open -n "$APP" --args "$REPO"
else
    open -n "$APP"
fi
say "If no window appears, run: bash scripts/macos/run.sh --logs"
