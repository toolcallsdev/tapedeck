"""End-to-end and static checks for the Chromebook Option B installer and website guide."""

import json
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

import pytest

from tapedeck import config

REPO = pathlib.Path(__file__).resolve().parents[1]
SCRIPT = REPO / "site" / "chromebook.sh"
SITE_INDEX = REPO / "site" / "index.html"
SITE_PLAY = REPO / "site" / "play.html"
SITE_REDIRECTS = REPO / "site" / "_redirects"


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

        # Icon extracted as real 512x512 PNG with mode 0644
        icon_file = home / ".local" / "share" / "icons" / "hicolor" / "512x512" / "apps" / "tapedeck.png"
        icon_bytes = icon_file.read_bytes()
        assert icon_bytes[:8] == b"\x89PNG\r\n\x1a\n"
        assert struct.unpack(">II", icon_bytes[16:24]) == (512, 512)
        assert stat.S_IMODE(icon_file.stat().st_mode) == 0o644

        # Desktop entry + Chromebook systemd unit + launcher created cleanly with expected modes; desktop app unit untouched
        launcher = home / ".local" / "bin" / "tapedeck-chromebook"
        desktop = home / ".local" / "share" / "applications" / "tapedeck.desktop"
        unit = home / ".config" / "systemd" / "user" / "tapedeck-chromebook.service"
        assert launcher.exists() and os.access(launcher, os.X_OK)
        assert stat.S_IMODE(desktop.stat().st_mode) == 0o644
        assert stat.S_IMODE(unit.stat().st_mode) == 0o644
        assert desktop_unit.read_text(encoding="utf-8") == "# desktop app unit\n"
        desktop_text = desktop.read_text(encoding="utf-8")
        assert "Name=Start Tapedeck" in desktop_text
        expected_exec = f'Exec="{launcher}"' if " " in str(launcher) else f"Exec={launcher}"
        assert expected_exec in desktop_text
        assert f"Icon={icon_file}" in desktop_text
        unit_text = unit.read_text(encoding="utf-8")
        assert f"--host 0.0.0.0 --port {port}" in unit_text
        assert "TAPEDECK_SETUP=open" in unit_text
        assert "TAPEDECK_INSTALL=chromebook" in unit_text and "TAPEDECK_INSTALL=chromebook" in launcher.read_text(encoding="utf-8")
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

        # 3. An update while the drive with the music folder is not connected (nothing can be created there) still ends
        # with a running server, and keeps the folder.
        (tmp_path / "usb").write_text("")
        away = first_env.replace(f"TAPEDECK_LIBRARY={home / 'Music' / 'Tapedeck'}\n", f"TAPEDECK_LIBRARY={tmp_path / 'usb' / 'Music'}\n")
        assert away != first_env
        env_file.write_text(away, encoding="utf-8")
        r3 = subprocess.run(["/bin/sh", str(SCRIPT)], env=env_update, capture_output=True, text=True, check=False, timeout=45)
        assert _health_ok(port), f"the update left the server off (exit {r3.returncode}):\n{r3.stderr}"
        assert r3.returncode == 0 and str(tmp_path / "usb" / "Music") in r3.stderr
        assert env_file.read_text(encoding="utf-8") == away

        # 4. Uninstall stops server, removes integration files, keeps user data & desktop app unit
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
    redirects = SITE_REDIRECTS.read_text(encoding="utf-8")

    # Exact URL consistency across the site and script
    install_cmd = "curl -fsSL https://gettapedeck.pages.dev/chromebook.sh | sh"
    uninstall_cmd = f"{install_cmd} -s -- --uninstall"
    assert install_cmd in index_html
    assert uninstall_cmd in index_html
    assert "64-bit" in index_html
    assert "ChromeOS" in index_html
    assert "Chromebook" in index_html
    assert 'data-os="chromebook" id="chromebook"' in index_html
    assert "/CrOS/.test(ua)" in index_html
    assert "/CrOS/.test(ua)" in play_html
    assert "userAgentData" in play_html
    assert 'href="/#chromebook"' in play_html
    assert not (REPO / "site" / "play" / "index.html").exists()
    assert re.search(r"^/play/\*\s+/play\s+200$", redirects, flags=re.MULTILINE)

    # Syntax-check every inline <script> block in both pages with node
    node = shutil.which("node")
    if node:
        for page_name, html in (("index.html", index_html), ("play.html", play_html)):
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
        monkeypatch.setenv(k, "")
        monkeypatch.delenv(k)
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


def test_tilde_expansion_and_read_env_var_quotes(tmp_path):
    """Tilde paths expand against $HOME (never creating literal ./~) and read_env_var handles single/double quotes."""
    home = tmp_path / "home"
    home.mkdir()
    workdir = tmp_path / "cwd"
    workdir.mkdir()
    env_file = tmp_path / "env"
    env_file.write_bytes(
        b"TAPEDECK_DATA='~/quoted-data'\n"
        b'export TAPEDECK_LIBRARY="~/quoted-lib"\n'
        b"TAPEDECK_APOSTROPHE=\"/home/o'brien/music\"\n"
        b"TAPEDECK_BACKSLASH='/tmp/a\\b'\n"
        b"TAPEDECK_CRLF='crlf-val'\r\n",
    )
    probe = _script_functions() + f"""
HOME='{home}'
ENV_FILE='{env_file}'
printf 'RD_DATA=%s\\n' "$(read_env_var TAPEDECK_DATA)"
printf 'RD_LIB=%s\\n' "$(read_env_var TAPEDECK_LIBRARY)"
printf 'RD_APO=%s\\n' "$(read_env_var TAPEDECK_APOSTROPHE)"
printf 'RD_BS=%s\\n' "$(read_env_var TAPEDECK_BACKSLASH)"
printf 'RD_CRLF=%s\\n' "$(read_env_var TAPEDECK_CRLF)"
printf 'RES_DATA=%s\\n' "$(resolve_data_dir)"
printf 'RES_LIB=%s\\n' "$(resolve_library_dir)"
printf 'TILDE_ONLY=%s\\n' "$(expand_tilde '~')"
printf 'TILDE_OTHER=%s\\n' "$(expand_tilde '~other/dir')"
ensure_library_env "$(resolve_library_dir)"
"""
    env = {k: v for k, v in os.environ.items() if k not in ("TAPEDECK_DATA", "TAPEDECK_LIBRARY")}
    env["HOME"] = str(home)
    r = subprocess.run([_sh(), "-c", probe], cwd=str(workdir), env=env, capture_output=True, text=True, check=False)
    assert r.returncode == 0, r.stderr
    vals = dict(line.split("=", 1) for line in r.stdout.strip().splitlines())
    assert vals["RD_DATA"] == "~/quoted-data"
    assert vals["RD_LIB"] == "~/quoted-lib"
    assert vals["RD_APO"] == "/home/o'brien/music"
    assert vals["RD_BS"] == r"/tmp/a\b"
    assert vals["RD_CRLF"] == "crlf-val"
    assert vals["RES_DATA"] == str(home / "quoted-data")
    assert vals["RES_LIB"] == str(home / "quoted-lib")
    assert vals["TILDE_ONLY"] == str(home)
    assert vals["TILDE_OTHER"] == "~other/dir"
    assert (home / "quoted-lib").is_dir()
    assert not (workdir / "~").exists(), "must never create a literal ~ directory in cwd"


def test_tapedeck_library_update_persists_on_rerun(tmp_path):
    """Explicit TAPEDECK_LIBRARY on re-run updates ENV_FILE (with tilde expanded); plain re-run keeps it."""
    home = tmp_path / "home"
    home.mkdir()
    env_file = home / ".config" / "tapedeck" / "env"

    # Initial save
    probe = _script_functions() + f"""
HOME='{home}'
ENV_FILE='{env_file}'
LIB_DIR="$(resolve_library_dir)"
ensure_library_env "$LIB_DIR"
remember_settings 4540
"""
    env1 = {k: v for k, v in os.environ.items() if k not in ("TAPEDECK_LIBRARY", "TAPEDECK_DATA")}
    env1["HOME"] = str(home)
    r1 = subprocess.run([_sh(), "-c", probe], env=env1, capture_output=True, text=True, check=False)
    assert r1.returncode == 0, r1.stderr
    assert f"TAPEDECK_LIBRARY={home / 'Music' / 'Tapedeck'}" in env_file.read_text(encoding="utf-8")

    # Re-run with explicit TAPEDECK_LIBRARY=~/new-music
    env2 = {**env1, "TAPEDECK_LIBRARY": "~/new-music", "TAPEDECK_DATA": "~/new-data"}
    r2 = subprocess.run([_sh(), "-c", probe], env=env2, capture_output=True, text=True, check=False)
    assert r2.returncode == 0, r2.stderr
    content2 = env_file.read_text(encoding="utf-8")
    assert f"TAPEDECK_LIBRARY={home / 'new-music'}" in content2
    assert f"TAPEDECK_DATA={home / 'new-data'}" in content2
    assert (home / "new-music").is_dir()

    # Plain re-run without TAPEDECK_LIBRARY preserves ~/new-music
    r3 = subprocess.run([_sh(), "-c", probe], env=env1, capture_output=True, text=True, check=False)
    assert r3.returncode == 0, r3.stderr
    assert env_file.read_text(encoding="utf-8") == content2


def test_ensure_uv_honors_xdg_bin_home_and_reports_curl_failure(tmp_path):
    """ensure_uv downloads to temp file, passes UV_INSTALL_DIR, handles XDG_BIN_HOME, and catches curl failure."""
    home = tmp_path / "home"
    home.mkdir()
    fake_bin = tmp_path / "fake-bin"
    fake_bin.mkdir()
    xdg_bin = tmp_path / "xdg-bin"
    xdg_bin.mkdir()
    uv_tmpdir = tmp_path / "uv-tmp"
    uv_tmpdir.mkdir()

    # Fake curl that writes an installer script verifying UV_INSTALL_DIR is set and writes $UV_INSTALL_DIR/uv.
    _write_exec(
        fake_bin / "curl",
        """#!/bin/sh
out=""
while [ $# -gt 0 ]; do
  if [ "$1" = "-o" ]; then out="$2"; shift 2; else shift; fi
done
cat > "$out" <<'INST'
#!/bin/sh
set -eu
mkdir -p "$UV_INSTALL_DIR"
cat > "$UV_INSTALL_DIR/uv" <<'UV'
#!/bin/sh
printf 'uv 0.9.9\n'
UV
chmod 0755 "$UV_INSTALL_DIR/uv"
INST
""",
    )

    # Provide a clean PATH without system uv so ensure_uv actually runs the installer path.
    minimal_path = f"{fake_bin}:/usr/bin:/bin"
    probe = _script_functions() + """
BIN_DIR="$HOME/.local/bin"
ensure_uv
"""
    env = {
        "HOME": str(home),
        "PATH": minimal_path,
        "XDG_BIN_HOME": str(xdg_bin),
        "TMPDIR": str(uv_tmpdir),
    }
    r = subprocess.run([_sh(), "-c", probe], env=env, capture_output=True, text=True, check=False)
    assert r.returncode == 0, r.stderr
    assert r.stdout.strip() == str(home / ".local" / "bin" / "uv")
    assert list(uv_tmpdir.iterdir()) == [], "temp uv installer script must be cleaned up"

    # Also verify find_uv discovers a pre-existing uv in XDG_BIN_HOME when not on PATH.
    _write_exec(xdg_bin / "uv", "#!/bin/sh\necho ok\n")
    probe_find = _script_functions() + f"""
HOME='{home}'
BIN_DIR='{tmp_path / "empty-bin"}'
find_uv
"""
    rf = subprocess.run([_sh(), "-c", probe_find], env=env, capture_output=True, text=True, check=False)
    assert rf.returncode == 0, rf.stderr
    assert rf.stdout.strip() == str(xdg_bin / "uv")

    # Verify failing curl exits non-zero with clear error and cleans temp file.
    _write_exec(fake_bin / "curl", "#!/bin/sh\nexit 22\n")
    env_fail = {"HOME": str(tmp_path / "home2"), "PATH": minimal_path, "TMPDIR": str(uv_tmpdir)}
    r_fail = subprocess.run([_sh(), "-c", probe], env=env_fail, capture_output=True, text=True, check=False)
    assert r_fail.returncode != 0
    assert "could not download uv installer" in r_fail.stderr
    assert list(uv_tmpdir.iterdir()) == [], "temp file must be removed even on curl failure"


def test_ensure_git_checks_capability_before_messaging_and_supports_root(tmp_path):
    """ensure_git checks root/sudo before printing 'Installing git...' and runs apt-get directly as root."""
    fake_bin = tmp_path / "fake-bin"
    fake_bin.mkdir()
    apt_log = tmp_path / "apt.log"

    # Case 1: non-root, no passwordless sudo -> must NOT say "Installing git..."
    _write_exec(fake_bin / "id", "#!/bin/sh\necho 1000\n")
    _write_exec(fake_bin / "apt-get", f"#!/bin/sh\necho \"$*\" >> '{apt_log}'\n")
    _write_exec(fake_bin / "sudo", "#!/bin/sh\nexit 1\n")
    probe = _script_functions() + "\nensure_git\n"
    r1 = subprocess.run([_sh(), "-c", probe], env={"PATH": str(fake_bin), "HOME": str(tmp_path)},
                        capture_output=True, text=True, check=False)
    assert r1.returncode != 0
    assert "Installing git" not in r1.stdout
    assert "git is not installed" in r1.stderr
    assert not apt_log.exists()

    # Case 2: root (id -u == 0) -> prints "Installing git..." and calls apt-get directly without sudo
    _write_exec(fake_bin / "id", "#!/bin/sh\necho 0\n")
    r2 = subprocess.run([_sh(), "-c", probe], env={"PATH": str(fake_bin), "HOME": str(tmp_path)},
                        capture_output=True, text=True, check=False)
    assert r2.returncode == 0, r2.stderr
    assert "Installing git" in r2.stdout
    log_text = apt_log.read_text(encoding="utf-8")
    assert "update -qq" in log_text and "install -y -qq git ca-certificates" in log_text


def test_upgrade_stops_running_server_before_uv_tool_install(tmp_path):
    """On re-run/upgrade, the running server must be stopped BEFORE uv tool install mutates the venv."""
    home = tmp_path / "home"
    home.mkdir()
    fake_bin = tmp_path / "fake-bin"
    fake_bin.mkdir()
    tool_dir = tmp_path / "uv-tools"
    venv_bin = tool_dir / "tapedeck" / "bin"
    port = _free_port()
    state_dir = home / ".local" / "state" / "tapedeck-chromebook"
    state_dir.mkdir(parents=True)
    pid_file = state_dir / "server.pid"
    alive_during_install = tmp_path / "alive_during_install.txt"

    stub_script = tmp_path / "tapedeck-stub.sh"
    stub_script.write_text("trap '' TERM\nwhile :; do sleep 0.2; done\n", encoding="utf-8")
    # Spawn detached (adopted by PID 1) so the kernel reaps it on exit instead of keeping a pytest-owned zombie.
    old_pid = int(
        subprocess.check_output(
            ["/bin/sh", "-c", f"nohup /bin/sh '{stub_script}' >/dev/null 2>&1 </dev/null & echo $!"],
            text=True,
        ).strip()
    )
    time.sleep(0.2)
    pid_file.write_text(f"{old_pid}\n", encoding="utf-8")

    py = sys.executable
    src_dir = str(REPO / "src")
    _write_fake_uname(fake_bin, "Linux", "x86_64")
    _write_exec(fake_bin / "garcon-url-handler", "#!/bin/sh\nexit 0\n")
    _write_exec(
        fake_bin / "uv",
        f"""#!/bin/sh
set -eu
case "${{1:-}} ${{2:-}}" in
  "tool dir") printf '%s\\n' '{tool_dir}' ;;
  "tool install")
    if kill -0 {old_pid} 2>/dev/null; then
      printf 'ALIVE\\n' > '{alive_during_install}'
    else
      printf 'STOPPED\\n' > '{alive_during_install}'
    fi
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
esac
""",
    )

    env = {
        **os.environ,
        "HOME": str(home),
        "PATH": f"{fake_bin}:{os.environ['PATH']}",
        "TAPEDECK_PORT": str(port),
        "TAPEDECK_NO_SYSTEMD": "1",
        "TAPEDECK_UV_BIN": str(fake_bin / "uv"),
        "TAPEDECK_SKIP_OPEN": "1",
    }
    try:
        r = subprocess.run(["/bin/sh", str(SCRIPT)], env=env, capture_output=True, text=True, check=False, timeout=45)
        assert r.returncode == 0, f"stdout:\n{r.stdout}\nstderr:\n{r.stderr}"
        assert alive_during_install.read_text(encoding="utf-8").strip() == "STOPPED"
    finally:
        try:
            os.kill(old_pid, signal.SIGKILL)
        except OSError:
            pass
        _stop_pid_file(pid_file)


def test_launcher_fast_fails_on_crash_with_log_tail_and_systemd_autorestart(tmp_path):
    """Launcher fails fast (not waiting 30s) on immediate crash or systemd auto-restart, printing log tail."""
    home = tmp_path / "home"
    venv_bin = tmp_path / "venv" / "bin"
    venv_bin.mkdir(parents=True)
    port = _free_port()
    _write_exec(
        venv_bin / "tapedeck",
        "#!/bin/sh\necho 'OSError: [Errno 98] Address already in use' >&2\nexit 1\n",
    )

    # 1. Fallback mode immediate crash
    probe = _script_functions() + f"""
HOME='{home}'
BIN_DIR="$HOME/.local/bin"; LAUNCHER="$BIN_DIR/tapedeck-chromebook"
STATE_DIR="$HOME/.local/state/tapedeck-chromebook"
write_launcher '{venv_bin}' {port} ''
"""
    r_gen = subprocess.run([_sh(), "-c", probe], capture_output=True, text=True, check=False)
    assert r_gen.returncode == 0, r_gen.stderr
    launcher = home / ".local" / "bin" / "tapedeck-chromebook"

    t0 = time.monotonic()
    r_fb = subprocess.run(
        [str(launcher), "--start-only"],
        env={**os.environ, "HOME": str(home), "TAPEDECK_NO_SYSTEMD": "1", "TAPEDECK_WAIT": "30"},
        capture_output=True, text=True, check=False, timeout=15,
    )
    elapsed_fb = time.monotonic() - t0
    assert r_fb.returncode != 0
    assert elapsed_fb < 5.0, f"expected fast fail in fallback mode, took {elapsed_fb:.1f}s"
    assert "Address already in use" in r_fb.stderr

    # 2. Systemd mode auto-restart fast-fail (~2s instead of 30s)
    fake_bin = tmp_path / "sd-bin"
    fake_bin.mkdir()
    unit_file = home / ".config" / "systemd" / "user" / "tapedeck-chromebook.service"
    unit_file.parent.mkdir(parents=True, exist_ok=True)
    unit_file.write_text("[Unit]\n", encoding="utf-8")
    _write_exec(
        fake_bin / "systemctl",
        """#!/bin/sh
case "$*" in
  "--user show-environment") exit 0 ;;
  "--user start "*) exit 0 ;;
  "--user show "*) printf 'activating\\nauto-restart\\n'; exit 0 ;;
esac
exit 0
""",
    )
    t1 = time.monotonic()
    r_sd = subprocess.run(
        [str(launcher), "--start-only"],
        env={**os.environ, "HOME": str(home), "PATH": f"{fake_bin}:{os.environ['PATH']}", "TAPEDECK_WAIT": "30"},
        capture_output=True, text=True, check=False, timeout=15,
    )
    elapsed_sd = time.monotonic() - t1
    assert r_sd.returncode != 0
    assert elapsed_sd < 8.0, f"expected fast fail in systemd auto-restart mode, took {elapsed_sd:.1f}s"
    assert "auto-restart" in r_sd.stderr
    assert "Address already in use" in r_sd.stderr


def test_foreign_tapedeck_port_hijack_warns_in_launcher_and_blocks_install(tmp_path):
    """Launcher warns and still opens Chrome when another Tapedeck holds $PORT; installer refuses to conflict."""
    home = tmp_path / "home"
    venv_bin = tmp_path / "venv" / "bin"
    venv_bin.mkdir(parents=True)
    fake_bin = tmp_path / "fake-bin"
    fake_bin.mkdir()
    opened_log = tmp_path / "opened.log"
    port = _free_port()
    _write_exec(venv_bin / "tapedeck", "#!/bin/sh\nexit 0\n")
    _write_exec(fake_bin / "garcon-url-handler", f"#!/bin/sh\nprintf '%s\\n' \"$1\" >> '{opened_log}'\n")

    # Spin up a tiny HTTP server answering 200 on /api/health (simulating another Tapedeck instance).
    srv_code = (
        "import http.server; "
        "H = type('H', (http.server.BaseHTTPRequestHandler,), "
        "{'do_GET': lambda self: (self.send_response(200), self.end_headers(), self.wfile.write(b'ok')), "
        "'log_message': lambda *a: None}); "
        f"http.server.HTTPServer(('127.0.0.1', {port}), H).serve_forever()"
    )
    srv = subprocess.Popen([sys.executable, "-c", srv_code])
    try:
        for _ in range(40):
            if _health_ok(port):
                break
            time.sleep(0.05)
        assert _health_ok(port)

        probe = _script_functions() + f"""
HOME='{home}'
BIN_DIR="$HOME/.local/bin"; LAUNCHER="$BIN_DIR/tapedeck-chromebook"
STATE_DIR="$HOME/.local/state/tapedeck-chromebook"
write_launcher '{venv_bin}' {port} ''
"""
        subprocess.run([_sh(), "-c", probe], capture_output=True, text=True, check=True)
        launcher = home / ".local" / "bin" / "tapedeck-chromebook"
        r = subprocess.run(
            [str(launcher)],
            env={**os.environ, "HOME": str(home), "PATH": f"{fake_bin}:{os.environ['PATH']}", "TAPEDECK_NO_SYSTEMD": "1"},
            capture_output=True, text=True, check=False, timeout=10,
        )
        assert r.returncode == 0, r.stderr
        assert "another Tapedeck server is already running" in r.stderr
        assert opened_log.read_text(encoding="utf-8").strip() == f"http://localhost:{port}"
    finally:
        srv.terminate()
        srv.wait(timeout=5)


def test_failed_update_restarts_previous_server(tmp_path):
    """If uv tool install fails during an update, the previously running server is restored."""
    home = tmp_path / "home"
    home.mkdir()
    fake_bin = tmp_path / "fake-bin"
    fake_bin.mkdir()
    tool_dir = tmp_path / "uv-tools"
    venv_bin = tool_dir / "tapedeck" / "bin"
    venv_bin.mkdir(parents=True)
    port = _free_port()
    py = sys.executable

    _write_fake_uname(fake_bin, "Linux", "x86_64")
    _write_exec(fake_bin / "uv", "#!/bin/sh\necho 'network unreachable' >&2\nexit 1\n")
    # Real HTTP health responder acting as the existing tapedeck server binary.
    # Include "tapedeck" in the command line so pid_is_tapedeck matches regardless of where Python is installed.
    _write_exec(
        venv_bin / "tapedeck",
        f"""#!/bin/sh
exec '{py}' -c "import http.server; H = type('H', (http.server.BaseHTTPRequestHandler,), {{'do_GET': lambda s: (s.send_response(200), s.end_headers(), s.wfile.write(b'ok')), 'log_message': lambda *a: None}}); http.server.HTTPServer(('127.0.0.1', {port}), H).serve_forever()" tapedeck-serve
""",
    )

    probe = _script_functions() + f"""
HOME='{home}'
BIN_DIR="$HOME/.local/bin"; LAUNCHER="$BIN_DIR/tapedeck-chromebook"
STATE_DIR="$HOME/.local/state/tapedeck-chromebook"
write_launcher '{venv_bin}' {port} ''
"""
    subprocess.run([_sh(), "-c", probe], capture_output=True, text=True, check=True)
    launcher = home / ".local" / "bin" / "tapedeck-chromebook"
    pid_file = home / ".local" / "state" / "tapedeck-chromebook" / "server.pid"
    env = {
        **os.environ,
        "HOME": str(home),
        "PATH": f"{fake_bin}:{os.environ['PATH']}",
        "TAPEDECK_PORT": str(port),
        "TAPEDECK_NO_SYSTEMD": "1",
        "TAPEDECK_UV_BIN": str(fake_bin / "uv"),
        "TAPEDECK_SKIP_OPEN": "1",
    }
    first_pid = None
    try:
        s = subprocess.run([str(launcher), "--start-only"], env=env, capture_output=True, text=True, check=False, timeout=15)
        assert s.returncode == 0, s.stderr
        assert _health_ok(port)
        first_pid = int(pid_file.read_text(encoding="utf-8").strip())

        r = subprocess.run(["/bin/sh", str(SCRIPT)], env=env, capture_output=True, text=True, check=False, timeout=20)
        assert r.returncode != 0
        assert "restarted your previous Tapedeck server" in r.stderr
        assert _health_ok(port)
    finally:
        _stop_pid_file(pid_file)
        if first_pid is not None:
            try:
                os.kill(first_pid, signal.SIGTERM)
            except OSError:
                pass


def test_xdg_runtime_dir_fallback_for_minimal_env_and_dangling_wants_uninstall(tmp_path):
    """Minimal-env launcher --stop recovers XDG_RUNTIME_DIR/DBUS socket; --uninstall removes dangling wants symlink."""
    home = tmp_path / "home"
    venv_bin = tmp_path / "venv" / "bin"
    venv_bin.mkdir(parents=True)
    _write_exec(venv_bin / "tapedeck", "#!/bin/sh\nexit 0\n")

    uid = os.getuid()
    # Create a real Unix domain socket at $short_run_dir/bus (keep path short enough for sun_path).
    short_run_base = pathlib.Path(f"/tmp/td-run-{os.getpid()}")
    short_run_dir = short_run_base / str(uid)
    short_run_dir.mkdir(parents=True, exist_ok=True)
    short_bus = short_run_dir / "bus"
    if short_bus.exists():
        short_bus.unlink()
    sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    sd_env_log = tmp_path / "sd-env.log"
    fake_bin = tmp_path / "fake-bin"
    fake_bin.mkdir()
    try:
        sock.bind(str(short_bus))
        _write_exec(
            fake_bin / "systemctl",
            f"""#!/bin/sh
printf 'CMD=%s XDG=%s DBUS=%s\\n' "$*" "${{XDG_RUNTIME_DIR:-}}" "${{DBUS_SESSION_BUS_ADDRESS:-}}" >> '{sd_env_log}'
exit 0
""",
        )
        probe = _script_functions() + f"""
HOME='{home}'
BIN_DIR="$HOME/.local/bin"; LAUNCHER="$BIN_DIR/tapedeck-chromebook"
STATE_DIR="$HOME/.local/state/tapedeck-chromebook"
write_launcher '{venv_bin}' {_free_port()} ''
"""
        subprocess.run([_sh(), "-c", probe], capture_output=True, text=True, check=True)
        launcher = home / ".local" / "bin" / "tapedeck-chromebook"

        # Run --stop with XDG_RUNTIME_DIR and DBUS_SESSION_BUS_ADDRESS completely absent.
        min_env = {
            "HOME": str(home),
            "PATH": f"{fake_bin}:/usr/bin:/bin",
            "TAPEDECK_RUN_USER_DIR": str(short_run_base),
        }
        r = subprocess.run([str(launcher), "--stop"], env=min_env, capture_output=True, text=True, check=False)
        assert r.returncode == 0, r.stderr
        log_text = sd_env_log.read_text(encoding="utf-8")
        assert f"XDG={short_run_dir}" in log_text
        assert f"DBUS=unix:path={short_bus}" in log_text
        assert "CMD=--user stop tapedeck-chromebook.service" in log_text
    finally:
        sock.close()
        shutil.rmtree(short_run_base, ignore_errors=True)

    # Verify --uninstall removes dangling default.target.wants symlink even with TAPEDECK_NO_SYSTEMD=1.
    unit_dir = home / ".config" / "systemd" / "user"
    wants_dir = unit_dir / "default.target.wants"
    wants_dir.mkdir(parents=True, exist_ok=True)
    dangling = wants_dir / "tapedeck-chromebook.service"
    dangling.symlink_to(unit_dir / "tapedeck-chromebook.service")
    assert dangling.is_symlink()
    u = subprocess.run(
        ["/bin/sh", str(SCRIPT), "--uninstall"],
        env={**os.environ, "HOME": str(home), "TAPEDECK_NO_SYSTEMD": "1"},
        capture_output=True, text=True, check=False,
    )
    assert u.returncode == 0, u.stderr
    assert not dangling.exists() and not dangling.is_symlink()


def test_open_browser_falls_back_when_garcon_fails_or_headless_xdg(tmp_path):
    """open_browser prints fallback URL if garcon-url-handler fails or xdg-open has no DISPLAY/WAYLAND_DISPLAY."""
    home = tmp_path / "home"
    venv_bin = tmp_path / "venv" / "bin"
    venv_bin.mkdir(parents=True)
    port = _free_port()
    _write_exec(venv_bin / "tapedeck", "#!/bin/sh\nexit 0\n")

    probe = _script_functions() + f"""
HOME='{home}'
BIN_DIR="$HOME/.local/bin"; LAUNCHER="$BIN_DIR/tapedeck-chromebook"
STATE_DIR="$HOME/.local/state/tapedeck-chromebook"
write_launcher '{venv_bin}' {port} ''
"""
    subprocess.run([_sh(), "-c", probe], capture_output=True, text=True, check=True)
    launcher = home / ".local" / "bin" / "tapedeck-chromebook"
    launcher_funcs = launcher.read_text(encoding="utf-8").split('\ncase "${1:-}" in', 1)[0]

    # 1. Failing garcon-url-handler -> prints Open http://localhost:<port> in Chrome.
    b1 = tmp_path / "b1"
    b1.mkdir()
    _write_exec(b1 / "garcon-url-handler", "#!/bin/sh\nexit 1\n")
    r1 = subprocess.run(
        [_sh(), "-c", launcher_funcs + "\nopen_browser\n"],
        env={"HOME": str(home), "PATH": f"{b1}:/usr/bin:/bin"},
        capture_output=True, text=True, check=False,
    )
    assert r1.returncode == 0, r1.stderr
    assert f"Open http://localhost:{port} in Chrome." in r1.stdout

    # 2. Headless xdg-open (no DISPLAY / WAYLAND_DISPLAY) -> does NOT invoke xdg-open, prints fallback URL.
    b2 = tmp_path / "b2"
    b2.mkdir()
    xdg_called = tmp_path / "xdg.called"
    _write_exec(b2 / "xdg-open", f"#!/bin/sh\ntouch '{xdg_called}'\n")
    r2 = subprocess.run(
        [_sh(), "-c", launcher_funcs + "\nopen_browser\n"],
        env={"HOME": str(home), "PATH": f"{b2}:/usr/bin:/bin"},
        capture_output=True, text=True, check=False,
    )
    assert r2.returncode == 0, r2.stderr
    assert f"Open http://localhost:{port} in Chrome." in r2.stdout
    assert not xdg_called.exists()


def test_js_runtime_fallback_to_node_when_deno_fails(tmp_path):
    """If deno fails to execute (e.g. SIGILL on unsupported CPU), installer falls back to nodejs-wheel>=22."""
    home = tmp_path / "home"
    home.mkdir()
    fake_bin = tmp_path / "fake-bin"
    fake_bin.mkdir()
    tool_dir = tmp_path / "uv-tools"
    venv_bin = tool_dir / "tapedeck" / "bin"
    uv_log = tmp_path / "uv.log"
    port = _free_port()
    py = sys.executable
    src_dir = str(REPO / "src")

    _write_fake_uname(fake_bin, "Linux", "x86_64")
    _write_exec(fake_bin / "garcon-url-handler", "#!/bin/sh\nexit 0\n")
    _write_exec(
        fake_bin / "uv",
        f"""#!/bin/sh
set -eu
printf '%s\\n' "$*" >> '{uv_log}'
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
    chmod 0755 '{venv_bin}/python' '{venv_bin}/tapedeck'
    case "$*" in
      *"nodejs-wheel>=22"*)
        rm -f '{venv_bin}/deno'
        cat > '{venv_bin}/node' <<'NDSH'
#!/bin/sh
printf 'v22.14.0\\n'
NDSH
        chmod 0755 '{venv_bin}/node'
        ;;
      *)
        cat > '{venv_bin}/deno' <<'DNSH'
#!/bin/sh
echo 'Illegal instruction' >&2
exit 132
DNSH
        chmod 0755 '{venv_bin}/deno'
        ;;
    esac
    ;;
esac
""",
    )

    env = {
        **os.environ,
        "HOME": str(home),
        "PATH": f"{fake_bin}:{os.environ['PATH']}",
        "TAPEDECK_PORT": str(port),
        "TAPEDECK_NO_SYSTEMD": "1",
        "TAPEDECK_UV_BIN": str(fake_bin / "uv"),
        "TAPEDECK_SKIP_OPEN": "1",
    }
    pid_file = home / ".local" / "state" / "tapedeck-chromebook" / "server.pid"
    try:
        r = subprocess.run(["/bin/sh", str(SCRIPT)], env=env, capture_output=True, text=True, check=False, timeout=45)
        assert r.returncode == 0, f"stdout:\n{r.stdout}\nstderr:\n{r.stderr}"
        assert "falling back to Node.js 22+" in r.stderr
        assert "nodejs-wheel>=22" in uv_log.read_text(encoding="utf-8")
        assert (venv_bin / "node").exists()
        assert _health_ok(port)
    finally:
        _stop_pid_file(pid_file)


@pytest.mark.skipif(not shutil.which("node"), reason="node is not installed")
def test_desktop_offline_banner_chromebook_copy_autorecovery_and_duration_metadata():
    """Exercise offlineBannerText (localhost vs remote), desktop auto-recovery, and metadata duration update in Node."""
    js = (REPO / "src" / "tapedeck" / "web" / "app.js").read_text(encoding="utf-8")

    # Extract progress/duration listener block, unreachableText, failed, offline block, and checkHealth to run in Node.
    p_start = js.index("const spot = ")
    p_end = js.index('audio.addEventListener("ended"', p_start)
    p_block = js[p_start:p_end]
    u_start = js.index("function unreachableText(")
    u_fn = js[u_start:js.index("\n}\n", u_start) + 3]
    f_start = js.index("function failed(")
    f_fn = js[f_start:js.index("\n}\n", f_start) + 3]
    o_start = js.index("let healthTimer = null;")
    o_end = js.index("\n// /api/health", o_start)
    o_block = js[o_start:o_end]
    ch_start = js.index("async function checkHealth(")
    ch_fn = js[ch_start:js.index("\n}\n", ch_start) + 3]

    probe = p_block + "\n" + u_fn + "\n" + f_fn + "\n" + o_block + "\n" + ch_fn + """
let HOST = "";
let intervals = 0, cleared = 0, routed = 0, setupChecked = 0, seeking = false;
const P = { i: 0, resumeAt: null, sentFinish: false };
const fsOpen = () => false, wantsLyrics = () => false, plainError = (err) => err.message;
const PHONE = () => false;
const fmt = (s) => s ? `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}` : "";
const UI = {
  tCur: { textContent: "0:00" }, tDur: { textContent: "0:00" }, seek: { value: 0, max: 1000, setAttribute() {} }, miniProg: { style: {} },
  fsTCur: { textContent: "0:00" }, fsTDur: { textContent: "0:00" }, fsSeek: { value: 0 },
};
const listeners = {};
var audio = {
  duration: 0, currentTime: 0,
  addEventListener(ev, fn) { (listeners[ev] = listeners[ev] || []).push(fn); },
};
const event = () => {};
const jam = { on: false, align() {} };
const books = { on: false };
const current = () => null;
const sleepTick = () => {};
const resumeStopped = () => {};
const TOKEN = "";  // nobody is signed in: nothing of theirs to ask for again
const reachable = async () => true;
const route = () => (++routed);
const checkSetup = () => (++setupChecked);
const setInterval = () => (++intervals);
const clearInterval = () => (++cleared);
const h = (tag, attrs, ...children) => ({ tag, attrs, children });
const icon = (name) => ({ icon: name });
const empty = (ic, msg, ...extra) => {
  const classes = new Set(["empty"]);
  return { ic, msg, extra, classList: { add: (c) => classes.add(c), has: (c) => classes.has(c) } };
};
const nodes = {
  "#offline": { hidden: true },
  "#offline-msg": { textContent: "" },
  "#app": { hidden: false },
  "#login": { hidden: true },
  "#fs": { hidden: true },
};
const $ = (sel) => nodes[sel];
let failEl = null;  // the error on the page, once it has failed
const view = {
  querySelector(sel) {
    return sel.includes(".empty.err") ? failEl : null;
  },
};
const document = { body: { classList: { toggle() {} } } };
const setNav = (val) => Object.defineProperty(globalThis, "navigator", { value: val, writable: true, configurable: true });
const setHost = (hostname) => Object.defineProperty(globalThis, "location", { value: { hostname }, writable: true, configurable: true });
"""
    setup_code = probe[probe.index("let HOST ="):]
    run_code = """
// 1. Metadata/durationchange updates #t-dur before any timeupdate fires.
audio.duration = 255;
for (const fn of (listeners.loadedmetadata || [])) fn();
const durOnMetadata = UI.tDur.textContent;
audio.duration = 429;
for (const fn of (listeners.durationchange || [])) fn();
const durOnChange = UI.tDur.textContent;

// 2. ChromeOS on localhost gets the Start Tapedeck hint; remote Tailscale host keeps generic wording.
setHost("localhost");
setNav({ userAgent: "Mozilla/5.0 (X11; CrOS x86_64 14541.0.0)", onLine: true });
setOffline(true);
const crosLocalMsg = nodes["#offline-msg"].textContent;
const crosTimer = intervals;
const crosVisible = !nodes["#offline"].hidden;

setHost("tapedeck.tailnet.ts.net");
setOffline(false);
setOffline(true);
const crosRemoteMsg = nodes["#offline-msg"].textContent;

// ChromeOS via userAgentData.platform on 127.0.0.1
setHost("127.0.0.1");
setOffline(false);
setNav({ userAgent: "Mozilla/5.0 (X11; Linux x86_64)", userAgentData: { platform: "Chrome OS" }, onLine: true });
setOffline(true);
const uadMsg = nodes["#offline-msg"].textContent;

// ChromeOS connecting to a Mac server keeps the Mac-asleep copy
HOST = "mac";
setOffline(true);
const macMsg = nodes["#offline-msg"].textContent;

// ChromeOS when browser itself is offline keeps generic copy
HOST = "";
navigator.onLine = false;
setOffline(true);
const netOffMsg = nodes["#offline-msg"].textContent;

// Plain Linux desktop (not ChromeOS) keeps generic copy and still starts healthTimer
setHost("localhost");
setNav({ userAgent: "Mozilla/5.0 (X11; Linux x86_64)", onLine: true });
setOffline(false);
const beforeDesktop = intervals;
setOffline(true);
const desktopTimerStarted = intervals > beforeDesktop;
const desktopMsg = nodes["#offline-msg"].textContent;

// Desktop failed() adds .err to .empty and checkHealth() re-routes desktop failed views
failEl = failed(new Error("Failed to fetch"), () => {});
const failedHasErrClass = failEl.classList.has("empty") && failEl.classList.has("err");
(async () => {
  await checkHealth();
  const desktopAutoRouted = routed === 1 && nodes["#offline"].hidden === true;
  nodes["#app"].hidden = true;
  nodes["#login"].hidden = false;
  await checkHealth();
  const loginSetupRefreshed = setupChecked === 1;
  console.log(JSON.stringify({
    durOnMetadata, durOnChange, crosLocalMsg, crosRemoteMsg, crosTimer, crosVisible, uadMsg,
    macMsg, netOffMsg, desktopTimerStarted, desktopMsg, failedHasErrClass, desktopAutoRouted, loginSetupRefreshed,
  }));
})();
"""
    script = setup_code + "\n" + p_block + "\n" + u_fn + "\n" + f_fn + "\n" + o_block + "\n" + ch_fn + "\n" + run_code
    res = subprocess.run(["node", "-e", script], capture_output=True, text=True, check=True)
    out = json.loads(res.stdout)
    assert out["durOnMetadata"] == "4:15"
    assert out["durOnChange"] == "7:09"
    assert out["crosLocalMsg"] == "Can't reach your tapedeck server — open Start Tapedeck first"
    assert out["crosRemoteMsg"] == "Can't reach your tapedeck server"
    assert out["crosTimer"] == 1
    assert out["crosVisible"] is True
    assert out["uadMsg"] == "Can't reach your tapedeck server — open Start Tapedeck first"
    assert out["macMsg"] == "Your Mac is asleep or off. Music will come back when it wakes."
    assert out["netOffMsg"] == "Can't reach your tapedeck server"
    assert out["desktopTimerStarted"] is True
    assert out["desktopMsg"] == "Can't reach your tapedeck server"
    assert out["failedHasErrClass"] is True
    assert out["desktopAutoRouted"] is True
    assert out["loginSetupRefreshed"] is True
