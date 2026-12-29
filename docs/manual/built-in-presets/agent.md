---
title: Claude Code launcher
sidebar_position: 2
---

# Claude Code launcher

The `agent` preset provides `ccenv` on **macOS, Linux, and Windows** to launch Claude Code with a selected provider:

- Store credentials encrypted with Shine, then decrypt and pass them to Claude Code at launch, avoiding long-term plaintext keys in shell startup files or provider configuration.
- Switch the provider's service address and model settings together.
- Apply the configuration to the new Claude Code process without changing the current terminal environment.

## Prepare an encrypted credential

Install Bun, Shine, and Claude Code. Configure a [GPG](../guides/secrets-and-workspaces.md#encrypt-values-with-gpg)
or [age](../guides/secrets-and-workspaces.md#use-age-identities) backend before encrypting credentials.
The bundled choices use these keys:

| Provider | Credential | Encrypted Shine variable |
| --- | --- | --- |
| Codex through local CLIProxyAPI (default) | CLIProxyAPI access token | `CLIPROXYAPI_AUTH_TOKEN_SECRET` |
| DeepSeek | DeepSeek API Key | `DEEPSEEK_API_KEY_SECRET` |
| Qwen | Qwen API Key | `QWEN_API_KEY_SECRET` |

The bundled menu also includes a disabled `glm5` placeholder entry; check or override the bundled
model names in [`cc.providers.toml`](#customize-providers) if your provider expects different IDs.

For a personal key, use `--global` even inside a project. On macOS or Linux, you can pass a new
key on stdin without storing plaintext in Shine first. Shine reads raw bytes until EOF and keeps
newlines—avoid trailing newlines and keep real keys out of shell history:

```bash
printf '%s' "$DEEPSEEK_API_KEY" | shine env secret encrypt --global --set DEEPSEEK_API_KEY_SECRET
```

On Windows PowerShell (which appends a newline when piping strings to native commands), or if you
already store `DEEPSEEK_API_KEY` in your private user `shine.env.toml`, encrypt that entry directly
instead. For a key stored in the project, use `--project` in place of `--global` after checking the
project recipients:

```bash
shine env secret encrypt --global --from DEEPSEEK_API_KEY
```

Encryption leaves the original plaintext entry in place. After confirming an encrypted launch below,
remove that entry from its [configuration layer](../guides/environment.md#inspect-and-set-values),
along with any plaintext copies in your shell or application settings. Do not put credentials in
the preset scripts or provider configuration.

For the default Codex choice, a local CLIProxyAPI proxy service must be running at
`http://127.0.0.1:8317` with the same access token configured on both sides (if you only use DeepSeek
or Qwen, select that provider in the menu instead of pressing Enter). Keep CLIProxyAPI bound to loopback.
`ccenv` manages the token used to access that service; it does not manage CLIProxyAPI's own upstream credentials.

## Install and launch

Inspect the preset, then install (Shine displays the full plan and defaults to No before writing):

```bash
shine info shell/agent
shine shell install agent
```

Open a new shell and run:

```bash
ccenv
```

Choose the provider whose credential you prepared (enter its menu number or provider ID; pressing
Enter selects Codex). `ccenv` decrypts
the selected credential and starts Claude Code without a separate `decrypt` or `export` command.
Complete any PIN, touch, or other authorization requested by your configured decryption backend.

Claude arguments are forwarded unchanged. For a one-shot prompt, for example:

```bash
ccenv --print "hello"
```

The provider prompt still appears. Leading `-r` and `--run` are consumed by `ccenv` itself;
to pass one through to Claude instead, insert `--` first:

```bash
ccenv -- --run
```

## Customize providers and models {#customize-providers}

Use an [overlay](../guides/custom-presets.md#override-selected-files-with-an-overlay) to override
`shell/agent/cc.providers.toml`. This complete example keeps only DeepSeek; built-in providers not
listed in the file are not retained.

```toml
defaultProvider = "deepseek" # Default selection; must match an enabled provider's ID

[[providers]]
id = "deepseek" # Start with a-z; use only a-z, 0-9, _ and -
label = "DeepSeek" # Display name in the menu
enabled = true
credentialKey = "DEEPSEEK_API_KEY" # Shine variable name, not the key value

[providers.env] # All values must be strings
ANTHROPIC_BASE_URL = "https://api.deepseek.com/anthropic" # Service address
ANTHROPIC_MODEL = "deepseek-v4-pro[1m]" # Default model
# Models used for Claude Code's Opus, Sonnet, and Haiku choices
ANTHROPIC_DEFAULT_OPUS_MODEL = "deepseek-v4-pro[1m]"
ANTHROPIC_DEFAULT_SONNET_MODEL = "deepseek-v4-pro[1m]"
ANTHROPIC_DEFAULT_HAIKU_MODEL = "deepseek-flash"
CLAUDE_CODE_SUBAGENT_MODEL = "deepseek-flash" # Default subagent model
```

Store the encrypted credential in `DEEPSEEK_API_KEY_SECRET` as described above; do not put the key
value in this file. To add another provider, add a `[[providers]]` entry with its own `[providers.env]`
and a unique `id`.

After linking the overlay, install as above for first use. For an existing installation, apply the
updated configuration with:

```bash
shine update shell/agent
shine upgrade shell/agent
```

To remove `ccenv` later, preview with `shine shell uninstall agent --dry-run` (then remove `--dry-run`).
See [Manage shell presets](../guides/shell-presets.md) for general lifecycle options.

## Credential behavior and limits

For a credential named `KEY`, resolution prefers `KEY_SECRET`, then legacy `KEY_GPG_SECRET`, then
plaintext `KEY` if neither encrypted entry exists. A decryption failure stops the launch without
falling back. Using `ccenv` alone does not encrypt a plaintext credential.

Encrypted storage reduces persistent plaintext copies. During use, the launcher and Claude Code
still receive plaintext; Claude Code, its child processes, and processes with sufficient permissions
may read it. Encryption does not isolate credentials from the program using them.
