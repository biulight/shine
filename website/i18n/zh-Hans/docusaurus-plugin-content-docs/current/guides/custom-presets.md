---
title: 自定义预设
sidebar_position: 9
---

# 自定义预设

少量个性化优先使用 overlay；需要完全维护一套预设时，再使用外部 `presets_dir`。

按你的角色选择起点：

**日常定制（大多数用户）：**

| 需求 | 从这里开始 |
| --- | --- |
| 微调少量内置文件（例如 Surge 或 Clash 规则） | [关联 Overlay](#使用-overlay-覆盖少量文件) |
| 维护完整的自有预设集合 | [导出预设](#导出完整预设) |

**编写与测试新预设：**

| 需求 | 从这里开始 |
| --- | --- |
| 新建 App、Shell 或 Sys 类别 | [新建类别元数据](#新建类别元数据) |
| 让 AI 起草预设 | [使用 AI 创建](#使用-ai-创建预设) |
| 查询 `shine.toml` 字段与默认值 | [预设编写规范（shine.toml）](../reference/preset-configuration.md) |
| 试用已写好的类别 | [预览并安装](#预览并安装自己的类别) |

Overlay 覆盖同路径文件，其余内容沿用基础来源。完整外部 `presets_dir` 提供全部 App 与 Shell
类别，缺少的文件不会从内置预设补齐。

查看命令输出中的 `Preset Source` 和 `Presets Overlay`，确认 Shine 当前使用的文件来源。
请将示例路径和 `<PATH>` 替换为自己的目录，包含空格的路径需要加引号。

如果 Shine 提示默认使用的 `$SHINE_CONFIG_DIR/presets/` 可能包含旧缓存，请先核对文件。
审阅和安装时都将 `SHINE_PRESETS` 指向你要使用的预设根目录。即使目录相同，显式选择来源时的授权
也不会自动用于隐式选择的 App 或 Shell 代码。

## 使用 Overlay 覆盖少量文件

定制内置类别时，先创建 overlay 目录，复制该类别，再关联目录。例如，从 Surge 开始：

```bash
mkdir -p ~/dotfiles/shine-overlay
cd ~/dotfiles/shine-overlay
shine preset copy app/surge
shine preset overlay link .
shine preset overlay info
```

编辑 `app/surge/` 下的文件，删除不需要定制的复制文件，让它们继续沿用基础来源。
后续应用步骤见 [Surge 配置](../built-in-presets/surge.md)。Overlay 也可以增加新类别。

`preset copy` 按 `app/<name>`、`shell/<name>` 或 `sys/<name>` 复制完整类别；
已有文件时只有加 `--force` 才会覆盖。

不再使用此 overlay 时再执行：

```bash
shine preset overlay unlink
```

解除链接只移除用户设置，保留源文件。托管镜像目录仍是保留位置。需要开发信任时，请保持 Git overlay
关联或使用单独的工作副本。通过 `SHINE_PRESETS` 选择已解除关联的镜像无法获得开发信任。

### 使用 Git 镜像 Overlay

要让多台设备共用一个只读 overlay，请在每台设备上执行以下命令。即使在项目内运行，修改的也是用户配置。

```bash
shine preset overlay link --git https://example.com/team/shine-overlay.git --branch main
shine preset pull
shine preset overlay info
```

请把托管镜像当作只读副本：拉取会替换其内容，包括本地修改和额外文件。请在另一个工作区修改、
推送，再在各设备运行 `shine preset pull`。需要保留本地修改时，使用手动关联的 overlay。
未指定 `--branch` 时，Shine 跟随远端默认分支。如果提示镜像路径被其他目录占用，请将该目录移到
别处后重试。

切换仓库或分支时，用新的来源重新运行 `shine preset overlay link --git`。如果已安装的命令直接
指向镜像，请先卸载该命令，切换后再安装。Shine 会保留旧副本并显示路径，删除前请检查其中的本地文件。

如果 Shine 提示切换中断，请在同一运行时单独运行 `shine preset pull`。这次调用只恢复用户配置
中已保存的选择。检查 `shine preset overlay info` 的结果和保留的副本，确认需要同步后再运行一次
拉取命令。如果恢复时报告冲突，请原样保留镜像及其同级目录，以便检查。

如果 Shine 无法核实镜像，先用 `shine preset overlay info` 确认来源，再运行 `shine preset pull`。
如果镜像未经核实导致 Shine 无法加载其中的 `shine.env.toml`，也按此处理。
授权新来源前，用 `shine trust inspect <TARGET>` 复核受影响的授权。

## 导出完整预设

```bash
shine preset link ~/dotfiles/shine-presets --create
shine preset export
```

导出内容包括内置预设以及当前 overlay 中的覆盖与新增文件（仅存在于外部基础目录中的文件不参与导出；
`preset copy` 始终只提取原始内置类别）。未指定 `--force` 时，已有普通文件会保留。

<details>
<summary>导出与复制的安全限制（符号链接与路径冲突）</summary>

- 覆盖内置预设时请使用普通文件。导出会跳过 overlay 内部的符号链接，同名的内置文件仍会导出。
- `preset copy` 和 `preset export` 都会拒绝作为输出的符号链接、特殊文件及链接子目录，即使指定 `--force` 也不例外。请选择普通目录树作为输出位置。
- 如果导出会覆盖 overlay 源文件或写入托管镜像的保留位置，请另选输出目录。即使指定 `--force`，将包含 `overlay/` 子目录的内容导出到镜像的父目录时也会停止。
- 如果两个 overlay 文件的名称在目标文件系统上发生冲突，请给其中一个改名，或选择能区分这两个名称的目标目录。

</details>

配置外部目录后，`install`、`list` 和 `update` 都从该目录读取。如果移动了已关联的预设目录或 overlay，
请在安装或升级前恢复目录，或重新关联到新位置。

也可以通过环境变量为单次命令选择来源：

```bash
SHINE_PRESETS=~/dotfiles/shine-presets shine preset export
```

不再使用整套外部预设时，运行 `shine preset unlink`。它只移除来源设置，不删除源文件或卸载
已安装预设。`SHINE_CONFIG_DIR` 或 `SHINE_PRESETS` 仍可能指定其他来源，请再次检查 `Preset Source`。

### 选择外部 Shell 的部署方式

外部 Shell 预设默认采用 **snapshot** 模式：已安装命令持续使用审阅过的副本，直到你应用更新。
编辑来源后，运行 `shine update` 检查变化，再用 `shine upgrade` 应用。

编写预设、希望反复测试源文件内容时，可在关联来源时显式启用 **live** 模式：

```bash
shine preset link ~/dotfiles/shine-presets --live
```

以 live 模式安装后，Shell 和 Bun 源文件的修改在下一次调用时生效。修改 `target`、`runtime`、
`transforms` 或 `env` 后，仍需执行 `shine upgrade`。

每次调用时，Live 模板都用用户级的值刷新共享脚本。需要随项目变化的值，请在 Bun 命令的
`env` 中声明，并从进程环境读取。模板替换失败时，命令停止，原脚本保留。如果渲染成功后
解密或启动失败，请解决相应错误后重试。Shine 会保留刷新后的脚本，其他调用还可能再次更新它。

如果其他命令也使用同一份渲染脚本，Shine 可能会阻止单独修改。请用
`shine upgrade shell/<CATEGORY>` 一起审阅该分类的已安装命令，解决部署模式或来源冲突后再重试安装。
多个命令渲染同一源文件时，转换步骤和顺序必须一致。需要不同转换时，请使用不同的源文件。

保留同一来源并恢复 snapshot 模式时，运行不带 `--live` 的
`shine preset link ~/dotfiles/shine-presets`。无论向哪个方向切换，都要对需要切换的已安装类别
运行 `shine update shell/<CATEGORY>`，再运行 `shine upgrade shell/<CATEGORY>`。
只修改关联设置不会改变已安装命令。

Live 模式需要[开发信任](#声明权限)，也就是同时授权未来的代码修改。移动已关联的来源后，请关联
新路径并运行 `shine update`，再用 `shine upgrade` 应用报告中的变更。

### 在外部 Bun 预设中使用锁定依赖

内置 Bun 预设不需要额外安装依赖。外部预设与 overlay 若要使用包仓库中的依赖，必须把
`package.json` 和 `bun.lock` 一起提交到有效脚本所在的同一类别目录：

```text
shell/my-tools/
├── shine.toml
├── package.json
├── bun.lock
├── command.ts
└── shared.ts
```

同一约定也适用于 `app/<category>/` 下采用 Bun 的 artifact、teardown 与 generator 脚本。两个
文件缺一不可；不允许任何 `trustedDependencies` 声明。Overlay 只有在自身提供有效脚本时才能
使用自己的依赖声明；仅在 overlay 中加入 package 文件，不会为继承的内置脚本启用依赖。

缺少所需清单与锁文件的脚本不能自动下载依赖。具备这两个文件的外部脚本首次执行时可能下载
缺失包；`list` 与 `info` 不会下载。分享预设时应带上清单和锁文件，不要依赖本地 `node_modules`
目录被一起带到另一台机器。

Snapshot Shell 预设的 package 或 lock 变化会显示在 `shine update` 中，并在 `shine upgrade` 后
生效。Live 模式会在下一次命令调用时读取当前文件，同时状态仍会提示刷新已安装命令。完全离线的
机器需要提前缓存相应依赖，或由作者将依赖打包进脚本。目前不保证原生扩展、workspace、
`file:`、`link:` 以及需要生命周期脚本的依赖可用。

使用预设所支持的 Bun 版本生成并提交 `bun.lock`。分享预设前，请在空 Bun 缓存下测试依赖加载。

## 建立可提交的预设仓库

```bash
cd ~/dotfiles/shine-presets
SHINE_PRESETS="$PWD" shine list --available
```

此设置仅对本次命令生效。如需保存为用户来源，请运行 `shine preset link .`。
用 `shine init` 创建项目不会为安装命令选择预设来源。

## 拉取 Git 管理的来源

外部预设目录或手动关联的 overlay 是 Git 工作区时，按需选择拉取操作：

| 操作 | 命令 |
| --- | --- |
| 仅拉取预设源 | `shine preset pull` |
| 拉取后检查更新 | `shine update --pull` |
| 拉取后更新配置 | `shine upgrade --pull` |

请先确保 `PATH` 中有 Git，并提交或另行保存本地修改。拉取完成后，
`update` 和 `upgrade` 会重新加载用户设置和所选 overlay 的环境值。

当 Shine 默认使用 `$SHINE_CONFIG_DIR/presets/` 时，只有确认该目录是独立的 Git 工作树根目录才会拉取。
Shine 会跳过包含运行时的父仓库，仍可更新独立的 overlay。显式选定的预设来源或手动关联的 overlay
可以是仓库的子目录，此时拉取会更新整个仓库。

拉取前，所有待处理仓库都必须满足以下条件：

- 工作区没有已跟踪或未跟踪的改动；
- 当前处于分支上，而不是 detached HEAD；
- 当前分支已经设置 upstream。

这些来源使用 `git pull --ff-only`。Shine 不会自动 stash、rebase、reset 或解决分支冲突；请自行
处理报告中的工作区或分支问题后重试。上述限制不适用于 `--git` 管理的 overlay，其本地镜像会被拉取替换。

## 新建类别元数据

每个类别都有自己的目录和 `shine.toml`。例如，新建一个 App 类别：

```bash
mkdir -p ~/dotfiles/shine-overlay/app/my-editor
cd ~/dotfiles/shine-overlay/app/my-editor
shine preset new app
```

这只会创建元数据。请在同一目录添加 `config.toml`，并将 `shine.toml` 中的 `dest` 改为应用的
配置目录，保留生成的 `metadata_schema_version = 2`。

创建其他类型时，改为在 `shell/<name>` 或 `sys/<os>` 下建立目录，并在其中执行对应命令：

| 操作 | 命令 |
| --- | --- |
| 创建 App 模板 | `shine preset new app` |
| 创建 Shell 模板 | `shine preset new shell` |
| 创建 Sys 模板 | `shine preset new sys` |

若从内置类别开始，请在仓库或 overlay 根目录运行 `shine preset copy <kind>/<name>`，命令会创建
对应的类型与类别路径。

已有文件时只有加上 `--force` 才会覆盖，请先检查现有内容。添加 `shine.toml` 引用的配置文件或
脚本，并按[下文](#声明权限)声明脚本访问和必需输入，然后[验证该类别](#验证与打包预设)，
再[预览安装](#预览并安装自己的类别)。

### 为单个 App 文件指定目标目录

App 类别的顶层 `dest` 是默认目标根目录；显式 `[[files]]` 条目可以用自己的 `dest` 覆盖它，`target` 仍然是相对于最终根目录的路径：

```toml
dest = "~/.config/my-app"

[[files]]
source = "config.toml"
target = "config.toml"

[[files]]
source = "shared/rules.list"
target = "rules/provider.list"
dest = { base = "data-dir", path = "com.example.my-app" }
```

目标形式、平台选择与路径限制见 [App 文件参考](../reference/preset-configuration.md#app-files)。
升级已安装类别前，先预览目标位置变更；冲突或已编辑的文件可能阻止迁移。

### 声明受管密钥文件 {#app-secret-files}

先按[管理环境变量](./environment.md)准备 workspace 文件组和加密策略，再在 App 类别中添加
`secret_files`，并使用 `metadata_schema_version = 3`。明文不得进入预设仓库。

```toml
metadata_schema_version = 3

[dest]
linux = "/srv/example-service"

[[files]]
source = "compose.yml"

[[secret_files]]
workspace = "shine.workspace.toml"
file_group = "credentials"
mode = "production"
auto_decrypt = true
unix_uid = 1000
unix_gid = 1000
unix_mode = "0400"
```

字段默认值与支持的组合见[密钥文件参考](../reference/preset-configuration.md#secret-files)。
启用释放前，先阅读[权限、冲突和恢复限制](./app-presets.md#managed-secret-files)。

## 使用 AI 创建预设

Shine 在源码仓库中提供 Agent Skill：`skills/shine-preset-author/`。通过 AI 客户端的 skill
安装器或 skills 目录安装后，直接描述需要的 App 配置、Shell 命令、系统初始化流程，或要定制的内置类别。

该 skill 会生成预设、完成校验，并在隔离目录中预览安装，不会激活预设或执行其中的脚本。
安装前请审阅结果。

## 参考内置示例 {#从来源文件夹到已安装能力}

需要完整的 Shell 示例时，可将内置图片工具复制到 overlay：

```bash
cd ~/dotfiles/shine-overlay
shine preset copy shell/image-tools
```

结合脚本阅读 `shell/image-tools/shine.toml`，了解如何配置命令名、Bun、支持的平台和环境输入。
命令用法见[图片工作流](../built-in-presets/image-tools.md)。

## 声明运行时环境输入

Shell Bun 命令与 App 的生成器（generator）、钩子（hook）和构建脚本（artifact）使用结构化 `env`：

```toml
env = [
  { source = "API_URL", sensitivity = "plain" },
  { source = "SERVICE_TOKEN", target = "API_TOKEN", sensitivity = "secret" },
]
```

用 `sensitivity = "secret"` 声明敏感输入，供权限审阅使用。这项声明不会加密实际值。
App 入口从用户设置读取同名值，不会自动解密。如果值需要随项目变化，
在 Shell Bun 命令里声明输入，执行时从进程环境读取。
共享模板使用用户值。实际值的配置见[环境指南](./environment.md)。
别名、读取规则及旧字符串数组的迁移见
[输入参考](../reference/preset-configuration.md#environment-inputs)。

## 可选运行时的 Shell 入口

JavaScript 或 TypeScript 命令在 `shine.toml` 中声明 `runtime = "bun"`：

```toml
[[files]]
source = "my-tool.ts"
target = "my-tool"
runtime = "bun"
platforms = ["unix", "windows"]
env = [{ source = "API_URL", sensitivity = "plain" }, { source = "SERVICE_TOKEN", target = "API_TOKEN", sensitivity = "secret" }]
```

安装后使用 `my-tool` 调用，不加源文件扩展名。每台设备都需要在 `PATH` 中安装 Bun；
使用输入注入时还需要 `shine`。Shine 不安装 Bun，外部类别可以使用
[锁定依赖](#在外部-bun-预设中使用锁定依赖)。

如果项目仍声明旧的 `presets_overlay_dir`，带输入声明的 Bun 启动器遇到来自项目外的值时
会停止。请用 `shine env explain` 分别核对 `SERVICE_TOKEN` 和 `SERVICE_TOKEN_SECRET`，
用户密文可能优先于项目明文。手动使用 `env run --no-workspace` 配合 `--with`，以相同的
`bun --no-install` 或 `bun --install=fallback` 参数运行脚本时，也会执行这项检查。

支持的入口类型与命令字段见[运行时](../reference/preset-configuration.md#runtimes)和
[Shell](../reference/preset-configuration.md#shell) 参考。

## 编写系统 Bootstrap Item

一个 Sys 类别对应一个操作系统目录，例如 `sys/macos/`。下面以 macOS 的 Homebrew 为例：
声明 `version = 2` 后，逐项描述如何检测和安装软件。

```toml
version = 2

[[items]]
id = "mise"
label = "mise"
description = "Install mise without managing its versions."

[items.detect]
kind = "command"
command = "mise"
version_args = ["--version"]

[items.install]
kind = "package"
provider = "homebrew" # 也支持 homebrew-cask、apt、pacman 或 winget
package = "mise"

[[items.shell]]
shells = ["bash", "zsh"]
phase = "post"
when_command = "mise"
eval = ["mise", "activate", "{shell}"]

[profiles.recommended]
items = ["mise"]
```

`provider = "pacman"` 仅适用于 `sys/arch/`，每个 item 只声明一个包名。它使用已有的
pacman 数据库；bootstrap 前应先完成全系统更新，见 [Arch Linux 准备工作](../built-in-presets/system-bootstrap.md#arch-linux-preparation)。

按 [Sys 字段参考](../reference/preset-configuration.md#sys)为工具调整检测、安装器与 Shell 集成。
复杂的项目逻辑放在 `profile/<item>.sh`，`profile/base.pre.sh` 与 `profile/base.post.sh`
只保留操作系统公共内容。旧版预设按 [v2 迁移指南](sys-preset-v2-migration.md)转换。

外部 Sys 安装脚本和可执行 Shell 配置需要[代码授权](#声明权限)。关联来源后，使用
`shine sys list` 和 `shine sys info <ITEM>` 检查，再用 `shine sys bootstrap <ITEM> --dry-run`
预览后决定是否应用。

只提供初始化配置时，`sys/<os>/shine.toml` 中声明 `version = 2`，无需添加 items。
将启动配置写入 `profile/base.pre.sh`（用户启动配置之前加载）或 `profile/base.post.sh`
（之后加载）；Windows 使用 `.ps1`。按[应用系统启动配置](./system-init.md#refresh-initialization)中的步骤首次应用或更新配置。

## App 构建脚本运行时

App 类别的 `[artifact]` 也可选择 Bun，使 `build` 与 `unbuild` 脚本跨平台运行：

```toml
[artifact]
script = "build.ts"
teardown = "unbuild.ts"
runtime = "bun"
env = [{ source = "PROFILE_PATH", sensitivity = "plain" }, { source = "API_TOKEN", sensitivity = "secret" }]
```

在每台运行此示例的机器上安装 Bun。字段与限制见 [artifact 参考](../reference/preset-configuration.md#artifacts)。
运行 `shine app artifact apply <CATEGORY>` 并审阅计划；授权与清理步骤见
[应用接入流程](./app-presets.md#构建辅助资源)。

### App 配置改动后运行脚本

在 `shine.toml` 顶层、任何表头之前声明 `post_install` 或 `post_upgrade`，可填写单个 hook 或列表。
例如：

```toml
post_upgrade = [{ script = "refresh.ts", runtime = "bun", env = [{ source = "API_URL", sensitivity = "plain" }, { source = "API_TOKEN", sensitivity = "secret" }] }]

[permissions]
schema_version = 1
network = [{ scope = "host", host = "api.example.com" }]
```

按脚本实际访问调整权限。字段见 [hook 参考](../reference/preset-configuration.md#hooks)，
触发时机与失败处理见[应用接入说明](./app-presets.md#构建辅助资源)。不要从 hook 调用 artifact 生命周期命令。

### App 脚本可用的路径

按 [App 脚本路径参考](../reference/preset-configuration.md#app-script-paths)选择输出位置。
源目录是临时的，需要保留的输出放在 state/cache 目录。

## 说明能力和必需输入 {#声明权限}

在 `shine.toml` 中说明脚本需要的访问：App 类别使用 `[permissions]`，Shell 命令使用
`[files.permissions]`，Sys 安装项使用 `[items.permissions]`。权限表本身是可选的，但 App
代码检查识别出的行为必须有相应声明。

例如：

```toml
[permissions]
schema_version = 1
filesystem = [
  { access = ["read", "write"], base = "home", path = ".config/example" },
]
network = [{ scope = "host", host = "api.example.com" }]
```

路径基准、网络范围和共用默认值见[能力参考](../reference/preset-configuration.md#permissions)。
不要重复其他元数据字段已声明的输入或操作。

**脚本没有沙箱隔离**，声明不会授予信任或管理员权限。请显式声明输入；需要管理员权限时，
使用 `administrator = true`。

### 授权外部代码

交互式安装或更新时，请审阅操作计划并确认其中列出的代码。本次授权仅适用于当前操作和已审阅内容，
也包含安装后才运行的 Shell 命令。审阅后内容变化需要重新批准。`--yes` 不能代替人工确认；
自动化操作必须事先获得匹配的信任授权。

需要持久授权时，先检查目标，再选择所需范围：

| 操作 | 命令 |
| --- | --- |
| 检查代码及所需访问 | `shine trust inspect <TARGET>` |
| 信任已审阅的版本 | `shine trust grant <TARGET>` |
| 同时信任未来的代码修改 | `shine trust grant <TARGET> --development` |
| 查看授权 | `shine trust list` |
| 撤销授权 | `shine trust revoke <TARGET>` |

目标写作 `app/<CATEGORY>`、`shell/<CATEGORY>/<COMMAND>`、`sys/<ITEM>`，
或用于系统公共启动配置的 `sys/profile/<os>`（`macos`、`ubuntu`、`arch`、`windows`）。
`preset` 代表当前预设中的所有可执行目标；
`shine trust revoke preset` 会清除所有已保存的预设信任授权。

快照信任在类别文件、元数据、来源层或可执行权限变化后需要重新审阅；它不会验证外部依赖、解释器、
工具或下载内容。开发信任还会接受所选本地来源中的未来代码修改；移动来源、新增目标或所需能力都
需要重新授权。对 Git 托管的 overlay，开发信任允许所选 URL 和分支的后续更新。
更改其中任一项后，请重新审阅使用该 overlay 的代码。仅在接受这一范围时使用开发信任。
Shell 的 live 模式必须使用它。希望逐次审阅更新时，
请选择 snapshot 模式。

显式 `info`/`update --run-generators` 同样需要持久信任；若只想授权一次生成操作，可使用交互式
`shine app refresh`。旧授权若提示需要重新审阅，请检查目标后重新授权。

AI 生成的代码也需要你审阅。对 AI 可写目录授予开发信任，也会授权所覆盖目标将来的 AI 修改。

## 验证与打包预设

在类别目录中依次执行：

```bash
shine preset validate .
shine preset lint .
shine preset plan . --platform macos
```

`validate` 检查元数据和引用文件，也接受预设仓库根目录或 `shine.toml` 文件。无论当前运行什么
系统，`validate` 和 `lint` 都会检查受支持的平台声明。`lint` 检查可移植性和代码声明问题；
请先修复错误，并审阅警告。若 lint 无法加载类别，使用 `validate` 查找输入错误。

对每个支持的平台分别运行 `plan`：`macos`、`linux` 或 `windows`。它模拟首次安装，报告权限与
阻断问题，不执行脚本或修改已安装配置。检查本机实际环境时，使用安装命令的 `--dry-run`。

需要重复测试时，在类别中加入 `shine.test.toml`，然后运行 `shine preset test .`。测试描述初始
条件和预期结果，不会执行脚本。源码仓库的 `examples/presets/` 目录提供 App、Shell 和 Sys 示例。
需要在其他机器上运行的测试应使用相对路径及 `${HOME}` 等受支持的占位符。
`plan` 和 `test` 每次只接受一个类别。

分发已审阅的类别时，将压缩包保存到类别目录之外：

```bash
shine preset pack . --output ../../my-editor.shine-preset.tar.gz
```

压缩包不包含 `shine.test.toml`。`--force` 只允许替换已有输出，不能绕过校验，也不能将输出放到
类别目录内，包括通过符号链接指向该目录的情况。

## 执行前检查 App 代码

分发 App 脚本前，运行：

```bash
shine preset lint <PATH>
```

Shine 会检查 Bun generator、脚本 hook、artifact、teardown，以及受支持的本地 JavaScript/TypeScript
依赖。根据报告的文件和行号修复阻断问题：声明脚本实际需要的访问，或修改脚本使其符合声明。
源码解析失败也会阻止执行。信任授权、`--yes` 和 `opaque_code = "unrestricted"` 都不能绕过这些检查。

常见声明如下：

| 脚本行为 | 所需声明 |
| --- | --- |
| 请求 `https://example.org/data` | 网络主机 `example.org` |
| 用 `Bun.file('in').text()` 读取 `in` | 对 `in` 的文件系统 `read` |
| 用 Node `copyFile` 复制文件 | 对来源的 `read` 和对目标的 `write` |
| 用 Node `rename` 重命名文件 | 对来源的 `remove` 和对目标的 `write` |
| 读取配置的环境值 | 含 `source`、可选 `target` 和 `sensitivity` 的 `env` 项 |

脚本读取环境映射中的 `target` 名称。只有文档列出的固定变量可以免于声明，`SHINE_` 前缀本身不代表
豁免。不要把环境值或 URL 凭据写入能力声明。

即使 `plan` 或 `test` 通过，也应运行 `lint`：前两者只检查模拟输入选中的脚本，lint 则会检查
所有 App 脚本入口，包括未启用的生成器。

静态检查无法覆盖脚本的所有行为。通过 lint 不代表代码安全；运行前仍需审阅代码，并完成正常的授权步骤。

## 预览并安装自己的类别

验证通过后，关联包含 `app/`、`shell/` 或 `sys/` 的根目录，而不是类别目录本身。
以上面的 `my-editor` 为例：

```bash
shine preset overlay link ~/dotfiles/shine-overlay
shine app info my-editor
shine app install my-editor --dry-run
```

检查输出中的来源、目标位置、必需输入和权限。准备好后，再安装并确认计划：

```bash
shine app install my-editor
```

修改已安装预设后，用 `shine update app/my-editor` 查看变化，再用 `shine upgrade app/my-editor`
应用。解除来源关联不会卸载预设；要移除它，先运行 `shine app uninstall my-editor --dry-run`
预览，再去掉 `--dry-run` 执行。

Shell 类别先运行 `shine shell install <CATEGORY> --dry-run`，再去掉 `--dry-run` 安装，并打开
新终端。Sys 安装项先用 `shine sys bootstrap <ITEM> --dry-run` 预览，再执行实际操作。
前提条件、更新、移除和恢复限制分别见 [Shell 指南](./shell-presets.md)、[App 指南](./app-presets.md)
和[系统指南](./system-init.md)。

## 工具兼容性 {#tool-compatibility}

编辑器和 CI 可为预设编写命令添加 `--format json`。校验错误会使命令失败，警告不会。
如果希望已审阅的警告也导致 CI 失败，可使用 `preset lint --deny-warnings`。

运行 `shine preset schema --format json`，获取当前安装版本支持的报告及 `shine.test.toml` 格式。
升级 Shine 后，请检查工具是否仍兼容这些格式。`complete = false` 或非空的 `unfinished_cases`
表示检查未完成；请解决报告中的问题后再接受结果。

## 迁移 1.x 来源

可预览当前使用的外部来源与 overlay，也可以指定仓库、类别或 `shine.toml`：

| 操作 | 命令 |
| --- | --- |
| 预览当前外部预设源的迁移 | `shine preset migrate --dry-run` |
| 预览指定预设源的迁移 | `shine preset migrate ./my-presets --dry-run` |
| 审阅预览后应用迁移 | `shine preset migrate ./my-presets` |

确认前请审阅元数据差异，默认回答为 No。迁移仅修改 `shine.toml`，并在写入前备份；不会修改
脚本、数据文件、环境值、已安装资源或信任。提示需要手动迁移的条目须自行处理；
旧版 Sys 预设请按 [v2 迁移指南](./sys-preset-v2-migration.md)操作。

仅在审阅后使用 `--yes`。自动化检查可用 `--format json --dry-run`；以 JSON 输出执行迁移时
还须添加 `--yes`。JSON 报告不含文件内容或差异。

Git 管理的 overlay 为只读镜像。请在上游工作区中迁移并验证，提交、推送后，
在各使用设备上运行 `shine preset pull`。

若迁移提示文件混用 LF/CRLF 换行，请为该文件统一换行方式后重试。

迁移后请验证类别，再通过正常的安装或升级命令应用。外部代码变化后，请按提示重新审阅。
