#!/bin/sh
# One-line Tapedeck installer for ChromeOS Linux (personal Chromebooks, Intel and ARM).
# Runs the local Tapedeck server in Linux and opens it as an installable Chrome app at http://localhost:4540.
#
# Install or update:
#   curl -fsSL https://gettapedeck.pages.dev/chromebook.sh | sh
# Uninstall (keeps your music and history in ~/.local/share/tapedeck):
#   curl -fsSL https://gettapedeck.pages.dev/chromebook.sh | sh -s -- --uninstall
set -eu

REPO_URL="${TAPEDECK_REPO_URL:-git+https://github.com/toolcallsdev/tapedeck@main}"
UNIT_NAME="tapedeck-chromebook.service"
ENV_FILE="$HOME/.config/tapedeck/env"
STATE_DIR="$HOME/.local/state/tapedeck-chromebook"
LOG_FILE="$STATE_DIR/server.log"
PID_FILE="$STATE_DIR/server.pid"
BIN_DIR="$HOME/.local/bin"
LAUNCHER="$BIN_DIR/tapedeck-chromebook"
APP_DIR="$HOME/.local/share/applications"
DESKTOP_FILE="$APP_DIR/tapedeck.desktop"
ICON_PATH="$HOME/.local/share/icons/hicolor/512x512/apps/tapedeck.png"
UNIT_DIR="$HOME/.config/systemd/user"
UNIT_FILE="$UNIT_DIR/$UNIT_NAME"

say() { printf '%s\n' "$*"; }
err() { printf 'tapedeck: %s\n' "$*" >&2; }

read_env_var() {
  key="$1"
  [ -f "$ENV_FILE" ] || return 0
  sed -n "s/^[[:space:]]*\(export[[:space:]]\{1,\}\)\{0,1\}${key}=[\"\']\{0,1\}\([^\"\']*\)[\"\']\{0,1\}[[:space:]]*$/\2/p" "$ENV_FILE" | head -n 1
}

resolve_port() {
  port="${TAPEDECK_PORT:-}"
  if [ -z "$port" ]; then
    port="$(read_env_var TAPEDECK_PORT)"
  fi
  if [ -z "$port" ]; then
    port="4540"
  fi
  case "$port" in
    *[!0-9]*|"")
      err "invalid TAPEDECK_PORT '$port' (expected a number between 1024 and 65535)"
      exit 1
      ;;
  esac
  if [ "$port" -lt 1024 ] || [ "$port" -gt 65535 ]; then
    err "TAPEDECK_PORT '$port' must be between 1024 and 65535 (ChromeOS cannot forward ports below 1024)"
    exit 1
  fi
  printf '%s\n' "$port"
}

resolve_data_dir() {
  d="${TAPEDECK_DATA:-}"
  if [ -z "$d" ]; then
    d="$(read_env_var TAPEDECK_DATA)"
  fi
  if [ -z "$d" ]; then
    d="$HOME/.local/share/tapedeck"
  fi
  printf '%s\n' "$d"
}

resolve_library_dir() {
  d="${TAPEDECK_LIBRARY:-}"
  if [ -z "$d" ]; then
    d="$(read_env_var TAPEDECK_LIBRARY)"
  fi
  if [ -z "$d" ]; then
    d="$HOME/Music/Tapedeck"
  fi
  printf '%s\n' "$d"
}

ensure_library_env() {
  lib_dir="$1"
  mkdir -p "$lib_dir"
  existing="$(read_env_var TAPEDECK_LIBRARY)"
  if [ -z "$existing" ]; then
    mkdir -p "$(dirname "$ENV_FILE")"
    (
      umask 077
      printf 'TAPEDECK_LIBRARY=%s\n' "$lib_dir" >> "$ENV_FILE"
    )
    chmod 0600 "$ENV_FILE"
  fi
}

has_user_systemd() {
  [ "${TAPEDECK_NO_SYSTEMD:-0}" != "1" ] \
    && command -v systemctl >/dev/null 2>&1 \
    && systemctl --user show-environment >/dev/null 2>&1
}

find_uv() {
  if [ -n "${TAPEDECK_UV_BIN:-}" ] && [ -x "$TAPEDECK_UV_BIN" ]; then
    printf '%s\n' "$TAPEDECK_UV_BIN"
    return 0
  fi
  if command -v uv >/dev/null 2>&1; then
    command -v uv
    return 0
  fi
  if [ -x "$BIN_DIR/uv" ]; then
    printf '%s\n' "$BIN_DIR/uv"
    return 0
  fi
  if [ -x "$HOME/.cargo/bin/uv" ]; then
    printf '%s\n' "$HOME/.cargo/bin/uv"
    return 0
  fi
  return 1
}

pid_is_tapedeck() {
  pid="$1"
  args=""
  if [ -r "/proc/$pid/cmdline" ]; then
    args="$(tr '\0' ' ' < "/proc/$pid/cmdline" 2>/dev/null || true)"
  elif command -v ps >/dev/null 2>&1; then
    args="$(ps -p "$pid" -o args= 2>/dev/null || true)"
  fi
  case "$args" in
    *tapedeck*) return 0 ;;
    *) return 1 ;;
  esac
}

stop_fallback_pid() {
  [ -f "$PID_FILE" ] || return 0
  pid="$(cat "$PID_FILE" 2>/dev/null || true)"
  rm -f "$PID_FILE"
  case "$pid" in
    *[!0-9]*|"") return 0 ;;
  esac
  if kill -0 "$pid" 2>/dev/null && pid_is_tapedeck "$pid"; then
    kill "$pid" 2>/dev/null || true
    waited=0
    while [ "$waited" -lt 30 ] && kill -0 "$pid" 2>/dev/null; do
      waited=$((waited + 1))
      sleep 0.1
    done
  fi
}

do_uninstall() {
  say "Removing Tapedeck for Chromebook..."
  if has_user_systemd; then
    systemctl --user disable --now "$UNIT_NAME" >/dev/null 2>&1 || true
  fi
  stop_fallback_pid
  rm -f "$UNIT_FILE" "$DESKTOP_FILE" "$ICON_PATH" "$LAUNCHER"
  if has_user_systemd; then
    systemctl --user daemon-reload >/dev/null 2>&1 || true
  fi
  if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
  fi
  if uv_bin="$(find_uv 2>/dev/null)"; then
    "$uv_bin" tool uninstall tapedeck >/dev/null 2>&1 || true
  fi
  data_dir="$(resolve_data_dir)"
  lib_dir="$(resolve_library_dir)"
  say "Done. Tapedeck has been removed."
  say "Your playlists and history were kept in: $data_dir"
  say "Your saved music files were kept in: $lib_dir"
  say "Your config and logs were kept in: $ENV_FILE and $STATE_DIR"
  say "Delete those if you want to remove everything."
}

ensure_linux() {
  os="$(uname -s 2>/dev/null || printf 'unknown')"
  if [ "$os" != "Linux" ]; then
    err "this installer is for Chromebook (ChromeOS Linux), not $os."
    err "Get the Mac, Windows, or Linux app at https://gettapedeck.pages.dev"
    exit 1
  fi
  arch="$(uname -m 2>/dev/null || printf 'unknown')"
  case "$arch" in
    x86_64|aarch64) ;;
    *)
      err "this installer needs 64-bit Chromebook Linux (x86_64 or aarch64), not $arch."
      exit 1
      ;;
  esac
}

ensure_curl() {
  if ! command -v curl >/dev/null 2>&1; then
    err "curl is required. Install it with: sudo apt-get update && sudo apt-get install -y curl"
    exit 1
  fi
}

ensure_git() {
  if command -v git >/dev/null 2>&1; then
    return 0
  fi
  say "Installing git (needed once to fetch Tapedeck)..."
  if command -v apt-get >/dev/null 2>&1 && command -v sudo >/dev/null 2>&1 && sudo -n true 2>/dev/null; then
    sudo apt-get update -qq
    sudo apt-get install -y -qq git ca-certificates
  else
    err "git is not installed. Run: sudo apt-get update && sudo apt-get install -y git"
    exit 1
  fi
}

ensure_uv() {
  if uv_bin="$(find_uv 2>/dev/null)"; then
    printf '%s\n' "$uv_bin"
    return 0
  fi
  say "Installing uv (fast Python package manager)..." >&2
  curl -LsSf https://astral.sh/uv/install.sh | env UV_NO_MODIFY_PATH=1 sh >&2
  if uv_bin="$(find_uv 2>/dev/null)"; then
    printf '%s\n' "$uv_bin"
    return 0
  fi
  err "uv installed, but could not be found in $BIN_DIR/uv"
  exit 1
}

sd_escape_dq() {
  printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g; s/%/%%/g; s/\$/\$\$/g'
}

sd_escape_env() {
  printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g; s/%/%%/g'
}

sd_escape_path() {
  printf '%s' "$1" | sed 's/%/%%/g'
}

desktop_escape_exec() {
  # Freedesktop Desktop Entry Spec: '%' is always doubled to '%%'; paths with
  # whitespace or reserved characters are double-quoted with double-escaped specials.
  pct="$(printf '%s' "$1" | sed 's/%/%%/g')"
  case "$pct" in
    *[[:space:]\"\'\\\`\$\(\)\;\|\&\<\>\*\?\~]*)
      # shellcheck disable=SC2016
      escaped="$(printf '%s' "$pct" | sed 's/\\/\\\\\\\\/g; s/"/\\\\"/g; s/\$/\\\\\$/g; s/`/\\\\`/g')"
      printf '"%s"' "$escaped"
      ;;
    *)
      printf '%s' "$pct"
      ;;
  esac
}

write_launcher() {
  venv_bin="$1"
  port="$2"
  cert_file="$3"
  mkdir -p "$BIN_DIR" "$STATE_DIR"
  cat > "$LAUNCHER.tmp" <<EOF
#!/bin/sh
# Starts the local Tapedeck server if needed and opens it in ChromeOS Chrome.
set -eu

VENV_BIN='$(printf '%s' "$venv_bin" | sed "s/'/'\\\\''/g")'
DEFAULT_PORT='$port'
CERT_FILE='$(printf '%s' "$cert_file" | sed "s/'/'\\\\''/g")'
UNIT_NAME='$UNIT_NAME'
ENV_FILE="\$HOME/.config/tapedeck/env"
STATE_DIR="\$HOME/.local/state/tapedeck-chromebook"
LOG_FILE="\$STATE_DIR/server.log"
PID_FILE="\$STATE_DIR/server.pid"

read_port() {
  p="\${TAPEDECK_PORT:-}"
  if [ -z "\$p" ] && [ -f "\$ENV_FILE" ]; then
    p="\$(sed -n 's/^[[:space:]]*\(export[[:space:]]\{1,\}\)\{0,1\}TAPEDECK_PORT=["'\'']\{0,1\}\([0-9]\{1,\}\)["'\'']\{0,1\}[[:space:]]*$/\2/p' "\$ENV_FILE" | head -n 1)"
  fi
  printf '%s\n' "\${p:-\$DEFAULT_PORT}"
}

PORT="\$(read_port)"
HEALTH_URL="http://127.0.0.1:\${PORT}/api/health"
OPEN_URL="http://localhost:\${PORT}"

is_healthy() {
  curl -fsS --max-time 2 "\$HEALTH_URL" >/dev/null 2>&1
}

has_systemd() {
  [ "\${TAPEDECK_NO_SYSTEMD:-0}" != "1" ] \\
    && command -v systemctl >/dev/null 2>&1 \\
    && systemctl --user show-environment >/dev/null 2>&1
}

stop_fallback() {
  [ -f "\$PID_FILE" ] || return 0
  pid="\$(cat "\$PID_FILE" 2>/dev/null || true)"
  rm -f "\$PID_FILE"
  case "\$pid" in
    *[!0-9]*|"") return 0 ;;
  esac
  if kill -0 "\$pid" 2>/dev/null; then
    args=""
    if [ -r "/proc/\$pid/cmdline" ]; then
      args="\$(tr '\\0' ' ' < "/proc/\$pid/cmdline" 2>/dev/null || true)"
    elif command -v ps >/dev/null 2>&1; then
      args="\$(ps -p "\$pid" -o args= 2>/dev/null || true)"
    fi
    case "\$args" in
      *tapedeck*)
        kill "\$pid" 2>/dev/null || true
        waited=0
        while [ "\$waited" -lt 30 ] && kill -0 "\$pid" 2>/dev/null; do
          waited=\$((waited + 1))
          sleep 0.1
        done
        ;;
    esac
  fi
}

start_server() {
  if is_healthy; then
    return 0
  fi
  mkdir -p "\$STATE_DIR"
  used_systemd=0
  if has_systemd && [ -f "\$HOME/.config/systemd/user/\$UNIT_NAME" ]; then
    if systemctl --user start "\$UNIT_NAME" >/dev/null 2>&1; then
      used_systemd=1
    fi
  fi
  if [ "\$used_systemd" -eq 0 ]; then
    if [ -n "\$CERT_FILE" ] && [ -f "\$CERT_FILE" ]; then
      export SSL_CERT_FILE="\$CERT_FILE"
    fi
    PATH="\$VENV_BIN:\$PATH" TAPEDECK_SETUP=open \\
      nohup "\$VENV_BIN/tapedeck" serve --host 0.0.0.0 --port "\$PORT" \\
      >>"\$LOG_FILE" 2>&1 </dev/null &
    printf '%s\n' "\$!" > "\$PID_FILE"
  fi
  wait_sec="\${TAPEDECK_WAIT:-30}"
  case "\$wait_sec" in
    *[!0-9]*|"") wait_sec=30 ;;
  esac
  max_tries=\$((wait_sec * 4))
  tries=0
  while [ "\$tries" -lt "\$max_tries" ]; do
    if is_healthy; then
      return 0
    fi
    tries=\$((tries + 1))
    sleep 0.25
  done
  printf 'tapedeck: server did not answer on %s. Check %s\n' "\$HEALTH_URL" "\$LOG_FILE" >&2
  return 1
}

open_browser() {
  [ "\${TAPEDECK_SKIP_OPEN:-0}" = "1" ] && return 0
  if command -v garcon-url-handler >/dev/null 2>&1; then
    nohup garcon-url-handler "\$OPEN_URL" >/dev/null 2>&1 </dev/null &
  elif command -v xdg-open >/dev/null 2>&1; then
    nohup xdg-open "\$OPEN_URL" >/dev/null 2>&1 </dev/null &
  else
    printf 'Open %s in Chrome.\n' "\$OPEN_URL"
  fi
}

case "\${1:-}" in
  --start-only)
    start_server
    ;;
  --stop)
    if has_systemd; then
      systemctl --user stop "\$UNIT_NAME" >/dev/null 2>&1 || true
    fi
    stop_fallback
    ;;
  --status)
    if is_healthy; then
      printf 'running (%s)\n' "\$OPEN_URL"
    else
      printf 'stopped\n'
      exit 1
    fi
    ;;
  "")
    start_server
    open_browser
    ;;
  *)
    printf 'usage: tapedeck-chromebook [--start-only|--stop|--status]\n' >&2
    exit 2
    ;;
esac
EOF
  chmod 0755 "$LAUNCHER.tmp"
  mv "$LAUNCHER.tmp" "$LAUNCHER"
}

write_desktop_entry() {
  mkdir -p "$APP_DIR"
  exec_val="$(desktop_escape_exec "$LAUNCHER")"
  cat > "$DESKTOP_FILE.tmp" <<EOF
[Desktop Entry]
Type=Application
Name=Tapedeck
Comment=Search any song, play it ad-free, and keep it in your library
Exec=$exec_val
Icon=$ICON_PATH
Terminal=false
Categories=AudioVideo;Audio;Music;Player;
StartupNotify=false
EOF
  mv "$DESKTOP_FILE.tmp" "$DESKTOP_FILE"
  if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
  fi
}

write_systemd_unit() {
  venv_bin="$1"
  port="$2"
  cert_file="$3"
  mkdir -p "$UNIT_DIR" "$STATE_DIR"
  tapedeck_q="$(sd_escape_dq "$venv_bin/tapedeck")"
  path_env="$(sd_escape_env "PATH=$venv_bin:/usr/local/bin:/usr/bin:/bin")"
  log_p="$(sd_escape_path "$LOG_FILE")"
  work_p="$(sd_escape_path "$STATE_DIR")"
  extra_env=""
  if [ -n "$cert_file" ] && [ -f "$cert_file" ]; then
    cert_env="$(sd_escape_env "SSL_CERT_FILE=$cert_file")"
    extra_env=" \"$cert_env\""
  fi
  cat > "$UNIT_FILE.tmp" <<EOF
[Unit]
Description=Tapedeck music server (Chromebook)

[Service]
ExecStart="$tapedeck_q" serve --host 0.0.0.0 --port $port
Environment="$path_env" "TAPEDECK_SETUP=open"$extra_env
WorkingDirectory=$work_p
Restart=always
RestartSec=10
StandardOutput=append:$log_p
StandardError=append:$log_p

[Install]
WantedBy=default.target
EOF
  mv "$UNIT_FILE.tmp" "$UNIT_FILE"
}

do_install() {
  ensure_linux
  ensure_curl
  PORT="$(resolve_port)"
  DATA_DIR="$(resolve_data_dir)"

  ensure_git
  UV_BIN="$(ensure_uv)"

  say "Installing Tapedeck and its audio tools (this takes a minute on first run)..."
  "$UV_BIN" tool install --python 3.13 --with "deno>=2.0,<3" --with "yt-dlp-ejs" --force --upgrade "$REPO_URL"

  TOOL_DIR="$("$UV_BIN" tool dir 2>/dev/null || printf '%s\n' "$HOME/.local/share/uv/tools")"
  VENV_BIN="$TOOL_DIR/tapedeck/bin"
  if [ ! -x "$VENV_BIN/tapedeck" ]; then
    err "tapedeck executable not found at $VENV_BIN/tapedeck"
    exit 1
  fi
  if [ ! -x "$VENV_BIN/deno" ]; then
    err "deno executable not found at $VENV_BIN/deno"
    exit 1
  fi
  "$VENV_BIN/deno" --version >/dev/null

  say "Setting up local tokens, music folder, and app icon..."
  env -u CLAUDECODE -u AI_AGENT -u TAPEDECK_SCOPE "$VENV_BIN/tapedeck" token --init >/dev/null
  LIB_DIR="$(resolve_library_dir)"
  ensure_library_env "$LIB_DIR"

  "$VENV_BIN/python" - "$ICON_PATH" <<'PY'
import importlib.resources, pathlib, shutil, sys
res = importlib.resources.files("tapedeck.web").joinpath("icon-512.png")
with importlib.resources.as_file(res) as src:
    dst = pathlib.Path(sys.argv[1])
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(src, dst)
PY

  CERT_FILE="$("$VENV_BIN/python" -c 'import certifi; print(certifi.where())' 2>/dev/null || true)"

  write_launcher "$VENV_BIN" "$PORT" "$CERT_FILE"
  write_desktop_entry
  write_systemd_unit "$VENV_BIN" "$PORT" "$CERT_FILE"

  say "Starting Tapedeck server on http://localhost:$PORT..."
  if has_user_systemd; then
    stop_fallback_pid
    systemctl --user daemon-reload
    systemctl --user enable "$UNIT_NAME" >/dev/null 2>&1 || true
    systemctl --user restart "$UNIT_NAME"
    TAPEDECK_WAIT="${TAPEDECK_WAIT:-90}" "$LAUNCHER" --start-only
  else
    stop_fallback_pid
    TAPEDECK_WAIT="${TAPEDECK_WAIT:-90}" "$LAUNCHER" --start-only
  fi

  say ""
  say "Tapedeck is running at: http://localhost:$PORT"
  SETUP_CODE_FILE="$DATA_DIR/setup-code"
  if [ -f "$SETUP_CODE_FILE" ]; then
    CODE="$(tr -d '[:space:]' < "$SETUP_CODE_FILE" 2>/dev/null || true)"
    if [ -n "$CODE" ]; then
      say ""
      say "========================================"
      say "  First-run setup code: $CODE"
      say "========================================"
      say "Paste this code in Chrome when you create your username and password."
    fi
  fi
  say ""
  say "Tip: Click 'Install app' in Tapedeck's sidebar (or the install icon in Chrome's"
  say "address bar) to pin Tapedeck to your Chromebook shelf."
  say "Next time, click Tapedeck in your Chromebook app launcher."

  "$LAUNCHER"
}

case "${1:-}" in
  --uninstall)
    do_uninstall
    ;;
  ""|--install)
    do_install
    ;;
  -h|--help)
    say "Usage: sh chromebook.sh [--install|--uninstall]"
    ;;
  *)
    err "unknown option: $1 (use --uninstall to remove Tapedeck)"
    exit 2
    ;;
esac
