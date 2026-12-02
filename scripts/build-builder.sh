#!/usr/bin/env bash
set -euo pipefail

# Build the cached Ubuntu Rust builder Docker image once.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

UBUNTU_VERSION="${UBUNTU_VERSION:-26.04}"
PLATFORM="${PLATFORM:-linux/amd64}"
ARCH_TAG="${PLATFORM##*/}"
BUILDER_IMAGE="${BUILDER_IMAGE:-oracle-rust-builder:ubuntu-${UBUNTU_VERSION}-${ARCH_TAG}}"

if ! command -v docker >/dev/null 2>&1; then
  echo "Error: docker is not installed or not in PATH." >&2
  exit 1
fi

if ! docker info >/dev/null 2>&1; then
  echo "Error: Docker daemon is not running. Start Docker Desktop or OrbStack first." >&2
  exit 1
fi

echo "Building Docker builder image: ${BUILDER_IMAGE} (ubuntu:${UBUNTU_VERSION}, ${PLATFORM})..."

docker build \
  --platform "$PLATFORM" \
  --build-arg "UBUNTU_VERSION=${UBUNTU_VERSION}" \
  -t "$BUILDER_IMAGE" \
  -f "$ROOT_DIR/deploy/docker/Dockerfile.builder" \
  "$ROOT_DIR/deploy/docker"

echo "Done: ${BUILDER_IMAGE}"
