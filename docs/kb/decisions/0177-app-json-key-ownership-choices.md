# 0177 — Record personal JSON settings in the App receipt

- **Status** Accepted
- **Date** 2026-12-01

A preset can expand its declared key set after installation. An existing key outside the
receipt belongs to the user, even when its current value matches the preset. During upgrade,
review each occupied new key before final Plan approval. Default to keeping it personal.
Ordinary upgrades skip saved personal choices. Interactive `upgrade --review-keys` offers them
again while the preset still declares them, including when the file is up to date.
An explicit adoption selects the preset value and authorizes later removal on uninstall.

Store personal exceptions alongside the effective managed keys in the file receipt. Old
receipts have an empty personal set. Bind each selection to the reviewed file and observed
state. Status, replacement and uninstall compare only the effective managed subset.
The static JSON transaction records previous and desired ownership so an interrupted merge
can distinguish an old receipt from a committed ownership-only change. Recovery restores
only keys in the action and preserves unrelated current values.

A receipt with personal exceptions requires App manifest schema 3. Manifests without personal exceptions write schema 2. App journal schema 2 prevents older recovery code from ignoring ownership transitions.
Current readers also accept earlier receipts and journals.

See [ADR 0057](0057-key-owned-json-merge-transactions.md) for rollback and receipt commit.
