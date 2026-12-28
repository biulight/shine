# Shine 3.0 发布验收清单

10.1 固定验收范围和判定依据。盘点基线为 `79c4563f100c2b942c28c28de6ba6c21fbe30b84`。
10.2 的[内部 Alpha 评审](#内部-alpha-评审)只确认关键场景可复验。最终候选的放行条件见[证据与放行](#证据与放行)。

## 验收依据

以 [PRD 的 F01–F20](../../shine-3.0-prd.md#缺陷与回归验收)规定观察结果，
按[架构不变量](../architecture/invariants.md)、[数据流](../architecture/data-flows.md)与生效 ADR 判断具体行为。
若代码、测试和契约互相矛盾，保留差异，先判明原因再放行。以下决策取代 PRD 中对应的过渡方案。

- [用户选择预设、项目提供执行值、运行时持有安装](../decisions/0187-user-presets-project-environment.md)。
  [等待后复查运行时与持锁身份](../decisions/0206-runtime-directory-and-held-locks.md)也适用于审批和启动边界。
- [定向加密](../decisions/0207-directed-encryption-scope.md)按目标限制明文来源。
  [Workspace 归属](../decisions/0208-workspace-encryption-owner.md)决定策略，[缓存](../decisions/0209-workspace-cache-validity.md)须复查策略和输入。
- [目标与映射共同绑定](../decisions/0213-proxy-grant-binding.md)。新用户规则含 `grant_id`、`mappings` 和 `source`，
  [发布时先写规则](../decisions/0218-proxy-publication.md)。只有[已验证的新入口](../decisions/0219-bound-proxy-activation.md)
  可自动注入。[旧入口限制](../decisions/0200-automatic-injection-during-migration.md)继续适用。
- [配置锁](../decisions/0223-runtime-configuration-lock.md)协调同一运行时内的写入。
  [迁移保护](../decisions/0226-migration-recovery-dependencies.md)按改动范围选锁，转换停用项时按 App、代理、配置顺序取锁。
  [恢复](../decisions/0229-reviewed-recovery-operations.md)逐资源复查审批，保留用户编辑与重试证据。

### 历史证据的适用范围

- [阶段 0](shine-3.0-baseline.md#重放方式)记录 macOS 上的旧行为和合成样本，重现旧缺陷只证明对照有效。
  阶段 1–5、7 的回归和阶段 9 的复审可复用测试设计。阶段 9 调整了配置读取、迁移和代理测试路径，
  候选须复核来源、描述继承、迁移计划和实际授权写入。
- [阶段 6](shine-3.0-baseline.md#阶段-6-的代理降级对照)使用 macOS 上的两代程序及合成后端。
  [协议矩阵](../../../tests/proxy_protocol.rs)只在 Unix 编译。
  [Windows 脚本测试](../../../cli/src/env/proxy/launcher.rs)使用探针接收参数，不能证明两代 CLI 的实际注入行为。
- [阶段 8](shine-3.0-baseline.md#阶段-8-的升级恢复与搬迁对照)覆盖 macOS、WSL2 Ubuntu 和 Windows 的配置读写。
  [原地升级样本](../../../tests/support/state_upgrade.rs)由旧 CLI 迁移用户配置，项目、Workspace 和中断记录另行合成。
  搬迁样本使用占位私有文件，没有启动包装器和解密后端。WSL2 结果单列。

## F01–F20 复核分工

每行列出一个可定位的回归入口。执行时保留 PRD 该编号的全部子场景，逐平台记录实际命中的测试及未覆盖分支。
领域维护者核对回归，平台验收人用候选补齐右栏，外部集成由获授权的设备或服务操作人完成。
右栏包括已有场景的候选复验，不能据此推断缺少自动化测试。

| 编号 | 领域与 ADR | 现有回归入口 | 候选补验与正向对照 |
|---|---|---|---|
| F01 | 代理 0210 | [Env](../../../tests/env_configuration.rs) `f01_proxy_pass_through_preserves_dispatch_name_and_rejects_a_new_chain` | 跨运行时 PATH、目录别名及目标变化。正常分发保留原名 |
| F02 | 代理 0211–0212 | [代理](../../../cli/src/env/proxy.rs) `f02_proxy_edited_member_blocks_the_whole_group_even_with_marker` | 三种管理操作遇冲突整组不变，归属明确时可移除 |
| F03 | 代理 0213–0214 | [Env](../../../tests/env_configuration.rs) `f03_proxy_mixed_receipts_verify_binding_without_enabling_a_new_launcher` | 真实旧版用户 A 后项目 B，离开项目仍拒绝旧授权，显式重绑后成功 |
| F04 | 代理 0215、0219 | [Env](../../../tests/env_configuration.rs) `proxy_legacy_overlay_blocks_automatic_fallback_without_opening_the_old_source` | 旧停用仍有效。旧项目 overlay 声明仍在时，目录缺失或损坏不得回退到用户凭据。授权无冲突且项目完整提供所需值时可用 |
| F05 | 代理 0215 | [代理](../../../cli/src/env/proxy.rs) `f05_proxy_duplicate_and_windows_case_conflicts_preserve_the_full_group` | 调换顺序和大小写，冲突时不写，显式修复后读写一致 |
| F06 | 持久化 0194 | [Env](../../../tests/env_configuration.rs) `inactive_mirror_rejects_project_writes_before_locks_or_encryption` | 按[写入入口](../../shine-3.0-prd.md#托管镜像)查别名、暂存和提交前变化，保留合法读取与同步 |
| F07 | 发现 0188 | [CLI](../../../tests/cli_dispatch.rs) `relative_config_dir_keeps_nested_tasks_in_selected_registry_after_cwd_change` | 三种相对覆盖、默认目录别名和任务换目录。隐式跳过父仓库，显式子目录可拉取 |
| F08 | 身份 0199 | [CLI](../../../tests/cli_dispatch.rs) `f08_age_reads_the_same_runtime_identities_from_two_projects` | 核对本机、代理、Workspace、Broker 实际身份，区分默认、显式缺失与手机，输出仍按调用目录 |
| F09 | 加密 0207–0209 | [Workspace](../../../tests/workspace_secret_files.rs) `f09_cache_tracks_only_effective_ordered_recipients_and_backend` | 双向跨层拒绝零调用，stdin 成功。跨项目封存、文件组及缓存核对实际收件人 |
| F10 | 代理 0216 | [取值](../../../cli/src/env/proxy/values/tests.rs) `f10_proxy_partial_project_never_mixes_sources` | 两种策略按整条规则选值，失败不启动，合法停用透传。显式 Env、SSH 和 Broker 分验 |
| F11 | 安装 0201–0202、0206 | [CLI](../../../tests/cli_dispatch.rs) `projects_share_outputs_approvals_and_read_only_convergence` | 改项目仍收敛，改用户输入或换锁使审批失效，含批量、刷新和拉取后重建 |
| F12 | Shell、代理 0203–0206、0217 | [Live](../../../tests/live_bun_launch.rs) `stage44_native_live_executes_and_sources_in_the_callers_shell` | 干扰运行时下联跑新旧 Bun、Native、source 和代理，核对参数、流、状态及目录变化时拒绝启动 |
| F13 | 安装 0198 | [CLI](../../../tests/cli_dispatch.rs) `f13_project_install_and_upgrade_use_user_app_root_and_shell_mode` | 项目设置不改变安装，验证已有自安装记录、保存和自卸载，保留旧项目原文 |
| F14 | 身份 0199 | [CLI](../../../tests/cli_dispatch.rs) `f14_review_binds_runtime_paths_once_before_tools_and_never_prompts_a_proxy` | 终端只确认本次，非交互和自动代理遇待审路径不调用后端 |
| F15 | 来源 0195–0197 | [App](../../../core/src/runtime/app/execution_tests.rs) `logical_receipts_never_authorize_even_trusted_replacement_teardown` | 混合缓存保留用户文件和备份，换仓不转移信任，同源正常更新 |
| F16 | 持久化 0220–0224 | [迁移](../../../cli/src/state.rs) `f16_migration_interrupt_and_retry_at_every_publication` | 双进程、超时、强制输出、自卸载及传输后复查原锁互斥，重试保留已提交编辑 |
| F17 | 代理 0212、0218–0219 | [发布](../../../cli/src/env/proxy/publication.rs) `f17_proxy_killed_writer_and_fresh_reader` | 分开记录写入报错后的回滚与进程终止后的状态。失配不解密、不启动，显式重绑恢复，解密期间停用不得交付旧值 |
| F18 | 恢复 0225–0229 | [运行时](../../../tests/runtime_boundaries.rs) `f18_state_check_reports_both_app_journals_without_touching_evidence` | 分领域验证损坏、缺钥、用户编辑、回滚及清理，解除冲突后重新审批成功 |
| F19 | 分发 0192 | [CLI](../../../tests/cli_dispatch.rs) `user_commands_ignore_broken_project_inputs_without_initializing_on_reads` | 按[命令入口](../../shine-3.0-prd.md#命令入口)查损坏项目、补全、保存后复查和恢复，无关读取不初始化 |
| F20 | Shell 0205–0206 | [Live](../../../tests/live_bun_launch.rs) `stage45_live_bun_releases_both_locks_before_decryption_and_never_reverts_a_peer` | 双项目并发分别查共享文件和进程值。转换失败保留旧输出，发布后失败不撤销有效输出 |

## 原生联合验收前的核对

在每台原生主机上用 `cargo test --workspace --locked --target-dir target --all-features --lib --tests -- --list`
枚举测试，再在 `--list` 后加 `--ignored` 单列默认忽略项。省略 `--workspace` 会漏掉 Core 的单元测试。按测试程序和完整名称对照上表，
区分未编译、默认忽略和运行时跳过。枚举成功不能证明场景执行。WSL2 仅供预演。

- Unix 的 [F01 执行权限检查](../../../tests/proxy_protocol.rs)在 root 下提前返回，须用普通用户。
  [Shell 测试](../../../tests/live_bun_launch.rs)可能跳过缺失的 Zsh 或 PowerShell 7。单独核对实际进程，
  macOS 的 Fish 用含 `set -gx` 和 `return` 的兼容脚本声明 `needs_source=true`，加载生成的
  `config.fish` 后调用函数，核对参数、当前会话变量和返回值。分别验证原样 Live、模板 Snapshot
  和模板 Live。用旧版生成的函数验证升级刷新，核对启动器及清单不变。模板 Live 还要修改用户值，
  确认[受管函数](../decisions/0230-fish-native-live-source.md)读取新值，渲染失败时不执行旧文件。
  将入口替换为指向旧渲染文件的链接，确认调用失败，恢复原入口后可以重试。仅直接加载渲染文件成功不足以通过此项。
- 上表的 F01、F08、F12、F14、F18 入口仅在 Unix 编译。逐项核对 Windows 等价路径及缺口，
  包括交互身份确认和双 App 日志。区分 [Shell 的两件套](../../../core/src/runtime/launcher.rs)
  （`.ps1`、`.cmd`）和[代理的三件套](../../../tests/support/proxy_matrix.rs)（另有无扩展名入口）。
- 用两个隔离项目区分身份读取和生成。读取时核对后端收到的运行时路径和顺序。
  生成时参照[相对输出回归](../../../tests/env_configuration.rs)
  `f08_relative_identity_output_belongs_to_each_caller_and_hint_round_trips`，将同名 `--output` 写入各自调用目录，
  回读提示中的 TOML 路径，确认指向各自新文件。重试不带 `--force` 时不得再次调用生成器。
- Windows 经 SSH 使用 ConPTY 时，先确认子进程的标准输入和标准错误都连接到终端。
  用 GPG 在前、age 在后的混合请求验证默认拒绝、管道输入和确认期间修改配置均无后端调用。
  连续两次显式执行各确认一次，再用相同身份运行已绑定代理，待审时不得提示或启动目标。
  换成绝对用户路径并移除项目旧设置后复验交付，分别记录版本探测、解密和目标启动次数。
- 仅对满足 [ADR 0153](../decisions/0153-read-only-converged-upgrade.md) 的收敛升级要求只读返回。
  代理查询与普通执行保持安装证据不变。[显式重绑](../../../tests/env_configuration.rs)生成新 `grant_id`，
  核对配套记录和原有停用状态。[身份确认](../decisions/0199-age-identity-review.md)只在同次调用内有效。

## 候选必须补齐的证据

1. **原生环境。** 每个平台都跑跨项目安装、启动、加密、升级、中断恢复和降级。macOS arm64 覆盖 Zsh、Bash、Fish 和目录别名。
   原生 Linux x86_64 覆盖权限、非 UTF-8 路径、链接和持久锁竞争。Windows x86_64 MSVC 覆盖 PowerShell 5.1、7 和 CMD，
   核对无扩展名、`.cmd`、`.ps1` 三件套、大小写、占用和替换。另按[发行目标](../architecture/platform-support.md#verification-coverage)
   检查六份归档，注明 QEMU 和仅下载检查的范围。
2. **两代程序。** 每个平台分别保留可信 `v2.14.2`（`bf70cf18`）生成的真实安装、合成异常副本和候选全新安装。
   核对程序来源和摘要，盘点基线的 Cargo 版本仍为 `2.14.2`。用绝对路径 `SHINE_TEST_V2142` 单独选择
   `f18_in_place_upgrade_from_v2142`，Unix 另选 `f12_proxy_downgrade_matrix` 和
   `f18_old_cli_reads_restored_configuration_without_launching_proxies`。三项默认忽略。测试构建和归档内程序分别标识。
3. **代理执行。** 每个平台交叉两代 CLI、两代实际生成的启动器、两代配套授权及记录，再单独改变记录代际或目标。
   覆盖项目内外、严格缺值、用户和项目停用。2.14.2 拒绝新入口，配旧启动器和新用户规则时全局配置解析失败。
   2.14.2 配旧启动器和旧规则可能忽略新项目停用、来源限制或替换后的记录，只作历史反例。
   3.0 能解析新用户规则，但[授权检查](../../../cli/src/env/proxy.rs)拒绝旧启动器使用新授权。
   旧入口不注入，仅允许完整绑定运行时且通过核验的历史透传。新入口须匹配新授权，
   失配即使停用也要拒绝。[新协议](../decisions/0217-proxy-launch-protocol.md)下的合法调用须保留字面参数和退出状态。
4. **升级与恢复。** 暂停旧写入者和自动调用，保留匹配备份。在同一运行时按[升级指南](../../manual/guides/upgrading.md#upgrade-to-shine-3)
   演练。逐项读 `state check`，阻塞可返回 0，恢复检查不完整会失败。维护缓存可变化，安装和恢复证据须保留。
   双 App 日志先私有再普通，分别审批。项目或 Workspace 有待写入时，任一未决日志阻断整批，另验仅运行时编辑的依赖检查。
   预演和应用选择同一项目与 Workspace，重试验证收敛。重绑保留旧停用，确认所有共享项目的旧读取者退出后才单独预演和应用
   [显式转换](../decisions/0227-project-disable-migration.md)。实际运行两个项目的 Shell、代理和解密。
5. **降级与搬迁分开。** [新版 Shell 记录](../decisions/0203-shell-launcher-compatibility.md)、新代理授权和
   [JSON 恢复进度](../decisions/0228-restored-json-progress.md)各有兼容边界。停止写入，用新版完成恢复并保留后续编辑，
   成套恢复旧程序、运行时、启动器、安装证据、项目及 Workspace，再对比旧版行为。另在新目录按
   [搬迁步骤](../../manual/guides/upgrading.md#move-runtime)重建安装并启动，核对旧证据完整。
6. **真实集成。** 软件 age、GPG、hybrid 用临时测试身份实测。单独选择默认忽略的
   [身份派生](../../../tests/cli_dispatch.rs) `identity_list_derives_every_native_recipient_independently_of_comments` 和
   [Unix 混合后端](../../../cli/src/secret/hybrid.rs) `real_gpg_age_and_implicit_recipient_isolation`。
   另列 Touch ID、手机、SSH/Broker、系统服务与受影响的特权操作，确认授权后在专用环境验成功、取消或拒绝及实际状态。
   未实测的外部能力保留缺口，实验能力例外需明确决定适用范围。

### 代理执行与重绑

先从两个项目和项目外调用同一入口，让另一个运行时占用 `SHINE_CONFIG_DIR`，并让 PATH 优先找到另一份同名目标。
用两个有效安装互为对照。分别核对实际目标、取值来源和停用透传，查询和执行前后比对规则、记录与启动器。
用户停用后按原参数重绑，要求 `grant_id` 更新，记录与新授权匹配，启动器及用户和项目停用状态保留。
即使当前停用，换回旧记录也必须拒绝启动。恢复配套记录后再验正常透传和启用。

在 Unix 和 Windows 上运行
`cargo test --locked --target-dir target --all-features --test proxy_upgrade f17_installed_proxy`。
[跨进程用例](../../../tests/support/proxy_history.rs)通过 Unix 脚本或 CMD 启动，在合成后端等待时由另一个 CLI
按原参数重绑。旧调用必须明确报告配置变化，后端只调用一次，目标没有启动。新调用应到达原绑定目标。
这项检查与[发布失败回滚及进程终止](../../../cli/src/env/proxy/publication.rs)分开记录。
在每个中断点用新进程读取授权，独立核对[模拟 GPG](../../../tests/support/proxy_probe.rs) 调用和目标启动回调。
失配时两者都应为零。完整且启用的绑定及显式重绑后的正常调用各解密一次，停用透传不解密。

### 并发写入和恢复

- **配置写入。** 用两个独立 CLI 对同一项目写不同的键。让合成加密后端分别报告已收到输入，再轮换放行顺序。
  先完成的编辑必须保留，持有旧快照的写入应拒绝并可重新执行。另用独立进程持有运行时锁直至超时，
  核对锁文件身份、原持锁者的互斥和释放后的重试。首次创建项目配置时检查项目目录没有新增配置锁。
- **封存。** [另一目录的同名源文件](../../../tests/env_configuration.rs)
  `f16_seal_rejects_another_workspaces_active_lock_before_any_write` 有两段独立断言。
  持锁时整批拒绝，第一份文件不变。释放后将该路径写成普通源文件，再检查整批结果。
  单独选择该文件和通过工作区选择都应成功。在等待加密时换入字节相同的文件，旧调用必须拒绝，
  两份原文都保留。重试后只更新新选择的文件。
- **Live。** 用[两个真实启动器调用](../../../tests/live_bun_launch.rs)
  `stage45_live_bun_releases_both_locks_before_decryption_and_never_reverts_a_peer`。
  在第一个调用等待解密时让第二个发布并启动。分别让首次调用解密失败、找不到 Bun 和遇到运行时替换，
  核对目标启动标记、返回状态、共享脚本内容及修改时间。Windows 用目录联接分别指回原目录和指向另一目录。
- **恢复。** 在同一隔离运行时并置私有与普通 App 日志，分别测试损坏、密钥缺失及目标被编辑。
  Windows 私有样本须使用仅当前用户可访问的受保护 ACL。目标被用户修改时核对
  `app_recovery_user_modified` 和 `app_recovery_journal_preserved`，并对比日志、目标和备份。
  首次批准只处理私有事务，普通事务需重新检查并另行批准。区分写入报错、终止进程和断电，分别记录已验证范围。

### 两代 CLI 的隔离对照

[代理升级测试](../../../tests/proxy_upgrade.rs)的常规用例只使用本次构建的 CLI。
在原生 Windows 上执行
`cargo test --locked --target-dir target --all-features --test proxy_upgrade -- history::windows:: --nocapture`，
确认 [CMD、Windows PowerShell 5.1 和 PowerShell 7](../../../tests/support/proxy_windows.rs) 三项均运行，
另核对三件套损坏、大小写冲突和运行时搬迁。
测试要求 PATH 可定位 `pwsh.exe`。每项由当前 CLI 安装代理，再由对应 Shell 执行生成的脚本和当前 `shine.exe`。
对照项目内外取值、停用透传、失败时的调用次数，以及三件套缺失或被占用后恢复的行为。
合成后端和原生目标用于核对参数、字节流与退出码，真实解密和跨版本执行另验。

Windows 上若已用早期 `next` 安装 `bound-v1` 代理，先检查生成的 `.cmd` 是否以单独一行
`exit /b` 结尾。修正直接调用的退出码后，[整组核验](../../../cli/src/env/proxy/launcher.rs)会拒绝该开发版模板，
包括 PowerShell 调用、重绑和卸载。保留匹配备份，用原构建卸载该代理，再用当前构建重新安装。
无法确认归属时停止并人工核实，勿直接覆盖启动器。此差异不涉及 `v2.14.2` 的历史模板。

在独立的可信 `v2.14.2` 标签源码目录用固定工具链执行 `cargo build --locked --target-dir target --bin shine`。
核对源码提交与程序 SHA-256，保留 Git 构建信息。测试还会核对旧版的提交缩写、日期、两代安装选项和摘要差异。
这些检查可以发现误选程序，不能证明任意外部程序可信。

回到当前源码目录，单次设置 `SHINE_TEST_V2142` 为该平台旧程序的绝对路径，执行
`cargo test --locked --target-dir target --all-features --test proxy_upgrade -- --include-ignored --nocapture`。
临时目录的祖先不能包含项目或 Workspace 定义。Windows 跨版对照使用纯 ASCII 临时根目录，
避免旧脚本的解码差异改变所选运行时。对照两代程序从同一运行时和项目读到的值，
并将输出的两份程序摘要与构建记录核对。

[历史安装样本](../../../tests/support/proxy_history.rs)在各自的临时目录用旧程序生成规则、安装记录和启动器。
H01–H02 对照用户启用与停用，H03–H04 在相同新绑定下比较旧项目普通映射与别名映射的停用转换。
H05–H06 对照同名项目重装和仅项目安装。H07 保留旧 overlay 声明，在重绑后检查回退限制和完整项目值。
配置输入和[后端与目标程序](../../../tests/support/proxy_probe.rs)均为合成样本。H01–H07 直接调用两代 CLI 的执行入口，
检查调用顺序及文件变化，无法证明真实解密或 Windows 脚本的执行结果。

在原生 Windows 上，上述含忽略项的命令还会运行[跨版脚本矩阵](../../../tests/support/proxy_matrix.rs)。
在同一路径先用旧程序安装，再用当前程序重绑。分别选择 CLI、启动器和用户规则与记录，
按 [POSIX 对照](shine-3.0-baseline.md#阶段-6-的代理降级对照)的十个场景核对每种 Shell 的 80 次调用。
错代、目标失配和迁移中途的文件组合由测试构造。单独核对有迁移记录时的显式修复，
进程终止仍用 F17 的写入检查点。旧 PowerShell 脚本按两代 Shell 共有的参数能力对照，
空参数及引号保真由当前脚本单验。

对照同一中文目标路径时，旧 CMD 脚本在代码页 437 下会找不到目标，65001 可用。
旧 PowerShell 脚本没有 UTF-8 BOM，Windows PowerShell 5.1 按系统默认编码读取，
代码页 936 下会找不到目标。PowerShell 7 和重绑后的当前脚本应正确启动。

### 旧版 App、Shell 与来源切换

沿用上节核对过的 `SHINE_TEST_V2142` 和[隔离目录](../../../tests/support/upgrade_case.rs)。
H10 核对 [mise.toml](../../../mise.toml) 固定的 Bun 版本。让 PATH 首先找到实际程序，
避免复制依赖外部环境的转发脚本。Windows 上 H10 执行旧脚本前要求临时根目录为纯 ASCII。
执行 `cargo test --locked --target-dir target --all-features --test installation_upgrade -- --ignored --nocapture`。
[安装样本](../../../tests/installation_upgrade.rs)使用最小本地来源，由旧 CLI 写入安装记录、备份、快照和启动器。
H10 实际运行样本中的 Bun 和 Native 脚本。仅对这些临时来源授予信任。

- H08 在旧 App 来源离线后核对用户修改保护。目标恢复为受管内容后，再卸载并比对原始备份。
- H09 分开验证两条路径。旧快照没有完整目录摘要，卸载可移除启动器并保留未核实的目录。
  重新安装前先核对来源并移开旧快照，分别检查新版本信任和安装审批，验证新快照可在来源离线后清理。
- H10 对照普通 Bun、模板 Live Bun 和模板 Native。检查隐式来源的开发信任、升级审批及启动器格式，
  在干扰运行时下分别核对共享渲染与进程输入。用旧 CLI 确认新版记录在渲染前被拒绝。
- H11 用旧 CLI 保存用户来源并安装项目选中的文件。旧项目字段由样本提供。
  对照迁移预演、应用和重试，检查调用级覆盖、用户来源和自定义运行时的优先级，保留用户文件及备份。

这些样本与 [F18 的合成恢复事务](../../../tests/support/state_upgrade.rs)分别运行。
来源切换使用本地目录，托管 Git 换仓、真实解密及整套降级另验。

### 旧版共同安装与原路径还原

先验证升级前的备份能独立还原。旧启动器、任务和安装记录可能引用绝对路径，
在另一目录运行复制品时仍可能命中原安装。[目录搬迁](../../manual/guides/upgrading.md#move-runtime)另验。

1. 用同一个可信旧 CLI 和隔离运行时安装带原始备份的 App、Snapshot 和 Live Shell、
   受管 Sys 文件及代理。在两个项目分别初始化 Env 和 Workspace，只在其中一个停用代理。
   保存带工作目录的任务。标明手工提供的设置、合成身份和后端，安装记录由旧程序生成。
2. 从新 Shell 核对命令实际解析路径。在两个项目和项目外记录脚本路径、进程输入、参数、
   退出码、后端及目标调用。另验任务工作目录、身份文件、受管目标和原始备份。
   另用独立样本区分用户和两个 Workspace 的收件人。让旧 CLI 封存两份不同输入，
   在还原前后分别重封，核对后端实际收到的密文和收件人。仅验证明文加载无法覆盖此项。
3. 停止样本调用和写入，确认没有待恢复事务。将程序、完整运行时、项目、Workspace、
   启动文件及运行时外的目标和备份一起私密备份。逐项核对相对路径、类型、内容、权限和链接。
   另用缺失安装记录和改动过备份的副本验证能检出差异。
4. 移开整棵原树，让原树和备份都不参与命令或配置发现。确认原路径已不可启动，干扰运行时
   也读不到原样本。只用核对过的备份恢复到原绝对路径，启动前核对清单及副本间的文件身份。
   不修改记录里的路径，不用重新安装补齐缺项。
5. 按相同入口重放，比较结果并复查原树、备份未变。启动后若维护缓存或 Shell 自身缓存变化，
   单独核实变化来源，仍须逐项检查启动文件、授权、记录和实际目标。旧版还原成功只证明升级前的基线。

### 原地切换与状态迁移

1. 停止旧写入者，处理旧版可恢复的事务并更新备份。固定运行时和项目路径，按程序摘要切换 CLI。
   逐项读 `state check` 的四个恢复结果，单列维护缓存变化。从两个项目及项目外分别预演。
   旧版已写入当前 schema 的安装可验证无变化路径，另用合成旧格式验证实际转换。
2. 比较[迁移计划](../decisions/0222-migration-and-external-observations.md)和实际文件差异。
   `--workspace` 替换默认工作区，仍检查用户和最近项目。保留未选定义、旧锁和被忽略的项目安装字段，
   核对忽略提示。分开验证 schema 0、已有配置缺少版本、缺少整个用户文件和仅缺清理版本标记。
3. 给用户、项目的 `gpg_key_id` 和工作区的 `env.encryption.recipient` 设置不同值，核对各自的
   单元素 `gpg_recipients`。覆盖普通表和内联表。混合 `age_recipients` 仅转换去除首尾空白后
   以 `age1se1` 开头且编码有效的旧值。检查其他值、顺序、条数和注释，不据此推断所有收件人均可用。
4. 分别构造新旧键冲突、类型错误、非法旧编码、损坏文档、未来版本和目标重叠。
   预演与应用须在清理前拒绝，核对诊断、不回显原值且整树不变。区分加载失败与命中迁移预检。
5. 用[发布中断测试](../../../cli/src/state.rs)在缓存清理、项目、工作区及用户配置发布后分别中止。
   核对用户收件人与两个版本字段最后一起落盘。加入个人编辑，从磁盘重新检查和预演，
   只重试剩余项。核对已发布文件未被重写，最后再预演和应用均无写入。

### 旧授权、来源及安装迁移

1. 在旧版共同安装中先普通迁移，再核对目标与映射并显式重绑。独立核对新授权及记录的绑定摘要。
   在备份完成、项目的旧读取者全部停用后，单独预演和应用[停用项转换](../decisions/0227-project-disable-migration.md)。
   每条限制须唯一且可核验。逐一移开启动器或目标，另验授权失配、别名、启用、重复及附注。
   核对保留原因和原文。转换前后实际调用，验证停用透传、严格来源缺值时零调用和补值后交付。
2. 在干扰运行时下从新会话执行升级后的普通及模板 Live 命令，核对两项目及项目外的脚本路径、
   渲染值、进程值、参数、标准流和退出码。移走 Live 来源，确认无法启动，同名未授权来源不能接管。
   区分升级旧启动器和仅刷新旧 Fish 函数。旧 Snapshot 离线卸载时保留无法核验的目录。
   分别修改 App 和 Sys 目标，验证编辑及原备份受保护，另存编辑并还原受管内容后再验证卸载恢复原件。
3. 用旧 CLI 关联本地 Git 镜像并授权。切换程序后检查镜像和信任，核实来源并同步后仍须复核旧授权。
   对照同源更新、换仓成功与失败。按[换仓恢复规则](../decisions/0197-source-selection-and-interrupted-rebinds.md)
   中止切换，断开上游，第一次独立拉取须能本地恢复并保留编辑，第二次才尝试同步。
4. 两个项目放置同名身份文件，重复确认后核对运行时路径和后端顺序。先由旧 CLI 封存并命中
   Workspace 缓存，再用新版从另一项目调用。分辨源密文与缓存读取，分别改变调用项目、归属项目、
   收件人顺序及工作区显式策略，核对实际收件人和缓存复用或重建。

### 多域中断恢复与迁移依赖

1. 分别构造 App 私有文件、普通文件、Shell 和 Sys 的中断事务，再组合双 App 和四域并存。
   区分旧程序写入的状态与合成日志。按[恢复检查规则](../decisions/0225-recovery-evidence.md)
   逐项核对 `state check`。缺原指纹密钥或日志损坏时仍须报告其他结果。分别占用维护目录和
   `checks.json`，区分取锁前失败和取锁后缓存保存失败，两者都须输出四域结果。
   跨域占用无法核实时保留未完成状态。用户编辑或备份缺失可使恢复受阻，即使退出码为 0。
2. 在同一运行时先不批准，再分别批准恢复。双 App 先恢复私有文件，复查普通文件后另行批准。
   混合已提交和未提交事务，核对前者只清理回滚材料，后者恢复原件。逐步比对权限、记录和其他域证据。
   在[逐资源复核](../decisions/0229-reviewed-recovery-operations.md)期间插入编辑，验证旧批准失效。
   [JSON 键恢复](../decisions/0228-restored-json-progress.md)写进度失败须保留副本，写成功后若清理中断，
   再审时保留无关编辑，拒绝已恢复键被改动的情形。
3. 按[迁移依赖](../decisions/0226-migration-recovery-dependencies.md)在运行时迁移中分别加入项目、工作区或两者。
   任一日志存在或无法检查时，预演和应用均须整批停止。仅改运行时时用可验证且无冲突的日志作正向对照，
   另验未知格式、不可读日志和占用待清理缓存。迁移成功后仍须单独确认恢复状态。
4. 在 App、代理和配置锁等待期间分别加入日志、更改授权或替换输入。核对旧计划未清缓存或写入配置，
   预演和无变化的应用无需等待执行锁。保存编辑、解除冲突，重新审阅并完成恢复，再预演和应用剩余迁移。

### 手动搬迁运行时

1. 用同一候选程序按[搬迁指南](../../manual/guides/upgrading.md#move-runtime)操作。先完成旧目录的恢复，
   再备份运行时、启动文件、项目、工作区、已安装文件和原始备份。用 CLI 实际生成私有 App 记录和指纹密钥。
   逐项核对独立副本的内容、权限和所有者。Windows 另核对访问规则相同但所有者不同的反例。
2. 保留旧启动器，只切换环境变量，核对实际命中的安装。用同名身份文件区分相对路径和旧绝对路径，
   另查任务的真实工作目录。复制代理授权、记录与启动器到另一目录时，核对绑定失配且目标和解密后端均未调用。
3. 用原领域命令卸载，验证用户编辑和原始备份受保护。保存解除安装后的整树，移开旧目录。
   只转移审阅过的配置、Env、任务和身份，复核路径。在新目录同步本地 Git 镜像，重新核对 Trust、
   Broker 和代理授权。验证同名启动器和旧启动配置块分别阻止接管，解除冲突时保留个人内容。
4. 重建 App、Sys、Live、Snapshot 和代理。用新 Shell 从两个项目及项目外核对解析路径、脚本、任务、
   合成解密、项目停用透传、安装结果及更新提示。移走 Live 来源时不得执行。比对新旧授权和私有记录，
   核实旧树未变。另从完整备份还原到原路径，重放相同调用。
5. 分开验证[运行时别名与 bin 链接](../decisions/0211-proxy-launcher-ownership.md)。用含空格及非 ASCII
   字符的路径，对照 CMD 代码页 936 和 65001，以及 Windows PowerShell 5.1 和 PowerShell 7。
   分开记录启动文件加载、直接执行脚本及代理结果，不能用代理成功代替 Shell 验收。

### 成套降级与再次升级

1. 从[旧版共同安装](#旧版共同安装与原路径还原)取得已验证的独立备份。原地升级后实际重绑代理、
   转换项目停用项、升级 App、Shell 和 Sys，核对项目内外的执行。再修改 Workspace 和外部文件。
   停止写入，用新版完成恢复，确认各领域没有未决日志。另存升级后的数据和编辑，保留原树供比对。
2. 用互不复用的隔离副本交叉替换程序、启动器、用户规则、安装记录和项目。每组先核对实际文件差异，
   再记录诊断、后端调用、目标收到的键及执行后的文件变化。仅换程序的失败无法证明其他边界。
   以可运行的 2.14.2 备份为起点，分别只替换以下内容。
   - 新用户规则在全局配置解析时失败。单换新启动器则在旧入口解析时失败。
   - 只换[已转换的项目停用项](../decisions/0227-project-disable-migration.md)时，旧版仍可能解密并注入。
     另验只还原旧程序和运行时、保留新版项目与 Workspace 的组合。对照原项目停用时无注入的透传，
     不能把启动成功当作安全兼容。
   - 只换 [Shell 清单](../decisions/0203-shell-launcher-compatibility.md)，用旧 Live 命令确认在渲染前拒绝
     schema 3。另用旧配置单验 [JSON 恢复进度](../decisions/0228-restored-json-progress.md)，
     核对旧版 `app recover` 明确拒绝 `json-restored` 且保留现场。用旧版可恢复的 `applied` 日志对照，
     用新版验证已还原的键无需重写，清理后仍保留个人字段。
3. 移开升级后的整树，确认原路径不可用。按[降级指南](../../manual/guides/upgrading.md#downgrade-to-shine-2)
   把旧备份恢复到原路径。在首次启动前核对完整清单、权限、链接及副本独立性。重放旧版入口，
   逐项比较项目停用、Workspace、任务、解密、安装目标及备份。再次升级并验证新授权和实际执行，
   确认旧备份、移开的整树和另存的编辑均未改变。

## 内部 Alpha 评审

10.2.6 的内部 Alpha 评审通过。复验基线为 `e359c9f6804fef57521fb2b545d6e2d54a160c40`，
历史对照为 `v2.14.2`（`bf70cf183be6729538d173e73283ee260f1e101a`）。两者的包版本相同，按提交和程序摘要区分。

- macOS、原生 Windows 和 WSL2 Ubuntu 均可生成 H01–H11，验证显式重绑、停用项转换或保留、
  旧 App 备份恢复、Shell 快照保护和来源切换。F18 在原位置恢复匹配的旧配置后，旧程序可再次读取。
- 对照两代 CLI、启动器和规则与记录的八种组合，每组十个场景。两个 Unix 环境及 Windows 三种 Shell
  的目标选择、后端调用与拒绝结果一致。旧程序配旧脚本时仍可能忽略新停用项或已更换的记录。
  **单换程序或记录不能安全降级。** Unix 样本逐步恢复旧脚本、记录和规则，整组恢复后才重新注入。
- macOS 逐项命中上表 F01–F20 的回归入口。其余平台在本批复验历史兼容和恢复路径。
  WSL2 仅作预演。原生 Linux、各平台全部子场景、成套升降级与搬迁、真实设备和服务、最终候选与归档仍待验收。

复验时沿用上节的可信旧程序和隔离条件。除 `proxy_upgrade` 和 `installation_upgrade` 外，
三端执行 `cargo test --locked --target-dir target --all-features --test cli_dispatch -- state_upgrade:: --include-ignored`。
Unix 另执行 `cargo test --locked --target-dir target --all-features --test proxy_protocol -- --include-ignored --nocapture`。
若启动临时脚本时报 `Text file busy`，保留失败记录并单独复跑该测试，再按原并行度核对。
进程未启动不能计作授权拒绝。F17 的写入中断和新进程复查仍需单独执行。

## 联合验收交叉复验

10.3.7 以 `4b9b218e` 复验 macOS 和 Windows，WSL2 仅作预演。原生 Linux 在 `4dc1f7ad`
补验 F01–F20，发现 F18 的 App 私有文件同步会在变更后报权限错误。修复后在原权限下复验通过。
B1 在 macOS 和 Windows 上用 `b6a243f4` 补验联合安装、并发与恢复。与[原生 Linux 复验](#原生-linux-交叉复验)
的 `a2706eaa` 相比仅有 KB 变化。编译输入一致，各平台的程序和实际命中分开记录。
Windows 的五个 Unix 专用入口分别用 EXE 绑定、身份路径、原生 Shell、ConPTY 和双 App 日志对照。
**10.3 三平台联合验收通过。** 最终候选仍需按差异补验。

复验时先确认普通用户、本地文件系统及工具，再核对当前程序和旧程序。优先复验上节的并行代理矩阵，
另跑两代程序实际生成的启动器。逐项核对 F01–F20，不能用 WSL2 或其他平台的通过数填补 Linux 缺项。

- 在同一安装中运行 App、Shell、Sys 和代理。项目 B 停用代理后，A 仍可注入，B 透传。
  再改变用户值并升级，核对共享输出、两个项目并发启动时的进程值、停用状态和用户编辑后的卸载保护。
- 用临时 Fish 验证[生成的函数](../../../tests/live_bun_launch.rs)时，在与测试相同的启动环境中先执行
  一条 Fish 命令。仅检查版本无法发现执行脚本时才出现的动态库加载问题。
- macOS 验证[私有文件升级](../../../cli/src/apps/secret_files/tests.rs)时，先核对重建文件的组号。
  临时目录可能让新文件继承与收据不同的组。[归属匹配](../../../core/src/runtime/secret_files/managed.rs)
  同时比较指纹和权限。即使原文字节相同，组号变化仍应保留用户文件。正向对照使用组号匹配的新样本。
- 逐程序核对默认忽略和提前返回。即使没有跳过提示，也要检查测试体内的平台判断和实际目录能力。
  在相同临时目录下确认 `.env.dev` 与 `.env.DEV` 能否共存，再判定[大小写导入](../../../tests/cli_dispatch.rs)
  是否执行。无法创建非 UTF-8 目录时，F02、F06 对应分支记为未验证。
  [dotenv 读取](../../../tests/workspace_export.rs)分别确认 Node 支持 `util.parseEnv` 和 Bun 实际参与。
- 私有 Zsh 在 PATH 中时，[Live 启动](../../../tests/live_bun_launch.rs)和[代理命令](../../../tests/builtin_presets/shell.rs)
  仍可能因缺少 `/bin/zsh` 跳过 Zsh 分支。用绝对路径补验，核对进程实际程序、版本、调用方变量与退出状态。
- F18 用 Unix 普通账户分别测试运行时目录和目标目录。已有上级目录只可穿过时，
  [App 私有文件](../../../cli/src/apps/secret_files.rs)仍应正常发布和恢复。逐层核对新建目录项和文件所在目录的同步。
  若实际需要变更的目录可写、可穿过却无法打开以同步，[验证](../../../cli/src/apps/secret_files/tests.rs)操作在变更前停止。
  复查旧失败现场时，先核对目标、收据和两份日志。目标已写出却缺少 `applied` 时，
  [恢复](../../../core/src/runtime/secret_files/managed.rs)仍应拒绝接管。私有日志已删除时，重试前确认待恢复的事务。

## 升级与恢复交叉复验

10.4.7 以 `174bff80` 复验 macOS 和 Windows，WSL2 仅作预演。原生 Linux 在 `a5f4c281`
用 Bash 和私有 Zsh 分别从 `v2.14.2` 安装开始，完成升级、多域恢复、搬迁、成套降级及再次升级。
B2 在 `914ebf9f` 用 macOS 的 Zsh 和 Bash 3.2、Windows 的 CMD 和 PowerShell 5.1、7 复验同一流程。
与[原生 Linux 复验](#原生-linux-交叉复验)的 `a2706eaa` 相比仅有 KB 变化，编译输入一致。
三平台均复现旧程序配旧运行时忽略已转换的项目停用项。成套还原后，停用项目恢复透传，另一项目仍按授权注入。
**10.4 暂不放行。** 最终候选仍需按差异补验。
两代程序的包版本相同，按提交和程序摘要区分。复用历史代理矩阵前，核对授权、启动器和测试入口的差异。
Windows 的 [Bun 启动器和 PowerShell 配置](../decisions/0231-windows-shell-unicode-paths.md)
需用实际 Shell 复验，不能用代理矩阵替代。

1. 用[旧版共同安装](#旧版共同安装与原路径还原)先试还原，再在原路径升级和重绑。分开标明旧版写出的文件、
   为触发转换而补入的旧字段以及构造的中断日志。把四类日志放在同一已升级的安装中，
   每次只审批一项恢复。逐次核对尚未处理的证据、Workspace 迁移的预演和应用，恢复完成后再迁移。
   另用[发布中断测试](../../../cli/src/state.rs)验证进程退出与写入错误。
2. 从同一恢复点制作两份独立副本，轮流放回原路径。一份按[搬迁流程](#手动搬迁运行时)移开旧运行时，
   重建安装并实际调用。另一份按[降级流程](#成套降级与再次升级)恢复旧备份、重放调用并再次升级。
   复查旧备份、停用的运行时和后续编辑。核对文件所有者和访问规则，不能只比内容或访问规则。
3. 单独检查补全注册。macOS 自带 Bash 3.2 加载 `v2.14.2` 或 `174bff80` 生成的旧配置时，
   命令可执行，补全却未注册。成套还原旧版也会恢复这一行为。升级后用新版 `shine completions install`
   刷新[受管配置](../../../core/src/runtime/profile.rs)，在新交互终端用 `complete -p shine` 确认注册，
   再核对 `shine compl` 的候选包含 `completions`。用同一份补全输出对照普通文件和进程替换两种加载方式。
   Linux 私有 Zsh 若找不到系统模块或补全函数，先为测试进程指定配套的 `module_path` 和 `FPATH`。
   核对实际运行的程序和版本，加载受管配置后确认 `compdef` 可用，再核对命令路径和实际执行结果。

## 外部集成前的隔离检查

10.5.1 只判定后续验收条件。按下节隔离运行时，记录工具的实际路径、版本和摘要。
清除继承的身份、代理和 SSH 会话变量，分别确认管道与终端的标准输入和标准错误。
核对版本管理器、系统目录和用户目录中同名程序的选择顺序。插件存在不能证明设备可用。

1. **软件加密。** 同时隔离用户目录和空的 `GNUPGHOME`。Windows 上仅查询 GPG 版本也可能在
   临时用户目录中生成 `AppData/Roaming/gnupg/common.conf`。复查两处写入。
   [混合后端测试](../../../cli/src/secret/hybrid.rs)另建两个密钥环，完成或中断后逐个核实测试 agent 和目录的清理。
   用不同收件人区分各层加密策略。解密时，Shine 按[用户运行时](../decisions/0199-age-identity-review.md)选择 age 身份路径，
   GnuPG 从对应密钥环选择私钥。[hybrid](../decisions/0084-hybrid-secret-envelope.md) 按本机选定的后端遵循相应规则。
2. **SSH。** 精简 Windows 子进程环境时保留指向隔离目录的 `ProgramData`，先验证 `ssh -V`。
   [传输](../../manual/guides/ssh-transfer.md)分开检查 rsync 默认跳过和 SCP 可能覆盖已有文件的行为，
   中断后核对两端。Broker 直接请求每次都要本地确认。对[混合请求](../../../cli/src/ssh/broker/tests.rs)
   在审批期间改变身份选择，复查失败时连首个 GPG 调用也不得发生。
3. **系统集成。** 盘点只查管理工具。不要用 `shine state check` 探测可用性，它可能触发
   [原生服务检查和维护缓存写入](../../../cli/src/maintenance/mod.rs)。Windows 的
   [历史任务](../../../cli/src/legacy_serve.rs)位于计划任务根目录，换账户不能隔离同名任务。
   仅在独立可恢复的系统中确认没有既有同名任务后安排实测。已有管理员会话不能证明普通用户提权行为。

## 真实软件加密与互操作

10.5.2 用临时身份和真实工具复验。把用户、项目和 Workspace 的值及收件人分开，
让错误选择可以被观察到。目标程序只报告比对结果，调用记录只保留工具、操作和次数。

1. 同时在两个调用目录放置同名的无关身份。核对相对输出、显式缺失、逐次确认和
   [自动代理拒绝](../../../tests/cli_dispatch.rs)。分别用真实启动器检查两种代理策略和 Live 渲染。
   缺值、拒绝确认或解密失败时核对目标未启动。停用代理另验正常透传。
2. 分开验证[普通缓存与 hybrid 本机缓存](../../../cli/src/env/workspace/cache.rs)。
   首次编译、再次命中、改变有序收件人或后端均要核对实际工具调用。缓存解密失败不得再从来源重试。
   用[文件组](../../../tests/workspace_secret_files.rs)分别检查临时交付后的清理、手工导出的保留和 App 受管文件的卸载。
   封存回读失败时保留明文。旧版封存、新版改换收件人后，另从原备份还原旧版再读。
3. Windows 先检查临时用户目录下 GPG agent 的套接字路径长度。另用同一份密文、程序和密钥环，
   对照普通盘符路径与 `\\?\` 扩展路径。基线 `d76527c3` 配 GnuPG 2.5.18 时，
   [临时密文](../../../cli/src/secret/exec.rs)存在，但 [GPG](../../../cli/src/secret/gpg.rs) 无法按扩展路径读取。
   复验需覆盖直接解密、代理、缓存、hybrid 的 GPG 分支及文件组。保留旧版和 age 成功对照，
   不能以加密成功、失败时未交付或切换到 age 代替合法 GPG 解密。

## SSH 转发与文件传输

10.5.3 分开发起端与远端。用不同的用户和项目样本，在同一键下同时提供明文和密文。
核对默认不选、`--with`、`--with-secret` 和双别名的实际交付。拒绝时检查 SSH 未启动。

1. [Windows 远端](../decisions/0015-windows-ssh-environment-forwarding.md)只验选定值和会话提示，
   另查传输及 Broker 被拒绝。用同一条返回指定非零码的命令，对照系统 SSH 和 Shine，
   分别记录管道、终端、外层 Shell 与子进程退出码。分配终端后，命令失败也可能返回零。
   用下一次输入复查本地回显和行模式。默认交互式登录会加载用户配置，需独立测试账户。
2. [双向传输](../decisions/0011-ssh-local-transfer-rsync-scp.md)分开验证预演、默认、强制和自动回退。
   对照接收端镜像别名、[持久锁](../decisions/0224-transfer-locks.md)及相邻普通文件。
   中断前确认已有数据写入，退出后分别复查已完成文件、部分文件、源文件和传输进程组。
3. 对照[默认复用](../../../cli/src/ssh/arguments.rs)和 `-o ControlPersist=no`。退出时和保持期结束后，
   都要检查本地会话目录与控制套接字。另核对[远端套接字](../../../cli/src/ssh/command.rs)是否仍在监听、
   文件是否残留。清理前核对归属和文件身份，不能按名称批量删除。

## Secret Broker 与文件授权

10.5.4 分开记录本地双端 CLI、真实 SSH 通道和人工交互。使用不同的合成用户值、项目值与接收端身份。
每次启动会话前清空目标启动标记，按请求划分后端调用区间。接收端只报告比对结果。
逐次核对审批、启动和目标文件状态，不保存明文或会话凭据。

1. [直接请求](../decisions/0024-ssh-on-demand-secret-broker.md)先核实身份复核发生在 SSH 启动前。
   同一受信会话内先拒绝再批准，另验错误别名、只有明文和无本地终端。身份复核不代替交付审批。
2. Workspace 在两次请求之间分别改变来源、声明、模式或命令，恢复原样后再验成功。
   检查和登记都不得交付。新会话中验证登记只允许原请求。hybrid 在两端指定不同偏好，
   观察本地选择、取消及失败后有无改用另一后端。
3. [文件策略](../decisions/0158-managed-app-secret-files-and-file-broker.md)分别改变主机、操作、
   有效文件组、密文、目标与 App 快照。用跨分块的二进制样本核对内容、权限、归属和安装记录，
   区分手工导出与卸载清理。审批中断开接收端，确认目标未创建，再用新会话复验。
   在后端调用期间和退出后的下一次输入复查终端状态。
4. 真实 SSH 验证时，让远端命令在审批后无需输入即可完成。本地确认或拒绝后停止输入，
   核对远端能否自行返回。若追加按键才继续，单列为交互失败。另用免提示的匹配策略和
   不读取标准输入的 SSH 单命令作对照，记录两端实际终端状态。不要在真实会话里发送探测按键。
   用独立终端分别做即时确认和延时确认。检查 SSH 等待的读取是否指向同一终端，
   包括标准输入的副本。单次成功或仅检查文件描述符 0，均不足以排除审批后停滞。
5. Windows 发起端的[本地交互](../../../cli/src/ssh/broker/interaction.rs)明确拒绝交互确认和展示。
   分开评估依赖提示的操作与可免提示的策略请求。能建立普通 SSH 会话不能证明 Broker 可用。

## Touch ID 与手机授权

10.5.5 分开记录 macOS Touch ID 和 macOS、Windows 的实验性手机授权。软件替身只能验证调用与失败处理。
生成硬件身份前确认保存和清理范围。使用专用设备和合成数据，由本人核对配对双方完整指纹、批准或取消。

Windows 隔离构建先固定已安装工具链的绝对路径，连版本查询也避开自动安装的转发程序。
更换用户目录后，核对系统返回的本地应用数据目录确实位于测试根内，再验缓存。
手机软件验收只允许命中测试插件。分别在插件返回前制造配置解析失败和写锁不可用，
核实两种错误都保留公开身份桩，按提示手工恢复后能列出新旧身份。

1. 固定实际调用的 age、插件及手机应用版本。核对密文头，不能仅凭 `age1tag` 地址判断兼容性。
   同一测试地址在 age 1.3.1 和 1.4.0 上分别生成 `p256tag` 和 `p256tagv2`。
   先对同一份样本分别用设备身份和独立恢复身份读回，验证恢复时移除设备依赖。
   age 1.4.0 默认生成的 `age1pq` 与上述经典标签混用会被拒绝。核对原值和待封装来源未改，
   不得为通过验收静默删除收件人或改变现有密钥。
2. [身份初始化](../../../cli/src/env/identity.rs)核对 Touch ID 访问策略及标签，手机配对后确认默认身份、
   原有收件人和后端保留。[配对完成后保存失败](../decisions/0075-phone-identity-setup-handoff.md)时，
   保留插件状态和并发编辑，按提示追加已核验的身份路径，不能再次配对。
3. 直接命令、Workspace 首次运行和[缓存命中](../../../cli/src/env/workspace/cache.rs)分别计数身份复核、
   设备提示、解密与目标启动。取消或设备不可用时核对无明文交付、无额外授权或后端切换。
   匹配缓存解密失败不能重新编译来源。另起一次合法请求，验证实际消费程序收到预期值。

B6 在 macOS 用公开测试标签和一次性 X25519 恢复身份做了独立恢复对照。移除封装端临时目录后，
在无设备插件的新环境中分别核对直接密文、Workspace 来源和新生成的缓存。三者均含 `p256tagv2`
和 `X25519`。错误身份未启动目标，首次失败未生成缓存，命中失败未替换缓存。显式换回恢复身份后，
三次交付均成功。此结果只验证软件恢复，不能证明 Touch ID 或手机能解开对应密文。

B6.1 在 Apple Silicon、macOS 27.0.1 的本机终端用 age 1.4.0、age-plugin-se 0.3.0 和
一次性 `any-biometry` 身份实测。直接解密、Workspace 首次运行和缓存命中各批准一次。
再次命中时本人取消，目标未启动，缓存未改写。新请求批准一次后交付成功。移除硬件身份文件和
插件入口后，独立恢复身份仍能读取直接密文和原缓存，也能从原来源重新编译并交付。

预检要在发起请求的会话内进行。系统直接返回认证取消不能计作本人取消。Intel Mac 上还要核对
插件的最低系统版本和实际加载结果。本次官方 0.3.0 压缩包的 Intel 程序要求 macOS 26，
在 15.7.7 上因缺少 Swift 运行库未能启动，未验证该组合的 Touch ID 解密。手机实机另验。

## 原生服务识别与历史清理

10.5.6 验证[旧 HTTP 服务的移除](../decisions/0107-remove-local-http-service.md)。临时 HOME 不能隔离服务管理器。
按上述系统集成条件准备无触发器的空操作注册，不启动 HTTP 服务。逐次核对账户、域、标签、程序和样本归属。
存在同名对象、归属不明或不能恢复时停止写入。真实只读查询、隔离替身与实际变更分别记录。

B5 在原生 Linux 的独立普通账户中，复用与 `78cb5cb8` 编译输入一致的 `a2706eaa` 程序，
验证四种状态下的识别、卸载预览、清理和重试。静态单元未启用自动启动，未覆盖已有启用链接的移除。
WSL2 用本批构建另作预演。macOS 复用修复后的 Intel 实机记录，
另查两个域的终态。Windows 仅查询任务计划程序并预览自卸载，清理使用替身，真实任务变更仍待验。

systemd 用户单元的“仅文件”状态要在首次查询前核对。记录单元文件和已加载单元列表，
再查 `LoadState` 和 `ActiveState`。查询后可能出现 `loaded`、`inactive`，不代表服务已运行。
模拟拒绝停止或禁用时，核对原有注册、文件和维护缓存保留。解除故障后重试，回读单元为
`not-found`、`inactive`，再确认重复清理报告未安装。

1. 分别构造无注册、仅有注册文件、已加载但文件缺失和两者同时存在的样本。检查文件并查询原生管理器，
   Windows 单独核对根目录任务。`shine state check` 将两项检查的清理提示合并为一条。
   查询失败时检查未完成计数，不能据此判定服务不存在。
2. [清理](../../../cli/src/legacy_serve.rs)前后从原生管理器回读，核对注册文件、旧 `http/` 发布文件、
   配置和无关项。清理成功后复查维护提示已消失，再次执行 `shine clear serve` 应报告未安装。
   macOS 分开记录 GUI 域和用户域，检查禁用标记。`launchctl unload -w` 可能返回 0 却报告失败，
   即使 plist 已删除，只要任务仍在就判清理失败。另测第二次清理能否移除残留。
3. 注入查询、停止和注销失败，检查错误、仍待清理的对象及修复条件后的重试。
   用目录和符号链接代替注册文件，确认拒绝清理且链接目标不变。
4. 对照[自卸载](../../../cli/src/self_install/uninstall.rs)的预览与执行。默认目录核对协同清理，
   自定义目录核对提示单独处理且未代删。服务移除与程序需交回原安装渠道处理分别判定。

## 特权操作与恢复

10.5.7 只在已授权的测试账户和限定目录内操作合成文件。分别记录授权提示、凭据检查、实际特权命令、
文件所有者和模式。区分替身、已具权限的进程和普通用户取得权限。Windows 已有管理员会话不能证明
标准账户拒绝、取消或重新提权的行为。不要为验收修改系统授权策略或启动整套初始化。

B4 在 macOS 普通账户下验证了无需提权的安装、升级与备份还原，并用只读目录验证手工移除程序后重试自卸载。
另在测试机检查免交互 sudo 时遇到密码要求，随即停止。此次预检的 Windows 会话已有管理员权限，
原生 Linux 管理连接直接以 root 登录。真实提权、Windows 标准账户与 UAC 仍待验。

Windows 的 [App 和 Sys 文件操作](../../../core/src/runtime/host.rs)及
[自安装](../../../cli/src/self_install/binary.rs)使用当前进程权限。分别验证可写目录成功、受保护目录拒绝，
再由测试人员手工启动提权终端重试。记录两次进程身份及配置归属，不以 `requires_admin` 推断出现了 UAC 提示。

1. [自安装](../../../cli/src/self_install/binary.rs)对照可写与受保护位置。替换失败后核对原程序、
   安装记录、配置和暂存文件，解除阻塞后比对副本摘要。[Unix 自卸载](../decisions/0165-self-uninstall.md)
   由安装用户发起，分别验证受保护程序需手工移除、重试以及各领域按需授权。
2. 用声明 `requires_admin` 的 App 静态文件和 Sys `managed-file` 验证实际写入、升级和卸载。
   预先放入不同的原文件，核对备份、收据中的权限标记和恢复内容。另测无需变更、用户修改需保留、
   目标缺失且无备份需要恢复时仅清理收据。以上三种情况逐项核对计划与授权次数，避免多余提权。
   目标重新出现时须重新核对归属。Sys [变更收据中的权限身份](../../../core/src/runtime/planner/tests/sys.rs)
   仍需审批，即使文件内容不变。
3. 分开测试无终端、交互取消和授权失败。检查目标、备份、配置及日志，确认未执行被拒绝的动作。
   区分授权期间的配置变动与[特权锁等待](../decisions/0201-lifecycle-inputs-after-lock-waits.md)期间的来源变动。
   对 Shell 另查持锁期间的领域锁身份，取得锁本身不代表发生了提权。
4. 在 App、Sys 目标写入后、收据提交前中断。另起进程拒绝恢复，核对日志与目标仍可复查，
   再批准恢复并重试安装。检查操作日志、备份及临时目录，分开记录事务回滚和暂存文件残留。

## 外部集成交叉复验

10.5.8 从实际接收端回查授权、来源和恢复。先将各批受测文件与候选对齐，沿调用链检查后续改动。
同一问题保留修复前的反例，以最后一次有效复验判定。传输层未变但接收端有改动时，补验实际接收流程，
分别标明本地双端和跨机结果。独立的分段证据不能合并记作候选整链通过。

原生 Linux 在 `494db545` 用一次性软件身份和本机回环 SSH 复现 Broker 即时审批后偶发停滞。
OpenSSH 等待读取本地终端时，age 已执行，接收端目标尚未启动。为 Broker 的 SSH 子进程
独立打开非阻塞终端输入后，40 次即时批准均无需追加按键，拒绝、身份变化、后续输入和管道
对照通过，原有 84 个接收端步骤结果保持一致。回环不覆盖跨机差异。
当时的测试账户无法连接 systemd 用户总线，检查未完成。B5 另用独立普通账户补验了
[原生服务清理](#原生服务识别与历史清理)，真实提权仍待验。

B3 在 `74182c43` 用 macOS 和 Windows 复验软件加密、来源选择、缓存和文件恢复。
macOS 发起真实 SSH，Windows 接收端核对环境转发与单命令退出码，WSL2 接收端另验双向传输和 Broker。
22 个 Broker 会话包含 44 条完整请求和一次审批前断开。均无需追加按键，断开时未解密或交付文件。
WSL2 仅作预演，Windows 发起端仍待验。真实提权、Windows 标准账户和真实任务变更、设备实测等缺口不变。
App 和 Sys 在写入后被 SIGKILL 中断时，回滚后仍可留下暂存副本，保留 P3。
**10.5 暂不放行。**

1. 用旧版生成密文并试读，升级迁移后用新版回读，给 Workspace 更换收件人并重封。
   清除隔离缓存后验证新身份可用、旧身份被拒，再还原旧备份并用旧版回读。
2. 同一自动代理按 A、B、A 顺序调用。用户层、项目 A 和项目 B 分别使用同名不同值及独立密文，另设无项目对照。
   从目标核对别名和值，按次检查解密次数、拒绝和禁用后的行为。
3. hybrid 分别验证两种偏好的缓存写入和命中。改变收件人后核对重建，错误身份命中时不得回退。
   在确认时取消，再以新请求批准，分别检查缓存、来源与消费结果。设备提示另用实机验证。
4. 用真实 SSH 串联本地审批和远端命令或文件。拒绝后再批准，按请求核对后端、目标和会话清理。
   App 文件另查收据、权限与卸载。卸载后核对目标和对应收据条目均已移除，允许保留空清单。
   终端恢复后补按键才完成的请求仍算失败。
5. 在系统变更后、收据提交前中断，先拒绝恢复再批准。对照系统实际状态、归属和操作日志，
   分开判定回滚、重试与残留。服务注册、真实提权和设备交互缺少授权或环境时保留未验证。

## 原生 Linux 交叉复验

以 `a2706eaa` 的普通账户开发构建复验 F01–F20 的代表用例。复验
[App 私有文件修复](../../../cli/src/apps/secret_files.rs)时保留仅可穿过的上级目录。
核对 [Broker 修复](../../../tests/ssh_session_cleanup.rs)时区分 SSH 子进程的输入标志和
真实 SSH 的交付结果。回环实测使用 `66b89714` 提交前的修复工作树，编译输入与本轮提交一致，
程序摘要不同。最终候选须按差异补验。

在私有 Zsh 中复验升级、恢复、搬迁、降级和再次升级。旧程序配旧运行时、项目仍用转换后的停用项时，
同一命令会重新注入。成套还原后该项目透传，另一个项目仍能按授权注入。
本轮不覆盖 Linux 跨机交付、真实服务变更或提权。其他平台和设备待验项保持不变。
10.4、10.5 及内部 Beta 暂不放行。

## 发布差异与文档覆盖

10.6.1 固定上一个稳定标签和本轮候选的完整提交。按[历史对照](shine-3.0-baseline.md)、
[F01–F20](../../shine-3.0-prd.md#缺陷与回归验收)和后续验收修复核对读者要改变的操作。分别记录原行为、当前行为、
证据、现有说明、适用版本和处置。区分已发布问题与开发期间引入又修复的问题。

1. 沿安装、升级、迁移、日常使用、恢复及降级入口走查两种语言，包含未改过的上游页面。
   新行为只进 Next。按[维护约定](../conventions.md)将已发布行为的勘误同步到最新稳定快照，
   保留[历史大版本](../decisions/0089-documentation-version-retention.md)。
2. 分开核对 CLI 参数与示例、库调用方的源码兼容、序列化数据和磁盘记录。
   能读取旧记录不能证明旧程序可以安全降级。标明旧版本实测、当前源码依据和待验平台。
3. 公开说明与内部契约分别判断。已有说明足够时记录理由，契约冲突先查证。
   在交付报告中保留差异清单和后续批次，按[手写变更记录约定](../decisions/0002-hand-written-changelog.md)
   筛选需要告知用户的变化。

## 证据与放行

每例隔离 HOME、平台配置目录、运行时、工具及 PATH，清除无关覆盖，分别限制项目和 Workspace 的向上发现。
默认目录用临时 HOME，清除继承的 `SUDO_USER`，避免[有效 home](../../../cli/src/home.rs)优先指向真实账户。
其他调用逐次指定独立 `SHINE_CONFIG_DIR`。写入前确认有效 home 和实际运行时均在隔离范围内，
无法确认就停止。sudo 专项使用独立测试账户。使用本地 Git 样本和经审阅的测试来源。
竞争用真实持锁进程或可控阻塞点，终止后另起进程读盘。进程终止不能证明断电恢复。

在交付报告或 CI 中逐项记录编号、平台及工具版本、候选完整 SHA 和程序摘要、样本来源、步骤及中断点、
预期与实际、退出状态、磁盘变化、后端及目标调用次数、脱敏证据链接和复验范围。值只在测试端比对，检查输出和日志无泄露。
结论用“通过、失败、未验证、不适用”，后两项说明原因。跳过或零命中记未验证。
候选变化后按差异复验受影响项，最终候选补齐适用检查，复用结论注明依据。

| 阶段 | 进入与后续批次 | 放行前由发布维护者确认 |
|---|---|---|
| 内部 Alpha | 10.1 确认清单并独立复审后，10.2 优先补 Windows 跨版执行和真实旧安装样本 | 回归通过，关键场景能重复执行，升级与降级可在隔离环境演练 |
| 内部 Beta | Alpha 通过后，10.3 原生联合验收、10.4 升降级与恢复、10.5 外部集成、10.6 文档收口 | 三平台必验项通过，外部缺口有明确处置，按双语指南可操作，ADR、KB 和手写变更记录与行为一致 |
| 公开 RC | Beta 阻断项清零后，10.7 冻结源码、依赖、版本与手册 | 发布前核验候选和归档，获授权发布后检查六目标 binstall 和三原生安装，保持最新稳定版不变 |
| 稳定版 | RC 通过后，10.8 复核差异和最终候选。影响行为、格式或升级流程的修复重新走 RC | 获授权发布后核对两包、资产、安装器、更新发现、网站版本及同步 PR |

[普通 CI](../../../.github/workflows/ci.yml)不会因推送 `next` 自动运行。核对同一候选的
[测试与质量检查](../../../.github/workflows/test.yml)、MSRV、专项回归、双语网站及[打包检查](../../../.github/workflows/package-assets.yml)。
内部 Alpha、Beta 不推版本标签。[所有 `v*` 标签](../../../.github/workflows/release.yml)都会触发含 crates 发布的流程，
binstall 在公开后验证。按[发布手册](release-runbook.md)处理部分发布，摘要冲突停止。

合入 `release` 前评估[滚动预览](../../../.github/workflows/preview.yml)和[文档部署](../../../.github/workflows/docs.yml)。
预览切回 2.x stable 不能替代成套恢复。正式发布前 3.0 文档留在 Next，按[版本保留规则](../decisions/0089-documentation-version-retention.md)
协调稳定首页切换。验收通过不授权推送、打标签、部署或发布。

数据损失、错误凭据交付、越权写入或恢复证据破坏立即停止相关操作并保留现场。
必验缺证、支持路径失败、候选身份不明、交付错误或迁移指引会误导用户时暂停放行。
缺陷先保留失败回归与正向对照，修复后独立复审、复验。仅非关键问题可记录影响和延期理由后另行决定。
