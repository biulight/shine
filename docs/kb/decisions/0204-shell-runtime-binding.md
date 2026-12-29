# 0204 — Bind Shell launchers to their installation

**Status** Accepted for Shine 3.0 stage 4.4 (F12)

[ADR 0231](0231-windows-shell-unicode-paths.md) changes template selection for Windows
Bun commands with non-ASCII paths or names. The invocation and binding rules below still apply.

## Decision

Enable [runtime-bound-v1](0203-shell-launcher-compatibility.md) for ordinary Bun and
transformed Native Live commands on reviewed install and upgrade. Keep the existing
[Live Bun entry](0102-single-process-live-bun-launch.md) for transformed Live Bun.
A native command without live rendering still uses its platform link or shim.
The installer and inspector use the same selection. Reconstruction follows the recorded
format, including during rollback. Invoking a historical launcher cannot migrate it.

With declared inputs, pass the installation root to `shine --config-dir` before
`env run --no-workspace`. Without inputs, launch Bun directly with `SHINE_CONFIG_DIR`
for the child so a nested Shine command stays in the same installation. Keep the caller's
working directory, streams, argument boundaries, dependency policy and exit status.
PowerShell uses the same Windows argument encoder as Live Bun. Native Live binds the
renderer explicitly even for directories named `.shine`. Source the result in the
current shell when the wrapper was sourced.

PowerShell can change its file system location independently of the process directory.
Pass the provider path to `ProcessStartInfo.WorkingDirectory` so the child selects the
caller's project after `Set-Location`. Start new bound PowerShell scripts with a UTF-8
BOM so Windows PowerShell 5.1 reads non-ASCII paths correctly. For transformed Live Bun,
use `live-bun-v3` on Windows to change the PowerShell bytes while keeping the CMD
companion and single-process protocol. Keep `live-bun-v2` on Unix and reconstruct both
historical Windows files exactly for ownership checks and recovery.

Reject `SHINE_CONFIG_DIR` and `SHINE_PRESETS` as final Shell Bun input targets, folding
ASCII case on Windows. Check selected declarations during validation and delivery and
check the complete mapping list again before resolving values. Keep old records readable
for cleanup. As with [retired overlays](0200-automatic-injection-during-migration.md),
a manual command with exactly the launcher's argument shape has the same checks.
Other explicit environment commands and App input rules retain their own semantics.
