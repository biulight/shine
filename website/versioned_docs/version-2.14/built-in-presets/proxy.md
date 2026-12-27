---
title: Proxy commands
sidebar_position: 4
---

# Proxy commands

The `proxy` preset provides commands to set and clear proxy settings for the terminal and package managers.

## Install and use

Point the preset at an existing proxy server through [Shine's environment settings](../guides/environment.md#inspect-and-set-values).
Substitute your server's address and ports. Run these steps outside all Shine projects to avoid project overrides.

```bash
shine env set PROXY_HOST 127.0.0.1 --global
shine env set HTTP_PROXY_PORT 7890 --global
shine env set SOCKS5_PROXY_PORT 7891 --global
shine env set PROXY_NO_PROXY 'localhost,127.0.0.1,::1' --global
```

Outside any project, run `shine env explain HTTP_PROXY_PORT` and repeat for the other keys.
Check that the expected user settings take effect before installing.

```bash
shine shell install proxy
```

Open a new shell after installation, then choose an operation:

| Operation | Command |
| --- | --- |
| Use HTTP (default) | `setproxy` or `setproxy http` |
| Use SOCKS5 (note the spelling `sock5`, without the second `s`) | `setproxy sock5` |
| Verify active proxy variables | `printenv http_proxy https_proxy all_proxy` |
| Clear the proxy-related session variables and Yarn proxy entries | `usetproxy` |

Even in SOCKS5 mode, npm, pnpm and Yarn use the HTTP proxy. `setproxy` sets the npm and
pnpm registry to `https://registry.npmjs.org/` for this session. `usetproxy` clears proxy and registry
settings even if you set them yourself. It does not restore earlier values.

Yarn settings persist after the terminal closes. If Yarn reports an error, the session
changes still apply. Fix the error and rerun the same command in the same directory.

`PROXY_NO_PROXY` sets `NO_PROXY` and `no_proxy` (default `localhost,127.0.0.1,::1`).
After changing a proxy variable, review the changes with `shine update shell/proxy`,
then apply them with `shine upgrade shell/proxy`.

To preview or remove this preset later, run `shine shell uninstall proxy --dry-run` (then remove
`--dry-run` to apply). See [Manage shell presets](../guides/shell-presets.md) for general lifecycle options.
