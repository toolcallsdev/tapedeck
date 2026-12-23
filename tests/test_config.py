import os
import pwd
import socket
from pathlib import Path

import pytest

from tapedeck import config


def test_these_tests_have_a_home_and_a_data_folder_of_their_own():
    """Not those of whoever runs them: their history and their sign-ins are in there."""
    assert Path.home() != Path(pwd.getpwuid(os.getuid()).pw_dir)
    assert config.data_dir().is_relative_to(Path.home()) and config.env_path().is_relative_to(Path.home())


def test_these_tests_reach_only_this_computer():
    for host in ("music.youtube.com", b"music.youtube.com", "192.0.2.1"):
        with pytest.raises(socket.gaierror, match="these tests reach only this computer"):
            socket.create_connection((host, 443), timeout=1)
    assert socket.getaddrinfo("127.0.0.1", 80) and socket.getaddrinfo("localhost", 80) and socket.getaddrinfo(None, 80)


def test_env_file_fills_missing_settings_only(tmp_path, monkeypatch):
    f = tmp_path / "env"
    f.write_text("# comment\nTAPEDECK_LIBRARY=/srv/music\nTAPEDECK_PROXY = socks5://127.0.0.1:1080\n\nBROKEN LINE\n")
    monkeypatch.delenv("TAPEDECK_LIBRARY", raising=False)
    monkeypatch.setenv("TAPEDECK_PROXY", "http://already-set")
    config.load_env_file(f)
    import os
    assert os.environ["TAPEDECK_LIBRARY"] == "/srv/music"
    assert os.environ["TAPEDECK_PROXY"] == "http://already-set"


def test_js_runtime_prefers_deno_then_node(tmp_path, monkeypatch):
    # Point sys.executable at an empty bin dir so host venv binaries cannot interfere.
    fake_py = tmp_path / "empty-venv" / "bin" / "python"
    fake_py.parent.mkdir(parents=True)
    fake_py.write_text("")
    monkeypatch.setattr(config.sys, "executable", str(fake_py))

    monkeypatch.setattr(config.shutil, "which", lambda n: f"/bin/{n}" if n in ("deno", "node") else None)
    assert config.js_runtimes() == {"deno": {}}
    monkeypatch.setattr(config.shutil, "which", lambda n: "/usr/local/bin/node" if n == "node" else None)
    assert config.js_runtimes() == {"node": {"path": "/usr/local/bin/node"}}
    monkeypatch.setattr(config.shutil, "which", lambda n: None)
    assert config.js_runtimes() == {"deno": {}}


def test_js_runtime_prefers_venv_deno_over_stale_system_node(tmp_path, monkeypatch):
    venv_bin = tmp_path / "venv" / "bin"
    venv_bin.mkdir(parents=True)
    fake_py = venv_bin / "python"
    fake_py.write_text("")
    venv_deno = venv_bin / "deno"
    venv_deno.write_text("#!/bin/sh\n")
    venv_deno.chmod(0o755)
    monkeypatch.setattr(config.sys, "executable", str(fake_py))
    # Simulate stale Debian /usr/bin/node on PATH with no deno on PATH.
    monkeypatch.setattr(config.shutil, "which", lambda n: "/usr/bin/node" if n == "node" else None)
    assert config.js_runtimes() == {"deno": {"path": str(venv_deno)}}


def test_js_runtime_prefers_venv_node_over_system_node_when_deno_absent(tmp_path, monkeypatch):
    venv_bin = tmp_path / "venv" / "bin"
    venv_bin.mkdir(parents=True)
    fake_py = venv_bin / "python"
    fake_py.write_text("")
    venv_node = venv_bin / "node"
    venv_node.write_text("#!/bin/sh\n")
    venv_node.chmod(0o755)
    monkeypatch.setattr(config.sys, "executable", str(fake_py))
    monkeypatch.setattr(config.shutil, "which", lambda n: "/usr/bin/node" if n == "node" else None)
    assert config.js_runtimes() == {"node": {"path": str(venv_node)}}


def test_js_runtime_ignores_cwd_when_sys_executable_is_empty(tmp_path, monkeypatch):
    cwd_deno = tmp_path / "deno"
    cwd_deno.write_text("#!/bin/sh\n")
    cwd_deno.chmod(0o755)
    monkeypatch.chdir(tmp_path)
    monkeypatch.setattr(config.sys, "executable", "")
    monkeypatch.setattr(config.shutil, "which", lambda n: "/usr/bin/node" if n == "node" else None)
    assert config.js_runtimes() == {"node": {"path": "/usr/bin/node"}}


def test_env_file_strips_quotes_and_export(tmp_path, monkeypatch):
    import os
    f = tmp_path / "env"
    f.write_text('export TAPEDECK_X="/srv/music"\nTAPEDECK_Y=\'a b\'\n')
    monkeypatch.delenv("TAPEDECK_X", raising=False)
    monkeypatch.delenv("TAPEDECK_Y", raising=False)
    config.load_env_file(f)
    assert os.environ["TAPEDECK_X"] == "/srv/music" and os.environ["TAPEDECK_Y"] == "a b"


def test_library_path_is_absolute(monkeypatch):
    monkeypatch.setenv("TAPEDECK_LIBRARY", "rel/music")
    assert config.library().is_absolute()


def test_data_dir_expands_home(tmp_path, monkeypatch):
    monkeypatch.setenv("HOME", str(tmp_path))
    monkeypatch.setenv("TAPEDECK_DATA", "~/td")
    assert config.data_dir() == tmp_path / "td"
