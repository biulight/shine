# 0184 — Refresh and detach account startup blocks

Amends [self uninstall](0165-self-uninstall.md) and [Sys init](0172-independent-sys-init.md).

An explicit Sys init selects the current base and enabled integrations. Reconcile personal
edits and update the account owner after successful publication. Keep the owner for implicit
profile changes and interrupted transactions. A missing record cannot identify a legacy writer.

Configuration directories and program installations have different lifetimes. Self-uninstall
checks the invoking executable, PATH and known installation records without running discovered
programs. Only verified self-install receipts authorize deletion. A surviving executable or
incomplete discovery preserves shared startup dependencies. Otherwise review recognizable
account startup blocks together, independent of their original configuration. Recheck discovery
and edits under the existing final cleanup locks. Unknown copies outside these locations cannot
be ruled out.
