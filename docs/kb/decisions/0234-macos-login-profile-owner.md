# 0234 — One account owner for every Sys phase

Amends [ADR 0233](0233-macos-zsh-login-integrations.md).

A linked `~/.zprofile` can still source the generated login script after the last
known program is removed. Reinstalling an unrelated item can recreate the manifest
without a receipt for the login section. An empty match cannot prove detachment.

Changing a separate writer record before a failed script publication left the new
writer beside old code. Never infer safe removal from disabled receipts. Refuse a
linked login file during cleanup even when the previous writer reported no active items.

Keep the canonical runtime path in `~/.shine/profile/<os>-sys.owner.json`. Establish
ownership before publishing the first script. An existing owner must detach before
another runtime can attach. For a missing owner directory require positive evidence
of a local missing path, explicit consent and a second check under the account lock.
Uncertain locations and pending recovery block deletion.

Remove only recognized startup blocks, then generated scripts. Verify that neither
remains before releasing the owner. Interrupted cleanup can repeat under the same
identity. Retain software and activation receipts. Last-program cleanup uses the
same checked removal. Legacy conflicting login evidence blocks migration.
