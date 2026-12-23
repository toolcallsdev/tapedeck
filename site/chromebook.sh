#!/bin/sh
# One-line Tapedeck installer for ChromeOS Linux (personal Chromebooks, Intel and ARM).
# Runs the local Tapedeck server in Linux and opens it as an installable Chrome app at http://localhost:4540.
#
# Install or update:
#   curl -fsSL https://gettapedeck.pages.dev/chromebook.sh | sh
# Uninstall (keeps your playlists and history in ~/.local/share/tapedeck and your music in ~/Music/Tapedeck):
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

expand_tilde() {
  case "$1" in
    \~) printf '%s\n' "$HOME" ;;
    \~/*) printf '%s\n' "$HOME/${1#\~/}" ;;
    *) printf '%s\n' "$1" ;;
  esac
}

read_env_var() {
  key="$1"
  [ -f "$ENV_FILE" ] || return 0
  awk -v k="$key" '
    {
      l = $0
      sub(/^[ \t]+/, "", l)
      sub(/^export[ \t]+/, "", l)
      if (index(l, k "=") == 1) {
        v = substr(l, length(k) + 2)
        sub(/^[ \t]+/, "", v)
        sub(/[ \t\r]+$/, "", v)
        if (length(v) >= 2 && ((substr(v, 1, 1) == "\"" && substr(v, length(v), 1) == "\"") || (substr(v, 1, 1) == "\047" && substr(v, length(v), 1) == "\047"))) {
          v = substr(v, 2, length(v) - 2)
        }
        print v
        exit
      }
    }
  ' "$ENV_FILE"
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
  else
    d="$(expand_tilde "$d")"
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
  else
    d="$(expand_tilde "$d")"
  fi
  printf '%s\n' "$d"
}

# Sets KEY=VALUE in $ENV_FILE: drops any earlier KEY line (with or without "export"), keeps every other line,
# and always ends lines with a newline (a file without one would glue the new line onto the last token).
set_env_var() {
  key="$1"
  val="$2"
  mkdir -p "$(dirname "$ENV_FILE")"
  (
    umask 077
    tmp="$ENV_FILE.tmp.$$"
    if [ -f "$ENV_FILE" ]; then
      awk -v k="$key" '{ l = $0; sub(/^[ \t]+/, "", l); sub(/^export[ \t]+/, "", l); if (index(l, k "=") == 1) next; print }' \
        "$ENV_FILE" > "$tmp"
    else
      : > "$tmp"
    fi
    printf '%s=%s\n' "$key" "$val" >> "$tmp"
    mv "$tmp" "$ENV_FILE"
  )
  chmod 0600 "$ENV_FILE"
}

ensure_library_env() {
  lib_dir="$(expand_tilde "$1")"
  # The server is stopped by now and runs without this folder: a drive that isn't connected must not end the update.
  mkdir -p "$lib_dir" || err "can't reach the music folder $lib_dir. Connect its drive, or choose another folder in Manage server > Settings."
  cur_lib="$(read_env_var TAPEDECK_LIBRARY)"
  if [ -z "$cur_lib" ]; then
    set_env_var TAPEDECK_LIBRARY "$lib_dir"
  elif [ -n "${TAPEDECK_LIBRARY:-}" ] && [ "$cur_lib" != "$lib_dir" ]; then
    set_env_var TAPEDECK_LIBRARY "$lib_dir"
  fi
}

# Writes what this install was set up with, so a plain re-run (the update command) and the server after a
# restart keep the same port and data folder (TAPEDECK_LIBRARY is persisted by ensure_library_env).
remember_settings() {
  port="$1"
  if [ "$(read_env_var TAPEDECK_PORT)" != "$port" ]; then
    set_env_var TAPEDECK_PORT "$port"
  fi
  if [ -n "${TAPEDECK_DATA:-}" ]; then
    exp_data="$(expand_tilde "$TAPEDECK_DATA")"
    if [ "$(read_env_var TAPEDECK_DATA)" != "$exp_data" ]; then
      set_env_var TAPEDECK_DATA "$exp_data"
    fi
  fi
}

ensure_systemd_env() {
  if [ -z "${XDG_RUNTIME_DIR:-}" ]; then
    uid="$(id -u 2>/dev/null || true)"
    run_dir="${TAPEDECK_RUN_USER_DIR:-/run/user}/$uid"
    if [ -n "$uid" ] && [ -d "$run_dir" ] && [ ! -L "$run_dir" ] && [ -n "$(find "$run_dir" -prune -user "$uid" 2>/dev/null)" ]; then
      XDG_RUNTIME_DIR="$run_dir"
      export XDG_RUNTIME_DIR
    fi
  fi
  if [ -n "${XDG_RUNTIME_DIR:-}" ] && [ -z "${DBUS_SESSION_BUS_ADDRESS:-}" ] && [ -S "$XDG_RUNTIME_DIR/bus" ]; then
    DBUS_SESSION_BUS_ADDRESS="unix:path=$XDG_RUNTIME_DIR/bus"
    export DBUS_SESSION_BUS_ADDRESS
  fi
}

has_user_systemd() {
  [ "${TAPEDECK_NO_SYSTEMD:-0}" != "1" ] || return 1
  ensure_systemd_env
  command -v systemctl >/dev/null 2>&1 \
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
  if [ -n "${UV_INSTALL_DIR:-}" ] && [ -x "$UV_INSTALL_DIR/uv" ]; then
    printf '%s\n' "$UV_INSTALL_DIR/uv"
    return 0
  fi
  if [ -n "${XDG_BIN_HOME:-}" ] && [ -x "$XDG_BIN_HOME/uv" ]; then
    printf '%s\n' "$XDG_BIN_HOME/uv"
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

# The PID file stays until the server is really gone: a server busy with a stream may ignore SIGTERM, so after
# 3 s it gets SIGKILL. Removing the file first would leave a running server nothing can stop.
stop_fallback_pid() {
  [ -f "$PID_FILE" ] || return 0
  pid="$(cat "$PID_FILE" 2>/dev/null || true)"
  case "$pid" in
    *[!0-9]*|"") rm -f "$PID_FILE"; return 0 ;;
  esac
  if kill -0 "$pid" 2>/dev/null && pid_is_tapedeck "$pid"; then
    kill "$pid" 2>/dev/null || true
    waited=0
    while [ "$waited" -lt 30 ] && kill -0 "$pid" 2>/dev/null; do
      waited=$((waited + 1))
      sleep 0.1
    done
    if kill -0 "$pid" 2>/dev/null && pid_is_tapedeck "$pid"; then
      kill -9 "$pid" 2>/dev/null || true
      waited=0
      while [ "$waited" -lt 20 ] && kill -0 "$pid" 2>/dev/null; do
        waited=$((waited + 1))
        sleep 0.1
      done
    fi
  fi
  rm -f "$PID_FILE"
}

do_uninstall() {
  say "Removing Tapedeck for Chromebook..."
  if has_user_systemd; then
    systemctl --user disable --now "$UNIT_NAME" >/dev/null 2>&1 || true
  fi
  stop_fallback_pid
  rm -f "$UNIT_FILE" "$UNIT_DIR/default.target.wants/$UNIT_NAME" "$DESKTOP_FILE" "$ICON_PATH" "$LAUNCHER"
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
  # Some older ARM Chromebooks run a 32-bit Linux on a 64-bit kernel: uname says aarch64, but 64-bit programs fail.
  bits="$(getconf LONG_BIT 2>/dev/null || printf '64')"
  if [ "$bits" != "64" ]; then
    err "this installer needs 64-bit Chromebook Linux; this Linux is ${bits}-bit."
    exit 1
  fi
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
  if command -v apt-get >/dev/null 2>&1 && [ "$(id -u)" -eq 0 ]; then
    say "Installing git (needed once to fetch Tapedeck)..."
    DEBIAN_FRONTEND=noninteractive apt-get update -qq </dev/null
    DEBIAN_FRONTEND=noninteractive apt-get install -y -qq git ca-certificates </dev/null
  elif command -v apt-get >/dev/null 2>&1 && command -v sudo >/dev/null 2>&1 && sudo -n true 2>/dev/null; then
    say "Installing git (needed once to fetch Tapedeck)..."
    sudo DEBIAN_FRONTEND=noninteractive apt-get update -qq </dev/null
    sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq git ca-certificates </dev/null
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
  mkdir -p "$BIN_DIR"
  tmp_uv="$(mktemp "${TMPDIR:-/tmp}/tapedeck-uv.XXXXXX")"
  uv_url="${TAPEDECK_UV_INSTALL_URL:-https://astral.sh/uv/install.sh}"
  if ! curl -LsSf "$uv_url" -o "$tmp_uv"; then
    rm -f "$tmp_uv"
    err "could not download uv installer from $uv_url (check your internet connection)"
    exit 1
  fi
  if ! env UV_NO_MODIFY_PATH=1 UV_INSTALL_DIR="$BIN_DIR" sh "$tmp_uv" >&2; then
    rm -f "$tmp_uv"
    err "uv installer failed"
    exit 1
  fi
  rm -f "$tmp_uv"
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
    *[[:space:]\"\'\\\`\$\(\)\;\|\&\<\>\*\?\~\#]*)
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
STATE_DIR="\$HOME/.local/state/tapedeck-chromebook"
LOG_FILE="\$STATE_DIR/server.log"
PID_FILE="\$STATE_DIR/server.pid"

# The port the installer set up (and wrote into the systemd unit). To change it, run the installer again with
# TAPEDECK_PORT=<port>; reading it from elsewhere here would make this launcher and the unit disagree.
PORT="\$DEFAULT_PORT"
HEALTH_URL="http://127.0.0.1:\${PORT}/api/health"
OPEN_URL="http://localhost:\${PORT}"

is_healthy() {
  curl -fsS --max-time 2 "\$HEALTH_URL" >/dev/null 2>&1
}

ensure_systemd_env() {
  if [ -z "\${XDG_RUNTIME_DIR:-}" ]; then
    uid="\$(id -u 2>/dev/null || true)"
    run_dir="\${TAPEDECK_RUN_USER_DIR:-/run/user}/\$uid"
    if [ -n "\$uid" ] && [ -d "\$run_dir" ] && [ ! -L "\$run_dir" ] && [ -n "\$(find "\$run_dir" -prune -user "\$uid" 2>/dev/null)" ]; then
      XDG_RUNTIME_DIR="\$run_dir"
      export XDG_RUNTIME_DIR
    fi
  fi
  if [ -n "\${XDG_RUNTIME_DIR:-}" ] && [ -z "\${DBUS_SESSION_BUS_ADDRESS:-}" ] && [ -S "\$XDG_RUNTIME_DIR/bus" ]; then
    DBUS_SESSION_BUS_ADDRESS="unix:path=\$XDG_RUNTIME_DIR/bus"
    export DBUS_SESSION_BUS_ADDRESS
  fi
}

has_systemd() {
  [ "\${TAPEDECK_NO_SYSTEMD:-0}" != "1" ] || return 1
  ensure_systemd_env
  command -v systemctl >/dev/null 2>&1 \\
    && systemctl --user show-environment >/dev/null 2>&1
}

service_active() {
  has_systemd && [ -f "\$HOME/.config/systemd/user/\$UNIT_NAME" ] \\
    && systemctl --user is-active --quiet "\$UNIT_NAME" 2>/dev/null
}

show_log_tail() {
  if [ -s "\$LOG_FILE" ]; then
    printf '%s\n' "--- last lines of \$LOG_FILE ---" >&2
    tail -n 15 "\$LOG_FILE" >&2 || true
  fi
}

pid_is_tapedeck() {
  args=""
  if [ -r "/proc/\$1/cmdline" ]; then
    args="\$(tr '\\0' ' ' < "/proc/\$1/cmdline" 2>/dev/null || true)"
  elif command -v ps >/dev/null 2>&1; then
    args="\$(ps -p "\$1" -o args= 2>/dev/null || true)"
  fi
  case "\$args" in
    *tapedeck*) return 0 ;;
    *) return 1 ;;
  esac
}

# The PID of a fallback server that is still running (it may still be starting), or nothing.
fallback_pid() {
  [ -f "\$PID_FILE" ] || return 0
  pid="\$(cat "\$PID_FILE" 2>/dev/null || true)"
  case "\$pid" in
    *[!0-9]*|"") return 0 ;;
  esac
  if kill -0 "\$pid" 2>/dev/null && pid_is_tapedeck "\$pid"; then
    printf '%s\n' "\$pid"
  fi
}

# The PID file stays until the server is really gone: a server busy with a stream may ignore SIGTERM, so after
# 3 s it gets SIGKILL.
stop_fallback() {
  pid="\$(fallback_pid)"
  if [ -n "\$pid" ]; then
    kill "\$pid" 2>/dev/null || true
    waited=0
    while [ "\$waited" -lt 30 ] && kill -0 "\$pid" 2>/dev/null; do
      waited=\$((waited + 1))
      sleep 0.1
    done
    if kill -0 "\$pid" 2>/dev/null && pid_is_tapedeck "\$pid"; then
      kill -9 "\$pid" 2>/dev/null || true
      waited=0
      while [ "\$waited" -lt 20 ] && kill -0 "\$pid" 2>/dev/null; do
        waited=\$((waited + 1))
        sleep 0.1
      done
    fi
  fi
  rm -f "\$PID_FILE"
}

start_server() {
  if is_healthy; then
    if service_active || [ -n "\$(fallback_pid)" ]; then
      return 0
    fi
    printf 'tapedeck: another Tapedeck server is already running on port %s (not managed by %s); opening it.\n' "\$PORT" "\$UNIT_NAME" >&2
    return 0
  fi
  mkdir -p "\$STATE_DIR"
  chmod 0700 "\$STATE_DIR"
  mode="fallback"
  wait_pid=""
  if has_systemd && [ -f "\$HOME/.config/systemd/user/\$UNIT_NAME" ]; then
    mode="systemd"
    # The unit restarts the server itself; starting a second copy beside it would fight it for the port.
    if ! systemctl --user start "\$UNIT_NAME" >/dev/null 2>&1; then
      printf 'tapedeck: could not start %s. Check: systemctl --user status %s\n' "\$UNIT_NAME" "\$UNIT_NAME" >&2
      show_log_tail
      return 1
    fi
  else
    wait_pid="\$(fallback_pid)"
    if [ -z "\$wait_pid" ]; then
      # A second click while the first server is still starting waits for it instead of starting another.
      if [ -n "\$CERT_FILE" ] && [ -f "\$CERT_FILE" ]; then
        export SSL_CERT_FILE="\$CERT_FILE"
      fi
      PATH="\$VENV_BIN:\$PATH" TAPEDECK_SETUP=open TAPEDECK_INSTALL=chromebook \\
        nohup "\$VENV_BIN/tapedeck" serve --host 0.0.0.0 --port "\$PORT" \\
        >>"\$LOG_FILE" 2>&1 </dev/null &
      wait_pid="\$!"
      printf '%s\n' "\$wait_pid" > "\$PID_FILE"
    fi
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
    if [ "\$mode" = "fallback" ]; then
      if [ -n "\$wait_pid" ] && ! kill -0 "\$wait_pid" 2>/dev/null; then
        if is_healthy; then
          return 0
        fi
        rm -f "\$PID_FILE"
        printf 'tapedeck: server exited before answering on %s. Check %s\n' "\$HEALTH_URL" "\$LOG_FILE" >&2
        show_log_tail
        return 1
      fi
    elif [ "\$tries" -ge 8 ]; then
      sd_states="\$(systemctl --user show -p ActiveState -p SubState --value "\$UNIT_NAME" 2>/dev/null || true)"
      sd_active="\$(printf '%s\n' "\$sd_states" | sed -n '1p')"
      sd_sub="\$(printf '%s\n' "\$sd_states" | sed -n '2p')"
      if [ "\$sd_active" = "failed" ] || [ "\$sd_active" = "inactive" ] || [ "\$sd_sub" = "auto-restart" ] || [ "\$sd_sub" = "failed" ]; then
        if is_healthy; then
          return 0
        fi
        printf 'tapedeck: %s failed to start (%s/%s). Check %s\n' "\$UNIT_NAME" "\$sd_active" "\$sd_sub" "\$LOG_FILE" >&2
        show_log_tail
        return 1
      fi
    fi
    tries=\$((tries + 1))
    sleep 0.25
  done
  printf 'tapedeck: server did not answer on %s. Check %s\n' "\$HEALTH_URL" "\$LOG_FILE" >&2
  show_log_tail
  return 1
}

open_browser() {
  [ "\${TAPEDECK_SKIP_OPEN:-0}" = "1" ] && return 0
  if command -v garcon-url-handler >/dev/null 2>&1; then
    if ! garcon-url-handler "\$OPEN_URL" >/dev/null 2>&1; then
      printf 'Open %s in Chrome.\n' "\$OPEN_URL"
    fi
  elif command -v xdg-open >/dev/null 2>&1 && { [ -n "\${DISPLAY:-}" ] || [ -n "\${WAYLAND_DISPLAY:-}" ]; }; then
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
Name=Start Tapedeck
Comment=Starts Tapedeck's server in Linux and opens Tapedeck in Chrome
Exec=$exec_val
Icon=$ICON_PATH
Terminal=false
Categories=AudioVideo;Audio;Music;Player;
StartupNotify=false
EOF
  chmod 0644 "$DESKTOP_FILE.tmp"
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
Environment="$path_env" "TAPEDECK_SETUP=open" "TAPEDECK_INSTALL=chromebook"$extra_env
WorkingDirectory=$work_p
Restart=always
RestartSec=10
StandardOutput=append:$log_p
StandardError=append:$log_p

[Install]
WantedBy=default.target
EOF
  chmod 0644 "$UNIT_FILE.tmp"
  mv "$UNIT_FILE.tmp" "$UNIT_FILE"
}

do_install() {
  ensure_linux
  ensure_curl
  PORT="$(resolve_port)"
  DATA_DIR="$(resolve_data_dir)"

  ensure_git
  UV_BIN="$(ensure_uv)"

  prev_running=""
  if has_user_systemd; then
    if systemctl --user is-active --quiet "$UNIT_NAME" 2>/dev/null; then
      prev_running="systemd"
    fi
    systemctl --user stop "$UNIT_NAME" >/dev/null 2>&1 || true
  fi
  if [ -z "$prev_running" ] && [ -f "$PID_FILE" ]; then
    old_pid="$(cat "$PID_FILE" 2>/dev/null || true)"
    case "$old_pid" in
      *[!0-9]*|"") ;;
      *)
        if kill -0 "$old_pid" 2>/dev/null && pid_is_tapedeck "$old_pid"; then
          prev_running="fallback"
        fi
        ;;
    esac
  fi
  stop_fallback_pid

  venv_replaced=0
  restore_previous_server() {
    [ -n "$prev_running" ] || return 0
    if [ "$venv_replaced" = "1" ]; then
      err "update failed and Tapedeck was stopped. Re-run the installer once fixed, or open 'Start Tapedeck'."
      return 0
    fi
    if [ -x "$LAUNCHER" ] && TAPEDECK_WAIT="${TAPEDECK_WAIT:-15}" "$LAUNCHER" --start-only >/dev/null 2>&1; then
      err "update failed; restarted your previous Tapedeck server."
      return 0
    fi
    err "update failed and Tapedeck was stopped. Open 'Start Tapedeck' to start it again."
  }

  say "Installing Tapedeck and its audio tools (this takes a minute on first run)..."
  if ! "$UV_BIN" tool install --python 3.13 --with "deno>=2.0,<3" --with "yt-dlp-ejs" --force --upgrade "$REPO_URL"; then
    restore_previous_server
    exit 1
  fi
  venv_replaced=1

  TOOL_DIR="$("$UV_BIN" tool dir 2>/dev/null || printf '%s\n' "$HOME/.local/share/uv/tools")"
  VENV_BIN="$TOOL_DIR/tapedeck/bin"
  if [ ! -x "$VENV_BIN/tapedeck" ]; then
    err "tapedeck executable not found at $VENV_BIN/tapedeck"
    restore_previous_server
    exit 1
  fi
  deno_err=""
  node_err=""
  if [ ! -x "$VENV_BIN/deno" ] || ! deno_err="$("$VENV_BIN/deno" --version 2>&1)"; then
    if [ ! -x "$VENV_BIN/deno" ]; then
      say "deno was not found in the install; falling back to Node.js 22+..." >&2
    else
      say "deno could not run on this CPU; falling back to Node.js 22+..." >&2
    fi
    if ! "$UV_BIN" tool install --python 3.13 --with "nodejs-wheel>=22" --with "yt-dlp-ejs" --force --upgrade "$REPO_URL"; then
      restore_previous_server
      exit 1
    fi
    if [ ! -x "$VENV_BIN/tapedeck" ]; then
      err "tapedeck executable not found at $VENV_BIN/tapedeck"
      restore_previous_server
      exit 1
    fi
    if [ ! -x "$VENV_BIN/node" ] || ! node_err="$("$VENV_BIN/node" --version 2>&1)"; then
      err "no working JavaScript runtime (deno or node) could be installed for YouTube playback."
      [ -n "$deno_err" ] && err "deno: $deno_err"
      [ -n "$node_err" ] && err "node: $node_err"
      restore_previous_server
      exit 1
    fi
  fi

  say "Setting up local tokens, music folder, and app icon..."
  (umask 077; env -u CLAUDECODE -u AI_AGENT -u TAPEDECK_SCOPE "$VENV_BIN/tapedeck" token --init >/dev/null)
  LIB_DIR="$(resolve_library_dir)"
  ensure_library_env "$LIB_DIR"
  remember_settings "$PORT"
  # The server log holds the first-run setup code: only this user may read it.
  mkdir -p "$STATE_DIR"
  chmod 0700 "$STATE_DIR"

  "$VENV_BIN/python" - "$ICON_PATH" <<'PY'
import importlib.resources, pathlib, shutil, sys
res = importlib.resources.files("tapedeck.web").joinpath("icon-512.png")
with importlib.resources.as_file(res) as src:
    dst = pathlib.Path(sys.argv[1])
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(src, dst)
PY
  chmod 0644 "$ICON_PATH"

  CERT_FILE="$("$VENV_BIN/python" -c 'import certifi; print(certifi.where())' 2>/dev/null || true)"

  write_launcher "$VENV_BIN" "$PORT" "$CERT_FILE"
  write_desktop_entry
  write_systemd_unit "$VENV_BIN" "$PORT" "$CERT_FILE"

  say "Starting Tapedeck server on http://localhost:$PORT..."
  if curl -fsS --max-time 2 "http://127.0.0.1:${PORT}/api/health" >/dev/null 2>&1; then
    err "another Tapedeck server is already running on port $PORT (not managed by $UNIT_NAME)."
    err "Stop that server first, or re-run with TAPEDECK_PORT=<free-port>."
    exit 1
  fi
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
  say "Next time, open 'Start Tapedeck' from your Chromebook launcher. It starts Linux and"
  say "Tapedeck's server, then opens Tapedeck. After you restart your Chromebook, open"
  say "'Start Tapedeck' first: the Tapedeck app window can't start Linux by itself."
  say "Tip: click 'Install app' in Tapedeck's sidebar for its own window, then right-click"
  say "its icon on the shelf and choose Pin."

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
