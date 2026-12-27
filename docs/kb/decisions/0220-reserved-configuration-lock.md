# 0220 — Reserve the configuration lock before switching writers

Extend [control file protection](0183-reserved-control-files.md) to
`config-write.lock` at the runtime root. Reservation works on an empty runtime.
Reservation alone creates no lock. [ADR 0223](0223-runtime-configuration-lock.md)
subsequently switched cooperating configuration writers to this path.
Keep existing sidecar locks in place. Never infer abandonment from an empty file.

Share control names between lifecycle claims and native CLI output checks.
Use the CLI's `external_output` for destinations selected by arguments, settings
or an asset inventory, including forced replacements. It supplies the effective
home so a custom runtime still protects `~/.shine/sys-profile.lock` and the
Sys owner records under `~/.shine/profile`. Compare each declared and physical
parent. A file output cannot occupy or replace `.shine` or `profile` itself,
including a directory link. Unrelated files in those directories remain valid.

App and managed Sys plans use the same account path rules. Recheck them against
current aliases before mutation, including during recovery. Directory creation
must still work. Only Sys profile reconciliation publishes the owner record.
The shared permission review also sees that legitimate write, so the concrete
file checks belong in the domain plan and the writer.

Reserve `OutputPath::new` for fixed outputs of the owning subsystem. Core's native lifecycle writer
can publish its own receipts, journals and fingerprint key. It rejects locks
and other control files even at final publication. Derived paths and publication
checks retain the original policy. Check the full inventory of a directory
export so unrelated siblings remain usable even when exporting into a parent
of the runtime.

Maintenance can use a directory alias. Reserve the hash scopes in its physical
directory as well as the declared tree. Reject a redirected scope directory
before opening locks or saving the cache, so protection never requires scanning
the directory. Other files next to those scopes remain usable.

Recognize project and other persistent sidecar locks outside the runtime by
their established names and locations. Omit configuration sidecars from the
Overlay export inventory without deleting them or weakening destination checks.
Ordinary seal still uses the
[opened lock identity](0185-env-seal-lock.md) to distinguish its own lock
from a same-named source elsewhere. Conflicting receipts and journals grant
no permission to remove or replace a lock during recovery.
