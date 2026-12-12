# shine-template: true
# Set proxy environment variables for the current PowerShell session.
# Git, npm, and pnpm inherit these values from the current PowerShell session.
# Yarn proxy settings are updated in Yarn config because they are not reliably session-scoped.
# Usage: setproxy [http|sock5] (default: HTTP)

# Keep temporary variables local even when the caller dot-sources this script.
& {
    $Mode = if ($args.Count -eq 0) { 'http' } else { $args[0] }
    if ($args.Count -gt 1 -or $Mode -notin @('http', 'sock5')) {
        throw "Invalid argument: $args. Usage: setproxy [http|sock5]"
    }

    $HttpProxyPort = '@@HTTP_PROXY_PORT@@'
    $Socks5ProxyPort = '@@SOCKS5_PROXY_PORT@@'
    $ProxyHost = '@@PROXY_HOST@@'
    $NoProxy = '@@PROXY_NO_PROXY@@'
    $ToolProxy = "http://${ProxyHost}:${HttpProxyPort}"
    $ProxyAddress = $ToolProxy
    $ProxyType = 'HTTP'
    if ($Mode -eq 'sock5') {
        $ProxyAddress = "socks5://${ProxyHost}:${Socks5ProxyPort}"
        $ProxyType = 'SOCKS5'
    }

    $env:http_proxy = $ProxyAddress
    $env:https_proxy = $ProxyAddress
    $env:HTTP_PROXY = $ProxyAddress
    $env:HTTPS_PROXY = $ProxyAddress
    $env:all_proxy = $ProxyAddress
    $env:ALL_PROXY = $ProxyAddress
    $env:no_proxy = $NoProxy
    $env:NO_PROXY = $NoProxy

    $env:npm_config_proxy = $ToolProxy
    $env:npm_config_https_proxy = $ToolProxy
    $env:npm_config_registry = 'https://registry.npmjs.org/'
    $env:NPM_CONFIG_PROXY = $ToolProxy
    $env:NPM_CONFIG_HTTPS_PROXY = $ToolProxy
    $env:NPM_CONFIG_REGISTRY = 'https://registry.npmjs.org/'

    $yarnVersion = $null
    if (Get-Command yarn -ErrorAction SilentlyContinue) {
        try {
            $yarnVersion = yarn --version
            if (-not $? -or $LASTEXITCODE) { throw 'version detection failed' }
            if ($yarnVersion -match '^1\.') {
                $keys = 'proxy', 'https-proxy'
            } elseif ($yarnVersion -match '^[234]\.') {
                $keys = 'httpProxy', 'httpsProxy'
            } else {
                throw "unsupported version '$yarnVersion'"
            }
            Write-Host "Updating persistent Yarn proxy settings..."
            $failed = @()
            foreach ($key in $keys) {
                yarn config set $key $ToolProxy
                if (-not $? -or $LASTEXITCODE) { $failed += $key }
            }
            if ($failed.Count) { throw "failed to set $($failed -join ', ')" }
        } catch {
            throw "Session proxies set, but Yarn reported an error: $($_.Exception.Message)"
        }
    }

    Write-Host "Proxy setup complete."
    Write-Host ""
    Write-Host "Current proxy configuration:"
    Write-Host "System proxy type: $ProxyType"
    Write-Host "System proxy address: $ProxyAddress"
    Write-Host "Tool proxy address: $ToolProxy"
    Write-Host "Scope: current PowerShell session for Git/npm/pnpm-compatible environment variables"
    if ($yarnVersion) {
        Write-Host "Yarn config was updated because Yarn proxy settings are not reliably session-scoped."
    }
    Write-Host ""
    Write-Host "To remove the proxy settings, run: usetproxy"
} @args
