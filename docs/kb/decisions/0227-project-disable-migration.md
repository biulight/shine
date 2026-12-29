# 0227 — Convert project proxy disables only by explicit selection

Shine 2.14.2 ignores the [new project list](0215-project-proxy-restrictions.md).
A shared project may still have old readers even after a local rebind. Ordinary
migration therefore preserves the old restrictions. Applying
`state migrate --convert-project-disables` confirms a matching backup and retirement
of 2.x readers across the project. Preview uses the same selection and checks.

Inspect captured project TOML without loading Env, overlay sources or identities.
Report ignored settings, identity review and unbound installations. Never derive a
user grant from a project rule, target path or historic receipt. Only
[explicit installation](0218-proxy-publication.md) can create a grant.

Move a unique, explicitly disabled legacy entry into `[proxy].disable` in the same
project replacement as any recipient changes. Preserve aliases, unsupported fields,
case collisions, duplicate rules and entries whose removal would discard notes.
Require a verified user grant, matching receipt, complete current launcher set and
an inspectable target. An unfinished launcher transition prevents conversion.
Other commands can retain their legacy rules.

Extend the [migration lock order](0226-migration-recovery-dependencies.md) only
when converting a restriction. Acquire App, proxy, then configuration. Recheck
the selected inputs, receipt snapshot, complete launcher set and target identity
after waits and before publication. A changed installation requires a new preview.
For downgrade, stop writers and restore the matching program, runtime, launchers,
receipts and project files together.
