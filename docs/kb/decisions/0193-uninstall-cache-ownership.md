# 0193 — Preserve unverified preset files during uninstall

**Status** Accepted for Shine 3.0 stage 2. Supersedes the cache deletion scope in
[ADR 0148](0148-uninstall-includes-internal-cleanup.md).

## Decision

[User source selection](0192-user-command-inputs.md) can classify a former external
checkout as an Embedded cache. Neither the current source kind nor approval of a
whole-domain uninstall establishes ownership of its contents.

Keep the ordinary, preview and self-uninstall paths on the same domain rules.
App receipts describe installed destinations and logical sources. Preserve existing
App preset trees, including apparently pristine copies. Keep the existing decisions
for overlapping resources, backups, journals and empty manifest cleanup.

After the last command in a Shell category is removed, only remove a regular file
under real cache directories when its exact path and content hash match a snapshot
receipt and its bytes match the Embedded source. Retain edits, metadata, helpers
and files without that evidence. Keep the per-file removal journal and the separate
installed snapshot workflow. Never recursively purge the preset root.

## Consequences

Leftover files may require manual review. Do not restore project discovery to determine
cache ownership. Wider historical ownership and safe reuse on installation or upgrade
remain part of the [source migration](../../shine-3.0-prd.md#来源选择与历史目录归属).
