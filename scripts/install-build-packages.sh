#!/usr/bin/env bash
# Installs what is needed to build on Ubuntu 24.04. The workflows use it too.
set -euo pipefail

sudo apt-get update
sudo apt-get install --yes libwebkit2gtk-4.1-dev build-essential curl wget file jq \
    libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev
