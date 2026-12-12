# Remove proxy environment variables for the current PowerShell session.
# Yarn proxy settings are also cleared because setproxy may update Yarn config.
# Usage: usetproxy

# Clear the variables without printing proxy URLs, which may contain credentials.
Write-Host "Clearing session environment variable proxies..."
& {
    $ProxyVars = @(
        'http_proxy',
        'https_proxy',
        'HTTP_PROXY',
        'HTTPS_PROXY',
        'all_proxy',
        'ALL_PROXY',
        'no_proxy',
        'NO_PROXY',
        'npm_config_proxy',
        'npm_config_https_proxy',
        'npm_config_registry',
        'NPM_CONFIG_PROXY',
        'NPM_CONFIG_HTTPS_PROXY',
        'NPM_CONFIG_REGISTRY'
    )

    foreach ($Name in $ProxyVars) {
        Remove-Item "Env:\$Name" -ErrorAction SilentlyContinue
    }

    $yarnVersion = $null
    if (Get-Command yarn -ErrorAction SilentlyContinue) {
        try {
            $yarnVersion = yarn --version
            if (-not $? -or $LASTEXITCODE) { throw 'version detection failed' }
            if ($yarnVersion -match '^1\.') {
                $keys = 'proxy', 'https-proxy'
                $action = 'delete'
            } elseif ($yarnVersion -match '^[234]\.') {
                $keys = 'httpProxy', 'httpsProxy'
                $action = 'unset'
            } else {
                throw "unsupported version '$yarnVersion'"
            }
            Write-Host "Clearing persistent Yarn proxy settings..."
            $failed = @()
            foreach ($key in $keys) {
                yarn config $action $key
                if (-not $? -or $LASTEXITCODE) { $failed += $key }
            }
            if ($failed.Count) { throw "failed to clear $($failed -join ', ')" }
        } catch {
            throw "Session proxies cleared, but Yarn reported an error: $($_.Exception.Message)"
        }
    }

    Write-Host "Proxy settings have been removed."
    Write-Host ""
    Write-Host "Notes:"
    Write-Host "  - Environment variable proxies have been cleared (current terminal session only)"
    Write-Host "  - Git/npm/pnpm global config was not modified"
    Write-Host "  - Yarn proxy config was cleared if Yarn was available"
    Write-Host "  - To set the proxy again, run: setproxy"
}
