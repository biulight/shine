# 0232 — Preserve Windows SSH command status without a terminal

This amends [ADR 0015](0015-windows-ssh-environment-forwarding.md) for explicit commands.
Windows OpenSSH with a PTY can report zero even when a native command returns 37.
Without a PTY, PowerShell as the login shell can still reduce 37 to 1.

## Decision

Default explicit commands to `RequestTTY=no` after user options. Keep the interactive login
and explicit terminal requests on the opaque `-EncodedCommand` path. A PTY can also change
quoting at the login shell, so a quoted `-Command` expression is unsuitable there.
Use the non-PTY path for automation that depends on status.

For non-PTY commands, keep the bootstrap and payload encoded. Only the fixed decoder and
`; exit $LASTEXITCODE` are shell syntax. PowerShell consumes the suffix in the login shell.
CMD passes it to Windows PowerShell as part of `-Command`. Neither path retries the payload.
Capture `$?` immediately to distinguish failed cmdlets from successful native commands.

## Verification

Exercise the [wrapper](../../../cli/src/ssh/command.rs) under CMD and PowerShell. Compare
pipe and local terminal launches over SSH with codes 0, 7 and 37. Count an independent
remote output marker exactly once. Test forced PTYs separately for execution and input
restoration, recording the actual status even when the transport loses it.
