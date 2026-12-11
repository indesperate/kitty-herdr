#!/usr/bin/env sh
set -eu

REPO_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
BIN_DIR="${HOME}/.local/bin"

cargo build --release --manifest-path "${REPO_DIR}/Cargo.toml"
mkdir -p "${BIN_DIR}"
install -m 755 "${REPO_DIR}/target/release/kitty-herdr" "${BIN_DIR}/kitty-herdr"
"${BIN_DIR}/kitty-herdr" install "$@"
