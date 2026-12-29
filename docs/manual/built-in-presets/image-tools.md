---
title: Image tools
sidebar_position: 3
---

# Image tools

`image-tools` provides batch compression, resizing, and conversion for JPEG, PNG, and WebP on
**macOS, Linux, and Windows** while keeping the original images. Compression does not guarantee a smaller file.

## Install and use

Install Bun 1.3.14 or newer in `PATH`; Shine does not bundle Bun. No separate image library is needed.

Inspect and install the category (equivalent to `shine install shell/image-tools`; Shine displays the
full plan and defaults to No before writing):

```bash
shine info shell/image-tools
shine shell install image-tools
```

If you only need compression, install `shine shell install image-tools/img-compress` instead. Open a new terminal
or reload your shell profile, then choose the operation you need:

| Operation | Example |
| --- | --- |
| Compress a file and the images in a directory | `img-compress photo.jpg screenshots/` |
| Resize to a maximum width of 1280 and save to another directory | `img-resize --width 1280 --output-dir ./resized photos/` |
| Convert to WebP at quality 75 | `img-convert --format webp --quality 75 --output-dir ./webp hero.png gallery/` |

For updates and removal (for example, `shine shell uninstall image-tools --dry-run`), follow
[Manage shell presets](../guides/shell-presets.md).

## Options and defaults

| Option / variable | Applies to | Details |
| --- | --- | --- |
| `--quality <1-100>` / `IMAGE_QUALITY` (default `80`) | All commands | Applies to JPEG and WebP; PNG uses a fixed compression level. |
| `--width`, `--height` / `IMAGE_MAX_WIDTH` (`1920`), `IMAGE_MAX_HEIGHT` (`1080`) | `img-resize` | Maximum output dimensions; images already within bounds are skipped without writing a file. |
| `--format <jpg\|jpeg\|png\|webp>` (required) | `img-convert` | Target format; images already in that format are skipped. |
| `--output-dir <DIR>`, `--force` | All commands | Write outputs to `<DIR>` (flattened); `--force` overwrites existing outputs but never replaces input files. |

Set a personal default with `shine env set IMAGE_QUALITY 75 --global`, or a project override with
`--project`. Installed commands read these [environment settings](../guides/environment.md#inspect-and-set-values)
at run time.

## Batch behavior and errors

Each command accepts multiple file or directory inputs. A directory scan processes direct JPEG,
PNG, and WebP children only; it never recurses. Empty directories and direct symbolic-link
arguments are rejected as failures (symbolic links inside a scanned directory are skipped). Without `--output-dir`, output stays beside its source as `photo.compressed.jpg`,
`photo.resized.jpg`, or the selected conversion extension. An output directory flattens the selected
inputs, so duplicate target names fail explicitly.

Batch processing continues after an individual failure and returns a nonzero status if any item
failed. The first 20 failures appear in the terminal. If there are more, the complete list is also
written to a uniquely named `image-tools-errors-*.log` under `--output-dir`, or the current directory
when no output directory was supplied.

If you customize these scripts through an overlay or external source, run `shine upgrade` to apply
script edits to installed commands.
