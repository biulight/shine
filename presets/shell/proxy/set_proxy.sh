#!/bin/bash
# shine-template: true
# Set proxy environment variables (`http_proxy`, `https_proxy`, `all_proxy`).
# Git, npm, and pnpm inherit these values from the current shell.
# Yarn proxy settings are updated in Yarn config because they are not reliably session-scoped.
# Set the HTTP proxy port with `shine env set HTTP_PROXY_PORT 7890 --global`, then review `shine update shell/proxy`.
# Usage: source setproxy [http|sock5]
# HTTP is the default. Use sock5 to select SOCKS5 explicitly.

if ! (return 0 2>/dev/null); then
    echo "setproxy must be sourced to update the current shell environment." >&2
    echo "Run: source setproxy [http|sock5]" >&2
    echo "If you just installed it, first reload your shell config or open a new shell." >&2
    exit 1
fi

# Reject invalid input before defining helpers or changing the caller's environment.
case "$#:${1-http}" in
    0:http|1:http|1:sock5) ;;
    *)
        echo "❌ Invalid argument: $*" >&2
        echo "Usage: source setproxy [http|sock5]" >&2
        return 1
        ;;
esac

_shine_setproxy_main() {
    unset -f _shine_setproxy_main
    local mode="${1-http}"
    local proxy_host="@@PROXY_HOST@@"
    local http_port="@@HTTP_PROXY_PORT@@"
    local socks_port="@@SOCKS5_PROXY_PORT@@"
    local bypass="@@PROXY_NO_PROXY@@"
    local tool_proxy="http://${proxy_host}:${http_port}"
    local proxy_address="$tool_proxy" proxy_type=HTTP

    echo "🚀 Setting up proxy configuration..."
    if [ "$mode" = sock5 ]; then
        proxy_address="socks5://${proxy_host}:${socks_port}"
        proxy_type=SOCKS5
    fi

    export http_proxy="${proxy_address}"
    export https_proxy="${proxy_address}"
    export HTTP_PROXY="${proxy_address}"
    export HTTPS_PROXY="${proxy_address}"
    export all_proxy="${proxy_address}"
    export ALL_PROXY="${proxy_address}"

    export no_proxy="${bypass}"
    export NO_PROXY="${bypass}"

    # npm and pnpm read npm_config_* values from the process environment.
    export npm_config_proxy="${tool_proxy}"
    export npm_config_https_proxy="${tool_proxy}"
    export npm_config_registry="https://registry.npmjs.org/"
    export NPM_CONFIG_PROXY="${tool_proxy}"
    export NPM_CONFIG_HTTPS_PROXY="${tool_proxy}"
    export NPM_CONFIG_REGISTRY="https://registry.npmjs.org/"

    local yarn_version="" key rc=0
    if command -v yarn >/dev/null 2>&1; then
        yarn_version=$(yarn --version) || {
            rc=$?
            echo "Session proxies set, but Yarn version detection failed. Yarn settings were not changed." >&2
            return "$rc"
        }
        case "$yarn_version" in
            1.*) set -- proxy https-proxy ;;
            2.*|3.*|4.*) set -- httpProxy httpsProxy ;;
            *)
                echo "Session proxies set, but Yarn version '$yarn_version' is unsupported. Yarn settings were not changed." >&2
                return 1
                ;;
        esac
        echo "🧶 Updating persistent Yarn proxy settings..."
        for key in "$@"; do
            yarn config set "$key" "$tool_proxy" || {
                rc=$?
                echo "Session proxies set, but Yarn failed to set $key." >&2
            }
        done
        if [ "$rc" -ne 0 ]; then return "$rc"; fi
    fi

    echo "✅ Proxy setup complete!"
    echo ""
    echo "Current proxy configuration:"
    echo "System proxy type: ${proxy_type}"
    echo "System proxy address: ${proxy_address}"
    echo "Tool proxy address: ${tool_proxy}"
    echo "Scope: current shell session for Git/npm/pnpm-compatible environment variables"
    if [ -n "$yarn_version" ]; then
        echo "Yarn config was updated because Yarn proxy settings are not reliably session-scoped."
    fi
    echo ""
    echo "To remove the proxy settings, run: source usetproxy"
}

_shine_setproxy_main "$@" || return "$?"
