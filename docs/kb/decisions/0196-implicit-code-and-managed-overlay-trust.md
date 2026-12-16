# 0196 — Separate implicit preset code and managed Git sources in trust review

**Status** Accepted for Shine 3.0 stage 3. Updates the temporary rebind restriction in
[ADR 0192](0192-user-command-inputs.md) and the synchronization sequence in
[ADR 0010](0010-git-managed-overlay.md).

[ADR 0197](0197-source-selection-and-interrupted-rebinds.md) defines recovery after an interrupted switch.

## Decision

Keep the [cache write checks](0195-preset-cache-write-ownership.md) independent of
execution. In an implicitly selected state-local base, require explicit source selection
for executable App and Shell categories shared with the bundle, former state-local
Shell snapshot sources, and the default runtime's historical release tree. Include
effective base inputs to mixed categories. Other implicit App and Shell sources use
separate snapshot and development identities, since old releases could also have
shipped categories absent from the current binary. Keep inspection of installed
state, recovery, revocation and independent overlay-only targets available.

For a Git-managed overlay, record a selector digest and the synchronized commit in
the checkout's local Git configuration. Verify the standalone worktree, local origin,
selector and HEAD when capturing the source. A legacy checkout without a binding
cannot supply executable code or managed Env values until synchronization. A detached
mirror can supply an explicitly reviewed snapshot. Exclude it from local development
trust even when an alias or the external base selects it. Include the URL and requested
branch selector in the development identity of targets consuming that layer. A
normal fetch can change the commit without invalidating development trust. Omitted
branch means remote HEAD. Preserve the content-based snapshot contract and existing
trust store. The selector is local evidence, never a portable grant or a remote URL
in a Plan.

Keep first-clone retry and same-source force-mirroring. For a changed or unverified
binding, stage a new standalone clone, then serialize publication with lifecycle
changes. Refuse a pending Shell transaction or receipts pointing directly into the
mirror. Keep the previous checkout in a reserved sibling, verify the published
checkout and save a changed link only after verification. Restore the previous
checkout if publication or saving fails and the names still identify the expected
directories. Preserve competing entries. A failed pull after a manual settings edit
does not authorize using the old checkout as the new source.

## Consequences

Existing managed development grants need a new review. Ordinary updates within
the same selection retain subsequent development grants. Retired checkouts require
manual inspection and removal. A crash during directory replacement can leave a
reserved sibling. This does not change how already installed direct launchers run
or extend the [code trust boundary](0091-derived-code-boundaries-and-author-capability-statements.md)
to external interpreters or dependency resolution.
