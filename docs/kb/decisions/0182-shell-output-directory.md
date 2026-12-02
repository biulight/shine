# 0182 — Reserve rendered/shell for Shell output

Accepted on 2026-12-02. Extends [cross-domain file ownership](0179-cross-domain-file-ownership.md).

App files, secrets and managed Sys files cannot target this subtree of the selected configuration
directory, including through directory aliases. Shell validates the output and any rollback
sibling before mutation and recovery. Links below the configuration directory cannot redirect
those operations.

Rendered actions do not reserve individual paths in other domains or scan their receipts.
Live rendering retains the Shell lock. Cache and profile transactions retain their existing
cross-domain checks. No real overlapping installations are known. An old App or Sys receipt
inside the subtree does not prevent Shell from replacing or removing the output. There is no
migration or journal schema change.
