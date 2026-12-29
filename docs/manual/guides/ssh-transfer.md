---
title: SSH sessions and file transfer
sidebar_position: 8
---

# SSH sessions and file transfer

`shine ssh` wraps your system `ssh` client to add:

- **File transfer (`shine local`)** between your local machine and a macOS/Linux remote host.
- **Selective environment forwarding** (`--with` / `--with-secret`) for a session or single remote command.
- **On-demand remote decryption** — if you want private keys or YubiKeys to stay on your local machine while approved remote commands request secrets, see [SSH Secret Broker](./ssh-secret-broker.md).

:::info Prerequisites
- Ordinary SSH sessions and `--with` / `--with-secret` environment forwarding work with standard `ssh`.
- File transfer (`shine local`) requires compatible Shine on a macOS or Linux remote. For a Windows remote, use `--remote-shell windows` for environment forwarding; file transfer is unavailable.
:::

See [Manage environment variables and command wrappers](./environment.md#provide-variables-and-secrets-to-remote-commands)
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

## Need on-demand remote decryption?

To keep private keys and hardware tokens on your local machine while approved remote commands
request decrypted values or secret files on demand, continue to
[SSH Secret Broker](./ssh-secret-broker.md).

## Version compatibility {#version-compatibility}

When a Shine channel reports a protocol version mismatch, upgrade the older local or remote
Shine and reconnect. Coordinate both peers before upgrading automated workflows.
