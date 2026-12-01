#!/bin/sh
# UI-harness server wrapper: disable the deferred status open promise so the
# first status render is the only render the client receives. Without the
# background expansion there is no deferred render to race a scenario's first
# repository mutation. Select it from a scenario `env:` block via
# `MAGIT_LSP_SERVER_WRAPPER`, which the harness turns into `MAGIT_LSP_BIN`
# while passing the real binary in `MAGIT_LSP_REAL_BIN`.
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
exec "${MAGIT_LSP_REAL_BIN:-$root/target/debug/magit-lsp}" --open-promise-ms 0 "$@"
