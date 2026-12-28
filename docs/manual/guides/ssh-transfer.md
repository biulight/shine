---
title: SSH sessions, secret brokering, and file transfer
sidebar_position: 6
---

# SSH sessions, secret brokering, and file transfer

`shine ssh` wraps your system `ssh` client to add three optional capabilities:

- **File transfer (`shine local`)** between your local machine and a macOS/Linux remote host.
- **Selective environment forwarding** (`--with` / `--with-secret`) for a session or single remote command.
- **SSH Secret Broker** (`--secret-broker`), letting an approved remote command request on-demand local decryption while private keys or YubiKeys stay on your local machine.

:::info Prerequisites
- Ordinary SSH sessions and `--with` / `--with-secret` environment forwarding work with standard `ssh`.
- File transfer (`shine local`) and SSH Secret Broker require compatible Shine on a macOS or Linux remote.
  For a Windows remote, use `--remote-shell windows` for environment forwarding. File transfer and Broker are unavailable.
- Windows can be the local client for file transfer but cannot [review or confirm broker requests](#broker-client) interactively.
:::

See [Manage environment variables and secrets](./environment.md#provide-variables-and-secrets-to-remote-commands)
for local value management.

## Open a session

Choose one connection example:

| Operation | Command |
| --- | --- |
| Open an interactive remote shell | `shine ssh user@example.com` |
| Use a custom SSH port | `shine ssh -p 2222 user@example.com` |
| Connect to an IPv6 address | `shine ssh user@2001:db8::1` |
| Run one remote command | `shine ssh user@example.com uname -a` |

Shine forwards the supplied SSH arguments to the system `ssh`. Run file-transfer commands inside
the remote shell opened by Shine.

The file transfer commands below use the default `posix` mode with a macOS or Linux remote.

Choose a destination outside the receiving machine's managed preset mirror, even with
`--force`. For downloads, check the local destination. For uploads, check the remote one.
For wildcard or directory transfers, choose a separate receiving directory such as
`./downloaded/` if the transfer could reach the mirror or Shine's account files under
`~/.shine/`. Those files stay protected even when you set `SHINE_CONFIG_DIR` elsewhere.

If a transfer is interrupted, files already copied are not rolled back. Check both locations
before retrying.

## Download from remote to local

Run these commands inside the remote shell opened by `shine ssh`. Preview the destination before
allowing replacement; SCP may overwrite existing files even without `--force`.

| Operation | Command |
| --- | --- |
| Download to the local starting directory | `shine local download ./logs/app.log` |
| Preview destination | `shine local download ./logs/app.log ./downloaded/app.log --dry-run` |
| Allow replacement at the destination | `shine local download ./logs/app.log ./downloaded/app.log --force` |
| Use SCP directly | `shine local download ./logs/app.log --scp` |
| Download a directory | `shine local download ./dist ./dist-copy` |

The remote side resolves the source; the local side resolves the destination. Without a destination,
the item is placed in the local directory from which `shine ssh` started, using the source name.

Install `rsync` on both ends for directories or wildcard filenames. Rsync skips existing
files unless you use `--force` to merge changes. Shine excludes persistent lock files such as
`.shine-seal.lock` even with `--force`.

On Windows, use `rsync` and `ssh` from the same MSYS2 installation. Check
`where.exe rsync` and `where.exe ssh` in the terminal where you start `shine ssh`.
If Windows OpenSSH comes first, login can succeed while rsync fails with code 12.
Use a local drive path such as `C:/work/logs` for transfers. UNC paths are unsupported
with rsync.

Shine uses SCP for `--scp`, automatic fallback and literal IPv6 hosts. SCP supports individual
files with literal remote paths. For SCP uploads, spell out the local filename even if a
pattern would match only one file. To use rsync over IPv6, connect through an SSH
host alias. SCP may overwrite files even without `--force`. Its
`--dry-run` only previews paths.

With rsync, quote paths containing spaces and wildcard patterns in the command you enter:

```bash
shine local download './build output/*.log' ./downloaded/
shine local upload './release notes.txt' '/tmp/release files'
```

Use `*`, `?` and bracket patterns in sources. Rsync treats these characters literally in upload
destinations.

## Upload from local to remote

Run uploads inside the same remote shell. Preview first, and use `--force` only when replacement
is intended. When uploading from Windows with SCP, use forward slashes in the local source
path, for example `logs/report.txt` or `C:/work/report.txt`.

| Operation | Command |
| --- | --- |
| Preview upload | `shine local upload ./release.tar.gz /tmp/release.tar.gz --dry-run` |
| Allow replacement at the destination | `shine local upload ./release.tar.gz /tmp/release.tar.gz --force` |
| Upload a directory | `shine local upload ./site /tmp/site` |

The local side resolves the source and the remote side resolves the destination. Without a
destination, Shine places it in the remote current directory using the source name. Directory upload
refuses file-to-directory or directory-to-file replacement. Preview resolved paths and overwrite
behavior with `--dry-run`.

Local transfer paths must be valid UTF-8. Local path hints expand only a leading `~`;
`$VAR` and `${VAR}` remain literal filename text.

## Inspect connection state

```bash
shine local status
```

Use the result to check whether the session is reachable and confirm the local default directory.
If session variables are missing, reconnect with `shine ssh`. Connection or authentication failures
require checking the SSH session before retrying a transfer.

When you connect from Windows, a transfer can open a separate SSH connection and ask
you to authenticate again on the local machine. If Shine cannot pass an SSH option containing
spaces to rsync, put that setting under a host alias in your SSH config and reconnect using the alias.
Switching to SCP can overwrite existing files.

## Forward selected environment values

In the local directory where you will start SSH, use `shine env explain API_URL`
or `shine env explain API_TOKEN_SECRET` to check the source before forwarding.
Project settings can override a user value with the same name. Place forwarding
options before the SSH target.

| Operation | Command |
| --- | --- |
| Forward a plain variable | `shine ssh --with API_URL dev` |
| Rename the forwarded variable | `shine ssh --with LOCAL_NAME=REMOTE_NAME dev 'printenv REMOTE_NAME'` |
| Forward a decrypted secret | `shine ssh --with-secret API_TOKEN dev` |

`--with` reads only the exact plaintext `[env]` key and never decrypts `KEY_SECRET` automatically.
Use `--with-secret KEY[=ALIAS]` explicitly for decryption. Values exist only in the remote process
environment, not remote configuration files, although remote shell startup files may override them.

Forwarding a secret makes plaintext available to the remote host. Privileged local or remote users
and other same-account processes may also observe process arguments or environments. Forward only
necessary keys to trusted hosts and never put tokens directly on a command line.

## Connect to a Windows remote

Select the PowerShell wrapper before the target:

```bash
shine ssh --remote-shell windows --with-secret GH_TOKEN windows-host
shine ssh --remote-shell windows --with API_URL windows-host Get-ChildItem Env:API_URL
```

Shine uses PowerShell 7 when available, otherwise Windows PowerShell 5.1. Opening a shell loads
your normal PowerShell profile. Running a single command skips the profile and requests no
terminal by default so scripts can check the exit code.

If the command needs a terminal, put `-t` before the host. With a terminal, Windows OpenSSH
can return zero even when the command fails. Use `-T` for automation that relies on the exit code.

Windows remote mode does not support `shine local download`, `upload`, or `status`. Use system
`scp`, `sftp`, or another transfer tool.

## Provide secrets to remote commands on demand

Use the SSH Secret Broker when the remote project has sealed workspace ciphertext but the private key or
YubiKey remains local. Plaintext never enters the login shell: a specifically approved remote child
requests local decryption and receives it only for that process.

The broker supports macOS/Linux (POSIX) remotes only. It cannot protect a remote controlled by an administrator,
root, or malicious same-account process, and the target program can read plaintext while running.
Prefer short-lived credentials or workload identity for production services that can support them.

### Check the local broker terminal {#broker-client}

Use an interactive terminal on the local macOS or Linux client for direct
`--allow-secret` requests, remote request inspection (`--secret-broker-inspect`) and
enrollment (`--secret-broker-enroll`). A Windows client cannot display the
broker review or confirm a request. Allocating a remote terminal does not help.

Workspace and file requests also need local confirmation by default. Only an
exact match to a single local policy can skip that prompt in a session already
authorized with `--trust-remote-session`. This trusts the entire remote session
and same-account processes. Keep confirmation enabled if you need to review
each request. Direct requests always require it.

### Options

Put Shine options before the SSH target. Use `--secret-broker` for a session that can release
secrets. Inspection (`--secret-broker-inspect`) and enrollment (`--secret-broker-enroll`) use
separate sessions and cannot be combined with it or with each other. All broker modes require a
macOS/Linux (POSIX) remote; they cannot be combined with `--remote-shell windows`.

Before starting a `--secret-broker` session, Shine may ask you to
[review local identity paths](environment.md#review-identity-paths-after-upgrading),
even for Workspace or file requests without named mappings. Confirming those paths
does not authorize a secret release. For unattended startup, resolve the identity
settings first.

The examples below cover each workflow. For the complete option list, run `shine ssh --help`.

### Use a local secret for one command

Before allowing requests for a key, run `shine env explain API_TOKEN_SECRET` in
the client's launch directory to check which file supplies the ciphertext.

```bash
# Local: every request requires local confirmation.
shine ssh --secret-broker --allow-secret API_TOKEN dev

# Remote: request API_TOKEN only for this child.
shine env run --no-workspace --secret-broker --secret API_TOKEN -- bun run build
```

The two key mappings must match and both accept `KEY=ALIAS`. Direct requests read only local
`KEY_SECRET`, never fall back to plaintext `KEY`, and always require local confirmation even with
`--trust-remote-session`. Pass the base key, not the `_SECRET` suffix. Reconnect after changing a
local secret; existing sessions continue using the value selected when they connected.

### Authorize a project command

For a fixed project, create a policy from a **trusted local checkout**. It authorizes the selected
secrets for one SSH target, workspace version, mode, and exact command. Policies do not save plaintext:

```bash
shine env broker policy add \
  --name dev-api-build \
  --ssh-target dev \
  --workspace ~/src/acme-api/shine.workspace.toml \
  --mode development \
  --release DEPLOY_TOKEN \
  -- bun run build

shine ssh --secret-broker dev
```

`--release DEPLOY_TOKEN` allows that workspace secret to reach the approved command; creating the
policy does not send it. Repeat `--release` for multiple keys. Unlisted secrets remain unavailable.

Instead of repeated `--release`, use `--release-all-declared` to authorize all secrets declared by
the current mode. Choose one form; they cannot be combined. This selection covers only the current
keys, not secrets added later.

Run the exact command from the remote project:

```bash
shine env run --mode development --secret-broker -- bun run build
```

Workspace values follow source order, just as in local `env run`. A later plain value overrides an
earlier secret; the shadowed secret is not sent to the remote. A later secret declaration hides an
earlier plain value even when that secret is not released.

Local confirmation is the default. `--trust-remote-session` affects both workspace and
file requests in the same session. Each request must match exactly one policy of its
own type to skip confirmation. Direct requests still require confirmation every time.
Review [what trusting the session allows](#broker-client) first.

### Load or update policies

To use a temporary or team policy file in addition to the default `~/.shine/ssh-secret-broker.toml`:

```bash
shine ssh --secret-broker \
  --secret-broker-policy ~/.config/shine/staging-broker.toml \
  staging
```

Keep policy files local and private. On Unix they must belong to you and have `0600` permissions;
symlinks are rejected. You can repeat `--secret-broker-policy` for additional files. A request must
match exactly one policy across all files; no match or multiple matches are rejected.

Review a policy change before updating it. Arguments are exact, not wildcarded, so changing the
command, mode, or source requires review:

```bash
shine env broker policy diff dev-api-build \
  --workspace ~/src/acme-api/shine.workspace.toml \
  --mode development --release DEPLOY_TOKEN -- bun run build
shine env broker policy update \
  --name dev-api-build --ssh-target dev \
  --workspace ~/src/acme-api/shine.workspace.toml \
  --mode development --release DEPLOY_TOKEN -- bun run build
```

Adding an existing policy name fails without replacing it. To update it, use `--name` and supply
the policy parameters again, including any project or remote-workspace constraints; see
`shine env broker policy update --help`. Changed policies still require review and confirmation.

Use `shine env broker policy list` to browse policies and `shine env broker policy info <NAME>`
to inspect one. If a policy changes while you are reviewing it, inspect the new version and retry.

### Review a project available only remotely

Without a trusted local checkout, inspect the remote project before creating a policy. Open an
inspect session locally and run `describe` in the remote project. Review its workspace, source
files, mode, command, and proposed secret access against your local policies:

```bash
# Local
shine ssh --secret-broker-inspect dev

# Remote
cd /srv/acme-api
shine env broker describe --mode development \
  --release-all-declared -- bun run build
```

Inspect does not release secrets or change policies. `--release` on `describe` only identifies
proposed access. If you have independently verified the remote host and project, reconnect in
enrollment mode to create the policy:

```bash
# Local
shine ssh --secret-broker-enroll --trust-remote-metadata dev

# Remote: sends only a description.
shine env broker describe --mode development \
  --release-all-declared -- bun run build
```

Enroll shows the candidate locally and writes only after local confirmation. It never silently
overwrites a same-name or overlapping policy; prefer `policy diff` and `policy update` from a trusted
checkout.

When only the remote copy exists and you accept it as the source, update an existing policy explicitly:

```bash
# Local
shine ssh --secret-broker-enroll --trust-remote-metadata \
  --update-policy dev-api-build dev

# Remote: mode and command must match exactly one allowed rule in the policy.
shine env broker describe --mode development \
  --release-all-declared -- bun run build
```

The policy must match the current SSH target and any constrained workspace path. Review the
proposed changes locally before confirming. Updating from remote metadata still requires trusting
that remote; prefer a verified local checkout when available.

### Hybrid secrets through the broker

For hybrid secrets, set `hybrid_decrypt_backend` in the local broker machine's global configuration.
The remote cannot choose the decryption backend or identity. Local approval is still required
unless an exact policy match has been authorized for the session; cancellation does not try another
backend. Only approved plaintext values reach the remote, never decryption keys. After resealing
or changing recipients, review and update the affected policies.

## Authorize secret files locally {#file-secret-broker}

File policies let the local machine decrypt selected files for a macOS/Linux (POSIX) remote.
Create a separate policy for each SSH target and operation. Environment policies alone
cannot authorize files. Check the [local broker terminal requirements](#broker-client) first.

The example below authorizes installation from a trusted local overlay. For upgrades,
use a different policy name and `--operation upgrade`. If you already have a policy file
(default `~/.shine/ssh-secret-broker.toml`), save a private copy before using
`--migrate-file-policy`. The option preserves environment policies, but downgrading Shine
does not restore the earlier format.

On the local machine:

```bash
shine env broker policy add --name service-install --ssh-target server \
  --workspace ~/overlay/app/example/shine.workspace.toml \
  --remote-workspace /srv/example-service/shine.workspace.toml \
  --mode production --file-group credentials --app example --operation install \
  --migrate-file-policy
shine ssh --secret-broker server
```

In the remote shell:

```bash
shine app install example
```

When sources change, review the files, destinations and permissions with
`shine env broker policy diff` before running `shine env broker policy update`.
An update cannot change the SSH target.

Without a trusted local checkout, start an inspection session locally.

```bash
shine ssh --secret-broker-inspect server
```

In the remote shell, inspect the request without decrypting files:

```bash
shine env broker describe --app example --operation install \
  --mode production --file-group credentials
```

Use `shine ssh --secret-broker-enroll --trust-remote-metadata server` only when you trust the
remote description. Run the same describe command and confirm locally; reconnect with
`--secret-broker` afterward. `--update-policy NAME` selects an existing file policy to replace.
Inspect and enrollment sessions never return plaintext.

For manual file export, omit `--app`, authorize the installed workspace with a separate export
policy, and run on the remote:

```bash
shine env workspace export --format files --workspace /srv/example-service/shine.workspace.toml \
  --mode production --file-group credentials --secret-broker
```

Local confirmation is the default. `--trust-remote-session` may suppress it only for an exact
policy match; the private key stays local, but authorized plaintext is transferred to the remote.
Manual export refuses to overwrite existing targets. It does not make the exported files
App-managed; you remain responsible for their permissions and cleanup.

## Version compatibility {#version-compatibility}

When a Shine channel reports a protocol version mismatch, upgrade the older local or remote
Shine and reconnect. Coordinate both peers before upgrading automated workflows.
