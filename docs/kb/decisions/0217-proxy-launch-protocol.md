# 0217 — Separate the bound launcher from historical target arguments

**Status** Accepted for Shine 3.0 stage 6D.1 (F12). Reader and templates only.

## Decision

The `bound-v1` launcher passes an explicit absolute installation path.
The Unix script invokes `shine --config-dir R env proxy __launch -- COMMAND`.
CMD and PowerShell use `shine.exe env proxy __launch --config-dir-base64 B64 -- COMMAND`.
Decode the UTF-8 path before anchoring overrides. Reject invalid encodings,
relative paths and conflicting runtime arguments. Require the internal
separator. Preserve every argument after the command, including a second
`--`, global flag names and a literal `--target`. The executable comes solely
from the [joint authorization](0213-proxy-grant-binding.md).

Verify the complete set of exact new launcher bytes under the
[execution locks](0214-proxy-execution-locks.md). Reject missing or mixed
members even for disabled grants. Keep both [historical formats](0211-proxy-launcher-ownership.md)
separate. Their management path cannot claim a new launcher. Only a complete
runtime-bound legacy set can pass through the old entry point.

Unix uses `exec`. CMD keeps the script ASCII so the active code page cannot
reinterpret a runtime path. Resolve `shine.exe` with the [PATH modifier](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/for)
before forwarding `%*`. Do not implicitly search the project directory.
Keep delayed expansion off and restore the scratch variable before spawning.
PowerShell uses a UTF-8 BOM and the current filesystem location. It uses the
[absolute end anchor](https://learn.microsoft.com/en-us/dotnet/standard/base-types/anchors-in-regular-expressions)
`\z` when doubling trailing backslashes. A backslash before a final LF
must remain single. Earlier Shell templates retain their original `$` anchor.
Changes to the shared code must preserve [historical Shell bytes](0203-shell-launcher-compatibility.md).

## Compatibility and release limits

In the [POSIX downgrade matrix](../operations/shine-3.0-baseline.md#阶段-6-的代理降级对照),
2.14.2 rejects the new subcommand during parsing. Its legacy launcher also
fails when the user rule has `mappings` without `with`. That incompatibility
can affect other old commands loading the same configuration.

An old launcher with an old user rule can still inject on 2.14.2 even after
replacing the manifest. Publishing the manifest first cannot revoke that
authorization. An added `source` field or a new project disable list alone
cannot protect it either. Keep the compatible disable until the complete
migration and recovery sequence is verified. Downgrade requires restoring
a matching backup of all components.

[ADR 0218](0218-proxy-publication.md) adds the writer. [ADR 0219](0219-bound-proxy-activation.md)
permits automatic injection through the verified new entry and retains disabled
pass-through. The historical entry still cannot inject.
