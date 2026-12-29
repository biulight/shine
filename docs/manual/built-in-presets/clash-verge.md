---
title: Clash Verge Rev
sidebar_position: 7
---

# Clash Verge Rev

Keep local proxies, groups, and rules in one `merge.yaml` on **macOS, Linux, and Windows**, then apply them through Clash Verge Rev's
four subscription editors without changing the remote subscription. Local rule lists can also live
in the overlay. The preset can request a rule-provider refresh through mihomo's controller.

The bundled configuration is an inactive example; customize it before applying.

## Prepare local configuration

For authorization, updates, and recovery, see [Manage application configuration](../guides/app-presets.md).

Install Bun, then copy the preset to an overlay:

```bash
mkdir -p ~/dotfiles/shine-overlay
cd ~/dotfiles/shine-overlay
shine preset copy app/clash-verge
shine preset overlay link .
```

For example, use this `app/clash-verge/merge.yaml` to route `example.com` and its subdomains through
a LAN SOCKS5 proxy. Replace the example address, port, and domain:

```yaml title="app/clash-verge/merge.yaml"
proxies:
  - { name: LAN-SOCKS, type: socks5, server: 192.0.2.10, port: 1080 }
proxy-groups:
  - { name: LAN PROXY, type: select, proxies: [LAN-SOCKS, DIRECT] }
prepend-rules:
  - DOMAIN-SUFFIX,example.com,LAN PROXY
```

`prepend-rules` places local rules before subscription rules. Delete other copied files you do not
customize; do not edit the managed copy under `~/.shine/clash-verge/`.

For rule lists, choose one of the bundled `rule-providers` examples: local files inside mihomo's
`HomeDir`, HTTP on the same device, or remote HTTPS. Enable the matching policy groups and
`prepend-rules`. Only the local-file layout uses `HomeDir/ruleset/shine-source/`; customize those
lists through the overlay. `proxy: DIRECT` affects downloads only; adjust it if the server needs
a proxy. Private domains relying on [system split DNS](./split-dns.md) also need mihomo `dns.nameserver-policy` configuration—disable Clash Verge Rev's **DNS Override** so Merge's DNS settings take effect.

## Install and apply

```bash
shine app install clash-verge --dry-run
shine app install clash-verge
```

For first use, open and save the current subscription's **Extend Config**, **Edit Rules**,
**Edit Proxies**, and **Edit Groups** editors in Clash Verge Rev. If your Clash Verge Rev data
directory is in a custom or portable location, point `CLASH_PROFILES_FILE` (global user setting)
to its `profiles.yaml` first. Apply replaces all four editors' contents with the configuration
generated from `merge.yaml`; back up existing customizations first. Then run:

```bash
shine app artifact apply clash-verge
```

Whenever editor files change (including the first apply or upgrades that change this category),
Shine skips immediate rule-provider refresh until Clash Verge Rev reloads them: **reselect the
subscription in Clash Verge Rev**, then run `shine app artifact apply clash-verge` a second time
if you want an immediate provider refresh. The remote subscription and editor bindings remain unchanged.

To use the SOCKS5 example above, switch Clash Verge Rev to Rule mode and select `LAN-SOCKS`
in `LAN PROXY`; select `DIRECT` to connect directly instead.

## Refresh and remove

For immediate refresh, set `CLASH_CONTROLLER_URL` (for example, `http://127.0.0.1:9097`) and
`CLASH_CONTROLLER_TOKEN` in your private user `shine.env.toml` (normally `~/.shine/shine.env.toml`)
to keep the token out of shell history, overlays, and documentation. Note that this preset reads
`CLASH_CONTROLLER_TOKEN` directly from plaintext user settings (it does not decrypt
`CLASH_CONTROLLER_TOKEN_SECRET`). Then run `shine app artifact apply clash-verge` again. Use the
same command to retry a failed refresh. Without the URL, providers still update at their own intervals.

Immediate refresh includes all rule providers declared in `merge.yaml`. Once all refreshes succeed,
it closes current mihomo connections so applications reconnect under the new rules. This can briefly
interrupt downloads and other long-lived sessions.

`shine app artifact remove clash-verge` does not clear subscription bindings stored by Clash Verge
Rev. For complete removal, manually clear the four editors as well, and remove Shine-managed files
with `shine app uninstall clash-verge --dry-run` (then remove `--dry-run`; see
[App uninstall](../guides/app-presets.md#uninstall-and-restore)).
