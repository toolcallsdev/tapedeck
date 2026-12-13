#!/bin/sh
# Every install gets its own random owner and agent tokens on first start. They are written to
# $HOME/.config/tapedeck/env (mode 600, in the data volume) and never printed; existing ones are kept.
# Print the agent token with: docker exec <container> tapedeck token --show agent
set -e
ENV_FILE="${HOME:-/root}/.config/tapedeck/env"
need_init() {
  [ "${1:-}" = "serve" ] || return 1
  if [ -z "${TAPEDECK_OWNER_TOKEN:-}" ]; then
    [ -f "$ENV_FILE" ] && grep -Eq '^TAPEDECK_OWNER_TOKEN=.+' "$ENV_FILE" || return 0
  fi
  if [ -z "${TAPEDECK_AGENT_TOKEN:-}" ]; then
    [ -f "$ENV_FILE" ] && grep -Eq '^TAPEDECK_AGENT_TOKEN=.+' "$ENV_FILE" || return 0
  fi
  return 1
}
if need_init "${1:-}"; then
  tapedeck token --init >/dev/null
fi
exec tapedeck "$@"
