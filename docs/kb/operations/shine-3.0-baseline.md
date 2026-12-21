# Shine 3.0 阶段 0 · 2.14.2 历史基线

使用 `v2.14.2`（`bf70cf18`）区分需要保留的行为、旧缺陷及迁移风险。
编号沿用 [3.0 验收表](../../shine-3.0-prd.md#缺陷与回归验收)。产品边界见
[ADR 0187](../decisions/0187-user-presets-project-environment.md)。

## 重放方式

在有 Git、Python 3.11+ 和 POSIX 文件锁的机器上，向[重放脚本](../../../scripts/test-shine-2-baseline.py)
传入可信的 2.14.2 可执行文件。可在该标签的独立源码目录构建，再从含脚本的目录运行。
版本号只能筛除其他版本，另需核对构建来源。本次对照使用 `93308a5d`，与标签仅相差三份规划文档。

```sh
# 在 2.14.2 源码目录构建
cargo build --locked --target-dir target --bin shine
# 在含脚本的目录重放，将参数替换为上一步的实际程序路径
python3 -I -B scripts/test-shine-2-baseline.py /path/to/target/debug/shine
```

脚本每例使用全新的临时 HOME、运行时和工具目录，预填版本检查缓存。默认路径对照只在临时 HOME 内撤下目录覆盖。
临时目录须在 Shine 项目以外，路径使用 UTF-8 且不含冒号。子进程只接收脚本列出的环境变量。
Git 使用本地仓库，age、GPG、代理目标和 teardown 均为合成探针。仅授权临时目录内的测试来源。
通过表示成功重现旧结果。实施新行为时在相应 Rust 测试中断言新结果，不把旧缺陷加入常规通过条件。

下表左列可用作脚本的 `-k` 过滤词。R 表示所选运行时目录。未标“合成”的结果由本地 macOS 进程直接观测。
所有数据都是虚构样本。“合成”标记手工拼出的磁盘状态或提案字段，随后仍用旧 CLI 实读。

| 样本 | 起始文件及操作 | 2.14.2 结果 | 切换条件 |
|---|---|---|---|
| `default_path` | 空的默认 `R/presets`，分别省略目录、用参数和环境变量指向同一 R，再进入空项目查 App 来源 | 依次为内置、外部、外部、内置 | F07、F15。默认位置一致，清理权限独立验证 |
| `mixed_source` | 合成。在同一 `R/presets/app` 放带元数据的源码及只有文件的缓存片段，显式指定 R，在空项目内外查列表 | 项目外两者均列为分类，项目内两者均不列出，文件内容未变 | F15。来源选择不能证明缓存归属，另验写入与清理 |
| `broken_project` | 在损坏的项目 TOML 下执行 `env proxy list` 和无目标 `upgrade` | 两者在解析项目时失败，原文不变，诊断不含探针值 | F19。按入口区分无关管理与需要项目值的操作 |
| `implicit_subdirectory` | 在忽略 `runtime/` 的干净 checkout 中建 `runtime/presets`，推进本地上游，在项目外指定这个运行时拉取 | 父仓库 HEAD 和普通文件一起更新 | F07。两者应保持不变，显式链接子目录仍可拉取 |
| `inactive_mirror` | 在未启用的 `R/overlay/sub` 放空项目配置，定向写项目 Env | 配置改变，旁边留下持久锁 | F06、F16。创建锁前拒绝，原文件不变 |
| `relative_identity` | R 和两个 cwd 各放同名身份，用单项加列表、项目单项解密，再放默认身份，项目分别清空列表或指定缺失文件 | 读取调用目录文件，项目可替换用户列表。清空后使用默认身份，显式缺失时未再调用解密 | F08、F14。按已确认的用户基准解析，项目无权换钥 |
| `cross_scope` | 用户和项目各有独占明文及不同收件人，交叉执行 `--from`，再从项目 A 显式 seal 同级且未设收件人的 Workspace B | 两个写入各自复制了另一层明文，三次加密均选 A 的收件人 | F09。禁止的复制在后端调用前拒绝，B 不继承 A |
| `other_runtime` | 先安装指向 A 的代理，再让第二个运行时从 PATH 优先找到第一个代理，其后才是真实 A | 第二份 manifest 指向第一份启动器，目标收到第一个运行时的值 | F01。跳过代理，保留真实程序名 |
| `unrecorded_marker` | 在 bin 放含 marker 的普通文本文件，未安装代理，普通卸载同名命令 | 文件被删除 | F02。保留冲突文件，分别验证重装和两种卸载 |
| `project_reinstall` | 用户安装 A 映射 X，项目同名安装 B 映射 Y，再走已安装启动器 | 用户文件未变，manifest 指向 B，项目内外分别得到 B＋Y、B＋X | F03。历史目标不能仅凭记录一致继承授权 |
| `project_only` | 仅项目安装，然后分别在项目和用户文件放置两条相反规则，交换顺序，先按首条现状切换，再执行反向切换 | 首先在项目外透传。项目执行取末条，用户执行取首条，两种编辑都只改首条 | F04、F05。保留无授权透传边界，冲突不可静默选取 |
| `overlay_only` | 用户与项目 overlay 提供同名值，项目没有代理规则。手工移除项目的 overlay 字段 | 启动器从公司值切到个人值 | F04、F10。移除覆盖前检查回退风险，不能把它当作普通继承 |
| `old_launcher` | 合成。在旧项目配置写入拟议的停用集合，再在用户规则写入严格来源，分别在项目内外调用旧启动器 | 两次都注入个人值 | F03、F10。新授权或停用转换前必须做真实新旧组合验证 |
| `disable_during` | 模拟 GPG 在解密返回前调用另一个 Shine 进程停用代理 | 本次仍注入，下一次透传，解密共一次 | F17。启动前复查，停用改变后不能继续使用已解密的值 |
| `interrupted_reinstall` | 合成。取 A＋X、B＋Y 两次真实安装的文件，按 Unix 启动器、用户规则、manifest 的写入顺序逐个替换，每步用新进程调用 | 依次得到 A＋X、B＋X、B＋Y、B＋Y。前两次部分写入的 manifest 仍为 A，各次调用后三个文件字节均未变 | F17。分别验证每个中断点，失配时不解密、不启动 |
| `same_name_teardown` | 安装无脚本的 App，移走原目录，再放同名来源并单独信任其标记脚本，预览和卸载 | 预览保留文件与 receipt，卸载运行替代来源的 teardown | F15。缺少来源关联时跳过脚本，独立清理有归属的文件 |
| `approval_and_shell_lock` | 持有 Shell 锁，安装只含模板的 Live 样本，探测到子进程持有 App 锁后改用户 Env 再放锁 | Env 已是新值，安装成功且渲染旧值 | F11。等待后复核真实输入，在发布前使原审批失效 |

## 入口与回归测试去留

上表记录旧 CLI 实测。下表列出可复用的 Rust 对照及静态判断，最后一列均待 3.0 验收。
在对应源码目录用 `cargo nextest run --workspace --target-dir target --all-features -E 'test(测试名)'`
筛选。缺来源的断言在阶段 0 加强，双日志用例在阶段 0 新增，其余测试名沿用 2.14.2。
替换旧语义时先保留独立的安全与兼容性断言。

| 编号和入口 | 可重放的旧对照或静态判断 | 保留或另验 |
|---|---|---|
| F01 [目标查找](../../../cli/src/env/proxy.rs) | `target_discovery_skips_bin_alias_without_resolving_executable_name` 跳过本运行时 bin 别名，保留所选链接名 | 保留原名分发，另验安装后目标变成代理 |
| F02 [代理归属](../../../cli/src/env/proxy.rs) | `windows_proxy_preflights_all_launchers_before_writing` 在三件套中放非代理文件，安装失败。`self_removal_preserves_proxy_edits_even_with_the_original_marker` 修改 CMD 后自卸载保留文件 | 对三种操作复用同组冲突，检查所有文件和规则 |
| F03 [执行](../../../cli/src/dispatch/environment.rs) | [Env 集成](../../../tests/env_configuration.rs) 的 `proxy_exec_preserves_normal_status_streams_and_injection_selection` 直接传目标，无 manifest 也能注入 | 缺记录和失配改验拒绝，合法安装另验参数、流、信号与退出码 |
| F04 [项目停用](../../../tests/runtime_boundaries.rs) | `proxy_uses_install_state_and_still_honors_project_rules` 在项目写唯一关闭项，原目标仍启动且不再注入 | 保留停用，另验旧启用、别名、overlay 删除和损坏 |
| F05 [规则编辑](../../../cli/src/env/proxy/rules.rs) | 上表两种顺序暴露读写差异。`proxy_rule_edits_retain_comments_and_unrelated_definitions` 保留无关定义 | 加入歧义诊断、显式修复及 Windows 大小写 |
| F06 [镜像](../../../cli/src/git_pull.rs) | [CLI 集成](../../../tests/cli_dispatch.rs) 的 `project_migration_keeps_the_global_mirror_read_only` 保护迁移路径，未覆盖上表的子目录定向写入 | 按 PRD 镜像入口逐项检查，含提交前换路径 |
| F07 [发现](../../../cli/src/config/discovery.rs)、[任务](../../../cli/src/task/mod.rs) | [Overlay 集成](../../../tests/preset_overlay.rs) 的 `preset_pull_with_embedded_base_updates_only_the_selected_overlay` 保留父仓库，`preset_pull_fast_forwards_an_external_base_in_a_repository_subdirectory` 更新显式来源。`relative_config_dir_keeps_nested_tasks_in_selected_registry_after_cwd_change` 保留所选任务 | 项目来源改为用户链接，另测相对环境变量与开发来源 |
| F08 [身份](../../../cli/src/config/mod.rs) | 上表检查模拟 age 实读内容。[手机探针](../../../tests/phone_identity_macos.rs) 的 `macos_phone_cli_preflight_blocks_pairing` 在项目清空列表时不调用配对工具 | 保留默认与缺失的区别，另验代理、Workspace、Broker 与输出路径 |
| F09 [定向写入](../../../cli/src/config/env_write.rs)、[加密](../../../cli/src/env/commands.rs)、[seal](../../../cli/src/env/workspace/sealing.rs) | `encryption_preflight_rejects_before_tool_and_changes_during_tool_reject_commit` 拒绝过期写入。[文件组](../../../tests/workspace_secret_files.rs) 的 `file_groups_preview_never_calls_backend_or_command` 验证预览零调用 | 保留二进制输出和清理，另验 stdin、同名值、仅打印、文件组与缓存跨 Workspace 选策略 |
| F10 [分层](../../../cli/src/config/env_resolution.rs) | `six_layers_descriptions_and_manual_inheritance_are_deterministic` 覆盖六层值和描述。`proxy_pass_through_ignores_unrelated_value_layers` 保留无关层损坏时透传 | 另验两种来源策略、整条规则取值和拒绝时目标未启动 |
| F11 [审批](../../../cli/src/lifecycle_plan.rs)、[锁内复查](../../../core/src/runtime/planner/approved.rs) | `approved_app_install_rejects_a_new_subscription_in_an_env_file` 审批后新增 Env 文件，执行前拒绝。上表仅在 Shell 安装持 App 锁时变更输入 | 分别验证等待前后、批量、刷新和拉取后重载 |
| F12 [启动器模板](../../../core/src/runtime/launcher/templates.rs) | `live_bun_legacy_format_upgrade_is_transactional_and_recoverable` 验证旧格式升级恢复。静态看普通 Unix Bun 有映射时调用 `shine env run --no-workspace`，未传运行时路径 | 保留 `live_bun_receipt_is_read_after_operation_lock_is_acquired` 的锁内读取和代理绑定，另测普通、嵌套、Native、sourced 和保留变量别名 |
| F13 [保存](../../../cli/src/config/save.rs)、[自卸载](../../../cli/src/self_install/uninstall.rs) | `self_install_saves_project_destination_with_invalid_env_sidecar` 在损坏 sidecar 下仍保存项目目的地，写自安装 receipt，用户文件未变 | 项目目的地改为历史输入，复查用户设置、receipt 和项目原文 |
| F14 [项目加载](../../../cli/src/config/load.rs) | `project_age_identities_replace_the_global_identity_set` 以项目列表替换用户单项及列表 | 反转替换断言，保留显式清空样本，另验首次确认与非交互路径 |
| F15 [App 计划](../../../core/src/runtime/planner/app_plan.rs)、[卸载测试](../../../core/src/runtime/planner/tests/app_transactions.rs) | `app_uninstall_can_use_manifest_without_original_preset` 计划删除指定文件，无执行步骤。`self_uninstall_keeps_restored_cache_files_through_both_inventory_checks` 合成缓存内旧 receipt 与备份，恢复原文件并清除旁边的额外目录 | 保留备份恢复。混合目录另验无归属源码保留与替代来源禁止执行 |
| F15 [重新绑定](../../../cli/src/git_pull.rs) | `managed_overlay_relink_uses_new_source_and_remote_default` 切换上游与默认分支，`managed_overlay_fetch_failure_keeps_existing_checkout` 拉取失败保留旧 checkout | 单独验证开发信任不会转移 |
| F16 [普通锁](../../../cli/src/config/write.rs)、[独立锁](../../../cli/src/env/workspace/sealing.rs) | `two_processes_cannot_commit_the_same_stale_snapshot` 拒绝过期写入。`workspace_seal_shares_one_lock_across_sources_and_calling_directories` 跨目录共享 seal 锁 | 保留 seal 互斥，另测普通锁切换、超时、迁移中断和强制覆盖 |
| F17 [代理发布](../../../cli/src/env/proxy.rs) | `proxy_install_rolls_back_every_failed_write_including_visible_replacements` 逐次注入写失败。`proxy_rollback_preserves_concurrent_edits_and_reports_incomplete_restore` 保留并发编辑 | 报错回滚与中断重启分别验收，另测授权变化后拒绝启动 |
| F18 [App 恢复](../../../core/src/runtime/action_executor/inspection.rs)、[私有文件](../../../cli/src/apps/secret_files/tests.rs) | `private_recovery_preserves_a_damaged_ordinary_journal_for_reinspection` 在私有 receipt 写失败后合成损坏的普通日志。计划不改两份日志和目标，回滚移除新建的私有文件后复查才报普通日志解析失败。`disabling_auto_keeps_ownership_and_missing_key_blocks_mutation` 覆盖指纹密钥缺失 | [维护检查](../../../cli/src/maintenance/mod.rs) 静态只检查旧服务，尚未分领域报告日志。[迁移](../../../cli/src/state.rs) 须保留恢复依赖 |
| F18 [普通 App](../../../core/src/runtime/planner/tests/app_recovery.rs)、[Shell](../../../tests/cli_dispatch.rs)、[Sys](../../../core/src/runtime/planner/tests/sys.rs) | `backup_install_receipt_failure_recovers_the_original_file` 恢复原文件。`shell_recovery_reports_rollback_and_committed_cleanup_without_reversing_committed_content` 区分回滚和清理。`committed_sys_file_recovery_verifies_final_resource_after_cleanup` 复查最终资源 | 保留用户修改和权限检查，另验未来格式与跨领域失败隔离 |
| F19 [提前分发](../../../cli/src/dispatch/before_config.rs)、[加载](../../../cli/src/dispatch/mod.rs) | `converged_upgrade_does_not_initialize_an_empty_configuration` 保留空运行时。上表损坏 TOML 与 F13 损坏 sidecar 分开验证 | 逐项覆盖不可读项目、补全、拉取后重载、保存后复查及卸载最后检查 |
| F20 [Live](../../../core/src/runtime/shell_launch.rs)、[启动测试](../../../tests/live_bun_launch.rs) | `live_bun_uses_project_config_above_global_env_for_rendering_and_injection` 模板和进程都取项目值。`live_bun_empty_env_exit_codes_and_errors` 转换失败保留旧输出，`live_bun_missing_env_and_corrupt_secret_do_not_execute_or_leak` 解密失败保留新渲染 | 模板改验用户值，进程仍取项目值。另验双项目并发和发布后启动失败 |

## 阶段 4 的回归对照

以下是 3.0 的断言入口。上表保留 2.14.2 的行为和当时的测试名。

- F11 对照 `approval_and_shell_lock`。用[真实锁等待](../../../cli/src/lifecycle_plan/prepared/tests.rs)
  验证用户输入、预设源码或持久授权变化使原审批失效。用[跨项目与整批升级](../../../tests/cli_dispatch.rs)
  验证项目变更不影响安装，首个操作前复查其他领域。拉取后重装配见[覆盖层测试](../../../tests/preset_overlay.rs)。
- F12 的 Shell 部分用[历史模板字节](../../../core/src/runtime/launcher/tests.rs)和
  [升级恢复](../../../core/src/runtime/shell_launch.rs)验证兼容性。普通执行与检查不改写旧模板。
  [格式与清单版本](../decisions/0203-shell-launcher-compatibility.md)单独验证，代理仍按降级矩阵验收。
- F20 用[启动器集成测试](../../../tests/live_bun_launch.rs)分别核对共享脚本与子进程。
  阻塞一个项目的合成解密后让另一个项目完成，前者失败不能撤销后者的发布。
  [事务等待测试](../../../core/src/runtime/planner/tests/shell_transactions.rs)另验共享收据变化时发布前停止。
- 用 `stage46_` 回归[运行时目录、领域锁与脚本位置](../decisions/0206-runtime-directory-and-held-locks.md)。
  等锁期间分别换入同名目录、替换已持有的锁文件，核对两套安装的目标和收据。
  解密期间仅改指脚本路径中的别名，即使配置目录不变也应阻止启动。
  重建指向原目录的别名、在原目录中原子刷新脚本应继续成功。

## 阶段 5 的身份回归对照

对照 `relative_identity`，用 `-E 'test(f08_) | test(f14_)'` 检查用户身份、终端确认与拒绝。
[CLI](../../../tests/cli_dispatch.rs) 在两个调用目录放置同名文件，并在确认时增删默认身份。
[Workspace 与 App](../../../tests/workspace_secret_files.rs)、[Bun 启动器](../../../tests/live_bun_launch.rs)
和 [SSH 与 Broker](../../../cli/src/ssh/broker/tests.rs) 的合成后端核对实际身份参数和文件内容。
将临时目录指向镜像时，hybrid 自动选择也不能启动版本探测。[已绑定代理](../decisions/0219-bound-proxy-activation.md)
遇到待审核身份时，即使在终端中也不询问、不探测后端、不启动目标。

## 阶段 5 的定向加密回归对照

对照 `cross_scope` 的两个定向写入，用 [Env CLI 测试](../../../tests/env_configuration.rs)
的 `-E 'test(f09_)'` 核对双向拒绝时零调用、同名值和标准输入的实际字节、收件人参数以及写入位置。
加密期间更改明文来源或收件人时，保留并发编辑和原目标。合成后端只记录 Shine 传入的参数，
不能据此判断真实 GPG 配置是否添加其他收件人。

同一过滤条件下，[Workspace 回归](../../../tests/workspace_secret_files.rs) 核对跨项目普通封存、
文件组和普通缓存首次写入的接收者，以及显式 `--with` 的取值和解密偏好。
[目录别名回归](../../../tests/cli_dispatch.rs) 检查实际所属项目，Unix 还在身份确认时新增项目配置。
同组封存测试在加密、暂存后的 Git 检查和回读期间修改输入，核对已完成文件保留、
过期密文不发布、替换的密文不送入解密后端、未删除的明文保留。
用 `-E 'test(f09_cache_)'` 固定源与工作区字节，只改继承的接收者或后端，核对旧缓存失效、
命中只解密一次、失败不再解密源文件。对普通和混合缓存分别在源解密和缓存加密期间改动输入，
检查并发写入与旧缓存是否保留。

## 阶段 6 的代理降级对照

在仓库根目录运行 [POSIX 启动器矩阵](../../../tests/proxy_protocol.rs)。按上文从可信的
`v2.14.2` 标签独立构建历史程序。下列第二条命令需要用其绝对路径替换示例路径。
当前开发版仍可能与旧版显示相同版本号，不能只靠 `--version` 选择程序。

```sh
cargo test --locked --target-dir target --test proxy_protocol -- --nocapture
SHINE_TEST_V2142=/path/to/old/target/debug/shine cargo test --locked --target-dir target --test proxy_protocol f12_proxy_downgrade_matrix -- --ignored --nocapture
```

每个 CLI 分别交叉执行历史和[新协议](../decisions/0217-proxy-launch-protocol.md)启动器、
历史和新授权。用临时 HOME、合成 GPG 和目标记录调用顺序、注入变量及参数，逐次对比文件内容。
`mixed` 只交换 manifest 代际，`mismatch` 和 `disabled-mismatch` 只改变记录目标。
另将 Windows 启动器使用的 `--config-dir-base64` 直接交给 CLI，核对旧版拒绝和当前版路径还原。
这一步不执行 Windows 脚本。

| CLI 与启动器 | 观察结果 |
|---|---|
| 2.14.2 与旧启动器 | 旧用户规则下忽略新增 `source`、项目 `[proxy].disable` 及 manifest 变化，仍可能解密。旧项目规则能改变映射。新用户规则在配置解析阶段失败 |
| 2.14.2 与新启动器 | 参数解析拒绝 `__launch`，不调用后端和目标 |
| 当前 CLI 与旧启动器 | 只允许通过归属及授权检查的历史透传。拒绝新授权及失配记录 |
| 当前 CLI 与新启动器 | 完整授权按来源策略注入。项目明文优先于用户密文，项目外可继承整组用户值。停用时验证后透传。严格来源缺值、混合或失配均不解密、不启动 |

降级测试还用当前安装命令重绑历史样本，再依次恢复旧启动器、旧记录和旧规则。
只要新用户规则仍在，旧程序就无法通过历史启动器注入。成套恢复后用合成目标验证旧行为。
[进程终止测试](../../../cli/src/env/proxy/publication.rs) 另行覆盖首次安装、模板迁移和重绑，
在写入边界终止持锁进程，再由新进程验证执行判定和显式恢复。

该对照使用 macOS 的真实本地程序、合成安装副本和合成后端。
原生 Windows、Linux 和真实密钥仍需另行验收。禁止仅替换 manifest 或二进制来实施迁移或降级。

### 只核对旧版配置读取与成套恢复

检查[项目停用转换](../decisions/0227-project-disable-migration.md)的配置兼容性时，可单独运行
以下对照。旧版只运行 `state migrate --dry-run`。当前版在隔离副本上执行
`state migrate --convert-project-disables`，将旧项目停用项转入新列表。
整个对照不启动代理或解密后端。

```sh
SHINE_TEST_V2142=/path/to/old/target/debug/shine cargo test --locked --target-dir target --test proxy_protocol f18_old_cli_reads_restored_configuration_without_launching_proxies -- --ignored
```

macOS 上的本地 `v2.14.2` 在项目内外均能预演旧配置。换用新用户授权格式和转换后的项目配置时，
旧版报告全局配置解析失败。成套恢复旧启动器、用户配置、安装记录和项目配置后，旧版再次预演成功。
此项只验证配置读取，启动行为仍以上述分代矩阵为准。

## 阶段 7 的配置写入回归对照

基线脚本保留旧版旁锁观察。当前版本使用[运行时配置锁](../decisions/0223-runtime-configuration-lock.md)。

- [配置写入测试](../../../cli/src/config/write.rs)在持有用户配置锁时写项目，验证超时、换运行时、释放后重试及取消期间的保护。
- [真实 CLI](../../../tests/cli_dispatch.rs)核对项目初始化、旧锁保留和自卸载最终等待。
  [Env 竞争测试](../../../tests/env_configuration.rs)在加密阻塞期间提交其他目标，再让两个旧快照竞争。
- [迁移中断测试](../../../cli/src/state.rs)在删除缓存和各次发布后独立探测配置锁，分别注入错误和退出，再由新进程重试。
  同时保留普通 seal 互斥、代理启动复查、Git 和服务查询期间的锁探针。

## 阶段 8 的升级、恢复与搬迁对照

用可信标签 `v2.14.2`（`bf70cf18`）单独构建旧程序，保留其绝对路径，避免被当前构建覆盖。
在当前源码目录运行[跨平台 CLI 对照](../../../tests/support/state_upgrade.rs)。
先运行常规合成用例。运行第二条命令时，将 `SHINE_TEST_V2142` 设为该平台旧程序的绝对路径。
不要以版本字符串区分两个程序。

```sh
cargo test --locked --target-dir target --all-features --test cli_dispatch state_upgrade::
cargo test --locked --target-dir target --all-features --test cli_dispatch f18_in_place_upgrade_from_v2142 -- --ignored
```

常规用例从合成的旧用户设置开始。历史对照先让真实旧程序将同一目录的用户配置从 schema 1
迁到 2，再放入合成项目、工作区和[中断的 App 文件创建记录](../../../tests/support/app_journal.rs)。
两条路径都保留旧代理停用项。用户改动使恢复受阻时，预演和执行均须保留原状。解除冲突后，
先确认无审批不会恢复，再单独批准恢复，复查四个领域，迁移选定工作区并重试，核对密文来源。
旧程序能预演保留旧规则的配置。当前程序在隔离副本中重绑后，旧程序应报告全局配置解析失败。
换回成套旧运行时后，旧版预演再次成功。项目和工作区在这组读写对照期间保持不变。

| F18 场景 | 复核入口与边界 |
|---|---|
| 01–03、14 检查与维护 | [CLI 检查](../../../tests/runtime_boundaries.rs)覆盖损坏配置、多领域报告、旧服务与缓存。区分探测失败和[恢复检查不完整](../decisions/0225-recovery-evidence.md) |
| 04–08 双日志和私有文件 | [私有文件测试](../../../cli/src/apps/secret_files/tests.rs)与 CLI 对照覆盖私有优先、原指纹密钥、权限和用户编辑。两次恢复分别审批 |
| 09–13 回滚、已提交清理和重试 | [App](../../../core/src/runtime/planner/tests/app_recovery.rs)、[Shell](../../../core/src/runtime/planner/tests/shell_recovery.rs)、[Sys](../../../core/src/runtime/planner/tests/sys.rs)用合成事务区分已提交与未提交部分。CLI 对照验证冲突解除后重新审批 |
| 15–18 迁移、锁和中断 | [迁移测试](../../../cli/src/state.rs)按发布边界中断并重试，[镜像切换](../../../cli/src/git_pull.rs)单独核对用户配置保护。保留[未完成事务依赖](../decisions/0226-migration-recovery-dependencies.md) |
| 19 旧代理与降级 | 上述配置读取对照与[显式停用转换](../decisions/0227-project-disable-migration.md)分开检查。启动及注入行为见[阶段 6 矩阵](#阶段-6-的代理降级对照) |
| 20 缺失来源、替代来源与搬迁 | [Shell 缺来源](../../../core/src/runtime/planner/tests/shell_transactions.rs)与 [App 同名来源](../../../core/src/runtime/app/execution_tests.rs)按原记录判断。搬迁用例先解除旧代理，手动转移一个用户设置，新建绑定并核对启动器指向新目录，旧目录快照保持不变 |

macOS、WSL2 Ubuntu x86_64、Windows x86_64 MSVC 均用本机编译的两代 CLI 对照原地升级和配置读取，
再用当前 CLI 验证手动搬迁。Windows 另核对 CMD 与 PowerShell 伴随文件中的运行时路径。
搬迁用例的私有文件和备份是占位样本，未使用实际凭据。它检查文件保留和启动器内容，
未启动包装器或解密后端。模板、内存主机和隔离文件测试不能替代实际 Shell 启动、
系统服务变更、设备解密、断电或跨版本代理执行矩阵的发布前验证。

## 阶段 0 的证据范围

- 本地重放验证安装、配置、进程和磁盘结果。部分 Rust 测试使用内存主机或模拟 Windows 文件集合。
  不据此推断 Windows 原生替换、真实设备授权或远端服务行为。
- 新格式尚未发布。[降级矩阵](../../shine-3.0-prd.md#降级验证)中的错代样本由文件组合构造，
  没有强杀进程，未模拟权限变化或断电。
- Shell 等锁、普通 seal 和同名 App 的结果各自限于该入口。App 批量升级、
  重新绑定后的开发信任和其他写入口仍须在相应阶段验证，不能由单例推断。
