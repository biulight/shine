---
title: SSH 会话与文件传输
sidebar_position: 8
---

# SSH 会话与文件传输

`shine ssh` 基于系统 `ssh` 客户端，提供以下常用能力：

- **文件传输（`shine local`）：** 在本机与 macOS/Linux 远端之间直接下载或上传文件。
- **按需转发环境变量：** 通过 `--with` / `--with-secret` 向远端会话或单次命令传入选定变量。
- **远端按需解密：** 如需让私钥或 YubiKey 始终留在本机、仅在运行获批远端命令时按需解密，请参见 [SSH 密钥授权（Secret Broker）](./ssh-secret-broker.md)。

:::info 前置条件
- 普通 SSH 连接和 `--with` / `--with-secret` 环境变量转发只需系统自带 `ssh`。
- 文件传输（`shine local`）要求 macOS/Linux 远端安装兼容版本的 Shine。Windows 作为远端时，请用 `--remote-shell windows` 转发环境变量，无法使用文件传输。
:::

环境变量与密钥的本机管理方式见[管理环境变量与命令包装器](./environment.md#向远端命令提供变量与密钥)。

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

目标路径要放在接收端 Shine 管理的预设镜像之外，`--force` 也不能绕过此限制。下载时检查本机目标，上传时检查远端目标。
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

## 需要远端按需解密？

如果想让私钥和硬件令牌始终留在本机、仅在运行获批远端命令时按需解密变量或密钥文件，请继续阅读
[SSH 密钥授权（Secret Broker）](./ssh-secret-broker.md)。

## 版本兼容性 {#version-compatibility}

Shine 通道报告协议版本不匹配时，升级本地或远端较旧的 Shine，再重新连接。
用于自动化流程时，请提前协调两端的升级。
