---
title: 配置参考
sidebar_position: 2
---

# 配置参考

Shine 将全局配置和状态保存在 `~/.shine/`，需要时创建 `config.toml`。
Unix 上，若 `SUDO_USER` 指明发起 sudo 的用户，主目录相对路径使用该用户的主目录。

配置步骤见[管理环境变量与命令包装器](../guides/environment.md)、[加密密钥与项目工作区](../guides/secrets-and-workspaces.md)或[用 Overlay 自定义预设](../guides/custom-presets.md)，
类别级 `shine.toml` 字段见[预设编写规范](./preset-configuration.md)。

## 我该修改哪个配置文件？

| 文件 | 作用范围 | 常见用途 | 能否提交到 Git |
| --- | --- | --- | --- |
| `~/.shine/config.toml` | 全局（本机用户） | 预设来源/overlay、默认加密设置、全局 `[env]` 与 `[[env_proxy]]` | 否 |
| `~/.shine/shine.env.toml` | 全局（本机用户） | 全局环境覆盖值（无 `[env]` 表头） | 否 |
| `shine.config.toml` | 项目根目录 | 执行环境值、加密设置和命令包装器停用规则 | 仅限非敏感值 |
| `shine.env.toml` | 项目根目录 | 项目环境覆盖值（无 `[env]` 表头） | 仅限非敏感值或密文 |
| `shine.workspace.toml` + `.env*.shine.toml` | 项目根目录 | 分层环境模式（`development`/`production`）、加密密钥与敏感文件组 | 封存密钥后可以提交 |
| `shine.config.local.toml` | 项目根目录（仅限本机） | 覆盖工作区旁的个人 `hybrid_decrypt_backend` 偏好 | 绝不提交（加入 `.gitignore`） |
| `<category>/shine.toml` | 预设作者 | 自定义 App、Shell 或 Sys 预设元数据（见[编写规范](./preset-configuration.md)） | 是 |

## 常用全局字段

在 `~/.shine/config.toml` 中只添加所需配置，并替换示例路径与接收者。
敏感值应先加密，不要直接写入 `[env]`。
同时使用设备和备用接收者时，请先[验证 age 接收者组合](../guides/secrets-and-workspaces.md#test-age-recipients)。

```toml
presets_dir = "~/dotfiles/shine-presets"
# 预设开发时才设为 live
external_shell_mode = "snapshot"
presets_overlay_git = "https://example.com/team/shine-overlay.git"
presets_overlay_git_branch = "main"
app_default_dest_root = "~/.config"
sync_terminal_theme = true
gpg_recipients = ["user@example.com", "team-backup@example.com"]

secret_backend = "age"
age_recipients = ["age1tag1qexample...", "age1qteammate..."]
age_identity = "~/.shine/age/identity.txt"
age_identities = ["C:/Users/<user>/AppData/Local/age-plugin-phone/identity-....txt"]

[env]
HTTP_PROXY_PORT = "6152"
SOCKS5_PROXY_PORT = "6153"
PROXY_HOST = "127.0.0.1"
PROXY_NO_PROXY = "localhost,127.0.0.1,::1"
IMAGE_QUALITY = "80"
IMAGE_MAX_WIDTH = "1920"
IMAGE_MAX_HEIGHT = "1080"
API_URL = { value = "https://api.example.com", description = "API 地址" }
```

| 字段 | 作用 |
| --- | --- |
| `presets_dir` | 使用完整的外部预设目录替代内置预设 |
| `external_shell_mode` | 外部 Shell 预设的部署方式；默认 `snapshot`，可显式设为 `live` |
| `presets_overlay_dir` | 覆盖同路径预设文件的本地目录；不能与 `presets_overlay_git` 同用 |
| `presets_overlay_git` | 由 Shine 管理在 `~/.shine/overlay/` 下的 Git overlay URL；仅用于全局配置 |
| `presets_overlay_git_branch` | Git overlay 跟踪的分支；省略时使用远端默认分支 |
| `app_default_dest_root` | 未声明目标路径的旧式 app 预设默认根目录 |
| `self_install_dest` | `shine self upgrade` 同步更新的额外 Shine 副本路径（通过 `shine self install --dest` 登记） |
| `sync_terminal_theme` | 受管 Unix Shell 的自动终端主题同步，默认启用；仅用于全局配置 |
| `gpg_recipients` | `shine env secret encrypt` 默认 GPG 接收者列表 |
| `secret_backend` | 默认密钥后端，省略时为 `gpg` |
| `hybrid_decrypt_backend` | 混合加密工作区首选的本机解密后端（`"gpg"` 或 `"age"`） |
| `age_recipients` | `age` 后端默认加密接收者列表 |
| `age_identity` | 解密 `age:` 密文时使用的身份文件路径，省略时可使用 `~/.shine/age/identity.txt` |
| `age_identities` | 附加身份文件路径列表，排在 `age_identity` 之后并自动去重 |
| `[env]` | 模板变量及 shell helper 使用的值 |
| `[[env_proxy]]` | 用 `shine env proxy install` 一起记录 `command`、`mappings`、`source` 和 `grant_id`。旧规则使用 `with`。用 `enable` 或 `disable` 修改 `enabled`（默认为 `true`）。只有与安装记录匹配的规则才能注入变量。 |

旧的 `gpg_key_id`、`[env.encryption].recipient` 或 `age1se...` 接收者可用
`shine state migrate --dry-run` 预览转换，审阅后运行 `shine state migrate`。普通读取不会改写这些配置。
重新封存前，请阅读[加密设置](../guides/secrets-and-workspaces.md#使用-gpg-加密值)和
[age 身份](../guides/secrets-and-workspaces.md#使用-age-identity)。
手机接收者（Windows 与 macOS）需要单独[手动转换](../guides/secrets-and-workspaces.md#在-windows-上实验手机授权)。

## 环境变量

| 环境变量 | 作用 |
| --- | --- |
| `SHINE_CONFIG_DIR` | 覆盖默认的 `~/.shine` 配置与状态目录（优先级低于 `--config-dir`） |
| `SHINE_PRESETS` | 为当前命令覆盖基础预设目录 |
| `SHINE_SYNC_TERMINAL_THEME` | 覆盖 `--auto` 启动同步的 `sync_terminal_theme`（设为 `0` 禁用，其他任意非 `0` 值均启用） |
| `SHINE_TERMINAL_THEME` | `shine theme sync` 使用的当前终端外观（`light` 或 `dark`） |
| `NO_COLOR` | 设置后禁用终端彩色输出 |
| `SUDO_USER` | 在 Unix 上将 `~` 解析为发起 `sudo` 的用户主目录 |

## 外部代码信任

执行外部预设代码前，请审阅它要执行的操作和访问范围。交互确认可以只授权本次列出的代码，
不保存长期信任；自动化与 `--yes` 需要已有授权。Live Shell 预设要求开发信任，
这也会授权未来的代码修改。显式 `--run-generators` 检查同样需要已有授权。

使用以下命令检查和管理信任。不要手改 `~/.shine/trust.toml`，也不要把授权写入项目配置。

| 操作 | 命令 |
| --- | --- |
| 仅检查 App 类别，不授予信任 | `shine trust inspect app/example` |
| 仅检查 Shell 命令，不授予信任 | `shine trust inspect shell/tools/my-command` |
| 为单个目标授予快照信任 | `shine trust grant app/example` |
| 为当前生效的全部目标授予快照信任 | `shine trust grant preset` |
| 授予开发信任（允许此本地来源后续代码修改） | `shine trust grant app/example --development` |
| 查看已有授权 | `shine trust list` |
| 撤销目标信任 | `shine trust revoke app/example` |

快照授权涵盖整个预设类别及已审阅的目标、来源层和能力，变化后需要重新审阅。`--development`
允许所显示本地来源中的代码继续修改。目标、能力、来源层或实际目录变化时，请重新审阅授权。
父目录链接改指其他位置、Shine 管理的 Git overlay 更换仓库或指定分支时也一样。每次操作前仍需检查计划。

`preset` 覆盖当前生效的目标，不包括将来新增的目标。旧授权即使仍可查看和撤销，也可能需要
重新审阅。已停用的 `allow_app_hooks` 和 `allow_sys_code` 不再授予信任，请使用上面的信任命令。

## Env 条目格式与说明

全局 `config.toml`、项目 `shine.config.toml` 的 `[env]`，以及各层 `shine.env.toml` 覆盖
文件，都支持两种等价的值格式：

```toml
[env]
PLAIN_VALUE = "example"
DETAILED_VALUE = { value = "example", description = "供构建任务使用的示例变量" }
```

- 字符串适合不需要补充说明的变量。
- 详细格式中的 `value` 参与 `env get`、模板替换、`env secret encrypt`、`env secret export` 和
  `env run --with`，行为与字符串格式相同。
- `description` 只用于 `shine env list` 的可读说明，不会传入子进程或模板。
- 当前配置中的内联 `description` 优先于预设 `<presets>/env.toml` 中的同名说明。
- `shine env set` 更新已有详细条目时会保留其 `description`。
- 字符串与仅有 `value` 的详细项只覆盖值并继承低层说明。只有显式 `description` 才替换说明；
  空字符串清空说明并阻止使用预设中的默认说明。
- 数字、数组、缺少字符串 `value` 等无效类型会报告文件路径和变量名，不会被静默忽略。

## 项目配置

需要项目值的命令从当前目录向上查找最近的 `shine.config.toml`。如果无法读取，请修复后重试。
在现有项目之外运行 `shine init` 会创建仅含空 `[env]` 表的配置文件。同目录已有的
`shine.env.toml` 随即参与项目取值。

将项目环境值写入 `[env]`。将 `secret_backend`、`age_recipients` 和 `gpg_recipients`
写在 `[env]` 之前的顶层：

```toml
secret_backend = "age"
age_recipients = ["age1qteammate..."]

[proxy]
disable = ["gh"]

[env]
API_URL = "https://staging.example.com"
```

预设来源、overlay、共享模板以及 `external_shell_mode`、
`app_default_dest_root`、`self_install_dest` 等安装设置均使用用户配置。运行旧脚本前请先检查，
即使在项目内，`shine preset link` 和 `shine preset unlink` 也会修改用户配置。

如果项目曾单独指定 overlay，请用 `shine env explain KEY` 逐一检查凭据及对应的 `KEY_SECRET`
来自哪里。先明确设置项目所需的值，再移除旧 overlay 设置，以免回退到个人凭据。

仅凭用户 `config.toml` 中的映射无法授权自动注入。在 `shine.config.toml` 中，唯一且已停用的
`[[env_proxy]]` 条目或在 `[proxy].disable` 中仅列出一次的命令都会保持停用。
Shine 2.14.2 会忽略 `[proxy].disable`，仍使用旧版本时请保留原有的停用条目。
旧项目启用项或重复规则会阻止对应命令运行。同一命令同时使用两种项目限制也算重复。请在项目内运行
`shine env proxy list`，先[核对包装器和规则](../guides/environment.md#为固定凭据变量安装透明代理)，再修改配置。

如果仍在使用旧的 `config.toml`、`.env.toml` 或全局 `env.toml`，请按
[旧配置恢复步骤](../troubleshooting.md#升级到-040-后提示旧配置文件)处理。

## 目录与来源优先级

Shine 以调用时所在的目录解析相对的 `--config-dir`、`SHINE_CONFIG_DIR` 和 `SHINE_PRESETS` 路径。
子进程继承解析后的绝对路径。任务通过 `--cwd` 切换目录时，这些路径保持不变，嵌套的 Shine 命令
从任务的工作目录查找项目。

Shine 依次按 `--config-dir`、`SHINE_CONFIG_DIR`、`~/.shine` 确定用户配置和运行时状态目录。
预设管理和补全按以下顺序选用第一个适用的基础来源。

1. 本次调用指定的 `SHINE_PRESETS`
2. 所选用户 `config.toml` 中的 `presets_dir`，相对路径以该文件所在目录为准
3. 自定义运行时下的 `presets/` 子目录，允许为空或不存在
4. `~/.shine` 对应的内置预设，即使显式指定该目录也一样

如果显式指定的来源缺失，请恢复目录或更改选择。Shine 不会自动回退到其他来源。
要继续使用 `~/.shine/presets/` 中自己的文件，请先检查内容，再用
`shine preset link ~/.shine/presets` 显式选择该目录。

外部预设或 overlay 根目录可以是符号链接；更改链接目标后需要重新审阅，失效的根目录链接会报错。
预设树内部的链接不会被包含，请使用普通文件和目录；套接字、设备等特殊文件会被拒绝。

外部 Shell 预设默认使用 `snapshot` 模式：修改来源后，需运行 `shine update` 和
`shine upgrade` 才能应用。仅在开发时使用 `external_shell_mode = "live"`；该模式下来源修改
会在下次调用时生效，必须授予开发信任（`--development`）。`target`、`runtime`、`transforms` 或 `env`
变化后仍需运行 `shine upgrade` 更新已安装命令。切换 snapshot/live 模式也需要更新已安装命令，
步骤见[外部 Shell 部署方式](../guides/custom-presets.md#选择外部-shell-的部署方式)。

升级 Shine 后，如果已安装的命令使用 Bun 或 Live 渲染，请分别在各套配置下运行
`shine --config-dir <DIR> upgrade shell/<CATEGORY>`，将 `<DIR>` 换成安装命令时的配置目录。
运行或查询旧命令不会更新启动器，旧启动器仍可能使用调用方的配置。安装了绑定配置目录的
新启动器后，Shine 2.14.2 无法再读取该目录的 Shell 安装记录。
需要更新已加载的函数或补全时，请[按 Shell 刷新并验证](../guides/shell-presets.md#refresh-shell-integration)。

更新后的启动器使用安装所属的用户环境渲染。Bun 命令可以从调用目录所在的项目读取已声明的输入。
未声明输入的普通 Bun 命令直接运行，通过 `SHINE_CONFIG_DIR` 将安装所属的配置目录传给嵌套的 Shine 调用。

Overlay 在选定的基础预设来源上按相同相对路径覆盖文件，不替代整棵目录。手动关联的
`presets_overlay_dir` 与 `presets_overlay_git` 互斥；使用 `shine preset overlay link` 可避免同时配置。
`presets_overlay_git` 和 `presets_overlay_git_branch` 仅用于全局 `config.toml`；
在任意目录执行 `shine preset overlay info` 均可查看用户选择。
关联命令克隆成功后，Git overlay 即可生效；手动填写配置时，则需先成功执行 `shine preset pull`。
本地检出会在后续拉取时强制镜像到远端状态，因此不要直接修改 `~/.shine/overlay/`。

## Env 值覆盖顺序

共享模板使用第 1–4 层。`shine env get` 等执行命令还使用第 5–6 层。第 2 层只使用用户 overlay。
同名环境值按以下顺序合并，后者覆盖前者。

1. 内置默认值（仅运行时兜底）；
2. 当前 overlay 的 `shine.env.toml`（共享基线）；
3. 全局 `config.toml` 的 `[env]`；
4. 全局 `shine.env.toml`；
5. 项目 `shine.config.toml` 的 `[env]`；
6. 项目 `shine.env.toml`。

`SHINE_CONFIG_DIR` 可将全局根目录改为 `~/.shine/` 之外的位置。显式保存的值即使等于默认值，
也会继续生效；从对应层删除后才恢复继承。单独存在 `shine.env.toml` 不构成项目。
项目 env 文件只从最近 `shine.config.toml` 所在目录读取，不合并多个祖先项目。

用 `shine env explain KEY` 查看值来源、描述来源、覆盖链和默认写入目标；默认不显示值，
`--reveal` 才显示且不会解密。旧版本用户请参阅
[升级与回退步骤](../guides/upgrading.md#从-23x-或更早版本升级环境分层)。

`shine.env.toml` 是不带 `[env]` 表头的覆盖文件，例如：

```toml
HTTP_PROXY_PORT = "7890"
PROXY_HOST = { value = "127.0.0.1", description = "本地代理主机" }
```

## 工作区环境 {#workspace-环境}

`shine.workspace.toml` 定义项目可用模式（mode）、环境源文件和项目共享的加密接收者：

```toml
version = 2

[env]
modes = ["development", "production"]
default_mode = "development"
override_process_env = false
files = [
  ".env.shine.toml",
  ".env.local.shine.toml",
  ".env.{mode}.shine.toml",
  ".env.{mode}.local.shine.toml",
]

[env.encryption]
gpg_recipients = ["user@example.com", "team-backup@example.com"]
# 也可使用 age 后端
# backend = "age"
# age_recipients = ["age1tag1qexample...", "age1qteammate..."]
```

环境源按 `files` 顺序合并。默认保留当前进程已经存在的变量；设置 `env.override_process_env = true` 后，改由工作区值覆盖。

使用 GPG 或 age 封存环境源或文件组时，Shine 优先从 `[env.encryption]` 读取后端及该后端的
接收者名单。写入普通环境缓存时也遵循这一规则。若有缺项，Shine 从所选工作区目录向上查找最近的
`shine.config.toml`，仍缺少的设置由用户配置补齐。从项目 A 运行命令并通过 `--workspace` 选择项目 B 时，
请在分享密文前检查 B 的设置。`shine env secret seal` 显式指定的 `--backend` 和 `--recipient` 优先级最高。

团队接收者名单放在 `[env.encryption]` 中。接收者是公开信息。私有身份文件及本机
`age_identity`/`age_identities` 路径不能提交到共享仓库。

创建包含普通变量和待封存密钥的环境源文件：

```toml
version = 1

[plain]
PUBLIC_VALUE = "example"

[secret]
API_TOKEN = false
```

| 环境源条目 | 含义 |
| --- | --- |
| `[plain]` 字符串 | 非敏感值 |
| `[secret]` 值为 `false` | 下次运行 `shine env secret seal` 时提示输入 |
| `[secret]` 值为 `true` | 保留此文件中已封存的值 |
| `[secret]` 字符串 | 等待封存的明文，不能提交 |
| `[payload].data` | Shine 写入的密文，不要手工填入 |

封存会加密待处理值，并将对应条目改为 `true`。`shine env run` 按环境源顺序合并普通值和解密值。

实际使用的后端或接收者名单变化后，普通工作区缓存会失效，源文件不会自动重新加密。
如果你取消解密缓存，或解密失败，`shine env run` 会停止，不会再尝试解密源文件。

请先检查能否使用所选密钥。如果缓存仍然无法解密，只移走报错中指明的缓存文件，然后重新运行命令。
Shine 会重新读取源文件，遇到加密内容时仍需使用相应的密钥。如果只是更新缓存失败，
Shine 会发出警告，并使用本次读取的值运行命令。

`shine env run --with KEY[=ALIAS]` 从运行命令的目录所对应的环境中先查找 `KEY_SECRET`，
再查找 `KEY`。即使指定了 `--workspace` 或 `--file-group`，显式注入的值仍使用用户配置中的
混合解密偏好，并覆盖工作区和当前进程中的同名变量。

## 工作区混合加密

`env.encryption.backend = "hybrid"` 要求工作区同时提供 `gpg_recipients` 和
`age_recipients`，每组至少一个非空项。GPG 项必须是本机已有公钥的完整 40 位十六进制
主密钥指纹。两组均不合并全局接收者；仅同时配置两组不会启用 hybrid。

工作区指定了 `backend = "hybrid"`，或环境源中包含混合密文时，`shine env run` 只使用
工作区中与所选后端对应的接收者名单加密本地缓存。如果该名单缺失或为空，Shine 会直接读取
环境源文件并跳过缓存。仅在文件组或 `--with` 映射中使用混合密文不会改变环境缓存规则。

在本机全局 `config.toml` 中设置 `hybrid_decrypt_backend = "gpg"` 或 `"age"`。
本机工作区操作可用工作区旁的 `shine.config.local.toml` 覆盖此字段；文件或字段缺失则继承
全局设置。共享的 `shine.config.toml` 不能覆盖或保存此偏好。将个人文件加入 `.gitignore`；
它只接受该字段，格式错误或未知字段会报错。此偏好只影响混合密文的解密选择，不授予密钥访问权限。
SSH Secret Broker 使用解密机器的选择，不接受远端个人配置。全局 `secret_backend` 只接受 `gpg` 或 `age`。

配置步骤和授权要求见[加密密钥与项目工作区](../guides/secrets-and-workspaces.md)。

## 工作区文件组 {#workspace-文件组}

工作区 version 3 支持 `file_groups.<名称>.files`，version 2 不支持：

```toml
version = 3

[env.encryption]
backend = "age"
age_recipients = ["age1qteammate..."]

[[file_groups.signing.files]]
source = "secrets/{mode}/signing.key.age"
target = ".secrets/{mode}/signing.key"
```

| 配置 | 要求 |
| --- | --- |
| 组名 | 字母、数字、短横线和下划线；每组必须包含文件 |
| `source` | 密文文件路径 |
| `target` | 明文文件路径 |
| 路径 | 相对工作区目录，可使用 `{mode}` |
| `env.files` | 声明文件组时可省略 |
| 加密设置 | 共享 `[env.encryption]`，不提供按组或按环境覆盖 |

封存、运行、导出、路径限制和明文清理步骤见[临时密钥文件](../guides/secrets-and-workspaces.md#workspace-secret-files)。

## 受管目录

以下路径位于全局根目录下，通常是 `~/.shine/`：

| 路径 | 用途 |
| --- | --- |
| `config.toml` | 全局配置 |
| `shine.env.toml` | 全局环境覆盖值 |
| `bin/` | 已安装命令入口，需要加入 `PATH` |
| `presets/` | 运行时预设，按 `app/`、`shell/`、`sys/` 分类 |
| `overlay/` | Shine 管理的 Git overlay，应修改上游仓库而非这份副本 |

Shine 还在这里保存安装记录、恢复文件和写入锁（`config-write.lock`）。不要手工删除后再期望 Shine 重新识别旧安装，
请使用对应的 `uninstall --dry-run` 和 `uninstall` 命令。旧服务残留的 `http/` 文件请按
[HTTP 服务迁移步骤](../guides/upgrading.md#清理旧版本的本地-http-服务)处理。

### 并发写入与锁文件

即使只运行 `shine init` 或修改项目 Env，Shine 也需要获取所选配置目录（默认 `~/.shine/`）中的 `config-write.lock`。
如果等待 30 秒超时，请等其他操作结束再重试，不要手动删除锁文件。升级或降级前请等待所有写入完成，
并发修改同一项目时使用同一版本和配置目录。若 Git 提示存在 `.shine.env.toml.shine.lock` 等旧锁文件，
请先核实来源再决定是否清理。
