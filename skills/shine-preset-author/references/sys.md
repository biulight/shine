# Sys preset authoring

Use a sys preset for operating-system bootstrap items, shell integrations, or
managed system resources. The category name is Shine's OS id (for example
`macos`, `ubuntu`, or `windows`). Use the skill's isolated scaffolding workflow;
sys presets must use `version = 2`.

## Bootstrap items

Every init item needs a unique `id`, non-empty `label`, one `detect` declaration,
and one `install` declaration. Detection may use a command, path, or non-empty
`any` probe list. Installation is either a supported package provider or a safe
relative script path. Keep installation scripts inside the category.

Profiles list known init item ids. `default_profile`, when present, must name a
defined profile. Profiles cannot include managed-mode items.

Each `[[items]]` entry may have an item-local capability statement. Fixed package
providers and typed managed targets need no empty table. Core automatically marks
scripts and executable profile content as unisolated; do not repeat the script path
or provider command. Optional command/filesystem/network/system entries are review
context. Environment inputs and Administrator authorization remain explicit when
Shine injects or elevates them. No statement makes script behavior statically provable.

## Shell integration and managed resources

Each shell integration selects at least one supported shell and exactly one of
`path`, `env`, `eval`, `source`, `aliases`, or `fragment`. Fragment paths are
relative, remain inside the category, and must be valid UTF-8. Validation reads
but never executes fragments or scripts.

Use `mode = "managed"` with `driver = "split-dns"` for private DNS. Declare
`config.domain_env` and `config.servers_env` in `required_env`. Keep bootstrap
fields out of managed items. Use an App category for file delivery.

Capability statements do not grant trust; external or overlay scripts and executable profile
content remain blocked until the user grants the current canonical target-scoped complete OS snapshot.

For host-matching bootstrap dry-runs, follow
[verification](verification.md#isolated-runtime-dry-run).
