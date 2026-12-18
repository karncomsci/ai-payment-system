#!/bin/sh
# Seeds the Codex CLI login from a base64 secret, then starts the requested binary.
set -eu

if [ -n "${CODEX_AUTH_JSON_B64:-}" ] && [ -n "${CODEX_HOME:-}" ]; then
  umask 077
  mkdir -p "$CODEX_HOME"
  if printf '%s' "$CODEX_AUTH_JSON_B64" | base64 -d > "$CODEX_HOME/auth.json" 2>/dev/null \
    && [ -s "$CODEX_HOME/auth.json" ]; then
    chmod 0600 "$CODEX_HOME/auth.json"
  else
    rm -f "$CODEX_HOME/auth.json"
    echo "CODEX_AUTH_JSON_B64 is not valid base64; Codex will stay unavailable" >&2
  fi
  unset CODEX_AUTH_JSON_B64
fi

if [ "$#" -eq 0 ]; then
  set -- api
fi
exec "$@"
