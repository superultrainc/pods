#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."

status=0
for gnome in false true; do
    for plasma in false true; do
        pair="gnomeExtension.enable=$gnome plasmaWidget.enable=$plasma"
        if nix-instantiate --eval --strict --option allow-import-from-derivation false \
            --arg gnome "$gnome" --arg plasma "$plasma" tests/home-manager.nix > /dev/null; then
            printf 'PASS %s\n' "$pair"
        else
            printf 'FAIL %s\n' "$pair" >&2
            status=1
        fi
    done
done
exit "$status"
