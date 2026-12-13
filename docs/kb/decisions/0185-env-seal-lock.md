# 0185 — One lock per ordinary environment seal

Amends the lock scope in [ADR 0084](0084-hybrid-secret-envelope.md#sealing-concurrency).
Per-source locks accumulated in projects as more environment files were added. Use one
persistent `.shine-seal.lock` beside the discovered or explicitly chosen workspace, including
when sealing a single file. Standalone seals share the lock in their source directory.

Acquire it before capturing snapshots and hold its file handle through the last replacement.
Compare candidate sources with the held file by identity before any write. Replacing the
lock would allow a second process to acquire the new file while the first still holds the old one.
Ordinary runs stay parallel and file groups use their existing path locks.

Coordination covers seals using the same lock. Cross-workspace shared sources and concurrent
mixed-version sealing are outside this contract. An idle single-machine upgrade can leave old
locks in place or remove them before the first seal. Shine neither scans for nor acquires them.
