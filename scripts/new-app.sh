#!/usr/bin/env bash
set -euo pipefail

# Scaffold a new Rust binary app under apps/<name>.
# Usage:
#   ./scripts/new-app.sh <name> [--service]

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

if [ $# -lt 1 ] || [ -z "${1:-}" ]; then
  echo "Usage: $0 <name> [--service]" >&2
  exit 1
fi

APP="$1"
WITH_SERVICE="${2:-}"

if ! echo "$APP" | grep -Eq '^[a-zA-Z][a-zA-Z0-9_-]*$'; then
  echo "Error: invalid app name '$APP'. Use letters, digits, '-' or '_'." >&2
  exit 1
fi

APP_DIR="$ROOT_DIR/apps/$APP"
if [ -e "$APP_DIR" ]; then
  echo "Error: $APP_DIR already exists." >&2
  exit 1
fi

mkdir -p "$APP_DIR/src"

cat > "$APP_DIR/Cargo.toml" <<EOF
[package]
name = "${APP}"
version = "0.1.0"
edition.workspace = true
license.workspace = true

[[bin]]
name = "${APP}"
path = "src/main.rs"
EOF

cat > "$APP_DIR/src/main.rs" <<EOF
fn main() {
    println!("${APP} started");
}
EOF

echo "Created app: $APP_DIR"

if [ "$WITH_SERVICE" = "--service" ]; then
  TMPL="$ROOT_DIR/deploy/systemd/app.service.tmpl"
  SERVICE_OUT="$ROOT_DIR/deploy/systemd/${APP}.service"
  mkdir -p "$ROOT_DIR/deploy/systemd"
  sed "s/__APP__/${APP}/g" "$TMPL" > "$SERVICE_OUT"
  echo "Created systemd service template: $SERVICE_OUT"
fi
