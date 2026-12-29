# 0208 — Select encryption defaults from the workspace owner

**Status** Accepted for Shine 3.0 stage 5

## Decision

For local Workspace commands, resolve the parent directory of the selected definition
before searching upward for the nearest `shine.config.toml`. Keep the existing file-link
rules of each operation. A standalone `seal FILE` uses the source directory only when
no Workspace was selected or discovered. Missing projects leave user defaults in effect.
An invalid project entry stops discovery.

For ordinary sealing, file groups and ordinary caches, resolve the backend and
the corresponding recipient list independently. Explicit seal options take precedence,
followed by Workspace settings, the owning project and user settings. Keep the independent
hybrid lists and personal preference rules of
[ADR 0085](0085-local-hybrid-preferences-and-cache.md).

## Consequences

Only explicit `--with` mappings require the caller's execution Env. Decrypt them with the
user preference even in file-group runs. For [identity review](0199-age-identity-review.md),
combine historical identity signals from participating projects and check both discoveries
and captured configuration files after the prompt. Broker authorization remains separate.

## Sealing and plaintext removal

Keep the selected backend and ordered recipients fixed. Under the existing
[ordinary seal lock](0185-env-seal-lock.md) or [file-group locks](0110-workspace-secret-file-groups.md),
repeat Workspace and project discovery and compare the loaded user and owner documents
before publication. This includes initial absence. Compare the personal preference file
when resealing an old hybrid payload or verifying hybrid files for removal. A change
stops the operation even if the resulting recipients might be equivalent.

Verify the held locks and the current file's inputs after private staging. Before
decrypting a published file for removal, compare its exact ciphertext with the generated
bytes. Recheck the verified files, policy and plaintext before each deletion. Keep
completed operations and report partial progress. An editor ignoring locks can still
race the last comparison and filesystem operation.

This refines [ADR 0192](0192-user-command-inputs.md). See
[ADR 0209](0209-workspace-cache-validity.md) for cache reuse and publication.
