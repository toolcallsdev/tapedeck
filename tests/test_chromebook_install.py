"""End-to-end and static checks for the Chromebook Option B installer and website guide."""

import os
import pathlib
import re
import shutil
import signal
import socket
import stat
import struct
import subprocess
import sys
import time
import urllib.error
import urllib.request

from tapedeck import config

REPO = pathlib.Path(__file__).resolve().parents[1]
SCRIPT = REPO / "site" / "chromebook.sh"
SITE_INDEX = REPO / "site" / "index.html"
SITE_PLAY = REPO / "site" / "play" / "index.html"


def _free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


def _write_exec(path: pathlib.Path, content: str) -> None:
    path.write_text(content, encoding="utf-8")
    path.chmod(0o755)


def _write_fake_uname(fake_bin: pathlib.Path, os_name: str = "Linux", arch: str = "x86_64") -> None:
    _write_exec(
        fake_bin / "uname",
        f"""#!/bin/sh
case "${{1:-}}" in
  -m) printf '%s\\n' '{arch}' ;;
  *) printf '%s\\n' '{os_name}' ;;
esac
""",
    )


def _health_ok(port: int) -> bool:
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{port}/api/health", timeout=1) as r:
            return r.status == 200
    except (urllib.error.URLError, OSError):
        return False


def _stop_pid_file(pid_file: pathlib.Path) -> None:
    if not pid_file.exists():
        return
    try:
        pid = int(pid_file.read_text(encoding="utf-8").strip())
        os.kill(pid, signal.SIGTERM)
    except (ValueError, OSError):
        pass


def test_chromebook_script_syntax_and_shellcheck():
    r = subprocess.run(["/bin/sh", "-n", str(SCRIPT)], capture_output=True, text=True, check=False)
    assert r.returncode == 0, r.stderr

    dash = shutil.which("dash") or ("/bin/dash" if pathlib.Path("/bin/dash").exists() else None)
    if dash:
        r = subprocess.run([dash, "-n", str(SCRIPT)], capture_output=True, text=True, check=False)
        assert r.returncode == 0, r.stderr

    sc = shutil.which("shellcheck")
    if sc:
        r = subprocess.run([sc, "-s", "sh", str(SCRIPT)], capture_output=True, text=True, check=False)
        assert r.returncode == 0, r.stdout + r.stderr


def test_chromebook_rejects_non_linux_32bit_arch_and_privileged_port(tmp_path):
    fake_bin = tmp_path / "bin"
    fake_bin.mkdir()
    _write_exec(fake_bin / "uv-fail", "#!/bin/sh\necho 'unexpected uv call' >&2; exit 99\n")
    base_env = {
        **os.environ,
        "HOME": str(tmp_path / "home"),
        "PATH": f"{fake_bin}:{os.environ['PATH']}",
        "TAPEDECK_UV_BIN": str(fake_bin / "uv-fail"),
    }

    _write_fake_uname(fake_bin, "Darwin", "arm64")
    r = subprocess.run(["/bin/sh", str(SCRIPT)], env=base_env, capture_output=True, text=True, check=False)
    assert r.returncode != 0
    assert "gettapedeck.pages.dev" in r.stderr

    _write_fake_uname(fake_bin, "Linux", "armv7l")
    r = subprocess.run(["/bin/sh", str(SCRIPT)], env=base_env, capture_output=True, text=True, check=False)
    assert r.returncode != 0
    assert "64-bit" in r.stderr

    _write_fake_uname(fake_bin, "Linux", "aarch64")
    r = subprocess.run(
        ["/bin/sh", str(SCRIPT)], env={**base_env, "TAPEDECK_PORT": "80"}, capture_output=True, text=True, check=False,
    )
    assert r.returncode != 0
    assert "1024" in r.stderr


def test_chromebook_escaping_helpers_handle_special_chars():
    """Verify systemd and Desktop Entry escaping helpers with spaces, %, $, and quotes."""
    src = SCRIPT.read_text(encoding="utf-8")
    # Extract the helper functions without executing the top-level dispatch.
    body = src.split("\ncase \"${1:-}\" in", 1)[0]
    probe = body + r"""
printf 'DQ=%s\n' "$(sd_escape_dq '/home/my user/a%b/$c/"q"')"
printf 'ENV=%s\n' "$(sd_escape_env 'PATH=/home/my user/a%b/$c/"q"')"
printf 'PATH=%s\n' "$(sd_escape_path '/home/a%b/c')"
printf 'EXEC_PLAIN=%s\n' "$(desktop_escape_exec '/home/alice/.local/bin/tapedeck-chromebook')"
printf 'EXEC_PCT=%s\n' "$(desktop_escape_exec '/home/a%b/tapedeck')"
printf 'EXEC_SPECIAL=%s\n' "$(desktop_escape_exec '/home/my user/a%b/$c/"q"')"
"""
    sh = shutil.which("dash") or ("/bin/dash" if pathlib.Path("/bin/dash").exists() else "/bin/sh")
    r = subprocess.run([sh, "-c", probe], capture_output=True, text=True, check=False)
    assert r.returncode == 0, r.stderr
    lines = dict(line.split("=", 1) for line in r.stdout.strip().splitlines())
    assert lines["DQ"] == r'/home/my user/a%%b/$$c/\"q\"'
    assert lines["ENV"] == r'PATH=/home/my user/a%%b/$c/\"q\"'
    assert lines["PATH"] == "/home/a%%b/c"
    assert lines["EXEC_PLAIN"] == "/home/alice/.local/bin/tapedeck-chromebook"
    assert lines["EXEC_PCT"] == "/home/a%%b/tapedeck"
    assert lines["EXEC_SPECIAL"] == r'"/home/my user/a%%b/\\$c/\\"q\\""'


def test_chromebook_end_to_end_install_upgrade_and_uninstall(tmp_path, monkeypatch):
    """Run site/chromebook.sh against a real local tapedeck server in a temp HOME."""
    home = tmp_path / "home"
    home.mkdir()
    fake_bin = tmp_path / "fake-bin"
    fake_bin.mkdir()
    tool_dir = tmp_path / "uv-tools"
    venv_bin = tool_dir / "tapedeck" / "bin"
    opened_log = tmp_path / "opened.log"
    uv_log = tmp_path / "uv.log"
    port = _free_port()

    _write_fake_uname(fake_bin, "Linux", "x86_64")
    _write_exec(
        fake_bin / "garcon-url-handler",
        f"#!/bin/sh\nprintf '%s\\n' \"$1\" >> '{opened_log}'\n",
    )
    # Build the fake uv shim that populates tool_dir/tapedeck/bin with this repo's real Python/tapedeck.
    py = sys.executable
    src_dir = str(REPO / "src")
    _write_exec(
        fake_bin / "uv",
        f"""#!/bin/sh
set -eu
printf '%s\\n' "$*" >> '{uv_log}'
case "${{1:-}} ${{2:-}}" in
  "tool dir")
    printf '%s\\n' '{tool_dir}'
    ;;
  "tool install")
    mkdir -p '{venv_bin}'
    cat > '{venv_bin}/python' <<'PYSH'
#!/bin/sh
PYTHONPATH='{src_dir}' exec '{py}' "$@"
PYSH
    cat > '{venv_bin}/tapedeck' <<'TDSH'
#!/bin/sh
PYTHONPATH='{src_dir}' exec '{py}' -c 'import sys; from tapedeck.cli import main; main(sys.argv[1:])' "$@"
TDSH
    cat > '{venv_bin}/deno' <<'DNSH'
#!/bin/sh
printf 'deno 2.9.9\\n'
DNSH
    chmod 0755 '{venv_bin}/python' '{venv_bin}/tapedeck' '{venv_bin}/deno'
    ;;
  "tool uninstall")
    rm -rf '{tool_dir}/tapedeck'
    ;;
  *)
    exit 1
    ;;
esac
""",
    )

    # Plant an unrelated desktop-app unit to prove chromebook.sh never overwrites or deletes it.
    desktop_unit = home / ".config" / "systemd" / "user" / "tapedeck-server.service"
    desktop_unit.parent.mkdir(parents=True, exist_ok=True)
    desktop_unit.write_text("# desktop app unit\n", encoding="utf-8")

    # Deliberately set AI agent env vars (CLAUDECODE, AI_AGENT, TAPEDECK_SCOPE=agent) to prove
    # the installer strips them before `tapedeck token --init`.
    env = {
        **os.environ,
        "HOME": str(home),
        "PATH": f"{fake_bin}:{os.environ['PATH']}",
        "TAPEDECK_PORT": str(port),
        "TAPEDECK_NO_SYSTEMD": "1",
        "TAPEDECK_UV_BIN": str(fake_bin / "uv"),
        "CLAUDECODE": "1",
        "AI_AGENT": "1",
        "TAPEDECK_SCOPE": "agent",
    }
    pid_file = home / ".local" / "state" / "tapedeck-chromebook" / "server.pid"
    try:
        # 1. Fresh install
        r = subprocess.run(["/bin/sh", str(SCRIPT)], env=env, capture_output=True, text=True, check=False, timeout=45)
        assert r.returncode == 0, f"stdout:\n{r.stdout}\nstderr:\n{r.stderr}"
        assert _health_ok(port), "tapedeck server did not answer /api/health"

        # Setup code generated by real tapedeck server and printed by installer
        setup_code_file = home / ".local" / "share" / "tapedeck" / "setup-code"
        assert setup_code_file.exists(), "expected TAPEDECK_SETUP=open to create setup-code"
        code = setup_code_file.read_text(encoding="utf-8").strip()
        assert len(code) == 14 and code in r.stdout

        # Token env file created with mode 0600
        env_file = home / ".config" / "tapedeck" / "env"
        assert env_file.exists()
        assert stat.S_IMODE(env_file.stat().st_mode) == 0o600
        first_env = env_file.read_text(encoding="utf-8")
        assert "TAPEDECK_OWNER_TOKEN=" in first_env
        assert f"TAPEDECK_LIBRARY={home / 'Music' / 'Tapedeck'}" in first_env
        assert (home / "Music" / "Tapedeck").is_dir()

        # Icon extracted as real 512x512 PNG
        icon_file = home / ".local" / "share" / "icons" / "hicolor" / "512x512" / "apps" / "tapedeck.png"
        icon_bytes = icon_file.read_bytes()
        assert icon_bytes[:8] == b"\x89PNG\r\n\x1a\n"
        assert struct.unpack(">II", icon_bytes[16:24]) == (512, 512)

        # Desktop entry + Chromebook systemd unit + launcher created cleanly; desktop app unit untouched
        launcher = home / ".local" / "bin" / "tapedeck-chromebook"
        desktop = home / ".local" / "share" / "applications" / "tapedeck.desktop"
        unit = home / ".config" / "systemd" / "user" / "tapedeck-chromebook.service"
        assert launcher.exists() and os.access(launcher, os.X_OK)
        assert desktop_unit.read_text(encoding="utf-8") == "# desktop app unit\n"
        desktop_text = desktop.read_text(encoding="utf-8")
        assert "Name=Start Tapedeck" in desktop_text
        assert f"Exec={launcher}" in desktop_text
        assert f"Icon={icon_file}" in desktop_text
        unit_text = unit.read_text(encoding="utf-8")
        assert f"--host 0.0.0.0 --port {port}" in unit_text
        assert "TAPEDECK_SETUP=open" in unit_text
        assert "After=network-online.target" not in unit_text

        # Prove the exact PATH written to the systemd unit resolves deno in the venv (not a fallback)
        m_path = re.search(r'Environment="PATH=([^"]+)"', unit_text)
        assert m_path, f"PATH missing from systemd unit:\n{unit_text}"
        assert shutil.which("deno", path=m_path.group(1)) == str(venv_bin / "deno")
        monkeypatch.setenv("PATH", m_path.group(1))
        assert config.js_runtimes() == {"deno": {}}

        # Validate unit syntax with systemd-analyze when available
        sd_analyze = shutil.which("systemd-analyze")
        if sd_analyze:
            chk = subprocess.run([sd_analyze, "verify", str(unit)], capture_output=True, text=True, check=False)
            assert chk.returncode == 0, chk.stdout + chk.stderr

        # Generated launcher itself passes dash -n and shellcheck
        dash = shutil.which("dash") or ("/bin/dash" if pathlib.Path("/bin/dash").exists() else None)
        if dash:
            chk = subprocess.run([dash, "-n", str(launcher)], capture_output=True, text=True, check=False)
            assert chk.returncode == 0, chk.stderr
        sc = shutil.which("shellcheck")
        if sc:
            chk = subprocess.run([sc, "-s", "sh", str(launcher)], capture_output=True, text=True, check=False)
            assert chk.returncode == 0, chk.stdout + chk.stderr

        # Browser opener ran with http://localhost:<port>
        # The launcher opens Chrome in the background; on a busy machine that can take a few seconds.
        for _ in range(100):
            if opened_log.exists() and f"http://localhost:{port}" in opened_log.read_text(encoding="utf-8"):
                break
            time.sleep(0.1)
        assert opened_log.exists() and f"http://localhost:{port}" in opened_log.read_text(encoding="utf-8"), r.stdout + r.stderr

        # Launcher --status reports running
        st = subprocess.run([str(launcher), "--status"], env=env, capture_output=True, text=True, check=False)
        assert st.returncode == 0 and f"running (http://localhost:{port})" in st.stdout

        assert f"TAPEDECK_PORT={port}" in first_env, "the port must be saved so a plain re-run keeps it"

        # 2. Idempotent re-run (update) preserves existing tokens, replaces the server process, and stays healthy.
        # The plain update command has no TAPEDECK_PORT: the saved one must be used.
        old_pid = pid_file.read_text(encoding="utf-8").strip()
        env_update = {k: v for k, v in env.items() if k != "TAPEDECK_PORT"}
        r2 = subprocess.run(["/bin/sh", str(SCRIPT)], env=env_update, capture_output=True, text=True, check=False, timeout=45)
        assert r2.returncode == 0, r2.stderr
        assert env_file.read_text(encoding="utf-8") == first_env
        assert _health_ok(port), "server not healthy after upgrade re-run"
        new_pid = pid_file.read_text(encoding="utf-8").strip()
        assert new_pid != old_pid, "the update must stop the old server and start the new one"
        try:
            os.kill(int(old_pid), 0)
            raise AssertionError("the old server is still running after the update")
        except ProcessLookupError:
            pass

        # 3. Uninstall stops server, removes integration files, keeps user data & desktop app unit
        u = subprocess.run(
            ["/bin/sh", str(SCRIPT), "--uninstall"], env=env, capture_output=True, text=True, check=False, timeout=20,
        )
        assert u.returncode == 0, u.stderr
        assert not _health_ok(port), "server still running after --uninstall"
        assert not desktop.exists()
        assert not icon_file.exists()
        assert not unit.exists()
        assert not launcher.exists()
        assert desktop_unit.read_text(encoding="utf-8") == "# desktop app unit\n"
        assert (home / ".local" / "share" / "tapedeck").exists()
        assert str(env_file) in u.stdout
        assert "tool uninstall tapedeck" in uv_log.read_text(encoding="utf-8")
    finally:
        _stop_pid_file(pid_file)


def test_chromebook_systemd_branch_does_not_spawn_duplicate_fallback(tmp_path):
    """When systemctl --user is active, the launcher uses systemd and never spawns a competing fallback PID."""
    home = tmp_path / "home"
    home.mkdir()
    fake_bin = tmp_path / "fake-bin"
    fake_bin.mkdir()
    tool_dir = tmp_path / "uv-tools"
    venv_bin = tool_dir / "tapedeck" / "bin"
    sd_log = tmp_path / "systemctl.log"
    sd_pid = tmp_path / "systemd.pid"
    port = _free_port()
    py = sys.executable
    src_dir = str(REPO / "src")

    _write_fake_uname(fake_bin, "Linux", "aarch64")
    _write_exec(fake_bin / "garcon-url-handler", "#!/bin/sh\nexit 0\n")
    _write_exec(
        fake_bin / "uv",
        f"""#!/bin/sh
set -eu
case "${{1:-}} ${{2:-}}" in
  "tool dir") printf '%s\\n' '{tool_dir}' ;;
  "tool install")
    mkdir -p '{venv_bin}'
    cat > '{venv_bin}/python' <<'PYSH'
#!/bin/sh
PYTHONPATH='{src_dir}' exec '{py}' "$@"
PYSH
    cat > '{venv_bin}/tapedeck' <<'TDSH'
#!/bin/sh
PYTHONPATH='{src_dir}' exec '{py}' -c 'import sys; from tapedeck.cli import main; main(sys.argv[1:])' "$@"
TDSH
    cat > '{venv_bin}/deno' <<'DNSH'
#!/bin/sh
printf 'deno 2.9.9\\n'
DNSH
    chmod 0755 '{venv_bin}/python' '{venv_bin}/tapedeck' '{venv_bin}/deno'
    ;;
  "tool uninstall") rm -rf '{tool_dir}/tapedeck' ;;
esac
""",
    )
    _write_exec(
        fake_bin / "systemctl",
        f"""#!/bin/sh
set -eu
printf '%s\\n' "$*" >> '{sd_log}'
case "$*" in
  "--user show-environment") exit 0 ;;
  "--user daemon-reload"|"--user enable "*) exit 0 ;;
  "--user restart "*|"--user start "*)
    if [ -f '{sd_pid}' ]; then
      old="$(cat '{sd_pid}' 2>/dev/null || true)"
      [ -n "$old" ] && kill "$old" 2>/dev/null || true
    fi
    TAPEDECK_SETUP=open nohup '{venv_bin}/tapedeck' serve --host 0.0.0.0 --port {port} >/dev/null 2>&1 </dev/null &
    printf '%s\\n' "$!" > '{sd_pid}'
    exit 0
    ;;
  "--user disable --now "*|"--user stop "*)
    if [ -f '{sd_pid}' ]; then
      old="$(cat '{sd_pid}' 2>/dev/null || true)"
      [ -n "$old" ] && kill "$old" 2>/dev/null || true
      rm -f '{sd_pid}'
    fi
    exit 0
    ;;
esac
exit 0
""",
    )

    env = {
        **os.environ,
        "HOME": str(home),
        "PATH": f"{fake_bin}:{os.environ['PATH']}",
        "TAPEDECK_PORT": str(port),
        "TAPEDECK_UV_BIN": str(fake_bin / "uv"),
    }
    for agent_var in ("CLAUDECODE", "AI_AGENT", "TAPEDECK_SCOPE"):
        env.pop(agent_var, None)
    fallback_pid = home / ".local" / "state" / "tapedeck-chromebook" / "server.pid"
    try:
        r = subprocess.run(["/bin/sh", str(SCRIPT)], env=env, capture_output=True, text=True, check=False, timeout=45)
        assert r.returncode == 0, f"stdout:\n{r.stdout}\nstderr:\n{r.stderr}"
        assert _health_ok(port)
        assert not fallback_pid.exists(), "fallback PID file must not be created when systemd succeeded"
        sd_calls = sd_log.read_text(encoding="utf-8")
        assert "--user restart tapedeck-chromebook.service" in sd_calls
    finally:
        _stop_pid_file(sd_pid)
        _stop_pid_file(fallback_pid)


def test_site_chromebook_guide_and_js_syntax(tmp_path):
    index_html = SITE_INDEX.read_text(encoding="utf-8")
    play_html = SITE_PLAY.read_text(encoding="utf-8")

    # Exact URL consistency across the site and script
    install_cmd = "curl -fsSL https://gettapedeck.pages.dev/chromebook.sh | sh"
    uninstall_cmd = f"{install_cmd} -s -- --uninstall"
    assert install_cmd in index_html
    assert uninstall_cmd in index_html
    assert "64-bit" in index_html
    assert 'data-os="chromebook" id="chromebook"' in index_html
    assert "/CrOS/.test(ua)" in index_html
    assert "/CrOS/.test(ua)" in play_html
    assert 'href="/#chromebook"' in play_html

    # Syntax-check every inline <script> block in both pages with node
    node = shutil.which("node")
    if node:
        for page_name, html in (("index.html", index_html), ("play/index.html", play_html)):
            scripts = re.findall(r"<script>(.*?)</script>", html, flags=re.DOTALL)
            assert scripts, f"no inline <script> in {page_name}"
            for i, body in enumerate(scripts):
                js_file = tmp_path / f"{page_name.replace('/', '_')}_{i}.js"
                js_file.write_text(body, encoding="utf-8")
                chk = subprocess.run([node, "--check", str(js_file)], capture_output=True, text=True, check=False)
                assert chk.returncode == 0, f"{page_name} script #{i}: {chk.stderr}"


def _script_functions() -> str:
    """The installer's functions without running its top-level dispatch."""
    return SCRIPT.read_text(encoding="utf-8").split("\ncase \"${1:-}\" in", 1)[0]


def _sh() -> str:
    return shutil.which("dash") or ("/bin/dash" if pathlib.Path("/bin/dash").exists() else "/bin/sh")


def test_env_file_edits_survive_missing_newline_and_empty_values(tmp_path, monkeypatch):
    """A file whose last line has no newline, or an empty TAPEDECK_LIBRARY=, must still end up with good values."""
    env_file = tmp_path / "env"
    env_file.write_text("TAPEDECK_OWNER_TOKEN=tok1\nexport TAPEDECK_LIBRARY=\nTAPEDECK_AGENT_TOKEN=tok2", encoding="utf-8")
    probe = _script_functions() + f"""
ENV_FILE='{env_file}'
ensure_library_env '{tmp_path / "music"}'
remember_settings 4545
"""
    r = subprocess.run([_sh(), "-c", probe], env={**os.environ, "TAPEDECK_DATA": str(tmp_path / "data")},
                       capture_output=True, text=True, check=False)
    assert r.returncode == 0, r.stderr
    assert stat.S_IMODE(env_file.stat().st_mode) == 0o600
    for k in ("TAPEDECK_OWNER_TOKEN", "TAPEDECK_AGENT_TOKEN", "TAPEDECK_LIBRARY", "TAPEDECK_PORT", "TAPEDECK_DATA"):
        monkeypatch.delenv(k, raising=False)
    config.load_env_file(env_file)
    assert os.environ["TAPEDECK_OWNER_TOKEN"] == "tok1"
    assert os.environ["TAPEDECK_AGENT_TOKEN"] == "tok2"
    assert os.environ["TAPEDECK_LIBRARY"] == str(tmp_path / "music")
    assert os.environ["TAPEDECK_PORT"] == "4545"
    assert os.environ["TAPEDECK_DATA"] == str(tmp_path / "data")
    assert env_file.read_text(encoding="utf-8").count("TAPEDECK_LIBRARY=") == 1


def _stubborn_server(tmp_path: pathlib.Path) -> subprocess.Popen:
    """A process named like the server that ignores SIGTERM, as a server busy with a stream can."""
    script = tmp_path / "tapedeck-stub.sh"
    script.write_text("trap '' TERM\nwhile :; do sleep 0.2; done\n", encoding="utf-8")
    p = subprocess.Popen(["/bin/sh", str(script)], start_new_session=True)
    time.sleep(0.3)
    return p


def test_stop_escalates_and_keeps_pid_file_until_the_server_is_gone(tmp_path):
    pid_file = tmp_path / "server.pid"
    p = _stubborn_server(tmp_path)
    try:
        pid_file.write_text(f"{p.pid}\n", encoding="utf-8")
        probe = _script_functions() + f"\nPID_FILE='{pid_file}'\nstop_fallback_pid\n"
        r = subprocess.run([_sh(), "-c", probe], capture_output=True, text=True, check=False, timeout=20)
        assert r.returncode == 0, r.stderr
        assert p.wait(timeout=5) is not None, "a server that ignores SIGTERM must get SIGKILL"
        assert not pid_file.exists()
    finally:
        if p.poll() is None:
            p.kill()


def test_launcher_waits_for_a_server_that_is_still_starting(tmp_path):
    """A second click while the first server starts must not start another one (it would lose the port)."""
    home = tmp_path / "home"
    venv_bin = tmp_path / "venv" / "bin"
    venv_bin.mkdir(parents=True)
    starts = tmp_path / "starts.log"
    _write_exec(venv_bin / "tapedeck", f"#!/bin/sh\nprintf 'start\\n' >> '{starts}'\n")
    p = _stubborn_server(tmp_path)
    try:
        env = {**os.environ, "HOME": str(home), "TAPEDECK_NO_SYSTEMD": "1", "TAPEDECK_WAIT": "1"}
        probe = _script_functions() + f"""
HOME='{home}'
BIN_DIR="$HOME/.local/bin"; LAUNCHER="$BIN_DIR/tapedeck-chromebook"
STATE_DIR="$HOME/.local/state/tapedeck-chromebook"; PID_FILE="$STATE_DIR/server.pid"
write_launcher '{venv_bin}' {_free_port()} ''
mkdir -p "$STATE_DIR"; printf '%s\\n' {p.pid} > "$PID_FILE"
"$LAUNCHER" --start-only || true
"""
        r = subprocess.run([_sh(), "-c", probe], env=env, capture_output=True, text=True, check=False, timeout=30)
        assert "did not answer" in r.stderr, r.stdout + r.stderr
        assert not starts.exists(), "a second server was started while the first was still starting"
        launcher = home / ".local" / "bin" / "tapedeck-chromebook"
        sc = shutil.which("shellcheck")
        if sc:
            chk = subprocess.run([sc, "-s", "sh", str(launcher)], capture_output=True, text=True, check=False)
            assert chk.returncode == 0, chk.stdout + chk.stderr
    finally:
        p.kill()
