---
title: 命令参考
sidebar_position: 1
---

# 命令参考

本页对应当前开发版（Next）。使用 `shine <COMMAND> --help` 查看已安装版本支持的选项。完整操作流程
请阅读对应指南；本页只提供便于查找的命令索引。

命令失败信息写入 stderr。设置 `NO_COLOR=1` 可禁用彩色输出。

## 目标名称

在脚本和文档中使用完整目标：

- 应用配置使用 `app/<category>`；
- Shell 预设使用 `shell/<category>` 或 `shell/<category>/<command>`；
- 系统项目使用 `sys/<item>`（`shine info` 支持所有系统项目；`shine upgrade` 仅支持受管系统项目；`shine update <TARGET>`、`shine install` 与 `shine uninstall` 仅支持 `app/` 和 `shell/` 目标）。

当 App 与 Shell 类别名称不会混淆时，也可以省略类型。单独的 Shell 命令名只用于查看信息。向 `shine upgrade` 传入 `app/<category>/<file>` 或 `shell/<category>/<command>` 时，会升级整个已安装类别。

目标名称按原值匹配。名称包含首尾空白时，请用引号完整引用；Shine 不会去掉这些空白。
完全由空白组成的目标会被拒绝。

```bash
shine list --available
shine info app/starship
shine install app/starship --dry-run
shine install app/starship
shine update
shine upgrade app/starship
```

## 顶层命令

| 命令 | 用途 |
| --- | --- |
| `shine init [--yes]` | 为当前项目创建 `shine.config.toml` |
| `shine list [--available [KIND]]` | 查看已安装资源或浏览 `app`、`shell`、`sys` 目录 |
| `shine info <TARGET> [--diff] [--verbose] [--run-generators]` | 查看可用或已安装目标的详情 |
| `shine install <TARGET> [--dry-run] [--replace-managed] [--yes] [--verbose]` | 安装或修复 App 或 Shell 目标。使用 `--dry-run` 预览所选文件或链接。 |
| `shine uninstall <TARGET> [--dry-run] [--force] [--yes] [--verbose]` | 卸载 App 或 Shell 目标（`--force` 仅适用于 App 目标） |
| `shine update [TARGET]` | 检查受管内容与 Shine 版本，不应用改动（目标仅限已安装的 `app/` 或 `shell/`） |
| `shine upgrade [TARGET]` | 应用全部或指定的受管更新（目标支持 `app/`、`shell/` 或受管 `sys/<item>`） |
| `shine shell ...` / `shine app ...` / `shine sys ...` | 使用资源类型专属操作 |
| `shine preset ...` | 创建、校验和管理预设来源 |
| `shine env ...` | 管理变量、工作区环境、透明命令包装和密钥 |
| `shine ssh ...` / `shine local ...` | 建立 SSH 会话与传输文件 |
| `shine task ...` / `shine run <NAME>` | 保存和运行个人命令 |
| `shine self ...` | 安装或升级 Shine 程序 |
| `shine state migrate` | 预览或应用受支持的旧状态迁移 |
| `shine state check` | 检查维护事项和中断的操作，不执行修复 |
| `shine clear serve` | 停止并移除已退役的 HTTP 用户服务注册 |
| `shine trust ...` | 审阅外部预设代码的目标级信任 |
| `shine completions ...` | 生成或安装 Shell 补全 |
| `shine theme sync` | 输出终端主题环境变量 |

所有命令都接受全局选项 `--config-dir <PATH>`。

目标名称含空格或 shell 特殊字符时，请加引号。名称以 `-` 开头时，将选项放在 `--` 前、
名称放在其后，例如 `shine app uninstall --dry-run -- -demo`。
终端建议的命令在 Unix 上使用 POSIX shell 语法，在 Windows 上使用 PowerShell 语法。

确认变更前，请审阅受影响的文件、权限、代码来源和执行步骤。添加 `--verbose` 查看详情；
升级时可同时添加 `--full-plan`，包括未变化的项目。审阅后相关文件或设置发生变化时，
请重新审阅计划。

交互确认可以仅授权本次列出的外部代码，不保存长期信任。通过自动化或 `--yes` 执行外部代码时，
必须已有信任授权。
`--yes` 只跳过提示，不跳过权限和执行检查，也不能与 `--dry-run` 同时使用。预设脚本没有沙箱隔离。

## Shell 预设

```text
shine shell list
shine shell info <CATEGORY|COMMAND|CATEGORY/COMMAND>
shine shell install [<CATEGORY>|<CATEGORY>/<COMMAND>] [--dry-run] [--replace-managed] [--yes] [--verbose]
shine shell recover [--yes] [--verbose]
shine shell uninstall [<CATEGORY>|<CATEGORY>/<COMMAND>] [--dry-run] [--yes] [--verbose]
```

- 使用 `--dry-run` 预览安装或卸载。
- `shell install --dry-run` 只列出链接候选，并非安全计划；它不评估归属冲突、
  `--replace-managed` 的替换效果、信任、权限或 profile 变更，`--verbose` 也不会扩展该预览。
  去掉 `--dry-run` 后，可在批准前审查计划。
- `shell list` 展示当前可用预设，包括 overlay 新增的命令和覆盖后的描述。
- `--replace-managed` 可能覆盖安装后被修改的受管内容，请先运行 `shine info <TARGET> --diff`。
- 如果 Shine 报告操作曾被中断，请运行 `shine shell recover`。发生过变化的文件会保留，可能需要人工处理。
- Shell 卸载遇到归属冲突时，会列出未删除的启动器路径。Shell 没有 `--force` 覆盖选项；
  请先检查这些文件，再决定是否移动或删除。冲突文件可能在安装记录清理后仍保留，输出会明确说明。

参见 [管理 Shell 预设](../guides/shell-presets.md)。

## 应用预设

```text
shine app list
shine app info <CATEGORY> [--run-generators] [--diff]
shine app install [CATEGORY] [--dry-run] [--replace-managed] [--yes] [--verbose]
shine app refresh <CATEGORY> [FILE] [--force] [--yes] [--verbose]
shine app recover [--yes] [--verbose]
shine app uninstall [CATEGORY] [--force] [--dry-run] [--yes] [--verbose]
shine app artifact apply <APP_ID> [--yes] [--verbose]
shine app artifact remove <APP_ID> [--yes] [--verbose]
```

- `app info` 和 `update` 只有在传入 `--run-generators` 时才会运行生成器。
- `app refresh` 显式刷新生成文件；`--force` 允许替换用户修改过的受管目标。目标必须已由
  该类别下的同一个源文件管理；`--force` 不能接管其他来源的目标。
  汇总会区分 `user-modified (kept)`（用户修改已保留）和执行失败；两者都会使刷新结果为未完成，
  并返回非零退出码，其他选中的文件仍可能刷新成功。
- `app uninstall --force` 可能删除用户修改过的受管内容，务必先使用 `--dry-run` 预览。
- App 操作中断并阻塞后续变更时，使用 `shine app recover`。

参见 [管理应用配置](../guides/app-presets.md)。

预设来源消失后，已安装的 App 文件仍会保留。先用
`shine app uninstall <OLD_CATEGORY> --dry-run` 预览，再去掉 `--dry-run` 执行卸载。
类别名称冲突时，使用 `app/` 或 `shell/` 前缀。

卸载默认保留用户修改过的文件，删除未修改的受管文件并恢复可用备份；JSON 合并卸载只移除
受管键。`--force` 允许删除本地修改。安装记录无法确认原脚本时，卸载会跳过产物清理脚本。请先核对外部资源，再决定是否执行 `shine app artifact remove <CATEGORY>`。
恢复与清理细节见 App 指南。

App 或 Shell 卸载未完成时，即使部分删除已成功，也会返回非零退出码；已完成的删除不会撤销。
请检查剩余冲突后再重试。`--dry-run` 成功只代表预览完成，不代表所有资源都可以删除。

## 状态、更新、信任与补全

```text
shine list [--available [<app|shell|sys>]]
shine info <TARGET> [--diff] [--verbose] [--run-generators]
shine update [TARGET] [--pull] [--diff] [--verbose] [--refresh-release] [--run-generators]
shine upgrade [TARGET] [--pull] [--verbose] [--full-plan] [--prune-stale] [--review-keys | --yes]
shine state migrate [--workspace <FILE>] [--convert-project-disables] [--dry-run]
shine state check
shine trust inspect <preset|app/CATEGORY|shell/CATEGORY/COMMAND|sys/ITEM|sys/profile/OS>
shine trust grant <preset|app/CATEGORY|shell/CATEGORY/COMMAND|sys/ITEM|sys/profile/OS> [--development] [--yes]
shine trust list [--verbose]
shine trust revoke <preset|app/CATEGORY|shell/CATEGORY/COMMAND|sys/ITEM|sys/profile/OS>
shine completions install
shine completions <bash|zsh|powershell>
```

动态补全会列出当前预设来源及其生效 overlay 中的候选。
按 Tab 补全不会执行预设代码或授予信任。

`info` 查看文件但不修复它们。`state migrate --dry-run` 预览受支持的旧状态迁移。
默认检查全局配置、项目配置以及最近的 `shine.workspace.toml`。要选择其他工作区文件，
请在预览和执行时传入相同的 `--workspace <FILE>`。如果配置文件校验失败，请修正该文件后重试。

即使运行时 schema 已是最新，也请核对有关已忽略的项目设置、age 身份和命令包装器的提示。
迁移默认保留旧项目包装器规则。只有在[检查包装器兼容性并完成备份](../guides/environment.md#为固定凭据变量安装透明代理)后，
才可使用 `--convert-project-disables`。

如果有未完成的 App、Shell 或 Sys 操作，迁移会在修改项目或工作区文件前停止。
仅更新运行时的迁移，在 Shine 能确认恢复所需文件不受影响时可以继续。
如果提示需要先恢复，请在同一运行时执行 `shine state check`，按提示完成恢复后再预览迁移。
请保留所有事务日志和备份。

迁移中断时，已完成的修改会保留。请在原目录中选择同一工作区，重新运行
`shine state migrate --dry-run`。核对剩余改动后，去掉 `--dry-run` 再次执行。

版本检查失败时，`update` 仍会报告配置更新。恢复连接后，可用 `shine update --refresh-release`
重试版本检查；该选项不能与目标名称同时使用。

`update` 默认不执行生成器；添加 `--run-generators` 可求值并检查生成结果。完全来自内置预设的
类别无需额外授权；类别中含外部或 overlay 文件时，需要匹配的信任授权。请先审阅报告的来源再授权。

评估失败或未完成时，无法据此确认已安装内容是最新的。即使只检查一个文件，同一 App 类别中
其他生成器失败也可能使命令返回退出码 1。使用 `--verbose` 查看诊断，或通过 `preset lint`
[检查预设源码](../guides/author-presets.md#执行前检查-app-代码)。

外部 Shell 预设使用 `snapshot` 模式时，`update --diff` 也会显示类别共享文件的变化。
`content: unchanged` 仅说明命令脚本未变，不代表辅助文件或元数据无需更新。
`update <TARGET>` 默认显示这些详情。差异用于审阅，不能直接作为补丁；仅换行格式变化也可能需要更新。

`update --verbose` 也会列出暂无更新的受管系统配置。`up-to-date (recorded)` 表示期望配置与
Shine 的安装记录一致，并非实时系统检查。请处理来源缺失或生成器未检查等提示，再判断是否全部为最新。

已安装的 App 类别或文件从预设来源中消失后，`update --verbose` 仍会报告保留的文件，并提供
卸载预览命令；检查本身不会删除它们。

`update` 只检查、不应用改动。`upgrade` 在需要修改时请求批准；没有待处理工作或未解决的检查时，
报告 `Nothing to upgrade.`。使用 `--yes` 前请先审阅计划。

即使 Shell 命令的源文件未变，配置或 Shell 集成仍可能需要更新。例如，修改模板变量后，
计划中可能出现 `Update rendered output`，表示 Shine 将更新由模板生成的脚本。

| 选项 | 作用 |
| --- | --- |
| `--pull` | 检查或升级前，先更新符合条件的 Git 预设来源 |
| `--review-keys` | 在终端重新选择所选 App 预设仍声明的个人 JSON 键，已是最新状态时也可使用。与 `--yes` 分开使用。 |
| `--prune-stale` | 允许删除预设中已不存在且未被修改的受管 App 文件 |
| `trust grant --development` | 授权所显示本地来源中未来的代码修改 |

Shell live 部署需要开发信任。授权仅覆盖批准的目标、能力及来源目录与来源层，不代表持续审阅
未来代码。使用 `trust list` 查看授权，添加 `--verbose` 查看详情；查看列表不会续授信任。
`shine trust inspect/grant/revoke` 接受 `preset`、`app/CATEGORY`、`shell/CATEGORY/COMMAND`、`sys/ITEM` 或 `sys/profile/OS`（其中 `OS` 为 `macos`、`ubuntu`、`arch` 或 `windows`，**不是** `linux`）。

详见[外部代码授权](../guides/custom-presets.md#授权外部代码)与[能力声明](../guides/author-presets.md#声明权限)。

来源缺失、用户修改、命令入口冲突、缺少必需输入或管理员授权，以及外部代码尚未信任时，
请按报告的提示处理；这些情况不会授予覆盖文件的权限。

## 系统预设

```text
shine sys list [--all]
shine sys info <ITEM>
shine sys status
shine sys recover [--yes] [--verbose]
shine sys init [--dry-run] [--force-profile] [--yes] [--verbose]
shine sys bootstrap [ITEM]... [--item <ITEM>]... [--preset <PROFILE>] \
  [--dry-run] [--force-profile] [--proxy] [--yes] [--verbose]
shine sys profile enable <ITEM> [--dry-run] [--yes] [--verbose]
shine sys profile disable <ITEM> [--dry-run] [--yes] [--verbose]
shine sys apply [ITEM] [--dry-run] [--yes] [--verbose]
shine sys uninstall <ITEM> [--dry-run] [--yes] [--verbose]
```

| 子命令 | 用途 |
| --- | --- |
| `sys list [--all]` / `sys info <ITEM>` | 浏览可用项目（默认按当前 Shell 筛选，`--all` 显示全部）并查看前置条件 |
| `sys status` | 查看每个系统项目最近一次保存的执行结果 |
| `sys init` | 安装或刷新 Shine 的 Shell 启动入口，不安装软件 |
| `sys bootstrap` | 安装选定的开发工具（可加 `--proxy` 走 Shine HTTP 代理）并启用 Shell 集成 |
| `sys profile enable` / `disable` | 开启或关闭某个工具的 Shine 受管 Shell 集成，不卸载软件 |
| `sys apply` / `uninstall` | 应用或移除可撤销的受管系统设置（如 `split-dns`） |
| `sys recover` | 恢复或回滚中断的受管系统操作 |

`sys init` 首次应用或更新当前系统预设的启动配置，保留已有的软件集成，不安装软件。

`sys list` 按当前 Shell 筛选安装项目；`sys list --all` 显示完整目录及 Shell 集成范围，
将其他操作系统标记为 `catalog only`（仅供浏览），只为当前系统显示 apply 提示。
`sys info`、`bootstrap`、`apply` 和 `uninstall` 始终按当前系统查找项目；其他系统存在同名项目时
也不会切换查找范围。

使用 `bootstrap` 确保选中的软件和 Shell 集成存在；使用 `apply` 与 `uninstall` 管理可撤销的系统配置。
这些操作可能在计划获批后请求管理员权限。`init` 与 `bootstrap` 的 `--force-profile` 会备份并替换
生成的配置文件，请先用 `--dry-run` 预览。

应用或删除系统配置前，可用 `--dry-run` 预览变更。它不能与 `--yes` 同时使用。
`--yes` 用于非交互确认，只跳过提示，不会跳过计划展示、权限检查或执行前复核。
交互确认可以仅授权本次列出的外部代码，不保存长期信任；使用 `--yes` 执行外部代码前，
必须已有相应的[信任授权](../guides/custom-presets.md)。

`bootstrap` 的位置参数按输入顺序选择项目，并忽略重复项；也可以重复使用 `--item`，例如
`shine sys bootstrap --item rust --item mise --yes`。位置参数、`--item` 和 `--preset` 不能组合。
非交互环境下，未指定项目或配置组合时使用预设的默认配置组合。交互候选、命名组合和默认组合
会排除已声明集成但均不匹配当前 Shell 的项目；未声明集成的项目仍可选择。
显式 ID 和 `--item` 跳过此筛选。有效选择经过筛选后为空时，正常结束，不安装任何项目。
项目 ID 以 `-` 开头时，将选项放在 `--` 前、名称放在其后，例如
`shine sys apply --dry-run -- -custom`。

对于受管系统配置，`shine update` 对比期望配置与安装记录，`shine upgrade` 还会检查实际系统资源。
Windows 的 split-DNS 配置与记录和期望配置一致时，无需更新或管理员权限。
若只想升级 Shell 预设，可使用 `shine upgrade shell/<CATEGORY>`。

参见 [初始化与管理系统](../guides/system-init.md)。

## 预设创作与来源

```text
shine preset new <app|shell|sys> [--unrestricted] [--force]
shine preset schema [--format <text|json>]
shine preset validate [PATH] [--format <text|json>]
shine preset lint [PATH] [--format <text|json>] [--deny-warnings]
shine preset plan [CATEGORY] --platform <macos|linux|windows> [--format <text|json>]
shine preset test [CATEGORY] [--format <text|json>]
shine preset pack [CATEGORY] --output <FILE> [--force] [--format <text|json>]
shine preset migrate [PATH] [--dry-run] [--yes] [--format <text|json>]
shine preset export [DIR] [--force]
shine preset copy <app|shell|sys>/<NAME> [--force]
shine preset link <PATH> [--create] [--live]
shine preset unlink
shine preset overlay link (<PATH> [--create] | --git <URL> [--branch <BRANCH>])
shine preset overlay info
shine preset overlay unlink
shine preset pull
```

| 子命令 | 用途 |
| --- | --- |
| `preset copy <KIND>/<NAME>` | 复制单个内置类别到当前目录，便于在 overlay 中定制 |
| `preset export [DIR]` | 导出全部内置预设及当前 overlay 覆盖，生成完整外部预设目录 |
| `preset link <PATH>` / `unlink` | 关联或取消关联完整外部预设目录（`--live` 启用 Shell 开发实时模式） |
| `preset overlay link` / `info` / `unlink` | 关联、查看或取消本地或 Shine 管理的 Git overlay 目录 |
| `preset pull` | 拉取更新符合条件的 Git 预设来源与 overlay |
| `preset new` / `validate` / `lint` / `plan` / `test` | 创建脚手架、检查元数据与脚本、模拟平台计划、运行预设测试（不实际安装） |
| `preset pack` / `schema` / `migrate` | 打包类别归档、查看 JSON 报告格式定义、迁移旧版元数据 |

预设链接、解除链接、查看和拉取始终使用用户配置。`preset unlink` 保留源文件。
如果仍在使用外部目录，请检查 `SHINE_PRESETS` 和 `SHINE_CONFIG_DIR`。
发布预设前使用 `validate`、`lint`、`plan` 和 `test`，这些命令检查预设但不会安装它。
先用 `migrate --dry-run` 预览元数据变更，审阅并确认后再应用。Git 管理的 overlay 应在上游
checkout 中迁移、验证并提交，推送后在各使用设备上运行 `shine preset pull`。

`--unrestricted` 会为新模板添加可选的作者说明，但不会隔离脚本执行，也不会授予信任或执行权限。

参见[用 Overlay 自定义预设](../guides/custom-presets.md)、[编写与发布预设](../guides/author-presets.md)与
[将系统预设迁移到 v2](../guides/sys-preset-v2-migration.md)。

## 环境变量与密钥

```text
shine env list [--reveal]
shine env set <KEY> <VALUE> [--global|--project|--overlay] [--env-file]
shine env get <KEY>
shine env explain <KEY> [--reveal]
shine env delete <KEY> [--global|--project|--overlay] [--env-file]
shine env run [--workspace <FILE>] [--mode <MODE>] [--with <KEY[=ALIAS]>]... [--secret-broker] -- <COMMAND>...
shine env run [--workspace <FILE>] [--mode <MODE>] (--file-group <NAME>)... [--dry-run] [--with <KEY[=ALIAS]>]... -- <COMMAND>...
shine env run --no-workspace [--with <KEY[=ALIAS]>]... [--secret-broker [--secret <KEY[=ALIAS]>]...] -- <COMMAND>...
shine env broker describe [--workspace <FILE>] --mode <MODE> \
  ((--release <KEY>)... | --release-all-declared) -- <COMMAND>...
shine env broker describe [--workspace <FILE>] --mode <MODE> (--file-group <NAME>)... \
  [--app <CATEGORY>] [--operation <install|upgrade|export>]
shine env broker policy <add|update|diff|list|info|remove> [OPTIONS]
shine env workspace init --from-dotenv [--mode <MODE>]... [--secret <KEY>]... [--force] [--dry-run]
shine env workspace export --format dotenv [--workspace <FILE>] --mode <MODE> \
  --output <FILE> [--include-secrets] [--force] [--dry-run]
shine env workspace export --format files [--workspace <FILE>] --mode <MODE> \
  (--file-group <NAME>)... [--secret-broker] [--dry-run]
shine env proxy install <COMMAND> (--with <KEY[=ALIAS]>)... [--source inherit|project] [--expect-target <PATH>]
shine env proxy list
shine env proxy uninstall <COMMAND>
shine env proxy enable <COMMAND> [--project]
shine env proxy disable <COMMAND> [--project]
shine env secret encrypt [--backend <gpg|age>] [-r|--recipient <RECIPIENT>]... \
  [--from <KEY>] [--set <KEY>] [--global|--project|--overlay] [--env-file]
shine env secret decrypt <KEY>
shine env secret export <KEY> [--as <ALIAS>]
shine env secret seal [FILE] [--workspace <FILE>] [--backend <gpg|age|hybrid>] [-r|--recipient <RECIPIENT>]...
shine env secret seal (--file-group <NAME>)... [--workspace <FILE>] [--mode <MODE>] \
  [--backend <gpg|age|hybrid>] [-r|--recipient <RECIPIENT>]... [--remove-plaintext] [--dry-run]
shine env secret identity init [--touch-id] [--access-control <POLICY>] [-o <PATH>] [--force]
shine env secret identity init --phone [--recipient-type <tag|phone>] \
  [--label <LABEL>] [--transport <auto|adb|qr>] [--adb-serial <SERIAL>]
shine env secret identity list
```

| 子命令组 | 用途 |
| --- | --- |
| `env list` / `get` / `explain` / `set` / `delete` | 查看、追踪覆盖来源（`explain`）、写入或删除 `[env]` / `shine.env.toml` 变量 |
| `env run` | 仅向单次命令注入指定变量、工作区密钥或临时密钥文件（`--dry-run` 须配合 `--file-group`；`--secret` 须同时指定 `--no-workspace` 与 `--secret-broker`） |
| `env broker describe` / `policy` | 查看 SSH Secret Broker 请求元数据，或管理本地 Broker 授权策略 |
| `env proxy install` / `enable` / `disable` / `list` / `uninstall` | 管理自动注入变量的命令包装器。旧规则需要重绑 |
| `env workspace init` / `export` | 从 `.env` 导入创建工作区，或将工作区导出为 `.env` / 解密文件 |
| `env secret encrypt` / `decrypt` / `export` | 加密单个变量、输出解密值或生成 Shell 导出语句 |
| `env secret seal` | 封存工作区中待加密的变量或加密文件组 |
| `env secret identity init` / `list` | 创建（普通、Touch ID 或实验性手机）及查看本机 age 身份 |

范围参数互斥；省略时选择当前项目，否则全局。`--env-file` 选择该范围的 `shine.env.toml`；
`--overlay` 只允许手动目录。变量被更高优先级来源覆盖时，请明确选择要修改的位置，并在完成后
核对生效来源。`set`、`delete` 与 `secret encrypt` 不再支持旧的 `--force`，请改用范围与文件参数。

`env explain --reveal`、`env list --reveal`、`env get`、`env secret decrypt`、带 `--include-secrets` 的导出，以及 `env run`
启动的子进程都可能接触明文。只在可信终端运行，也不要把密钥直接写入命令参数或文档。

Broker 策略命令及完整远程流程见[SSH 密钥授权（Secret Broker）](../guides/ssh-secret-broker.md)。
本地变量与命令包装器见[管理环境变量与命令包装器](../guides/environment.md)；工作区加密、GPG/age/Touch ID
与混合加密后端见[加密密钥与项目工作区](../guides/secrets-and-workspaces.md)。

文件组的配置、封存、持久导出、临时执行和清理边界见[临时密钥文件](../guides/secrets-and-workspaces.md#workspace-secret-files)。

## 任务与主题

```text
shine task save <NAME> [--force] [--cwd <PATH>] -- <COMMAND>...
shine task run <NAME> [-- EXTRA_ARGS...]
shine task list
shine task info <NAME>
shine task delete <NAME>
shine run <NAME> [-- EXTRA_ARGS...]

shine theme sync [--auto] [--quiet]
```

任务会运行保存的命令，并可使用保存的工作目录。

参见[常用任务](../guides/tasks-and-serve.md)和
[同步终端主题](../guides/terminal-theme-sync.md)。

## SSH 与文件传输

```text
shine ssh [--remote-shell <posix|windows>] [--with <KEY[=ALIAS]>]... \
  [--with-secret <KEY[=ALIAS]>]... [SSH_ARGS]... <HOST> [COMMAND]
shine ssh --secret-broker [--allow-secret <KEY[=ALIAS]>]... \
  [--secret-broker-policy <FILE>]... [--trust-remote-session] <HOST>
shine ssh --secret-broker-inspect <HOST>
shine ssh --secret-broker-enroll --trust-remote-metadata [--update-policy <NAME>] <HOST>
shine local download <REMOTE_SOURCE> [LOCAL_DESTINATION] [--force] [--dry-run] [--scp]
shine local upload <LOCAL_SOURCE> [REMOTE_DESTINATION] [--force] [--dry-run] [--scp]
shine local status
```

将转发与 Broker 选项写在 SSH 目标之前。直接转发密钥会让远端会话接触明文。
文件传输和 Broker 仅适用于 macOS/Linux（POSIX）远端，覆盖文件前请用 `--dry-run` 预览。
Windows 发起端无法进行 [Broker 交互确认和展示](../guides/ssh-secret-broker.md#broker-client)。

参见[SSH 会话与文件传输](../guides/ssh-transfer.md)与[SSH 密钥授权（Secret Broker）](../guides/ssh-secret-broker.md)。

## 安装和升级 Shine

```text
shine self install [--dest <PATH>]
shine self upgrade [--channel <stable|preview>]
shine self uninstall [--dry-run | --yes]
```

`stable` 跟随正式发布，`preview` 跟随会被持续替换的预览构建。
在 Unix 上，不带 `--dest` 运行 `shine self install` 默认安装到 `/usr/local/bin/shine`（可能需要 `sudo`），与默认安装到 `~/.local/bin/shine` 的 `install.sh` 不同。参见
[安装与升级](../installation.md)。

## 清理

### 维护提醒

Shine 可在普通交互式使用时提醒维护事项。检查不会删除服务或文件。
需要立即检查时，包括脚本调用或配置无法加载时，可运行：

```bash
shine state check
```

非交互调用会跳过自动提醒，部分提醒可能在后续调用时出现。
只有显式检查才会报告所选运行时的恢复记录。检查会更新维护缓存，保留安装和恢复文件原状。
若检查时用 `--config-dir` 或 `SHINE_CONFIG_DIR` 指定了运行时，恢复和复查时请沿用同一目录。

进程退出后仍可能留下事务日志。看到 `ready for review` 或 `recovery blocked` 时，
请用 `shine app recover`、`shine shell recover` 或 `shine sys recover` 审阅相应计划。
处理冲突时请保留相关文件。若同时存在两份 App 日志，先处理私有文件，再运行
`shine state check` 复查。每次恢复都需要单独批准。

在脚本中，退出码 0 仍可能表示恢复受阻，或某项旧服务探测失败。若有恢复检查未完成，
命令会报告其他检查结果并以退出码 1 结束。请按对应提示处理后重试。
不要删除事务日志，也不要用新密钥替代丢失的 App 指纹密钥。

### 移除旧 HTTP 服务

```bash
shine clear serve
```

`clear` 必须指定目标；单独运行不会清理所有内容。`clear serve` 会停止并移除旧版用户服务，
无需加载 Shine 配置，也不会删除已发布的文件。成功后重复清理也是安全的；系统服务管理器
报错时会报告失败。整个 `shine serve` 命令已移除。参见
[升级与迁移](../guides/upgrading.md#清理旧版本的本地-http-服务)。

版本化运行时状态迁移仍使用 `shine state migrate`。
