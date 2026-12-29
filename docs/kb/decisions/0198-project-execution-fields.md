# 0198 — Limit project configuration to execution values and encryption defaults

**Status** Accepted for Shine 3.0 stage 3

## Decision

Use the nearest project for `[env]`, its adjacent Env file, `secret_backend`,
`age_recipients` and `gpg_recipients`. User settings select the preset base, overlay,
installation policy and identities in both views. Validate the project TOML and supported
fields. For retired paths, record presence without resolving them. Keep historical proxy
entries separate under [ADR 0191](0191-legacy-proxy-restrictions.md).

A merged execution view cannot be saved as a file. Edit the captured project document
directly under the [runtime configuration lock](0223-runtime-configuration-lock.md).
Preserve unrelated fields and comments.
`shine init` creates only an empty `[env]` table. An existing Env sidecar participates
immediately and stays intact.

## Consequences

An old catalog may have marked arbitrary keys sensitive. Hide all values by default in
`env list` when the project still declares a base or overlay. Do not read that catalog.
An old overlay can also mean a change of credential source. Even if the path is gone,
prevent [proxy fallback to user values](0216-proxy-value-selection.md) and check the
[winning sources of declared Bun inputs](0200-automatic-injection-during-migration.md).
Keep the retired GPG recipient check.

[ADR 0199](0199-age-identity-review.md) replaces the temporary decryption stop with
invocation-scoped review of the selected user identities. Pairing and listing remain user operations. This replaces the project identity behavior in
[ADR 0075](0075-phone-identity-setup-handoff.md) and narrows the execution inputs in
[ADR 0192](0192-user-command-inputs.md). It does not establish proxy target authorization.
