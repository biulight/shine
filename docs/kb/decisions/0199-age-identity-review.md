# 0199 — Confirm user identity paths for one invocation

**Status** Accepted for Shine 3.0 stage 3

## Decision

Implement the [identity migration contract](0188-runtime-paths-and-implicit-pulls.md)
before the first use of an affected identity. Expand the captured user home, bind
relative paths to the selected runtime and deduplicate in order. Only an empty
configuration can select an existing default. Leave CLI output operands relative
to the caller. Never open project identities to establish equivalence.

An explicit nonempty project set can match the ordered, explicitly configured
user paths after home expansion. Relative project paths, malformed declarations,
cleared lists without a primary identity and different sets require review.
Any relative user entry requires review even if it duplicates another path.

Use terminal stdin and stderr for explicit, default-negative approval. Recheck
captured inputs and the user path selection after waiting. Share the result only
across clones of the same invocation. In execution views, repeat project discovery
even when no project existed before the prompt. User-only views skip discovery.
Do not persist consent. Keep identity selection failures distinct from
cache damage. Failure to resolve an absolute path, a declined review or any change
to an approved selection must stop the command even on a cache hit.

## Consequences

Check mixed requests before calling any tool, including GPG and age version probes.
For App releases, collect the selected sources across Workspaces and modes before
local decryption. Exclude retained ciphertext and keep the chosen local or Broker
route fixed through release. An independent GPG-only operation needs no age review.
Automatic proxies reject unresolved identities even in a terminal. A serving Broker performs the check before
starting SSH because a later request must not prompt on SSH's stdin. Broker policy
and release approval remain independent. Pairing and listing use only user settings.

This replaces the temporary stop in [ADR 0198](0198-project-execution-fields.md).
For [Workspace encryption](0208-workspace-encryption-owner.md), distinguish recipient
selection from local identities. Check [Broker authorization](0024-ssh-on-demand-secret-broker.md)
separately for each release.
