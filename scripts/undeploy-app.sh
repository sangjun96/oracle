#!/usr/bin/env bash
set -euo pipefail

# Uninstall a deployed app binary and optional systemd user service from the remote server.
# Usage:
#   HOST=... USER=... KEY=... ./scripts/undeploy-app.sh <app> [--purge]

if [ $# -lt 1 ] || [ -z "${1:-}" ]; then
  echo "Usage: $0 <app> [--purge]" >&2
  exit 1
fi

APP="$1"
PURGE="${PURGE:-0}"
if [ "${2:-}" = "--purge" ]; then
  PURGE=1
fi

HOST="${HOST:-}"
USER="${USER:-}"
KEY="${KEY:-}"

if ! echo "$APP" | grep -Eq '^[a-zA-Z][a-zA-Z0-9_-]*$'; then
  echo "Error: invalid app name '$APP'. Use letters, digits, '-' or '_'." >&2
  exit 1
fi

if [ "$APP" = "shpool" ]; then
  echo "Error: 'shpool' is a system session tool, not an app. Remove it manually if intended." >&2
  exit 1
fi

if [ -z "$HOST" ] || [ -z "$USER" ] || [ -z "$KEY" ]; then
  echo "Error: HOST, USER, and KEY environment variables must be set (run via 'make undeploy APP=${APP}')." >&2
  exit 1
fi

if [ ! -f "$KEY" ]; then
  echo "Error: SSH key not found at $KEY" >&2
  exit 1
fi

echo "Uninstalling '${APP}' from ${USER}@${HOST}..."

ssh -i "$KEY" "${USER}@${HOST}" bash -s -- "$APP" "$PURGE" <<'EOF'
set -euo pipefail
app="$1"
purge="$2"

bin_path="/usr/local/bin/${app}"
service_file="$HOME/.config/systemd/user/${app}.service"
app_dir="$HOME/apps/${app}"
removed_any=0

if [ -f "$service_file" ] || systemctl --user list-unit-files "${app}.service" 2>/dev/null | grep -q "^${app}\.service"; then
  echo "Stopping and removing systemd user service '${app}.service'..."
  systemctl --user stop "${app}.service" 2>/dev/null || true
  systemctl --user disable "${app}.service" 2>/dev/null || true
  rm -f "$service_file"
  systemctl --user daemon-reload
  systemctl --user reset-failed "${app}.service" 2>/dev/null || true
  removed_any=1
fi

if [ -e "$bin_path" ]; then
  echo "Removing binary '${bin_path}'..."
  sudo rm -f "$bin_path"
  removed_any=1
fi

if [ -d "$app_dir" ]; then
  if [ "$purge" = "1" ]; then
    echo "Purging app directory '${app_dir}'..."
    rm -rf "$app_dir"
    removed_any=1
  elif rmdir "$app_dir" 2>/dev/null; then
    echo "Removed empty app directory '${app_dir}'."
    removed_any=1
  else
    echo "Note: kept non-empty '${app_dir}' (re-run with PURGE=1 to delete it)."
  fi
fi

if [ "$removed_any" -eq 0 ]; then
  echo "Nothing to remove: '${app}' was not installed on remote."
else
  echo "Uninstalled '${app}' successfully."
fi
EOF
