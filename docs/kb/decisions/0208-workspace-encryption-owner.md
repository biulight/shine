# 0208 — Select encryption defaults from the workspace owner

**Status** Accepted for Shine 3.0 stage 5

## Decision

For local Workspace commands, resolve the parent directory of the selected definition
before searching upward for the nearest `shine.config.toml`. Keep the existing file-link
rules of each operation. A standalone `seal FILE` uses the source directory only when
no Workspace was selected or discovered. Missing projects leave user defaults in effect.
An invalid project entry stops discovery.

For ordinary sealing, file groups and new ordinary cache writes, resolve the backend and
the corresponding recipient list independently. Explicit seal options take precedence,
followed by Workspace settings, the owning project and user settings. Keep the independent
hybrid lists and personal preference rules of
[ADR 0085](0085-local-hybrid-preferences-and-cache.md).

## Consequences

Only explicit `--with` mappings require the caller's execution Env. Decrypt them with the
user preference even in file-group runs. For [identity review](0199-age-identity-review.md),
combine historical identity signals from participating projects and check both discoveries
and captured configuration files after the prompt. Broker authorization remains separate.

This refines [ADR 0192](0192-user-command-inputs.md). Policy selection alone does not
invalidate existing ordinary caches or verify policy changes during encryption.
