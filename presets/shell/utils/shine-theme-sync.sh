#!/bin/bash
# Sync SHINE_TERMINAL_THEME/BAT_THEME with the current terminal on demand.
# Usage: shine-theme-sync
eval "$(
    if _shine_theme_code="$(shine theme sync "$@")"; then
        printf '%s\n' "$_shine_theme_code"
    else
        printf 'return %d\n' "$?"
    fi
)"
