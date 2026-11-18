#!/bin/sh
set -eu
export DEBIAN_FRONTEND=noninteractive
apt-get update
apt-get install --yes --no-install-recommends \
    cmake g++ libssl-dev pkg-config libwayland-dev ffmpeg python3
