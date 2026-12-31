# Platform support assessment

The initial assessment at `4e2f98a5` dates from 2026-11-25. The Sys manifests define
what ships for each OS or distribution. Workflow matrices define targets and test hosts.
Use [candidate evidence](../operations/shine-3.0-acceptance.md#证据与放行) for release decisions.

## Built-in Sys presets

| Platform and manifest | Default selection and installation method | Managed profile shells | Built-in split DNS |
| --- | --- | --- | --- |
| [macOS](../../../presets/sys/macos/shine.toml) | `recommended` includes Rust. Tools use Homebrew, Homebrew Cask, or item-owned installers. | Zsh, including optional [login integrations](../decisions/0233-macos-zsh-login-integrations.md) | Per-domain files under `/etc/resolver` |
| [Ubuntu](../../../presets/sys/ubuntu/shine.toml) | `recommended` includes Rust via rustup and Docker Engine. Items use APT or item-owned installers. `minimal` is the smaller server selection. | Bash, Zsh | systemd-resolved with the local stub enabled |
| [Arch Linux](../../../presets/sys/arch/shine.toml) | Official x86_64 Arch Linux. The only profile is `minimal`, using pacman. The user completes a full system update before installation. | Bash, Zsh | No built-in item |
| [Windows](../../../presets/sys/windows/shine.toml) | `recommended` includes Rust and Neovim. Software items use WinGet. | PowerShell 7 and Windows PowerShell 5.1 | Name Resolution Policy Table (NRPT) |

Use `shine sys list --all` to inspect the active catalog across operating systems and shells.
For the shipped profile contents, see the [built-in selections](../../manual/built-in-presets/index.md#system-presets).
A bootstrap profile selects installation items. `shine sys refresh` refreshes Shell integration and enabled settings
independently of package installation. Where provided, `split-dns` is a managed resource
applied with `shine sys enable split-dns`. [Sys refresh](../decisions/0236-sys-refresh-and-migration.md) ·
[Split DNS prerequisites](../../manual/built-in-presets/split-dns.md)

## Other platform boundaries

| Area | What to check |
| --- | --- |
| Self-install and upgrade | On Unix, installing a copy at a protected path can request `sudo`. Self-upgrade needs permission to replace the running executable in its directory. On Windows, use an appropriately privileged terminal for protected locations. [Installation guide](../../manual/installation.md) |
| App and Shell presets | The [generated availability table](../../manual/built-in-presets/index.md#platform-support) lists shipped App categories and Shell commands for macOS, Linux and Windows. The [conformance test](../../../tests/builtin_presets/docs.rs) compares both manual locales with Core discovery. Use the Sys manifests above for distribution-specific support. |
| Shell integration | Unix uses symlinks or managed launchers. Windows uses marked PowerShell and CMD shims. Automatic completion registration supports Bash, Zsh and PowerShell. [Launcher implementation](../../../core/src/runtime/launcher.rs) · [Completion registration](../../../core/src/runtime/profile.rs) |
| Terminal theme | Windows can use an explicit theme or environment hints. The OSC 11 background-color query requires a Unix terminal. [Theme resolution](../../../cli/src/theme/mod.rs) |
| SSH transport | Transfer and Broker require a compatible POSIX remote. With `--remote-shell windows`, Shine forwards selected values through PowerShell. For exit status use an [explicit command without a PTY](../decisions/0232-windows-ssh-command-status.md). |
| Broker client | Direct release, inspection and enrollment need [local interaction](../../../cli/src/ssh/broker/interaction.rs). Non-Unix clients reject confirmation and display. Assess exact Workspace or file policy matches eligible for prompt-free release separately. |
| Hardware-backed identities | Touch ID uses the macOS Secure Enclave with `age-plugin-se`. Phone authorization on macOS and Windows uses the experimental external age plugin. Shine has no built-in Windows Hello backend. [Identity setup](../../manual/guides/secrets-and-workspaces.md#use-age-identities) · [Windows Hello decision](../decisions/0032-defer-windows-hello-to-external-age-plugin.md) |
| Legacy HTTP service | Shine 2.4.0 retired the server and its installation commands. `shine clear serve` stops and removes the old launchd, systemd user or Windows Task Scheduler registration and preserves published files. [Cleanup implementation](../../../cli/src/legacy_serve.rs) · [Migration guide](../../manual/guides/upgrading.md#retire-an-older-local-http-service) |

## Verification coverage

| Evidence | What it establishes |
| --- | --- |
| [Workspace test workflow](../../../.github/workflows/test.yml) | The native Rust test targets are Ubuntu x86_64, macOS arm64 and Windows x86_64. Offline installer tests also run on all three OS families. |
| [Release packaging](../../../.github/workflows/package-assets.yml) | The matrix builds x86_64 and aarch64 archives for macOS, GNU/Linux and Windows. Linux archives are checked against Ubuntu 22.04 / glibc 2.35. The x86_64 binary runs natively and aarch64 runs under QEMU for version, help and schema checks. |
| [RC and stable release verification](../../../.github/workflows/release.yml) | The `verify-binstall` job checks package resolution for all six targets and installs and runs the binary on the three native test architectures. |
| [Arch preset regressions](../../../tests/builtin_presets/arch.rs) | Fixtures exercise the pacman invocation, detection, reruns and shell integration. Live package installation, mirrors and signatures require separate acceptance on official x86_64 Arch. [Arch scope](../decisions/0167-arch-minimal-bootstrap.md) |

For a compatibility claim, record the host, operation, build and observed result.
Keep the 2026-10-11 macOS removal observation separate from the later
[launchd failure case](../lessons.md#verify-launchd-removal-before-deleting-the-registration).
Check [actual registration state](../operations/shine-3.0-acceptance.md#原生服务识别与历史清理)
after cleanup. On Windows, test removal of a running task separately from a
read-only user's failed cleanup and an administrator's retry on an idle task.

For 3.0, keep WSL2 rehearsals separate from the
[native Linux checks](../operations/shine-3.0-acceptance.md#原生-linux-交叉复验).
An SSH loopback test covers both processes on one host. It leaves cross-host behavior
unverified. If the systemd user bus is unreachable, a successful `state check`
exit with an incomplete check does not establish that a service is absent.

Windows as an SSH remote does not cover Windows as the initiating client.
The [Windows client checks](../operations/shine-3.0-acceptance.md#外部集成交叉复验)
cover SCP and two-way transfers with MSYS2 rsync 3.5.2-2 and matching MSYS2
OpenSSH 10.6p2. Use ordinary drive paths. UNC and device prefixes are rejected
for rsync. Keep [mixed SSH clients](../lessons.md#separate-windows-rsync-path-parsing-from-ssh-reconnection)
separate from this result. System OpenSSH could log in but failed during rsync.
For [elevation](../operations/shine-3.0-acceptance.md#特权操作与恢复), check each process
token and configuration owner. Windows UAC and macOS sudo results do not cover Linux sudo.
On Unix a privileged program copy requires both group and other read and execute bits
on the source, since the copy changes ownership. Use a user-writable destination to
retain a private `0700` program. This restriction applies to self-install and copy
synchronization, including when a sudo ticket is already valid.

[Touch ID](../operations/shine-3.0-acceptance.md#touch-id-与手机授权) depends
on the device, plugin build and OS. The tested Intel binary in the
`age-plugin-se` 0.3.0 archive, its [Swift package](https://github.com/remko/age-plugin-se/blob/v0.3.0/Package.swift)
and the [Homebrew formula](https://formulae.brew.sh/formula/age-plugin-se)
for 0.3.0 require macOS 26. The [upstream README](https://github.com/remko/age-plugin-se/blob/v0.3.0/README.md)
mentions macOS 14. Check the actual artifact before relying on it. Shine has
its own platform requirements. Encrypting to a tagged recipient with age 1.3+
does not require this plugin.

Phone authorization remains experimental. Shine owns the [setup handoff](../decisions/0075-phone-identity-setup-handoff.md),
identity selection and handling of age failures. The plugin owns device and
transport compatibility. Android foreground Wi-Fi is the observed integration
example. Shine releases do not require repeating the plugin's device matrix.

When support changes, update the owning manifest or platform implementation and its regression
coverage. Refresh the generated App/Shell table in both manual locales when availability changes.
Update this assessment when a platform boundary or the evidence for it changes.
