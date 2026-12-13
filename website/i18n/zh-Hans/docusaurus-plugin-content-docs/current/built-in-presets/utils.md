---
title: Shell 小工具
sidebar_position: 5
---

# Shell 小工具

`utils` 预设提供导入 Shine 变量、同步终端主题和复制文件内容到剪贴板的命令。

## 安装

查看并安装整个类别（也可只装单个命令，如 `shine shell install utils/copyfile`；写入前 Shine 会展示完整计划并默认选「否」），安装后打开新终端：

```bash
shine info shell/utils
shine shell install utils
```

请直接调用安装后的命令名，不要手动执行预设目录里的脚本：`shine-env-export` 和 `shine-theme-sync`
以 Shell 函数方式运行，才能直接修改当前终端会话的变量。卸载前可用 `shine shell uninstall utils --dry-run`
预览；通用操作见[管理 Shell 预设](../guides/shell-presets.md)。

## 导出变量 {#export-a-value}

```bash
shine-env-export MY_TOKEN --as API_TOKEN
```

该命令将 Shine 明文值或解密后的 `<KEY>_SECRET` 导入当前 Shell。导出的值会留给后续命令使用；
只有一个程序需要时，使用[单次注入](../guides/environment.md#只向一个命令提供变量)。加密准备及
导出限制见[环境密钥](../guides/environment.md#使用-gpg-加密值)。

## 应用终端主题 {#terminal-theme}

```bash
shine-theme-sync
```

该命令将 `SHINE_TERMINAL_THEME` 和 `BAT_THEME` 应用到当前会话，无需额外 `eval`。检测行为、
profile 自动同步及 SSH 转发见[同步终端主题](../guides/terminal-theme-sync.md)。

## 复制文件到剪贴板 {#copy-a-file-to-the-clipboard}

```bash
copyfile ./notes.txt
```

`copyfile` 通过终端的 OSC 52 转义序列把文件内容写入本地剪贴板，特别适合在 SSH 远端把文件内容直接复制到本机。
它仅支持 Unix（macOS/Linux），且终端（或 tmux 等终端复用器）需要允许 OSC 52 剪贴板写入。
