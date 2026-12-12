# 环境源文件封存共用一把锁

内部 PRD · 2026-12-12 · 已实施，待发布。

## 变更前的行为

普通 `shine env secret seal` 会在项目中留下锁文件。旧版有 workspace 时，先锁住 `shine.workspace.toml.shine-seal.lock`，再为每个选中的源文件取得专用锁。例如，封存 `.env` 和 `config/.env.dev` 会额外留下 `.env.shine-seal.lock` 和 `config/.env.dev.shine-seal.lock`。无 workspace 时，直接封存单个文件也会留下该文件的专用锁。解锁后文件保留，因此环境文件越多，项目里累积的锁文件也越多。[封存实现](../cli/src/env/workspace/sealing.rs)

按完整文件名派生锁名，是为了修复早期 `env.dev` 与 `env.prod` 同名冲突、同一进程第二次加锁失败的问题。本次将互斥范围改为整个 workspace，一次封存只加锁一次。增加源文件或拆分子目录后，workspace 都只需一个普通封存锁文件。[历史故障记录](kb/lessons.md#2026-09-09--seal-lock-names-must-preserve-the-complete-source-filename)

## 锁的位置与生命周期

| 调用条件 | 本次唯一的锁文件 |
| --- | --- |
| 从当前目录向上发现 workspace，无论封存全部来源还是指定 `FILE` | 所发现的 `shine.workspace.toml` 旁的 `.shine-seal.lock` |
| 通过 `--workspace` 显式选择 workspace，无论从哪里调用、是否指定 `FILE` | 所选 workspace 文件旁的 `.shine-seal.lock` |
| 无 workspace，直接封存 `FILE` | `FILE` 所在目录的 `.shine-seal.lock` |

显式 `FILE` 仍按调用目录解析。选定 workspace 后，源文件所在目录不再参与选锁。同一 workspace 内，即使两次封存各自指定不同文件，也竞争同一把锁。无 workspace 时，同目录的两个文件同样共用一把锁。[workspace 发现逻辑](../cli/src/env/workspace.rs)

1. 确定锁路径后，先尝试取得独占锁，再捕获本次封存使用的 workspace 和源文件快照。已有进程持锁时立即报错，提示稍后重试，本次调用不写回任何源文件。
2. 持锁期间完成源文件校验、快照捕获、收件人预检、解密、交互等待和写回。源文件必须是普通文件，拒绝符号链接；Unix 上还须只有一个硬链接。若任一候选源与本次持锁的文件是同一文件，整批在写回前报错，提示重命名源文件。子目录内与锁不同的同名文件仍可封存。每次原子替换前重新校验源文件，并逐字节复核当前源文件及所选 workspace 与各自快照一致。
3. 逐文件原子替换。写回阶段若文件消失、内容改变或无法复核，保留现场，停止处理；报告已完成数量、当前未更新的文件及尚未处理数量。已完成的文件保留结果。
4. 成功或出错退出时释放锁，保留 `.shine-seal.lock` 供下次复用。锁文件存在是正常状态，只有实际持锁才构成冲突。

以上互斥用于定位到同一把锁的普通封存。普通 `shine env run -- <命令>` 不获取这把锁，多个命令仍可并行。显式 `--file-group` 封存和运行继续使用文件组已有的路径锁。跨 workspace 共用源文件、新旧版同时封存均在本次协调范围之外。[普通运行](../cli/src/env/workspace/run.rs) · [文件组路径锁](../cli/src/env/workspace/file_groups/filesystem.rs)

## 单机升级与清理

升级后，确认旧版封存进程已退出，且当前没有封存正在进行，即可按需手动删除旧版专用锁，例如 `.env.shine-seal.lock`、`.env.dev.shine-seal.lock`、`shine.workspace.toml.shine-seal.lock`。可在首次运行新版前清理，也可继续保留。新版只使用 `.shine-seal.lock`，不扫描、删除或同时获取旧锁。

## 验收场景

以下场景使用独立临时目录和隔离的 `SHINE_CONFIG_DIR`。除升级场景外，初始目录不含锁文件。可用仅含 `[plain]` 的有效源文件验证写回，无需外部密钥。

| 场景 | 操作与可观察结果 |
| --- | --- |
| 自动发现，多目录多文件 | workspace 声明根目录的 `.env` 和 `config/.env.dev`。从根目录批量封存，两份文件都完成写回。再从 `config/` 运行 `shine env secret seal .env.dev` 成功。递归检查项目，两次操作都只留下根目录的 `.shine-seal.lock`。 |
| 从项目外显式选择单个文件 | 从相邻目录运行 `shine env secret seal --workspace ../project/shine.workspace.toml ../project/config/.env.dev`。只有指定源文件被封存，唯一的锁文件位于 `project/.shine-seal.lock`；调用目录和 `project/config/` 均未生成锁。 |
| 无 workspace | 在当前目录及其祖先均无 workspace 的位置，依次封存 `inputs/.env` 和 `inputs/.env.dev`。两次均成功，只留下 `inputs/.shine-seal.lock`。 |
| 持锁冲突 | 测试进程实际持有根目录的 `.shine-seal.lock`，分别尝试批量封存及指定子目录中的单个文件。两次都在持锁者释放前返回失败，所有源文件字节均与调用前一致。释放锁并保留锁文件，重试成功。 |
| 源文件与锁冲突 | 显式指定本次锁为源文件，或在 workspace 的多文件列表中加入指向该锁的路径。两种调用都提示重命名源文件，所有源文件字节保持原样。仅选中子目录中的另一个同名文件时可正常封存。 |
| 单机升级 | 在两个相同的 workspace 放入上述三种旧锁。一组保留旧锁运行新版，封存成功且旧锁原样保留；另一组在首次运行新版前手动删除旧锁，封存同样成功。两组都只新增根目录的 `.shine-seal.lock`。 |
| 普通运行并行 | 测试进程持有普通封存锁时，启动两个普通 `shine env run -- <命令>`。让两个子命令分别发出就绪信号并等待放行，应能在释放封存锁前同时观察到两者就绪。 |

## 实施与回归入口

- **回归测试**：调整现有按源文件持锁的断言，覆盖上述路径与冲突场景。保留同名前缀文件能一起封存、链接文件被拒绝、替换前检测外部编辑或文件消失，以及多文件部分完成报告的覆盖。[CLI 验收场景](../tests/env_configuration.rs) · [锁与快照回归](../cli/src/env/workspace/hybrid_snapshot_tests.rs) · [多文件封存验证](../scripts/test-hybrid-secrets.py)
- **中英文手册**：在环境指南现有的封存注意事项中说明到哪里找锁、冲突后何时重试、何时可清理旧锁，让升级用户能区分旧版遗留文件与新版仍会复用的锁。[英文指南](manual/guides/environment.md) · [中文指南](../website/i18n/zh-Hans/docusaurus-plugin-content-docs/current/guides/environment.md)
- **内部 KB**：记录本次决策对 ADR 0084 中 workspace 锁与逐源文件锁约定的替代关系，同步不变量、数据流和旧锁重名教训的适用范围。沿用既有快照与逐文件替换保证，包括外部编辑器在最终复核与替换之间仍可能写入的边界。[单锁决策](kb/decisions/0185-env-seal-lock.md) · [ADR 0084](kb/decisions/0084-hybrid-secret-envelope.md#sealing-concurrency) · [不变量](kb/architecture/invariants.md) · [数据流](kb/architecture/data-flows.md) · [混合加密 PRD](hybrid-secret-encryption-prd.md)
