---
title: 编写与发布预设
sidebar_position: 12
---

# 编写与发布预设

本页介绍如何新建 App、Shell 和 Sys 预设，声明脚本能力与运行时输入，用 `shine preset lint` / `plan` / `test`
完成验证，以及打包分享预设。

- 只需微调少量内置文件或管理 overlay？请先看[用 Overlay 自定义预设](./custom-presets.md)。
- 查阅 `shine.toml` 完整字段与默认值？请见[预设编写规范（shine.toml）](../reference/preset-configuration.md)。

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

先按[加密密钥与项目工作区](./secrets-and-workspaces.md#workspace-secret-files)准备工作区文件组和加密策略，再在 App 类别中添加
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
启用自动解密释放明文前，先阅读[权限、冲突和恢复限制](./app-presets.md#managed-secret-files)。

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
命令用法见[图片工具](../built-in-presets/image-tools.md)。

## 声明运行时环境输入 {#声明运行时环境输入}

Shell Bun 命令与 App 的生成器（generator）、钩子（hook）和辅助脚本（artifact）使用结构化 `env`：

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

## 可选运行时的 Shell 入口 {#可选运行时的-shell-入口}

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

如果项目仍声明已废弃的 `presets_overlay_dir`，带输入声明的 Bun 启动器遇到来自项目外的值时会停止。
请用 `shine env explain` 分别核对 `SERVICE_TOKEN` 和 `SERVICE_TOKEN_SECRET`（用户密文可能优先于项目明文）。

支持的入口类型与命令字段见[运行时](../reference/preset-configuration.md#runtimes)和
[Shell](../reference/preset-configuration.md#shell) 参考。

### 在外部 Bun 预设中使用锁定依赖 {#在外部-bun-预设中使用锁定依赖}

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

## 编写系统 Bootstrap Item {#编写系统-bootstrap-item}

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
只保留操作系统公共内容。旧版预设按 [v2 迁移指南](./sys-preset-v2-migration.md)转换。

外部 Sys 安装脚本和可执行 Shell 配置需要[外部代码授权](./custom-presets.md#授权外部代码)。关联来源后，使用
`shine sys list` 和 `shine sys info <ITEM>` 检查，再用 `shine sys bootstrap <ITEM> --dry-run`
预览后决定是否应用。

只提供初始化配置时，`sys/<os>/shine.toml` 中声明 `version = 2`，无需添加 items。
将启动配置写入 `profile/base.pre.sh`（用户启动配置之前加载）或 `profile/base.post.sh`
（之后加载）；Windows 使用 `.ps1`。按[应用系统启动配置](./system-init.md#refresh-initialization)中的步骤首次应用或更新配置。

## App 构建脚本运行时 {#app-构建脚本运行时}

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
使用 `administrator = true`。普通用户如何审阅和授予外部代码信任，见
[授权外部代码](./custom-presets.md#授权外部代码)。

## 验证与打包预设 {#验证与打包预设}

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

## 执行前检查 App 代码 {#执行前检查-app-代码}

分发 App 脚本前，运行：

```bash
shine preset lint <PATH>
```

Shine 会检查 Bun generator、脚本 hook、artifact、teardown，以及受支持的本地 JavaScript/TypeScript
依赖。根据报告的文件和行号修复阻断问题：声明脚本实际需要的访问，或修改脚本使其符合声明。
源码解析失败也会阻止执行。信任授权、`--yes` 和 `opaque_code = "unrestricted"`（用于标注无法静态列全影响的脚本）都不能绕过这些检查。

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

## 预览并安装自己的类别 {#预览并安装自己的类别}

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
升级 Shine 后，请检查工具是否仍兼容这些格式。如果 JSON 报告提示检查未完成（`complete = false` 或
`unfinished_cases` 非空），请先解决报告中的问题再接受结果。

## 迁移 1.x 来源 {#迁移-1x-来源}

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

Shine 管理的 Git overlay 为只读镜像。请在上游工作副本中迁移并验证，提交、推送后，
在各使用设备上运行 `shine preset pull`。

若迁移提示文件混用 LF/CRLF 换行，请为该文件统一换行方式后重试。

迁移后请验证类别，再通过正常的安装或升级命令应用。外部代码变化后，请按提示重新审阅。
