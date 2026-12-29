---
title: 代理命令
sidebar_position: 4
---

# 代理命令

`proxy` 预设提供设置和清除终端、包管理器代理的命令，支持 **macOS、Linux 和 Windows**。

## 安装与使用

通过 [Shine 环境设置](../guides/environment.md#查看和设置变量)指定已有代理服务器。
内置默认值为 `PROXY_HOST = 127.0.0.1`、`HTTP_PROXY_PORT = 6152`、`SOCKS5_PROXY_PORT = 6153`、`PROXY_NO_PROXY = localhost,127.0.0.1,::1`。只需覆盖与你代理服务器不同的项（共享脚本只读用户设置，因此使用 `--global`）：

```bash
shine env set PROXY_HOST 127.0.0.1 --global
shine env set HTTP_PROXY_PORT 7890 --global
shine env set SOCKS5_PROXY_PORT 7891 --global
shine env set PROXY_NO_PROXY 'localhost,127.0.0.1,::1' --global
```

如果配置了多层环境文件，可在项目外用 `shine env explain HTTP_PROXY_PORT` 核对最终生效的用户值，确认无误后安装：

```bash
shine shell install proxy
```

安装后打开新的 Shell，按需选择操作：

| 操作 | 命令 |
| --- | --- |
| 使用 HTTP（默认） | `setproxy` 或 `setproxy http` |
| 使用 SOCKS5（注意拼写为 `sock5`，没有第二个 `s`） | `setproxy sock5` |
| 检查当前会话代理变量 | macOS/Linux：`printenv http_proxy https_proxy all_proxy`<br />PowerShell：`Get-ChildItem Env:http_proxy, Env:https_proxy, Env:all_proxy` |
| 清除代理相关的会话变量与 Yarn 代理条目 | `usetproxy` |

即使选择 SOCKS5，npm、pnpm 和 Yarn 仍使用 HTTP 代理。`setproxy` 会将当前会话中 npm 和
pnpm 的 registry 设为 `https://registry.npmjs.org/`。`usetproxy` 会清除代理和 registry 设置，
包括你自行设定的值，也不会恢复原值。

关闭终端后，Yarn 的代理设置仍会保留。即使 Yarn 报错，当前会话的改动也已生效。
解决错误后，请在原目录重新执行同一条命令。

`PROXY_NO_PROXY` 用于设置 `NO_PROXY` 和 `no_proxy`，默认为 `localhost,127.0.0.1,::1`。
修改代理变量后，先用 `shine update shell/proxy` 查看变化，再用 `shine upgrade shell/proxy` 应用更新。

如需预览或卸载，运行 `shine shell uninstall proxy --dry-run`（确认后去掉 `--dry-run`）。通用管理说明见[管理 Shell 预设](../guides/shell-presets.md)。
