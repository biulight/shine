---
title: SSH 会话、文件传输与远程密钥授权
sidebar_position: 6
---

# SSH 会话、文件传输与远程密钥授权

`shine ssh` 基于系统 `ssh` 客户端，提供三项可选增强能力：

- **文件传输（`shine local`）：** 在本机与 macOS/Linux 远端之间直接下载或上传文件。
- **按需转发环境变量：** 通过 `--with` / `--with-secret` 向远端会话或单次命令传入选定变量。
- **SSH Secret Broker（`--secret-broker`）：** 私钥或 YubiKey 始终留在本机，远端获批子命令在运行时按需请求本机解密。

:::info 前置条件
- 普通 SSH 连接和 `--with` / `--with-secret` 环境变量转发只需系统自带 `ssh`。
- 文件传输（`shine local`）和 SSH Secret Broker 都要求 macOS/Linux 远端安装兼容版本的 Shine。
  Windows 作为远端时，请用 `--remote-shell windows` 转发环境变量，无法使用文件传输或 Broker。
- Windows 可以作为文件传输的本机客户端，但无法进行 [Broker 交互确认和展示](#broker-client)。
:::

环境变量与密钥的本机管理方式见[管理环境变量与密钥](./environment.md#向远端命令提供变量与密钥)。

## 开启会话

按需选择一种连接方式：

| 操作 | 命令 |
| --- | --- |
| 打开交互远端 shell | `shine ssh user@example.com` |
| 指定 SSH 端口 | `shine ssh -p 2222 user@example.com` |
| 连接 IPv6 地址 | `shine ssh user@2001:db8::1` |
| 运行一条远端命令 | `shine ssh user@example.com uname -a` |

`shine ssh` 会把你提供的 SSH 参数传给系统 `ssh`。文件传输命令必须在 Shine 打开的远端 Shell 中运行。

以下文件传输命令用于 macOS 或 Linux 远端的默认 `posix` 模式。

目标路径要放在接收端的托管预设镜像之外，`--force` 也不能绕过此限制。下载时检查本机目标，上传时检查远端目标。
如果通配符或目录传输可能写入镜像或 `~/.shine/` 下的 Shine 账户控制文件，请另选独立的接收目录，例如 `./downloaded/`。
即使将 `SHINE_CONFIG_DIR` 指向其他位置，这些账户控制文件仍受保护。

传输中断时，已经复制的文件不会自动回滚。重试前请检查两端文件。

## 从远端下载到本机

在 `shine ssh` 打开的远端 Shell 中运行以下命令。允许覆盖前先预览目标；SCP 即使不带
`--force` 也可能覆盖已有文件。

| 操作 | 命令 |
| --- | --- |
| 下载到本地连接起始目录 | `shine local download ./logs/app.log` |
| 预览目标路径 | `shine local download ./logs/app.log ./downloaded/app.log --dry-run` |
| 允许覆盖目标文件 | `shine local download ./logs/app.log ./downloaded/app.log --force` |
| 直接使用 SCP | `shine local download ./logs/app.log --scp` |
| 下载目录 | `shine local download ./dist ./dist-copy` |

`download` 的来源路径由远端解析，目标路径由本机解析。未指定目标时，Shine 会把文件或目录放到本机启动 `shine ssh` 时所在目录，并沿用来源名称。

传输目录或在文件名中使用通配符时，请在两端安装 `rsync`。Rsync 默认跳过已有文件，添加 `--force` 可合并写入并覆盖已有文件。
即使指定 `--force`，Shine 也会排除 `.shine-seal.lock` 等持久锁文件。

从 Windows 发起传输时，请使用同一套 MSYS2 中的 `rsync` 和 `ssh`。在启动 `shine ssh` 的终端里，
用 `where.exe rsync` 和 `where.exe ssh` 检查查找顺序。如果优先找到 Windows 自带的 OpenSSH，
可能出现登录成功但 rsync 返回错误码 12 的情况。本机路径请使用 `C:/work/logs` 这样的盘符路径。
使用 rsync 时不支持 UNC 路径。

指定 `--scp`、自动回退或直接用 IPv6 地址连接时，Shine 会使用 SCP。此时只能传输文件，远端路径要写明具体名称。
使用 SCP 上传时，即使通配符只匹配一个文件，也要写明本机文件名。
如需通过 IPv6 使用 rsync，请用 SSH 主机别名连接。
SCP 即使不带 `--force` 也可能覆盖文件，`--dry-run` 只预览路径。

使用 rsync 时，在输入的命令中为含空格的路径和通配模式加引号：

```bash
shine local download './build output/*.log' ./downloaded/
shine local upload './release notes.txt' '/tmp/release files'
```

来源路径可以使用 `*`、`?` 和方括号模式。Rsync 会把上传目标中的这些字符当作文件名的一部分。

## 从本机上传到远端

仍在同一远端 Shell 中运行上传命令。先预览，只有明确需要覆盖时才使用 `--force`。
从 Windows 本机使用 SCP 上传时，请在本机源路径中使用正斜杠，例如 `logs/report.txt` 或 `C:/work/report.txt`。

| 操作 | 命令 |
| --- | --- |
| 预览上传 | `shine local upload ./release.tar.gz /tmp/release.tar.gz --dry-run` |
| 允许覆盖目标文件 | `shine local upload ./release.tar.gz /tmp/release.tar.gz --force` |
| 上传目录 | `shine local upload ./site /tmp/site` |

`upload` 的来源路径由本机解析，目标路径由远端解析。未指定目标时，Shine 会把文件或目录放到远端当前目录，并沿用来源名称。

上传目录时，Shine 会拒绝把文件覆盖成目录或把目录覆盖成文件。先运行 `--dry-run` 可以确认解析后的两端路径和覆盖结果。

本机传输路径必须是有效 UTF-8。本机路径提示只展开开头的 `~`；`$VAR` 和 `${VAR}`
保留为文件名文本。

## 查看连接状态

```bash
shine local status
```

用结果检查连接是否可达，并确认本机默认目录。若提示缺少会话变量，请用 `shine ssh` 重新连接。
连接或认证失败时，请检查 SSH 会话后再重试传输。

从 Windows 发起连接时，文件传输可能另开 SSH 连接，要求你在本机再次认证。
若使用 rsync 时提示无法传递含空格的 SSH 选项，请将该设置写入 SSH 配置中的主机别名下，
再用别名重新连接。改用 SCP 可能覆盖已有文件。

## 转发选定的环境变量

先在准备发起 SSH 的本机目录中，用 `shine env explain API_URL` 或
`shine env explain API_TOKEN_SECRET` 核对要转发的值来自哪个文件。
项目设置可能覆盖同名用户设置。将转发选项写在 SSH 目标之前。

| 操作 | 命令 |
| --- | --- |
| 转发普通变量 | `shine ssh --with API_URL dev` |
| 重命名转发变量 | `shine ssh --with LOCAL_NAME=REMOTE_NAME dev 'printenv REMOTE_NAME'` |
| 转发解密后的密钥 | `shine ssh --with-secret API_TOKEN dev` |

`--with` 只读取完全同名的明文 `[env]` 键，不会自动解密 `KEY_SECRET`；需要解密时必须显式使用 `--with-secret KEY[=ALIAS]`。值只写入远端进程环境，不写远端配置文件，但远端 shell 启动文件仍可能再次覆盖同名变量。

转发密钥意味着远端主机可以读取明文；本机或远端具有足够权限、或同一用户的其它进程也可能从进程参数或环境中看到它。只向可信主机转发必要的键，不要把令牌直接写在命令行中。

## 连接 Windows 远端

Windows OpenSSH 远端需要在 SSH 目标之前显式选择 PowerShell 包装器：

```bash
shine ssh --remote-shell windows --with-secret GH_TOKEN windows-host
shine ssh --remote-shell windows --with API_URL windows-host Get-ChildItem Env:API_URL
```

Shine 优先使用 PowerShell 7，否则使用 Windows PowerShell 5.1。打开交互式 Shell 时会加载
你的 PowerShell profile。执行单条命令时跳过 profile，默认不分配终端，便于脚本检查退出码。

如果命令需要终端，在主机名前加 `-t`。分配终端后，即使命令失败，Windows OpenSSH
也可能返回零。依赖退出码的自动化脚本可用 `-T` 明确禁用终端。

Windows 远端模式不支持 `shine local download`、`upload` 或 `status`。需要传文件时，
请使用系统 `scp`、`sftp` 或其他传输工具。

## 按需向远端命令提供密钥

若远端项目保存的是已封存的工作区密文，而私钥或 YubiKey 只留在本机，请使用 SSH Secret Broker。它不会把明文放进登录 shell：远端仅在运行一个已明确允许的子命令时，请求本机解密并注入该子进程。

这个功能只支持 macOS/Linux（POSIX）远端，且不能保护已被管理员、root 或同账号恶意进程控制的远端。目标程序运行期间仍能读取明文；对可改造的生产服务，优先采用短期凭据或工作负载身份。

### 检查本机 Broker 终端 {#broker-client}

直接请求（`--allow-secret`）、检查远端请求（`--secret-broker-inspect`）和录入策略
（`--secret-broker-enroll`）需要在发起连接的 macOS 或 Linux 主机上使用交互终端。
Windows 发起端无法展示 Broker 的审阅内容，也无法确认请求。给远端分配终端不能解决这个问题。

工作区和文件请求默认也需要本机确认。只有已用 `--trust-remote-session` 授权的会话中，
精确匹配唯一一条本机策略的请求才可免去这次确认。该选项会信任整个远端会话和同账号进程。
如需逐次审阅，请保留确认。直接请求始终需要确认。

### 参数一览

Shine 参数都放在 SSH 目标前。需要释放密钥时，使用 `--secret-broker` 开启会话；检查模式
（`--secret-broker-inspect`）和录入模式（`--secret-broker-enroll`）使用独立会话，三者不能组合。
所有 Broker 模式都要求 macOS/Linux（POSIX）远端，不能与 `--remote-shell windows` 同用。

`--secret-broker` 启动会话前可能要求你[核对本机身份路径](environment.md#升级后核对身份路径)，
即使会话只处理 Workspace 或文件请求、没有指定映射也一样。确认路径不会授权释放凭据。
无人值守启动前请先处理身份设置。

下文按任务给出示例，完整选项见 `shine ssh --help`。

### 为单条命令使用本机密钥

在发起端运行 `shine env explain API_TOKEN_SECRET` 核对当前目录选中的密文来源，再允许远端请求这个键。

```bash
# 本机：开启一个普通 POSIX SSH 会话；每次请求都需要本机确认。
shine ssh --secret-broker --allow-secret API_TOKEN dev

# 远端：只向下面这个子进程请求 API_TOKEN。
shine env run --no-workspace --secret-broker --secret API_TOKEN -- bun run build
```

`--allow-secret` 与远端的 `--secret` 必须一一对应，均可写成 `KEY=ALIAS`。这种直接请求只读取本机的 `KEY_SECRET` 密文，找不到时会拒绝，绝不退回明文 `KEY`；每次请求都必须在本机确认，`--trust-remote-session` 对它无效。

传入基础键名 `API_TOKEN`，不要带 `_SECRET` 后缀。本机密钥修改后请重新连接；已有会话继续使用
建立连接时选定的值。

### 授权项目命令

对于固定项目，先从**本机可信的项目副本**创建策略，允许所选密钥用于指定 SSH 目标、工作区版本、
模式和完整命令。策略不会保存明文：

```bash
shine env broker policy add \
  --name dev-api-build \
  --ssh-target dev \
  --workspace ~/src/acme-api/shine.workspace.toml \
  --mode development \
  --release DEPLOY_TOKEN \
  -- bun run build

shine ssh --secret-broker dev
```

`--release DEPLOY_TOKEN` 允许该工作区密钥提供给获批命令；创建策略时不会发送它。
多个键可以重复使用 `--release`，未列出的密钥不能释放。

也可改用 `--release-all-declared`，允许当前模式声明的全部密钥。两种方式不能组合，必须选择一种；
它只覆盖当前的键，不会自动允许后来新增的密钥。

远端在该项目目录运行匹配的命令：

```bash
shine env run --mode development --secret-broker -- bun run build
```

工作区值与本地 `env run` 一样按环境源顺序覆盖。后面的明文值会覆盖前面的密钥，被覆盖的
密钥不会发送到远端。后面的密钥声明会隐藏前面的明文值，即使该密钥没有获准释放。

默认逐次在本机确认。`--trust-remote-session` 影响同一会话中的工作区请求和文件请求，
两者都必须各自精确匹配唯一一条对应策略才能免确认。直接请求仍需逐次确认。
请先核对[会话信任范围](#broker-client)。

### 加载或更新策略

除默认的 `~/.shine/ssh-secret-broker.toml` 外，也可加载临时或团队策略文件：

```bash
shine ssh --secret-broker \
  --secret-broker-policy ~/.config/shine/staging-broker.toml \
  staging
```

策略文件须留在本机并保持私有。Unix 上文件须归当前用户所有，权限为 `0600`，且不能是符号链接。
可重复使用 `--secret-broker-policy` 加载多份文件；请求必须在全部文件中恰好匹配一条策略，
无匹配或多条匹配都会被拒绝。

策略变化前可检查差异，之后显式更新；命令参数不是通配匹配，变更 build 命令、mode 或环境源都需要重新审阅：

```bash
shine env broker policy diff dev-api-build \
  --workspace ~/src/acme-api/shine.workspace.toml \
  --mode development --release DEPLOY_TOKEN -- bun run build
shine env broker policy update \
  --name dev-api-build --ssh-target dev \
  --workspace ~/src/acme-api/shine.workspace.toml \
  --mode development --release DEPLOY_TOKEN -- bun run build
```

添加已有名称的策略会失败，不会覆盖原策略。更新时应使用 `--name` 并重新提供策略参数，
包括原有的项目或远端工作区限制；详见 `shine env broker policy update --help`。
策略发生变化时仍需审阅并确认。

使用 `shine env broker policy list` 查看策略列表，用 `shine env broker policy info <NAME>`
查看某项策略。审阅期间策略发生变化时，请检查新版本后重试。

### 审阅仅存在于远端的项目

没有可信本机副本时，先检查远端项目再创建策略。在本机开启 inspect 会话，在远端项目中运行
`describe`，审阅它的工作区、源文件、模式、命令及拟申请的密钥权限，并与本机策略比较：

```bash
# 本机
shine ssh --secret-broker-inspect dev

# 远端
cd /srv/acme-api
shine env broker describe --mode development \
  --release-all-declared -- bun run build
```

检查不会释放密钥或修改策略，`describe` 中的 `--release` 只说明拟申请的权限。
独立确认远端主机和项目可信后，重新以录入模式连接并创建策略：

```bash
# 本机
shine ssh --secret-broker-enroll --trust-remote-metadata dev

# 远端：仍然只发送描述，不会执行 build 或解密。
shine env broker describe --mode development \
  --release-all-declared -- bun run build
```

enroll 会在本机显示候选内容并要求本地确认后才写入策略；同名或重叠策略不会静默覆盖，应回到可信的本机副本使用 `policy diff` / `policy update` 审阅变更。

只有远端副本可用、且仍愿意采信其上报的元数据时，才可显式更新已有策略：

```bash
# 本机：指定要更新的已有策略。
shine ssh --secret-broker-enroll --trust-remote-metadata \
  --update-policy dev-api-build dev

# 远端：mode 与完整命令必须恰好匹配该策略中的一条允许规则。
shine env broker describe --mode development \
  --release-all-declared -- bun run build
```

策略必须匹配当前 SSH 目标及限定的工作区路径。确认前请在本机审阅拟议变更。
从远端元数据更新策略仍需信任该远端；有已验证的本机副本时，应优先使用它。

### 通过 Broker 读取混合加密密钥

使用混合加密密钥时，在 Broker 所在本机的全局配置中设置 `hybrid_decrypt_backend`。远端不能选择
解密后端或身份。除非本次会话已允许精确匹配策略的请求免确认，否则仍需本机批准；取消后不会
尝试其他后端。远端只收到获准的明文值，不会收到解密密钥。重新封存或变更接收者后，请重新
审阅并更新受影响的策略。

## 在本机授权密钥文件 {#file-secret-broker}

文件策略允许本机为 macOS/Linux（POSIX）远端解密指定文件。每个 SSH 目标的每种操作都需要单独授权，
环境变量策略不能授权文件访问。开始前请核对[本机 Broker 终端要求](#broker-client)。

下面以可信本地 overlay 中的 App 安装为例。授权升级时，请另取策略名并使用 `--operation upgrade`。
如果已有策略文件（默认为 `~/.shine/ssh-secret-broker.toml`），使用 `--migrate-file-policy` 前请先在本地妥善备份。
迁移会保留环境变量策略，但降级 Shine 不会恢复原格式。

在本机执行：

```bash
shine env broker policy add --name service-install --ssh-target server \
  --workspace ~/overlay/app/example/shine.workspace.toml \
  --remote-workspace /srv/example-service/shine.workspace.toml \
  --mode production --file-group credentials --app example --operation install \
  --migrate-file-policy
shine ssh --secret-broker server
```

在远端 Shell 中执行：

```bash
shine app install example
```

源文件变化后，先用 `shine env broker policy diff` 核对文件、目标路径和权限，
再用 `shine env broker policy update` 更新策略。更新时不能更换 SSH 目标。

没有可信的本地副本时，先在本机开启检查会话。

```bash
shine ssh --secret-broker-inspect server
```

在远端 Shell 中检查请求，无需解密文件：

```bash
shine env broker describe --app example --operation install \
  --mode production --file-group credentials
```

只有信任远端描述时才使用 `shine ssh --secret-broker-enroll --trust-remote-metadata server`。
在远端运行相同的 describe 命令并在本机确认，然后重新以 `--secret-broker` 连接。
`--update-policy NAME` 用于指定要替换的已有文件策略。检查和录入会话从不返回明文。

手动文件导出应省略 `--app`，为安装后的工作区单独授权 export 操作，然后在远端执行：

```bash
shine env workspace export --format files --workspace /srv/example-service/shine.workspace.toml \
  --mode production --file-group credentials --secret-broker
```

默认仍需本机确认。`--trust-remote-session` 只能在精确策略匹配后跳过确认；
私钥留在本机，但获准的明文会传到远端。手动导出拒绝覆盖已有目标，不会将文件纳入 App 管理；
其权限和清理仍由你负责。

## 版本兼容性 {#version-compatibility}

Shine 通道报告协议版本不匹配时，升级本地或远端较旧的 Shine，再重新连接。
用于自动化流程时，请提前协调两端的升级。
