#!/usr/bin/env bash
set -euo pipefail

# One-time remote setup for shpool on the target Ubuntu server.
# Checks if shpool is already installed on the remote server before running
# any Docker build, avoiding unnecessary builds.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

UBUNTU_VERSION="${UBUNTU_VERSION:-26.04}"
PLATFORM="${PLATFORM:-linux/amd64}"
SHPOOL_VERSION="${SHPOOL_VERSION:-}"
FORCE="${FORCE:-0}"

TARGET_HOST="${HOST:-}"
TARGET_USER="${REMOTE_USER:-}"
TARGET_KEY="${KEY:-}"

usage() {
  cat <<EOF
Usage: $(basename "$0") [options]

Options:
  -H, --host <host>   Remote server host/IP (defaults to config.mk / Makefile HOST)
  -u, --user <user>   Remote SSH user (defaults to config.mk / Makefile USER)
  -i, --key <path>    SSH private key path (defaults to config.mk / Makefile KEY)
  -f, --force         Force rebuild and reinstall even if shpool is already present
  -h, --help          Show this help message
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    -H|--host)
      TARGET_HOST="${2:-}"
      shift 2
      ;;
    -u|--user)
      TARGET_USER="${2:-}"
      shift 2
      ;;
    -i|--key)
      TARGET_KEY="${2:-}"
      shift 2
      ;;
    -f|--force)
      FORCE=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Error: unknown option '$1'" >&2
      usage >&2
      exit 1
      ;;
  esac
done

read_mk_var() {
  local file="$1"
  local var="$2"
  if [ ! -f "$file" ]; then
    return 0
  fi
  awk -v var="$var" -v root="$ROOT_DIR" '
    $0 ~ "^ *" var "[[:space:]]*[:?]?=" {
      val = $0
      sub("^ *" var "[[:space:]]*[:?]?=[[:space:]]*", "", val)
      sub(/[[:space:]]+$/, "", val)
      gsub(/\$\(CURDIR\)/, root, val)
      res = val
    }
    END {
      if (res != "") print res
    }
  ' "$file"
}

if [ -z "$TARGET_HOST" ]; then
  TARGET_HOST="$(read_mk_var "$ROOT_DIR/config.mk" "HOST")"
  [ -n "$TARGET_HOST" ] || TARGET_HOST="$(read_mk_var "$ROOT_DIR/Makefile" "HOST")"
fi

if [ -z "$TARGET_USER" ]; then
  TARGET_USER="$(read_mk_var "$ROOT_DIR/config.mk" "USER")"
  [ -n "$TARGET_USER" ] || TARGET_USER="$(read_mk_var "$ROOT_DIR/Makefile" "USER")"
  [ -n "$TARGET_USER" ] || TARGET_USER="ubuntu"
fi

if [ -z "$TARGET_KEY" ]; then
  TARGET_KEY="$(read_mk_var "$ROOT_DIR/config.mk" "KEY")"
  [ -n "$TARGET_KEY" ] || TARGET_KEY="$(read_mk_var "$ROOT_DIR/Makefile" "KEY")"
fi

if [ -z "$TARGET_HOST" ] || [ -z "$TARGET_USER" ] || [ -z "$TARGET_KEY" ]; then
  echo "Error: host, user, and SSH key must be configured via flags, env vars, config.mk, or Makefile." >&2
  exit 1
fi

if [ ! -f "$TARGET_KEY" ]; then
  echo "Error: SSH key not found at $TARGET_KEY" >&2
  exit 1
fi

SSH_OPTS=(-i "$TARGET_KEY" -o ConnectTimeout=10)

echo "Checking remote shpool status on ${TARGET_USER}@${TARGET_HOST}..."
REMOTE_STATE="$(ssh "${SSH_OPTS[@]}" "${TARGET_USER}@${TARGET_HOST}" bash -s <<'EOF'
set -eu
bin_path=""
if [ -x /usr/local/bin/shpool ]; then
  bin_path="/usr/local/bin/shpool"
elif command -v shpool >/dev/null 2>&1; then
  bin_path="$(command -v shpool)"
fi

bin_ok=0
bin_ver=""
if [ -n "$bin_path" ] && "$bin_path" version >/dev/null 2>&1; then
  bin_ok=1
  bin_ver="$("$bin_path" version 2>/dev/null | head -n 1 || true)"
fi

unit_ok=0
if [ -f "$HOME/.config/systemd/user/shpool.service" ] && [ -f "$HOME/.config/systemd/user/shpool.socket" ]; then
  if systemctl --user is-enabled shpool.socket >/dev/null 2>&1 && systemctl --user is-active shpool.socket >/dev/null 2>&1; then
    unit_ok=1
  fi
fi

linger_ok=0
if [ "$(loginctl show-user "$USER" --property=Linger --value 2>/dev/null || echo no)" = "yes" ]; then
  linger_ok=1
fi

printf 'BIN_OK=%s\nBIN_PATH=%s\nBIN_VER=%s\nUNIT_OK=%s\nLINGER_OK=%s\n' \
  "$bin_ok" "$bin_path" "$bin_ver" "$unit_ok" "$linger_ok"
EOF
)"

BIN_OK=0
BIN_PATH=""
BIN_VER=""
UNIT_OK=0
LINGER_OK=0

while IFS='=' read -r k v; do
  case "$k" in
    BIN_OK) BIN_OK="$v" ;;
    BIN_PATH) BIN_PATH="$v" ;;
    BIN_VER) BIN_VER="$v" ;;
    UNIT_OK) UNIT_OK="$v" ;;
    LINGER_OK) LINGER_OK="$v" ;;
  esac
done <<< "$REMOTE_STATE"

if [ "$FORCE" -eq 0 ] && [ "$BIN_OK" -eq 1 ] && [ "$UNIT_OK" -eq 1 ] && [ "$LINGER_OK" -eq 1 ]; then
  echo "shpool is already installed and active on ${TARGET_USER}@${TARGET_HOST} (${BIN_VER:-$BIN_PATH}). Nothing to do."
  exit 0
fi

TMP_DIR=""
cleanup() {
  if [ -n "$TMP_DIR" ] && [ -d "$TMP_DIR" ]; then
    rm -rf "$TMP_DIR"
  fi
}
trap cleanup EXIT

if [ "$FORCE" -eq 1 ] || [ "$BIN_OK" -eq 0 ]; then
  if ! command -v docker >/dev/null 2>&1; then
    echo "Error: docker is not installed or not in PATH." >&2
    exit 1
  fi

  if ! docker info >/dev/null 2>&1; then
    echo "Error: Docker daemon is not running. Start Docker Desktop or OrbStack first." >&2
    exit 1
  fi

  TMP_DIR="$(mktemp -d)"
  echo "Building shpool for ubuntu:${UBUNTU_VERSION} (${PLATFORM})..."

  docker run --rm --platform "$PLATFORM" \
    -v "$TMP_DIR:/out" \
    -e DEBIAN_FRONTEND=noninteractive \
    -e SHPOOL_VERSION="$SHPOOL_VERSION" \
    "ubuntu:${UBUNTU_VERSION}" bash -euc '
      apt-get update
      apt-get install -y --no-install-recommends \
        build-essential \
        curl \
        ca-certificates \
        pkg-config \
        libpam0g-dev

      curl --proto "=https" --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
      . "$HOME/.cargo/env"

      if [ -n "${SHPOOL_VERSION:-}" ]; then
        cargo install shpool --version "$SHPOOL_VERSION" --root /tmp/cargo-out
      else
        cargo install shpool --root /tmp/cargo-out
      fi

      strip /tmp/cargo-out/bin/shpool || true
      install -m 0755 /tmp/cargo-out/bin/shpool /out/shpool
    '

  echo "Uploading shpool binary to ${TARGET_USER}@${TARGET_HOST}..."
  scp "${SSH_OPTS[@]}" -C -o IPQoS=throughput "$TMP_DIR/shpool" "${TARGET_USER}@${TARGET_HOST}:~/shpool.tmp"

  ssh "${SSH_OPTS[@]}" "${TARGET_USER}@${TARGET_HOST}" bash -s <<'EOF'
set -eu
sudo install -m 0755 "$HOME/shpool.tmp" /usr/local/bin/shpool
rm -f "$HOME/shpool.tmp"
/usr/local/bin/shpool version
EOF

  BIN_PATH="/usr/local/bin/shpool"
else
  echo "shpool binary already exists on ${TARGET_USER}@${TARGET_HOST} (${BIN_VER:-$BIN_PATH}). Skipping Docker build."
fi

if [ "$FORCE" -eq 1 ] || [ "$UNIT_OK" -eq 0 ] || [ "$LINGER_OK" -eq 0 ]; then
  echo "Configuring shpool systemd user service on ${TARGET_USER}@${TARGET_HOST}..."
  ssh "${SSH_OPTS[@]}" "${TARGET_USER}@${TARGET_HOST}" bash -s -- "$BIN_PATH" <<'EOF'
set -eu
bin_path="$1"
mkdir -p "$HOME/.config/systemd/user"
curl -fLo "$HOME/.config/systemd/user/shpool.service" \
  https://raw.githubusercontent.com/shell-pool/shpool/master/systemd/shpool.service
curl -fLo "$HOME/.config/systemd/user/shpool.socket" \
  https://raw.githubusercontent.com/shell-pool/shpool/master/systemd/shpool.socket
sed -i "s|/usr/bin/shpool|${bin_path}|" "$HOME/.config/systemd/user/shpool.service"
systemctl --user daemon-reload
systemctl --user enable --now shpool.socket shpool.service
sudo loginctl enable-linger "$USER"
EOF
fi

echo "Done: shpool is ready on ${TARGET_USER}@${TARGET_HOST}."
