#!/bin/bash
# Remove proxy environment variables for the current shell session.
# Yarn proxy settings are also cleared because setproxy may update Yarn config.
# Usage: source usetproxy

if ! (return 0 2>/dev/null); then
    echo "usetproxy must be sourced to update the current shell environment." >&2
    echo "Run: source usetproxy" >&2
    echo "If you just installed it, first reload your shell config or open a new shell." >&2
    exit 1
fi

# Clear the variables without printing proxy URLs, which may contain credentials.
echo "🧹 Clearing session environment variable proxies..."
unset http_proxy
unset https_proxy
unset HTTP_PROXY
unset HTTPS_PROXY
unset all_proxy
unset ALL_PROXY
unset no_proxy
unset NO_PROXY
unset npm_config_proxy
unset npm_config_https_proxy
unset npm_config_registry
unset NPM_CONFIG_PROXY
unset NPM_CONFIG_HTTPS_PROXY
unset NPM_CONFIG_REGISTRY

_shine_usetproxy_main() {
    unset -f _shine_usetproxy_main
    local yarn_version="" key action rc=0
    if command -v yarn >/dev/null 2>&1; then
        yarn_version=$(yarn --version) || {
            rc=$?
            echo "Session proxies cleared, but Yarn version detection failed. Yarn settings were not changed." >&2
            return "$rc"
        }
        case "$yarn_version" in
            1.*) action=delete; set -- proxy https-proxy ;;
            2.*|3.*|4.*) action=unset; set -- httpProxy httpsProxy ;;
            *)
                echo "Session proxies cleared, but Yarn version '$yarn_version' is unsupported. Yarn settings were not changed." >&2
                return 1
                ;;
        esac
        echo "🧶 Clearing persistent Yarn proxy settings..."
        for key in "$@"; do
            yarn config "$action" "$key" || {
                rc=$?
                echo "Session proxies cleared, but Yarn failed to clear $key." >&2
            }
        done
        if [ "$rc" -ne 0 ]; then return "$rc"; fi
    fi

    echo "✅ Proxy settings have been removed!"
    echo ""
    echo "📝 Notes:"
    echo "  - Environment variable proxies have been cleared (current terminal session only)"
    echo "  - Git/npm/pnpm global config was not modified"
    echo "  - Yarn proxy config was cleared if Yarn was available"
    echo "  - To set the proxy again, run: source setproxy"
}

_shine_usetproxy_main || return "$?"
