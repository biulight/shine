# 0229 — Bind recovery to the reviewed operations on each resource

A valid transaction can have several recoverable layouts. A file that appears after
review can turn journal cleanup into deletion. A profile with two files can still
require rollback after the file needing that rollback changes.

Retain the final locked review in memory through execution. Shell compares launcher
decisions, file and tree identities, and per-resource actions. Sys compares individual
profile paths and their required changes. App and Sys recheck files after repairing
receipts because other programs can save files during that write. This includes
file-backed split DNS. When a prior step vacates a destination, check the source
again and require that destination to remain absent before moving a file or tree.
A conflict preserves the journal and requires a new review, including any receipt
repair already saved.

For a managed Sys file, derive the ordered removals and moves from the reviewed
transaction layout. Use the same list for permissions and execution. A move removes
its source and writes an absent destination. After commitment, only exact rollback
cleanup can remain. A retry with nothing left to clean needs only journal removal.

Unix publication already preserves the existing mode for managed JSON and
applies the restrictive profile mode during replacement. Avoid a later mode
change by path. A private file or interrupted profile can still need a separate
permission repair. Recheck the reviewed identity before that step.

These checks preserve the lock order and journal formats. They detect changes at
the observed boundaries. They do not make separate filesystem operations atomic
with respect to other programs.
