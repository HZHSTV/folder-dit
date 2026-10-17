#!/bin/zsh
set -eu

cd -- "${0:A:h}"
export PATH="/opt/homebrew/bin:/usr/local/bin:$PATH"
export CARGO_TARGET_DIR="$PWD/target"
export FOLDER_FFMPEG="$(command -v ffmpeg)"
export FOLDER_FFPROBE="$(command -v ffprobe)"
export FOLDER_FFPLAY="$(command -v ffplay)"

exec cargo run --locked -- "$@"
