#!/bin/sh
# Every install gets its own random owner and agent tokens on first start. They are written to
# $HOME/.config/tapedeck/env (mode 600, in the data volume) and never printed; existing ones are kept.
# Print the agent token with: docker exec <container> tapedeck token --show agent
set -e
tapedeck token --init >/dev/null
exec tapedeck "$@"
