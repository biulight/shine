# Shine Product Roadmap

> **Status:** strategic direction, not released behavior or an implementation specification.
> Each phase requires scoped issues and, when architecture or security semantics change, an
> accepted ADR. Current behavior remains defined by the code, tests, public manual, and existing
> ADRs.

## Goal

将 Shine 从面向开发者的 Preset 管理工具，逐步演进为：

> A trusted lifecycle runtime for portable personal capabilities.

CLI 已通过共享 Frontend Service 审查和执行 Preset 生命周期操作。当前优先交付
[Shine 3.0](#shine-30)，让用户在不同项目中复用同一套安装，按项目选择执行环境和凭据。
后续 AI adapter 和可信人类界面继续复用同一服务，根据实际工作流需求分别验收。

## Current Baseline

以下里程碑截至 Shine `2.14.2`。3.0 目标行为单列在下方。

- Phase 1、Phase 2 的 lifecycle contract 与 Core extraction 已完成；App、Shell、Sys 的领域执行、
  manifest/receipt 和 host ports 由 `shine-core` 持有，CLI 保留参数、交互和展示。
- Phase 3 已完成：受 Plan 管理的生命周期操作按 snapshot 审批。Core 推导受管操作的权限，
  单独评估外部代码信任；支持的 App Bun 入口还须通过声明与代码的静态检查。
- `shine-preset-author` Skill 调用本地 CLI 起草和检查 Preset，`shine preset validate` 提供权威静态验证。
- Read-oriented App status/update 默认不运行 generator；开发者可通过 `--run-generators` 显式执行并
  在内存中检查最终内容。外部或 overlay generator 的显式检查需要匹配的持久信任。
- Phase 4 已收口：App 静态 Copy 与 key-owned JSON 的 create/update/relocate/remove，Shell 的
  launcher、cache、snapshot、rendered output 与 profile sentinel，以及 managed Sys file、split-DNS
  与显式 Sys profile sentinel 均已接入版本化 Action IR、domain operation journal、receipt/positive
  marker commit 与重新批准的显式 recovery Plan。`shine app recover`、`shine shell recover` 和
  `shine sys recover` 只在 destination、rollback、receipt 和 owned subset 的 fingerprint 仍匹配时
  回滚或清理；用户在中断后写入的其它 JSON key、profile 内容或文件状态会被保留并阻塞越界恢复。
  App hook/generator/artifact、已安装 Shell command body、Sys package/provider/bootstrap script、
  bootstrap profile composition 与 active/base/new/merge 三方合并文件已按 execution、privilege、
  provenance 和 rollback support 明确分类，并在执行前标记为 opaque 或不可事务恢复。Phase 4 不承诺
  package manager、network、跨 target 或命令处理过的用户数据的全局 rollback。
- Phase 5 已完成：`preset validate`、`lint`、`plan`、声明式合成 host-state fixture test、确定性
  unsigned bundle pack，以及由 shipped Rust types 与 live CLI help 生成的 schema reference 已形成
  authoring 闭环；App、Shell、Sys 示例均进入 CI。
- `2.0.0` 已在 macOS、Ubuntu 和 Windows 上完成真实 1.8 state 的 upgrade、lifecycle、uninstall
  与 recovery smoke test，并作为稳定版发布边界。后续 mutation frontend 仍须复用已经验证的
  lifecycle、安全与恢复 contract。
- Phase 6 已完成：Frontend Service 统一版本化 inventory、inspection、Plan review、journal-derived
  operation state、安全 events 和 lifecycle/recovery execution。CLI 已接入共享批准与执行入口；
  受限只读 facade 不持有运行时或批准权限。一次性批准保留完整 reviewed request，conformance
  fixtures 覆盖普通、专用和恢复操作及失效边界。`CoreRuntime` 继续是 workspace-internal。
- 生命周期 Plan、approval 与 review 使用 schema v4。除已有的 GPG/age portable secrets 和本机 env 外，
  托管 App secret 文件也有独立的所有权检查和逐文件恢复；通过 SSH broker 交付 secret 文件需要
  匹配本地授权策略。后续前端须保留这些授权与恢复边界，见
  [ADR 0158](kb/decisions/0158-managed-app-secret-files-and-file-broker.md)。

## Guiding Principles

```text
Local AI client + author Skill → CLI ──────────┐
Local MCP adapter (candidate, read-only) ──────┼→ Frontend Service (shine-core)
shine-ui (planned, human-facing) ──────────────┘        ↓
                                              Core lifecycle → OS
```

- AI proposes; Shine validates and plans; a human approves mutations; Core executes.
- Preset describes capabilities; Core owns lifecycle, security, ownership, and OS effects.
- CLI、MCP 和 UI 是 adapters/frontends，不是独立 lifecycle implementations。
- Shine 不成为 agent harness 或 AI shell agent；它向主流 harness 暴露受限、结构化、可审查的本地
  capability tools。
- 统一 identity、validation、plan、permissions 和 lifecycle result，同时保留 App、Shell、Sys
  各自的领域模型。
- Uninstall never touches user files or external Preset sources.

## Phase 1 — Stabilize Developer Lifecycle

**Outcome:** 稳定 Preset 模型、compatibility、manifest ownership、env/secrets，以及 App、Shell、Sys
共同的 structured lifecycle state 和 result。

**Exit criteria:**

- 所有内置 Preset 能对支持的平台分支完成静态验证。
- App、Shell、managed Sys 都有 install、update、upgrade、uninstall round-trip 测试。
- Targeted lifecycle 不修改其他 target；卸载只移除 Shine-owned state，并按策略恢复 backup 或移除
  managed keys。
- Schema、manifest、validation report 有明确版本和兼容策略，secret plaintext 不进入诊断或日志。

## Phase 2 — Extract and Expand `shine-core`

**Outcome:** 所有需要被 CLI/UI 复用的 product/domain logic 进入 `shine-core`；CLI 仅保留 argument
parsing、terminal interaction、formatting、prompts 和 distribution-specific behavior。

**Exit criteria:**

- 依赖方向只能是 `shine-cli → shine-core`；Core 不依赖 Clap、Tauri 或终端渲染库。
- App、Shell、Sys lifecycle 均通过 Core API 执行，CLI 不直接写对应 manifest 或底层资源。
- Fake/in-memory host 能在不访问真实 HOME、process、network 或管理员权限的情况下测试生命周期。
- 无 CLI 的 Rust harness 能完成 validate、inspect 和 plan；现有 CLI 行为通过兼容测试。

物理目录是否迁移到 `crates/shine-core` 和 `crates/shine-cli` 不是本阶段 gate；先完成依赖倒置，避免
同时扰动发布布局、`rust-embed` 路径和业务行为。

## Phase 3 — Security, Plan and Trust Model

**Outcome:** 对受 Plan 管理的生命周期操作，用户能审查 Shine 将执行的变更、所需权限和会触发的
外部代码。批准绑定到具体请求和当时的输入，代码信任按目标与能力单独判断。

**Exit criteria:**

- Core 从受管操作推导权限；无法确定必要权限时阻止执行。脚本作者对文件、网络和命令的声明
  供审查使用；任意脚本仍可访问其进程权限允许的资源。环境输入与管理员授权按执行契约检查。
- 对支持的 App Bun 入口，确定的声明差异或分析失败会阻止执行；分析覆盖缺口作为提示。
  静态检查本身不授予代码信任。
- Plan 不修改系统、不执行 Preset code，也不暴露 secret plaintext。
- Apply 重新捕获输入并生成 Plan；配置版本、Plan 指纹或权限与批准不匹配时，须重新审查。
- 现有 coarse grants 有兼容迁移，升级不能静默扩大授权。

可信交互前端可在符合条件的操作中取得仅对本次有效的外部代码同意。自动确认和外部 generator 的
显式只读检查仍要求匹配的持久信任。参见[代码信任](kb/decisions/0091-derived-code-boundaries-and-author-capability-statements.md)、
[静态检查](kb/decisions/0150-preset-code-analysis-admission.md)和[App 安装审查与执行流程图](kb/architecture/data-flows.md#frontend-authority-and-execution)。

## Phase 4 — Declarative Actions and Recovery (Complete)

**Outcome:** 建立版本化 Declarative Action IR、permission derivation、operation journal、crash
recovery 和 per-target rollback，同时保留明确标记的 opaque code escape hatch。

**Exit criteria:**

- Fully declarative Preset 对相同输入产生稳定、确定的 Plan。
- 中断后可以安全 resume 或 rollback，且不会覆盖 operation 后产生的用户修改。
- 不可回滚或 opaque 的 action 在执行前明确显示。
- 所有内置 executable Preset 均已迁移或完成 execution、privilege、provenance 分类。

Rollback 不承诺跨 package manager、network 和多个 target 的全局事务；删除动作默认只能作用于
transaction-created 或 manifest-owned 资源。

## Phase 5 — Preset Developer Experience (Complete)

**Outcome:** 在现有 `preset new` 和 `preset validate` 基础上，补齐 lint、authoring plan、test、pack、
fixtures、schema reference、examples 和 CI workflow。

具体命令边界、版本化报告、安全约束与交付顺序见
[`preset-developer-experience-prd.md`](preset-developer-experience-prd.md)。Authoring plan 是基于合成
状态的不可应用报告，不是 mutation approval；该边界由
[`ADR 0069`](kb/decisions/0069-hypothetical-preset-authoring-plans.md) 约束。

**Exit criteria:**

- 作者可以在不激活或安装 Preset 的情况下完成 scaffold、validate、lint、plan 和 test。
- Machine-readable reports 有稳定 schema，适合 CI 和 AI repair loop。
- Pack 可复现，并拒绝 plaintext secret、private absolute paths、`node_modules` 和未声明代码。
- 实现这些命令时同步更新 English 与 Simplified Chinese manual。

## Completed Release Gate — Stabilize Shine 2.0

**Outcome:** 在增加新的 mutation frontend 之前，证明 2.0 lifecycle、security 和 recovery contract
可以安全接管真实 1.8 state。

**Exit criteria:**

- macOS、Ubuntu 和 Windows 均完成从代表性 1.8 manifests、receipts、launchers、managed resources
  与 external Presets 出发的真实 upgrade smoke test。
- App、Shell、managed Sys 的 install/update/upgrade/uninstall 与显式 recovery 在支持平台完成真实
  lifecycle smoke；用户修改、legacy state 和中断 journal 场景保留安全边界。
- 发布 gate、失败证据与平台例外进入 release checklist；未通过的 mutation 路径不因 UI 或 AI
  adapter 而获得新的入口。

该 gate 已在 2.0.0 正式版前完成。后续真实 mutation surface 必须继续满足同等的跨平台验证和
安全边界，不能因新增 frontend 而降低要求。

## Phase 6 — Frontend Service and Conformance Contract

**Status:** complete；6A–6D 的实现与 conformance gate 已通过。此阶段不发布 MCP server 或 GUI。

**Outcome:** 在 `shine-core` 之上建立 CLI、MCP 和 UI 共用的 frontend-neutral application service，
统一真实 host 上的 inventory、inspection、Plan review、operation state、recovery 和 lifecycle result，
同时保留 Core 的安全与领域边界。

实现边界与切片顺序见
[`frontend-service-conformance-prd.md`](frontend-service-conformance-prd.md)；contract redaction、
event projection 与 approval ownership 由 [`ADR 0077`](kb/decisions/0077-frontend-service-contract-and-approval-ownership.md)
约束。

**Exit criteria:**

- 定义版本化、可序列化的 inventory、inspection、operation-state、diagnostic 和 event contracts；
  复用现有 `PlanV1` 与 `LifecycleResultV1`，不把 raw errors、private paths、content、argv、environment
  values 或 secret plaintext 加入稳定 contract。
- CLI、MCP 和 UI 通过同一个 runtime bootstrap、immutable Preset snapshot、configuration capture 和
  Core lifecycle methods 工作；adapter 不实现 directory walker、manifest writes、permission
  derivation、approval matching 或 recovery decisions。
- Approval handoff 明确区分“请求 review”和“人类已审批”；任何 AI adapter 都不能代表用户生成
  approval、传递等价于 `--yes` 的 authority，或绕过 fresh Plan regeneration。
- CLI compatibility tests 与 frontend conformance harness 证明不同 adapter 对同一 captured snapshot
  产生语义相同的 Plan、operation state 和 result。
- 新稳定 contract、兼容策略、event redaction 和 approval ownership 先由 ADR 接受；底层
  `CoreRuntime` 可继续保持 workspace-internal，不因本阶段自动成为通用第三方 Rust API。

本阶段不交付完整 GUI、通用 remote API 或 agent runtime。Read-only prototype 可以先行，mutation
adapter 只有在 2.0 release gate 和本阶段 conformance gates 同时满足后才能发布。

## Shine 3.0

**当前优先级**　直接迭代 3.0，把已知 2.x 问题随所属模块一起解决，不安排独立的 2.x 功能迭代。
如有无法等待 3.0 的严重问题，单独评估紧急补丁。产品版本与长期 Phase 分开编号。

**目标**　预设属于用户，环境属于项目，安装属于运行时。切换项目只改变执行环境。
范围由 [ADR 0187](kb/decisions/0187-user-presets-project-environment.md) 定义。
具体阶段、待定契约和 F01–F20 回归用例见 [3.0 设计与实施计划](shine-3.0-prd.md)。

**发布验收**

- 固定用户输入和主机状态后，跨项目的预设来源、安装计划和共享渲染一致。相关用户输入改变会使旧审批失效。
  项目配置损坏不影响用户级管理与恢复。
- 切换来源不能把用户源码当作缓存清理、拉取无关仓库或转移开发信任。保留历史安装归属、备份和恢复证据。
- 项目不能更换本机身份或扩大代理授权。加密不能隐式跨作用域复制明文。升级、并发重装或中断后，
  无法证明目标与授权匹配时停止自动注入。
- 托管镜像拒绝个人写入。普通配置写入不在项目配置旁新增锁，保留 Workspace 自身的并发保护。
- 在 macOS、Linux 和 Windows 演练从 2.x 升级、中断恢复和降级。双语迁移说明列出需重新绑定的旧启动器、
  需手动确认的来源与身份，以及必须恢复备份的版本组合。

## Phase 7 — Agent Integration and AI Preset Authoring

**Status:** 本地作者 Skill 已交付。受限 MCP 保留为后续候选。出现本地 shell + Skill 难以满足的具体
客户端工作流后，再确定首个切片；下列 MCP 验收条件在立项后适用。见 [ADR 0033](kb/decisions/0033-skill-first-ai-preset-authoring.md)。

**Outcome:** 保留 skill-first workflow。若 MCP 立项，用受限的本地 adapter 将现有起草、验证、
修复、最小权限审查和人类确认流程接入有需要的 AI clients。

**Exit criteria:**

- 对拥有本地 shell 的 coding agents，`shine-preset-author` skill 继续是默认 workflow；Shine 不探测、
  修改或维护 Codex、Claude、Cursor、Gemini、Copilot 等客户端配置。
- MCP 第一阶段只暴露 bounded scaffold/schema/examples、validate、lint、authoring plan、fixture test、
  capability inventory/inspection 和 lifecycle Plan tools；不暴露 arbitrary command execution、secret
  decrypt、`--yes`、自动 source activation 或直接 apply。
- AI 只能修改隔离 workspace 中的 Preset Draft；AI Draft 与手写 Preset 使用完全相同的 validate、
  plan 和 permission contracts。
- 若未来允许 AI 发起 mutation，只能创建待审 review request；trusted CLI/UI 必须重新捕获 state、
  重新生成 exact Plan，并由人类明确批准后调用 Core。模型不能持有或复用 approval authority。
- 模型只接触 secret names/handles/opaque versions，不接触 plaintext；安装前用户能在可信 frontend
  查看完整 semantic diff、permissions、opaque effects 和 rollback classification。
- 同一 MCP tools 与 fixtures 至少在三个独立主流 clients 上通过 conformance/evaluation；Prompt
  injection、secret exfiltration、隐藏命令、权限遗漏和诱导自动批准有对抗测试。

## Phase 8 — `shine-ui` and Consumer Expansion

**Outcome:** 先将 `shine-ui` 建成可信的人类 control surface，覆盖 Plan/permission review、explicit
approval、operation progress、recovery 和 secret input；随后再用 plain-language capability summaries
隐藏 TOML、shell、env syntax、平台路径和加密细节，让普通用户安全使用 personal capabilities。

**Exit criteria:**

- Tauri UI 直接复用 Phase 6 Frontend Service；不 spawn CLI、不解析 stdout，也不复制 lifecycle、
  approval、manifest 或 recovery logic。
- 第一个可发布 slice 覆盖浏览、已安装状态、details、permissions、Plan approval、operation state、
  recovery 和 env/secret input；不以 Preset editor、AI chat wrapper 或 registry client 作为前置条件。
- CLI 和 UI 对同一 snapshot 生成语义相同的 Plan 和 Apply result；UI 能恢复 journal 中的 operation
  state，且不持久化 secret plaintext 或向 AI adapter 暴露 secret input。
- 至少一个 Tier-1 平台通过真实端到端 smoke test，其他平台能力有明确 matrix。
- 代表性 capability 无需终端或编辑 TOML 即可完成安装、配置和安全移除；每次 mutation 前显示它做
  什么、访问什么、需要哪些 secret、将改变什么，以及哪些 effect 不可事务恢复。
- Capability uninstall 不删除或反向修改其处理过的照片、Downloads、backup source 等用户内容；
  不引入隐式后台执行、通用 workflow daemon 或 AI shell agent。

若未来让 Core 直接执行 user-data workflows，必须先用独立 ADR 定义 run transaction、preview、
backup/undo 和 ownership boundary；它不是 Preset uninstall/rollback 的自然延伸。

## Phase 9 — Sharing and Registry

**Outcome:** 在本地安全模型和 bundle format 稳定后，建立签名、author identity、provenance、
compatibility、permission history、revocation 和 verified distribution。

**Exit criteria:**

- Bundle 在解包或执行前验证 content hash 和 signature。
- 更新不能绕过 pinned identity、revoked key 或 permission-delta approval。
- Registry 不接受 plaintext secret、private machine paths 或未声明 executable code。
- Compromised key、恶意更新、rollback 和 registry unavailable 场景完成演练。

## Product Boundary

Shine 不应演进成 package version manager、Homebrew/Nix 替代品、generic workflow SaaS、shell plugin
manager、full automation daemon、agent harness 或 AI shell agent。

Shine 应专注：

> Package, deploy, secure, review, update and remove personal capabilities.

## Priority and Dependencies

```text
DONE       Preset model, lifecycle, env/secrets, shine-core    Phase 1–2
DONE       Plan, permissions, validation, trust                Phase 3
DONE       Declarative actions, recovery, Preset DX            Phase 4–5
DONE       Shine 2.0 real-state stabilization                 Release gate
DONE       Frontend Service and conformance contract          Phase 6
SHIPPED    Local preset authoring Skill                       Phase 7
NEXT       User presets, project env, runtime ownership       Shine 3.0
CANDIDATE  Local MCP adapter, pending client need             Phase 7
PLANNED    Trusted shine-ui and consumer UX                   Phase 8
PLANNED    Registry and sharing                               Phase 9
```

- Phase 2 依赖 Phase 1 的 structured lifecycle seam。
- Phase 3 必须在任何新的 AI/Registry execution path 之前完成。
- Phase 4 依赖 Phase 3 的 permission 和 plan model。
- Phase 6 已提供真实 lifecycle MCP tools 与 `shine-ui` 的共同前置；新的 mutation adapter
  仍须通过对应的真实平台验证和 conformance gate。
- Phase 7 的 authoring-only MCP 可先复用 Phase 5 reports；访问真实 host state 或发起 review request
  的 tools 依赖 Phase 6。
- Phase 8 可以提前做 UX prototype，但可发布 UI 必须复用 Phase 6 service；不得以 Tauri adapter
  反向定义 Core contract。
- Phase 9 只有在 bundle、permission history 和 signing verification 稳定后开始。

## Governance

- Roadmap 是方向与 phase gates，不是 live task list。
- 具体 deliverables、模块迁移映射和 acceptance tests 放入对应 planning issues 或 PRD。
- 改变现有设计或安全语义时，用 ADR 更新权威决策；Roadmap 不替代 ADR。
- Phase 7/8 adapters 遵循 Phase 6 已接受的 Frontend Service contract；新增审批或执行语义须先更新 ADR。
- 尚未发布的命令、schema 和 UI 不提前进入 public manual。
- User-visible release changes 必须同步 English 与 Simplified Chinese manual。
