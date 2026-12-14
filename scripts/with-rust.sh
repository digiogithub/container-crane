#!/bin/sh
# Run a command with the rustup toolchain on PATH (the Sluice daemon and some
# shells do not load ~/.cargo/bin). Usage: scripts/with-rust.sh cargo test
CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
PATH="$CARGO_HOME/bin:$PATH"
export PATH
exec "$@"
