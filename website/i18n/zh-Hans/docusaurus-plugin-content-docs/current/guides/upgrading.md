---
title: 升级与迁移
sidebar_position: 13
slug: /upgrading
---

# 升级与迁移

升级前运行 `shine --version` 确认当前版本，并阅读所有适用于来源版本和所用功能的事项。
跨版本升级时，这些要求累积适用；以下分组不表示需要逐个安装中间版本。
根据下列适用事项准备好配置或脚本变更，再按[安装与升级](../installation.md#升级-shine)更新程序。

从 **1.x** 升级时，还需阅读[从 Shine 1.x 升级](./upgrade-to-2.md)。

本页只记录需要提前准备或人工迁移的事项；新增功能与修复列表见
[版本说明](https://github.com/biulight/shine/releases)。

## RC.2 的 macOS Zsh 登录集成 {#macos-zsh-login}

**先升级 Shine，再更新外部预设。** 即使声明了 `version = 2`，只要 `sys/macos` 预设包含
`phase = "login"`，RC.1 和 2.14.2 都无法读取。多台机器共用预设时，请为尚未升级的机器
保留旧版预设。内置预设随程序一起更新。

从 2.x 升级时，请完成下方的[原地升级步骤](#upgrade-to-shine-3)。从 RC.1 升级时，先备份运行时、外部预设、`~/.zprofile` 和 `~/.zshrc`，再[安装 RC.2](../installation.md#choose-release)。
切换预设前用 `shine --version` 核对版本。

从 RC.1 或运行时 schema 为 2 的预览版升级时，每个运行时执行一次 `shine state migrate`。
从 2.x 升级时，下方同一步骤已包含此操作。Shine 原地迁移已有的 Sys 启动入口，保持停用状态，不改其他运行时的文件。
若生成脚本有个人修改，Shine 会在替换前显示备份位置。即使迁移中断也请记下路径。迁移完成后旧修改不再生效，请把需要的内容迁到 Overlay 或 Shine 管理块之外。
保留原有冲突副本供核对。运行时 schema 3 是降级边界，请成套还原匹配的运行时、预设、启动文件原件和恢复材料。
仅修改版本号不能恢复旧状态。

如果已启用 Homebrew 集成，打开新的 Zsh 登录 Shell，运行 `brew --prefix` 核对安装路径。如果同时安装了 Apple Silicon 和 Intel
两套 Homebrew，尤其要检查这一点，因为基础配置现在会保留两者在原有搜索路径中的先后顺序。

退回 RC.1 或 2.x 前，先用写入变更的版本完成恢复，再一并还原配套的预设和启动文件。
旧版无法识别 Shine 在 `~/.zprofile` 中添加的登录入口。退回 2.x 时，还需按[完整降级步骤](#downgrade-to-shine-2)成套还原。

## 从 2.x 原地升级到 3.0 {#upgrade-to-shine-3}

**升级时沿用原来的运行时目录。** 如需[搬迁目录](#move-runtime)，请在升级成功后单独进行。
停止所有正在写入配置的旧版 Shine 进程，暂停依赖 Shine 命令包装器的自动化任务。如果还有机器需要用
Shine 2.14.2 读取同一份用户配置，请暂缓升级：旧版本无法读取新版命令包装器授权或新版 Shell 安装记录。

保留配套的 2.x 程序，私密备份整个运行时目录、相关项目配置、环境变量文件和工作区定义。
同时备份 Shell 启动文件、运行时目录外的已安装文件及其原始备份。
确认能按原路径还原这些文件，并保留所有者、权限和符号链接。无法核实备份时，请暂缓升级。


**运行旧脚本前先检查命令包装器安装命令。** Shine 3.0 不再接受 `shine env proxy install --project`。
直接删掉 `--project` 会改为用户级授权。`--source project` 只限制取值来源，任何能提供
全部映射值的项目都可能符合条件。请暂停这类脚本，到第 5 步再选择执行方式。

如需试用 3.0 候选发布版（RC），请在完成上述检查后[安装指定版本](../installation.md#choose-release)。
稳定版更新不会提供 RC。继续前请用 `shine --version` 确认版本。

1. 在 3.0 中沿用同一个运行时目录。外部预设或 Overlay 用过 `managed-file` 时，请[检查旧文件](./system-init.md#legacy-sys-files)。已完成的安装记录不影响迁移。
2. 运行 `shine state migrate`，或先加 `--dry-run` 预览。两者都会检查中断的操作。若迁移受阻，请保留现场，用当前版本在同一运行时按提示[完成恢复](../reference/commands.md#维护提醒)，再重试迁移。
   在每个受影响的项目中重复迁移。除用户配置外，默认只选择最近的项目和工作区。
   要处理另一个工作区，预览和执行时都传入相同的 `--workspace <FILE>`。
   转换接收者不会改写已有密文，请保留解密所需的身份。中断时已完成的变更会保留，
   请回到同一目录，选择相同工作区重新预览。
   在核实旧锁文件归属并停止所有旧版写入进程之前，请保留这些锁文件。
3. 核对用户预设来源和旧脚本。项目里的预设路径、overlay、Shell 模式和安装目标已被忽略。
   `shine preset link` 和 `shine preset unlink` 会修改用户设置。Live 来源缺失时，恢复原来源，
   或依据安装记录审阅卸载计划。同名新来源无法接管旧安装。
4. 用 `shine env explain KEY` 查看变量来源，密文还要用 `shine env explain KEY_SECRET` 核对。
   原先由项目 overlay 提供的值应在项目中补齐。
   以运行时目录为基准核对 age 身份的相对路径，确认用户配置中的绝对路径后再移除旧项目覆盖。
5. 只需执行一次时，先核对来源，再用
   `shine env run --no-workspace --with KEY -- /verified/path/to/tool`。
   请换成实际变量名和真实程序的绝对路径。此时用户密文仍可能优先于项目明文。
   需要自动注入时，先核实 PATH 找到的真实程序和全部映射，
   再[安装或重新绑定命令包装器](./environment.md#为固定凭据变量安装透明代理)。
   映射的目标变量不得为 `SHINE_CONFIG_DIR` 或 `SHINE_PRESETS`，包括通过别名指定的目标。
   在 Windows 上，大小写不同的同名变量也受此限制。

   重新绑定后，回到原项目运行 `shine env proxy list`。即使命令在项目外可用，
   [项目配置](../reference/configuration.md#项目配置)中仍然启用的旧规则或重复条目也可能阻止命令执行。

   重新绑定会保留用户级包装器规则的停用状态；常规迁移默认保留旧项目的停用限制。
   只要还有机器用 2.x 读取此项目，就应保留这些旧限制。等所有机器都停止用 2.x 读取后，
   先核实包装器绑定状态；如需将旧项目停用规则转换为 3.0 格式，再单独运行一次预览与迁移，
   两次命令都加上 `--convert-project-disables`。
6. 运行 `shine update`，审阅变更后再升级已安装的类别。如果 Shell 启动器仍指向其他目录，
   请审阅对应类别的升级计划。
   重新打开终端，核对常用命令、解密和已安装文件，确认正常后再恢复自动化任务。

## 降级到 2.x {#downgrade-to-shine-2}

Shine 2.14.2 会忽略 3.0 新的项目停用列表。只还原旧程序和旧运行时，可能让已停用命令包装器的项目
重新注入凭据。替换任何文件前，先找到配套的程序和[完整备份](#upgrade-to-shine-3)。
如有缺失，请停止降级并保持自动化任务暂停。

1. 暂停自动化任务并停止写入进程。用新版完成待恢复的操作。将备份后新增的数据和修改单独私密保存。
2. 将配套的 2.x 程序和整套备份还原到原路径。还原范围包括运行时及其启动器和安装记录，
   备份中的项目配置、环境变量文件和工作区定义，以及运行时外的启动文件、已安装文件及其原始备份。
   启动 Shine 前核对所有者、权限和符号链接。
3. 打开新终端，核对程序和启动器路径、已安装文件、工作区配置及各项目的命令包装器停用项，
   再使用凭据或恢复自动化任务。

## 将运行时搬到另一个目录 {#move-runtime}

修改 `--config-dir` 会选中另一套运行时，已有启动器仍可能指向旧目录。
先确认原安装工作正常，再开始搬迁。

若已接入 Sys，请在旧运行时运行 `shine sys detach`。新运行时就绪后，用 `shine sys refresh` 重新接入。

1. 在旧运行时检查并完成恢复。私密备份整个目录、受影响的启动文件、已安装文件及其备份，
   确认副本保留了所有者和权限。对需要重建的安装，使用相应的 App、Shell、Sys 或命令包装器
   卸载命令。遇到归属或备份冲突时先停止。仅搬迁目录时不要使用
   `shine self uninstall`，它还会影响程序和共享启动文件。
2. 只私密迁移已核对的用户设置、Env 数据、任务和身份。检查绝对路径、相对路径、任务工作目录、
   信任和 Broker 授权。旧安装记录、备份、恢复日志、App 私有记录和指纹密钥应成套保留。
   不要复制锁、渲染缓存或启动器。
3. 重装 Shell 命令前，逐一检查启动文件。卸载后，`# >>> shine >>>` 和 `# <<< shine <<<`
   之间的配置块可能仍会加载旧目录的 Shell 配置，Shine 会拒绝覆盖。确认该块属于已经停用的
   旧运行时且不含个人修改后，仅移除该块及两行标记。无法确认时保留原文并停止搬迁。
4. 显式选择新目录。若未另选来源，自定义运行时使用自己目录下的 `presets/`。
   核对预设来源，重新同步 Shine 管理的 overlay，审阅后重建安装和命令包装器。
5. 更新 PATH 并打开新终端。运行 `shine state check` 和 `shine update` 时，继续用 `--config-dir`
   或 `SHINE_CONFIG_DIR` 指定新运行时。保留旧目录，直到核对过检查结果，并确认新运行时的
   已安装文件、Shell 命令、命令包装器、任务和解密都正常。在 Windows 上，逐一用平时使用的
   Shell 验证命令。使用 PowerShell 时，请在加载了启动文件的新会话中验证。

## 升级到 2.10 时检查外部 App 预设 {#upgrade-to-shine-210}

如果你维护含 Bun 脚本的 App 预设，请先用 Shine 2.10 运行 `shine preset lint ./my-presets`，
再将预设用于自动化。此前 2.9 接受的脚本可能因访问未声明而被阻止。遇到这类诊断时，请修正脚本
或声明所需权限，再运行一次 lint。
详见[执行前检查 App 代码](./author-presets.md#执行前检查-app-代码)。

## 从 2.7.x 或更早版本升级：SSH 与降级准备 {#upgrade-to-shine-28}

- **使用 Shine SSH 时，先协调两端升级。** 本机与远端一起升级后再重新连接；只更新一端可能中断现有工作流。
- **启用 SSH 文件授权前，先备份策略并阅读[文件授权迁移](./ssh-secret-broker.md#file-secret-broker)。**
  已有环境变量策略不会自动授权文件，降级程序也不会撤销策略迁移。
- **已安装的 App 需要兼容版本的 Shine 管理。** 新版本写入 App 状态后，2.7.x 及更早版本无法读取。
  降级前应备份配置，并按[升级与降级](./app-presets.md#upgrade-and-downgrade)使用新版本完成卸载。
  不要删除安装记录来绕过兼容性检查。

## 从 2.6.x 或更早版本升级：Preset 环境输入 {#upgrade-to-shine-27}

从 2.6 或更早版本升级时，请在更新外部 Preset 或自动化前检查以下兼容性变化。
源码构建现在要求 Rust 1.90；使用预编译二进制无需安装 Rust。

**转换旧 Preset 环境输入。** Shell Bun 命令及 App 的 generator、hook、artifact 要求结构化
`env`，包含 `source`、可选 `target` 和 `sensitivity`；旧字符串数组会被拒绝。
使用 Shine 2.7 或更高版本预览并应用转换；迁移命令会自动备份修改的元数据：

| 操作 | 命令 |
| --- | --- |
| 预览指定预设源的迁移 | `shine preset migrate ./my-presets --dry-run` |
| 审阅预览后应用迁移 | `shine preset migrate ./my-presets` |
| 验证迁移后的元数据 | `shine preset validate ./my-presets` |
| 检查预设编写问题 | `shine preset lint ./my-presets` |

迁移需要旧声明中的显式敏感性；缺失或冲突时须人工修正。Shine 管理的 Git overlay 要在上游
工作副本中迁移，再重新运行 `shine preset pull`。迁移会备份元数据，但不会执行脚本、解密值或更新信任。
正常 install/upgrade 前，请重新审阅变化后的外部快照。
详见[运行时环境输入](./author-presets.md#声明运行时环境输入)。

## 从 2.5.x 或更早版本升级：卸载脚本 {#upgrade-to-shine-26}

Shine 2.6 从 `uninstall`、`app uninstall` 和 `shell uninstall` 中移除了 `--purge`。
请从脚本中删除该选项；仍含此选项的命令会失败。

## 从 2.3.x 或更早版本升级：替换 HTTP 服务依赖 {#清理旧版本的本地-http-服务}

Shine 2.4.0 移除了旧 HTTP 服务。如果 Surge、Clash Verge 等应用仍引用它，升级前先改为读取
本地文件。脚本中的 `SHINE_APP_HTTP_DIR` 也需替换；应用 artifact 的持久输出可写入
`SHINE_STATE_DIR` 或 `SHINE_CACHE_DIR`。

完成引用调整并升级到 2.4.0 或更高版本后，以安装服务的用户运行：

```bash
shine clear serve
```

此命令会停止旧服务并删除其用户服务注册，即使旧版配置无法加载也可运行。
升级前，也可使用旧二进制的 `shine serve uninstall` 移除服务。

升级不会删除旧 `http/` 目录中的文件。请保留仍需使用的文件，并先更新应用中的引用再删除。

## 从 2.3.x 或更早版本升级：环境分层

此版本调整了环境值优先级：内置默认值 < overlay 基线 < 全局 `[env]` < 全局 env 文件 <
项目 `[env]` < 项目 env 文件。旧版 overlay 和 env 文件的位置不同，升级后实际值可能变化，
不会自动迁移为相同结果。完整规则见[配置参考](../reference/configuration.md#env-值覆盖顺序)。

1. 升级前记录重要项目的变量来源，对准备修改的配置做私有备份，不要把密钥放入公开日志。
2. 更新旧的环境写入 `--force` 用法：全局 env 文件使用 `--global --env-file`，项目 env 文件使用
   `--project --env-file`，手动 overlay 使用 `--overlay`。Git 管理的 overlay 应在上游修改，或改用本地覆盖。
3. 升级后，在项目外及每个重要项目内分别运行 `shine env list` 和 `shine env explain KEY`，
   确认实际值的来源。
4. 旧的显式配置仍然优先，即使它等于过去的默认值。只有确认不再需要时，才指定写入层用
   `shine env delete` 删除，再检查继承结果。调整明文键不会取消同名 `KEY_SECRET` 的优先使用。
5. 运行 `shine update` 检查已安装配置，再审阅并执行 `shine upgrade`。修改环境值或升级程序
   不会自动更新已安装的配置。

回退 Shine 版本会恢复旧的优先级，但不能恢复已删除的值或已更新的应用配置。
需要时从私有备份恢复，并检查是否会覆盖后续修改；没有专用的 env 回退命令。
旧版本可能重新写入默认值，但不会恢复已删除的自定义值。
