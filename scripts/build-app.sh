#!/usr/bin/env bash
set -euo pipefail

# Build one or all workspace Rust apps inside the cached Ubuntu Docker builder.
# Usage:
#   ./scripts/build-app.sh <app>
#   ./scripts/build-app.sh --all

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

UBUNTU_VERSION="${UBUNTU_VERSION:-26.04}"
PLATFORM="${PLATFORM:-linux/amd64}"
ARCH_TAG="${PLATFORM##*/}"
PROFILE="${PROFILE:-release}"
OUT_DIR="${OUT_DIR:-$ROOT_DIR/dist}"

BUILDER_IMAGE="${BUILDER_IMAGE:-oracle-rust-builder:ubuntu-${UBUNTU_VERSION}-${ARCH_TAG}}"
CARGO_REGISTRY_VOLUME="${CARGO_REGISTRY_VOLUME:-oracle-cargo-registry}"
CARGO_GIT_VOLUME="${CARGO_GIT_VOLUME:-oracle-cargo-git}"
TARGET_CACHE_VOLUME="${TARGET_CACHE_VOLUME:-oracle-rust-target-${ARCH_TAG}}"

if [ $# -lt 1 ] || [ -z "${1:-}" ]; then
  echo "Usage: $0 <app|--all>" >&2
  exit 1
fi

TARGET_ARG="$1"

if ! command -v docker >/dev/null 2>&1; then
  echo "Error: docker is not installed or not in PATH." >&2
  exit 1
fi

if ! docker info >/dev/null 2>&1; then
  echo "Error: Docker daemon is not running. Start Docker Desktop or OrbStack first." >&2
  exit 1
fi

if [ "$PROFILE" != "release" ] && [ "$PROFILE" != "debug" ]; then
  echo "Error: PROFILE must be 'release' or 'debug' (got '$PROFILE')." >&2
  exit 1
fi

APPS=()
if [ "$TARGET_ARG" = "--all" ] || [ "$TARGET_ARG" = "all" ]; then
  if [ -d "$ROOT_DIR/apps" ]; then
    for dir in "$ROOT_DIR/apps"/*; do
      if [ -d "$dir" ] && [ -f "$dir/Cargo.toml" ]; then
        APPS+=("$(basename "$dir")")
      fi
    done
  fi
  if [ ${#APPS[@]} -eq 0 ]; then
    echo "Error: no Rust apps found under $ROOT_DIR/apps/." >&2
    exit 1
  fi
else
  if [ ! -f "$ROOT_DIR/apps/$TARGET_ARG/Cargo.toml" ]; then
    echo "Error: app '$TARGET_ARG' not found at $ROOT_DIR/apps/$TARGET_ARG/Cargo.toml" >&2
    exit 1
  fi
  APPS+=("$TARGET_ARG")
fi

if ! docker image inspect "$BUILDER_IMAGE" >/dev/null 2>&1; then
  echo "Builder image '$BUILDER_IMAGE' not found. Building it once..."
  UBUNTU_VERSION="$UBUNTU_VERSION" PLATFORM="$PLATFORM" BUILDER_IMAGE="$BUILDER_IMAGE" \
    "$SCRIPT_DIR/build-builder.sh"
elif ! docker run --rm --platform "$PLATFORM" --entrypoint /root/.cargo/bin/cargo "$BUILDER_IMAGE" --version >/dev/null 2>&1; then
  echo "Builder image '$BUILDER_IMAGE' has no working cargo. Rebuilding..."
  UBUNTU_VERSION="$UBUNTU_VERSION" PLATFORM="$PLATFORM" BUILDER_IMAGE="$BUILDER_IMAGE" \
    "$SCRIPT_DIR/build-builder.sh"
fi

mkdir -p "$OUT_DIR"

APPS_STR="${APPS[*]}"
echo "Building [${APPS_STR}] (${PROFILE}) using ${BUILDER_IMAGE}..."

docker run --rm --platform "$PLATFORM" \
  -v "$ROOT_DIR:/workspace" \
  -v "$OUT_DIR:/out" \
  -v "${CARGO_REGISTRY_VOLUME}:/root/.cargo/registry" \
  -v "${CARGO_GIT_VOLUME}:/root/.cargo/git" \
  -v "${TARGET_CACHE_VOLUME}:/cache/target" \
  -e CARGO_TARGET_DIR=/cache/target \
  -e PROFILE="$PROFILE" \
  -e APPS_STR="$APPS_STR" \
  "$BUILDER_IMAGE" bash -euc '
    CARGO_FLAGS=()
    if [ "$PROFILE" = "release" ]; then
      CARGO_FLAGS+=(--release)
    fi

    for app in $APPS_STR; do
      echo "==> cargo build -p $app --bin $app (${PROFILE})"
      cargo build --manifest-path /workspace/Cargo.toml -p "$app" --bin "$app" "${CARGO_FLAGS[@]}"
      bin_path="/cache/target/${PROFILE}/${app}"
      if [ "$PROFILE" = "release" ]; then
        strip "$bin_path" || true
      fi
      install -m 0755 "$bin_path" "/out/${app}"
    done
  '

for app in "${APPS[@]}"; do
  echo "Done: $OUT_DIR/$app"
  file "$OUT_DIR/$app" || true
done
