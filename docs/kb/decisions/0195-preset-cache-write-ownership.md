# 0195 — Require ownership evidence before reusing preset files

**Status** Accepted for Shine 3.0 stage 3. Extends [ADR 0193](0193-uninstall-cache-ownership.md).

## Decision

A selected preset supplies desired bytes. The same path can hold a checkout, a
previously extracted file or unrelated user content. Keep source selection independent
of the right to write, execute or remove files. Apply the same ownership checks
under the [source order in ADR 0197](0197-source-selection-and-interrupted-rebinds.md).
Keep trust checks and App teardown restrictions independent.

- Publish missing cache files exclusively under real directories. Reject checkout
  markers and redirected parents. For `R/presets`, include a checkout rooted at
  `R` itself and stop there. App consumes captured bytes and preserves existing
  cache entries, including on forced installs and upgrades.
- An existing Embedded Shell command needs an unchanged snapshot receipt for its
  exact category and file. Matching the bundle alone cannot establish ownership.
  Store exact paths and content hashes of helpers written by Shine in `cache_helpers`.
  Equal unowned helpers may be read without gaining write rights. Preserve metadata
  and helpers on uninstall. Keep the stricter bundle comparison for script removal.
- An installed external Shell category needs a receipt pointing into its installed
  directory with a matching `snapshot_digest` over relative paths and content hashes.
  Record the full category even for command-scoped installs. Keep executable modes
  in the reviewed transaction so mode-only repairs remain possible.

A command-scoped update may change the shared inventory even when a sibling command's
source is unchanged. Journal the new digest for each sibling that proved the old tree
and consumes the same path and bytes in the new tree. Preserve its remaining receipt
and trust state. Never advance a stale digest or substitute a new command hash. Include
transformed categories in the same snapshot transaction and render from reviewed bytes.

A shared replacement binds the other installed receipts in the affected category to
the plan. If an unselected command would lose its script or receive different bytes,
require review of the category before any replacement. Trust in shared code alone
cannot update an unselected command's source identity. Use the original plan selection
for this check because an approved category upgrade executes one command at a time.

A legacy launcher pointing into the installed tree makes its command a consumer
even without a receipt. Check names from the verified inventory and incoming catalog.
Bind both the original launcher evidence and the resolved snapshot-relative script
path to the plan. Require the same code review as for a receipted sibling.
Conflicting or incomplete Windows pairs prevent replacement.
Keep the tree while a legacy consumer remains. Its launcher proves neither inventory
ownership nor permission to create a receipt during another command's update.

For a mixed category uninstall, plan and execute legacy removal from the same
candidate set. Require both the usual launcher ownership checks and a matching
declared script in the verified snapshot. Journal those launcher removals with
the selected receipts and tree. Report a snapshot removal only for a tree
included in the transaction.

An interruption between command commits can leave a current tree and an older receipt
on a later command. Verify tree ownership first. Compare the selected receipt's source
hash and inventory digest even when the installed files match. A pending receipt update
requires fresh review and code authorization, and only the manifest needs writing.
A missing proof for the tree still blocks this path. Keep the existing per-command
commit and [read-only convergence](0153-read-only-converged-upgrade.md) contracts.

## Compatibility and recovery

Both optional receipt fields travel through the Shell manifest and journal transitions.
An old receipt with no inventory cannot authorize whole-tree replacement or removal.
Block conflicting installations and upgrades, preserve the tree on uninstall, and
allow reinstall after the user checks the original source and moves the old snapshot
aside. Keep missing evidence absent when reading legacy journals. An interrupted
operation still needs the journal's matching resources, receipts and commit markers.
Do not downgrade with a pending journal containing new fields.
