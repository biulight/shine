# 0187 — User presets, project execution environments and runtime ownership

**Status** Accepted for Shine 3.0. See the [implemented contracts](../../shine-3.0-prd.md#已落实的契约)
and [remaining work](../../shine-3.0-prd.md#交付顺序与依赖).

**Date** 2026-12-15

## Context

In 2.x a project can override preset sources, installation settings, local identities and
proxy mappings. The same merged configuration can feed persistent installation and dynamic
execution. Changing the working directory can therefore affect shared files and credentials.

## Decision

The user selects one base and at most one overlay, installation policy, local identities and
proxy permissions. The selected runtime owns installation records, launchers and recovery.
Project discovery supplies execution values, encryption recipients and a way to disable
user proxies. It cannot choose the runtime, install proxies or grant new mappings.

Use user inputs for lifecycle review, execution, revalidation and shared rendering. Resolve
declared execution values separately. Keep explicit App secret resources and SSH Broker
authorization under their existing contracts. Preserve the disk layout. Migration remains
explicit and must preserve evidence of ownership, user changes and interrupted operations.

Selecting a source does not establish ownership of an existing cache or associate a
replacement teardown with an old installation. Preserve ambiguous resources. Implicit
discovery must not pull a parent repository. Explicit links may select a subdirectory.
Revalidate approved user inputs after lock waits. A change of source must not silently
transfer development trust.

Encryption must respect both the plaintext source and the intended recipients. A launcher
receipt alone cannot prove that the user authorized a target to receive credentials.
If migration, a concurrent edit or an interrupted write leaves that association uncertain,
stop automatic injection until it can be verified. Removing a project override must not
silently expose a different credential.

## Consequences

Implement the [3.0 plan](../../shine-3.0-prd.md) in the affected domains, retaining regression
coverage when removing a 2.x feature. Keep [discovery](0005-config-discovery-priority-chain.md),
[overlay](0010-git-managed-overlay.md) and [Env](0109-env-baseline-and-directed-writes.md)
contracts authoritative for 2.x. Record the replacement contracts with the corresponding
3.0 changes. Establish safe reads and test older binaries before publishing new authorization
formats. Keep [proxy write rollback](0101-proxy-install-failure-rollback.md) separate from
detecting incomplete authorization after a crash. For the decisions left open in the
original plan, follow the [implemented contracts](../operations/shine-3.0-acceptance.md#验收依据)
and the [downgrade boundaries](../../shine-3.0-prd.md#降级验证).
