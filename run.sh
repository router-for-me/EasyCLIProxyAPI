#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

VARIANT="desktop"
if [ $# -gt 0 ]; then
  case "$1" in
    --web)
      VARIANT="web"
      shift
      ;;
    --desktop)
      VARIANT="desktop"
      shift
      ;;
  esac
fi

case "$VARIANT" in
  desktop)
    APP_BIN="$ROOT_DIR/bin-work/EasyCLIProxyAPI"
    BUILD_HINT="Run ./build.sh first."
    ;;
  web)
    APP_BIN="$ROOT_DIR/bin-web/EasyCLIProxyAPI-web"
    BUILD_HINT="Run ./build.sh --web first."
    ;;
esac

if [ ! -x "$APP_BIN" ]; then
  echo "Executable not found: $APP_BIN" >&2
  echo "$BUILD_HINT" >&2
  exit 1
fi

exec "$APP_BIN" "$@"
