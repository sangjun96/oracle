#!/usr/bin/env bash
set -euo pipefail

# Deploy a built binary from dist/<app> to the remote server.
# If deploy/systemd/<app>.service exists, also installs and restarts the user service.
# Usage:
#   HOST=... USER=... KEY=... ./scripts/deploy-app.sh <app>

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

if [ $# -lt 1 ] || [ -z "${1:-}" ]; then
  echo "Usage: $0 <app>" >&2
  exit 1
fi

APP="$1"
HOST="${HOST:-}"
USER="${USER:-}"
KEY="${KEY:-}"
OUT_DIR="${OUT_DIR:-$ROOT_DIR/dist}"
BIN_PATH="$OUT_DIR/$APP"
SERVICE_FILE="$ROOT_DIR/deploy/systemd/${APP}.service"

if [ -z "$HOST" ] || [ -z "$USER" ] || [ -z "$KEY" ]; then
  echo "Error: HOST, USER, and KEY environment variables must be set (run via 'make deploy APP=${APP}')." >&2
  exit 1
fi

if [ ! -f "$BIN_PATH" ]; then
  echo "Error: binary not found at $BIN_PATH. Run 'make build APP=${APP}' first." >&2
  exit 1
fi

echo "Deploying binary '${APP}' to ${USER}@${HOST}:/usr/local/bin/${APP}..."
scp -i "$KEY" -C -o IPQoS=throughput "$BIN_PATH" "${USER}@${HOST}:~/${APP}.tmp"

ssh -i "$KEY" "${USER}@${HOST}" bash -s -- "$APP" <<'EOF'
set -euo pipefail
app="$1"
sudo install -m 0755 "$HOME/${app}.tmp" "/usr/local/bin/${app}"
rm -f "$HOME/${app}.tmp"
ls -lh "/usr/local/bin/${app}"
EOF

if [ -f "$SERVICE_FILE" ]; then
  echo "Installing systemd user service for '${APP}'..."
  scp -i "$KEY" "$SERVICE_FILE" "${USER}@${HOST}:~/${APP}.service.tmp"
  ssh -i "$KEY" "${USER}@${HOST}" bash -s -- "$APP" "$USER" <<'EOF'
set -euo pipefail
app="$1"
user="$2"
mkdir -p "$HOME/apps/${app}" "$HOME/.config/systemd/user"
mv -f "$HOME/${app}.service.tmp" "$HOME/.config/systemd/user/${app}.service"
systemctl --user daemon-reload
systemctl --user enable --now "${app}.service"
systemctl --user restart "${app}.service"
sudo loginctl enable-linger "$user"
systemctl --user --no-pager status "${app}.service"
EOF
fi

echo "Deployed '${APP}' successfully."
