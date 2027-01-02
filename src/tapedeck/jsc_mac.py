"""macOS JavaScriptCore challenge provider for yt-dlp's EJS solver.

Uses the small native `tapedeck-jsc` helper (linking macOS JavaScriptCore) so
the macOS desktop runtime does not have to bundle Deno. Cleanly unavailable
outside macOS or when `tapedeck-jsc` is not present, leaving deno/node untouched
on Linux, Windows, Chromebook, and NAS.
"""

from __future__ import annotations

import os
import shlex
import shutil
import subprocess
import sys
from pathlib import Path

from yt_dlp.extractor.youtube.jsc._builtin.ejs import EJSBaseJCP
from yt_dlp.extractor.youtube.jsc._registry import _jsc_preferences, _jsc_providers
from yt_dlp.extractor.youtube.jsc.provider import (
    JsChallengeProvider,
    JsChallengeProviderError,
    JsChallengeRequest,
    register_preference,
    register_provider,
)
from yt_dlp.utils import Popen
from yt_dlp.utils._jsruntime import JsRuntimeInfo

from . import config

PROVIDER_PRIORITY = 950
_EXEC_TIMEOUT_SECS = 30


def find_jsc_binary() -> str | None:
    """Return path to `tapedeck-jsc` on macOS, or None when unavailable."""
    if sys.platform != "darwin":
        return None
    override = (os.environ.get("TAPEDECK_JSC") or "").strip()
    if override:
        candidate = Path(override).expanduser()
        return str(candidate) if candidate.is_file() and os.access(candidate, os.X_OK) else None
    venv_bin = config._venv_runtime("tapedeck-jsc")
    if venv_bin:
        return venv_bin
    return shutil.which("tapedeck-jsc")


@register_provider
class MacJscJCP(EJSBaseJCP):
    PROVIDER_NAME = "tapedeck-jsc"
    JS_RUNTIME_NAME = "tapedeck-jsc"
    PROVIDER_VERSION = "1.0.0"
    BUG_REPORT_LOCATION = "https://github.com/toolcallsdev/tapedeck/issues"

    @property
    def runtime_info(self) -> JsRuntimeInfo | None:
        path = find_jsc_binary()
        if not path:
            return None
        return JsRuntimeInfo(
            name=self.JS_RUNTIME_NAME,
            path=path,
            version=self.PROVIDER_VERSION,
            version_tuple=(1, 0, 0),
            supported=True,
        )

    def _run_js_runtime(self, stdin: str, /) -> str:
        info = self.runtime_info
        if not info:
            raise JsChallengeProviderError("tapedeck-jsc binary is not available")
        cmd = [info.path]
        self.logger.debug(f"Running tapedeck-jsc: {shlex.join(cmd)}")
        try:
            with Popen(
                cmd,
                text=True,
                encoding="utf-8",
                errors="replace",
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            ) as proc:
                stdout, stderr = proc.communicate_or_kill(stdin, timeout=_EXEC_TIMEOUT_SECS)
        except subprocess.TimeoutExpired as e:
            raise JsChallengeProviderError(
                f"tapedeck-jsc timed out after {_EXEC_TIMEOUT_SECS}s"
            ) from e
        except OSError as e:
            raise JsChallengeProviderError(f"Failed to run tapedeck-jsc: {e}") from e

        err = stderr.strip()
        if proc.returncode or err:
            msg = f"Error running tapedeck-jsc process (returncode: {proc.returncode})"
            if err:
                msg = f"{msg}: {err}"
            raise JsChallengeProviderError(msg)
        if not stdout.strip():
            raise JsChallengeProviderError("tapedeck-jsc produced empty output")
        return stdout


@register_preference(MacJscJCP)
def mac_jsc_preference(provider: JsChallengeProvider, requests: list[JsChallengeRequest]) -> int:
    return PROVIDER_PRIORITY if provider.is_available() else 0


_PREF_ENTRY = next(
    (p for p in _jsc_preferences.value if getattr(p, "__wrapped__", None) is mac_jsc_preference),
    None,
)


def register() -> bool:
    """Idempotently ensure `MacJscJCP` and its preference are registered with yt-dlp."""
    if MacJscJCP.PROVIDER_KEY not in _jsc_providers.value:
        register_provider(MacJscJCP)
    if _PREF_ENTRY is not None and _PREF_ENTRY not in _jsc_preferences.value:
        _jsc_preferences.value.add(_PREF_ENTRY)
    return True
