# 0224 — Keep SSH transfers away from persistent locks

Amend [SSH transfer handling](0011-ssh-local-transfer-rsync-scp.md) for
[reserved control paths](0220-reserved-configuration-lock.md). Escape remote
patterns on upload so the destination checked by the receiver stays literal.
Retain download source patterns and local expansion of upload sources.

Checking a destination directory cannot establish which lock files a merge
will encounter. Give rsync basename exclusions at every depth, including
case variants for receivers with case-insensitive filesystems. Keep the
receiver's own runtime and account path checks. Reject a file-group lock
directory as the receiving root by declared or resolved name. A child filter
cannot match the root itself. No directory scan or protocol change is needed.

SCP lacks these filters. Omit recursive mode and reject ambiguous remote
patterns and upload selections containing lock names. The receiver checks a
specific child only for a literal basename. After expanding local upload
sources, require every basename to match that name. Apply the same boundary
to automatic fallback and IPv6. Preserve the metadata-only preview. Use an SSH
host alias and rsync on both machines for directory transfers over IPv6.
