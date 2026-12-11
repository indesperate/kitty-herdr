#!/usr/bin/env sh
set -eu

REPO_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
BIN_DIR="${HOME}/.local/bin"

cargo build --release --manifest-path "${REPO_DIR}/Cargo.toml"
mkdir -p "${BIN_DIR}"
install -m 755 "${REPO_DIR}/target/release/kitty-herdr" "${BIN_DIR}/kitty-herdr"

echo "Installed ${BIN_DIR}/kitty-herdr"
echo "To point Kitty at this checkout:"
echo "  ln -sfn \"${REPO_DIR}/kitty/launch_wrapper.py\" \"\${XDG_CONFIG_HOME:-\$HOME/.config}/kitty/launch_wrapper.py\""
echo "  ln -sfn \"${REPO_DIR}/kitty/herdr.conf\" \"\${XDG_CONFIG_HOME:-\$HOME/.config}/kitty/conf.d/herdr.conf\""
