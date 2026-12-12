#!/bin/bash
set -euo pipefail
sudo apt-get update
sudo apt-get install -y gpg wget
# Keep failed downloads and partial conversions out of APT's keyring.
keyring="$(mktemp)"
trap 'rm -f "$keyring"' EXIT
wget -qO- https://raw.githubusercontent.com/eza-community/eza/main/deb.asc | gpg --batch --dearmor > "$keyring"
sudo mkdir -p /etc/apt/keyrings
sudo install -m 0644 "$keyring" /etc/apt/keyrings/gierens.gpg
echo 'deb [signed-by=/etc/apt/keyrings/gierens.gpg] http://deb.gierens.de stable main' | sudo tee /etc/apt/sources.list.d/gierens.list >/dev/null
sudo apt-get update
sudo apt-get install -y eza
