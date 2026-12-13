# syntax=docker/dockerfile:1
# tapedeck server image: `tapedeck serve` on port 4540, data in /data, music library in /music.
# Builder and runtime use the same Python image, so the virtualenv's interpreter path is identical in both.

FROM python:3.13.18-slim-trixie AS builder
COPY --from=ghcr.io/astral-sh/uv:0.13.10 /uv /bin/uv
# git: uv fetches the pinned ytmusicapi commit (see pyproject.toml) from GitHub.
RUN apt-get update && apt-get install -y --no-install-recommends git && rm -rf /var/lib/apt/lists/*
ENV UV_COMPILE_BYTECODE=1 UV_LINK_MODE=copy UV_PYTHON_DOWNLOADS=0 UV_NO_DEV=1
WORKDIR /app
# Dependencies first, in their own layer, so code changes don't reinstall them.
RUN --mount=type=cache,target=/root/.cache/uv \
    --mount=type=bind,source=uv.lock,target=uv.lock \
    --mount=type=bind,source=pyproject.toml,target=pyproject.toml \
    uv sync --locked --no-install-project --no-editable
COPY pyproject.toml uv.lock README.md LICENSE /app/
COPY src /app/src
RUN --mount=type=cache,target=/root/.cache/uv \
    uv sync --locked --no-editable

FROM python:3.13.18-slim-trixie
# yt-dlp needs a JavaScript runtime for YouTube downloads; it uses deno by default.
COPY --from=denoland/deno:bin-2.9.8 /deno /usr/local/bin/deno
# uid/gid 1000 matches the usual first user on a home server, so files in the music folder belong to that user.
RUN groupadd --gid 1000 tapedeck \
 && useradd --uid 1000 --gid 1000 --home-dir /data --no-create-home --shell /usr/sbin/nologin tapedeck \
 && mkdir -p /data /music && chown tapedeck:tapedeck /data /music
COPY --from=builder /app/.venv /app/.venv
COPY --chmod=755 deploy/docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh
# HOME=/data puts the token file (~/.config/tapedeck/env) in the data volume, so it survives updates.
# TAPEDECK_SETUP=open lets the first browser create the owner login (closes as soon as one exists).
ENV PATH="/app/.venv/bin:$PATH" PYTHONUNBUFFERED=1 HOME=/data \
    TAPEDECK_DATA=/data TAPEDECK_LIBRARY=/music TAPEDECK_PORT=4540 TAPEDECK_SETUP=open
USER tapedeck
WORKDIR /data
VOLUME ["/data"]
EXPOSE 4540
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s --retries=3 \
  CMD ["python", "-c", "import http.client, os, sys; c = http.client.HTTPConnection('127.0.0.1', int(os.environ.get('TAPEDECK_PORT') or 4540), timeout=4); c.request('GET', '/api/health'); sys.exit(0 if c.getresponse().status == 200 else 1)"]
ENTRYPOINT ["docker-entrypoint.sh"]
CMD ["serve"]
