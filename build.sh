#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$ROOT_DIR"

VARIANT="desktop"
while [ $# -gt 0 ]; do
  case "$1" in
    --web)
      VARIANT="web"
      shift
      ;;
    --desktop)
      VARIANT="desktop"
      shift
      ;;
    --variant)
      if [ $# -lt 2 ]; then
        echo "Option --variant requires a value (desktop or web)." >&2
        exit 2
      fi
      VARIANT="$2"
      shift 2
      ;;
    --variant=*)
      VARIANT="${1#--variant=}"
      shift
      ;;
    -h|--help)
      echo "Usage: ./build.sh [--desktop | --web | --variant <desktop|web>]"
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      echo "Usage: ./build.sh [--desktop | --web | --variant <desktop|web>]" >&2
      exit 2
      ;;
  esac
done

BUILD_JOBS="${CARGO_BUILD_JOBS:-20}"
GITCODE_GUI_REPOSITORY="${GITCODE_GUI_REPOSITORY:-lzt404/EasyCLIProxyAPI}"
GITCODE_CORE_REPOSITORY="${GITCODE_CORE_REPOSITORY:-lzt404/CLIProxyAPI}"

if [ "$(uname -s)" = "Linux" ] && command -v mold >/dev/null 2>&1; then
  case " ${RUSTFLAGS:-} " in
    *"-fuse-ld="*) ;;
    *) export RUSTFLAGS="${RUSTFLAGS:+${RUSTFLAGS} }-C link-arg=-fuse-ld=mold" ;;
  esac
fi

if ! command -v bun >/dev/null 2>&1; then
  echo "bun is not installed or not in PATH." >&2
  exit 1
fi

echo "Build variant: $VARIANT"
echo "Cargo build jobs: $BUILD_JOBS"
echo "GitCode GUI fallback repository: $GITCODE_GUI_REPOSITORY"
echo "GitCode core fallback repository: $GITCODE_CORE_REPOSITORY"

bun install

case "$VARIANT" in
  desktop)
    APP_BIN="$ROOT_DIR/src-tauri/target/release/cpa-gui"
    BIN_DIR="$ROOT_DIR/bin-work"
    BIN_OUT="$BIN_DIR/EasyCLIProxyAPI"
    CARGO_BUILD_JOBS="$BUILD_JOBS" \
      GITCODE_GUI_REPOSITORY="$GITCODE_GUI_REPOSITORY" \
      GITCODE_CORE_REPOSITORY="$GITCODE_CORE_REPOSITORY" \
      bun tauri build --no-bundle
    ;;
  web)
    APP_BIN="$ROOT_DIR/src-tauri/target/release/ecpa-web"
    BIN_DIR="$ROOT_DIR/bin-web"
    BIN_OUT="$BIN_DIR/EasyCLIProxyAPI-web"
    bun run build
    CARGO_BUILD_JOBS="$BUILD_JOBS" \
      GITCODE_GUI_REPOSITORY="$GITCODE_GUI_REPOSITORY" \
      GITCODE_CORE_REPOSITORY="$GITCODE_CORE_REPOSITORY" \
      cargo build --manifest-path src-tauri/Cargo.toml -p ecpa-web --release
    ;;
  *)
    echo "Unsupported variant: $VARIANT (expected desktop or web)." >&2
    exit 2
    ;;
esac

if [ ! -x "$APP_BIN" ]; then
  echo "Build finished, but executable not found: $APP_BIN" >&2
  exit 1
fi

mkdir -p "$BIN_DIR"
bun "$ROOT_DIR/scripts/portable.mjs" \
  --variant "$VARIANT" \
  --binary "$APP_BIN" \
  --output "$BIN_DIR" \
  --download true \
  --preserve-runtime-config true
chmod +x "$BIN_OUT"

echo "Built: $APP_BIN"
echo "Copied: $BIN_OUT"
