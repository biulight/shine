#[cfg(unix)]
use std::path::PathBuf;

#[test]
fn agent_provider_config_is_embedded_auxiliary_data_on_every_platform() {
    use shine_core::runtime::RuntimePlatform;
    for platform in [
        RuntimePlatform::Macos,
        RuntimePlatform::Linux,
        RuntimePlatform::Windows,
    ] {
        let runtime = super::support::runtime(platform);
        let categories = runtime.shell_categories(Some("agent")).unwrap();
        let agent = categories.first().unwrap();
        assert_eq!(agent.files.len(), 1);
        assert_eq!(agent.files[0].command_name, "ccenv");
        assert_eq!(agent.files[0].source_rel, std::path::Path::new("cc.ts"));
        assert_eq!(
            runtime
                .presets()
                .get("shell/agent/cc.providers.toml")
                .unwrap(),
            include_bytes!("../../presets/shell/agent/cc.providers.toml")
        );
    }
}

#[test]
fn embedded_shell_metadata_includes_utils_and_describes_all_proxy_scripts() {
    let cats = super::support::runtime(shine_core::runtime::RuntimePlatform::Linux)
        .shell_categories(None)
        .unwrap();
    assert!(
        cats.iter().any(|c| c.name == "utils"),
        "utils category missing"
    );
    let proxy = cats
        .iter()
        .find(|c| c.name == "proxy")
        .expect("proxy category missing");
    assert!(!proxy.files.is_empty());
    for script in &proxy.files {
        assert!(
            !script.description.is_empty(),
            "{} should have a description",
            script.source_rel.display()
        );
    }
}

#[cfg(unix)]
#[test]
fn copyfile_sends_only_complete_osc52_payloads() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    let root = std::env::temp_dir().join(format!("shine-copyfile-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    let script = cli::presets::read_embedded_asset_bytes("shell/utils/copyfile.sh").unwrap();
    fs::write(root.join("copyfile.sh"), script).unwrap();
    let input = root.join("sample file");
    let command = || {
        let mut cmd = Command::new("/bin/bash");
        cmd.current_dir(&root)
            .env_clear()
            .env("PATH", ".:/usr/bin:/bin")
            .args(["copyfile.sh", "sample file"]);
        cmd
    };
    let assert_rejected = || {
        let output = command().output().unwrap();
        assert!(!output.status.success(), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(!output.stderr.is_empty(), "{output:?}");
    };
    assert_rejected(); // Missing file.
    let binary: Vec<u8> = (0..=255).collect();
    for contents in [b"hello\n".as_slice(), &binary, b""] {
        fs::write(&input, contents).unwrap();
        let output = command().output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let expected = format!(
            "\x1b]52;c;{}\x07Copied file contents to local clipboard via OSC52: sample file\n",
            STANDARD.encode(contents)
        );
        assert_eq!(output.stdout, expected.as_bytes());
    }

    fs::write(&input, b"data").unwrap();
    fs::set_permissions(&input, fs::Permissions::from_mode(0o000)).unwrap();
    // Privileged test runners may still read mode-000 files.
    if fs::File::open(&input).is_err() {
        assert_rejected();
    }
    fs::set_permissions(&input, fs::Permissions::from_mode(0o600)).unwrap();

    for tool in ["base64", "tr"] {
        let stub = root.join(tool);
        fs::write(&stub, "#!/bin/sh\ncat >/dev/null\nprintf 'cGFy'\nexit 7\n").unwrap();
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o700)).unwrap();
        assert_rejected();
        fs::remove_file(stub).unwrap();
    }

    // Give printf a read-only descriptor so it cannot send the OSC sequence.
    let failed_write = command()
        .stdout(fs::File::open(&input).unwrap())
        .output()
        .unwrap();
    assert!(!failed_write.status.success(), "{failed_write:?}");
    assert!(!String::from_utf8_lossy(&failed_write.stderr).contains("echo:"));
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn proxy_scripts_fail_fast_when_not_sourced() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let preset_dir = manifest_dir.join("presets/shell/proxy");

    for script in ["set_proxy.sh", "uset_proxy.sh"] {
        let output = std::process::Command::new("bash")
            .arg(preset_dir.join(script))
            .output()
            .expect("proxy script should run under bash");

        assert!(
            !output.status.success(),
            "{script} should fail when executed directly"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("must be sourced"),
            "{script} should explain source requirement: {stderr}"
        );
    }
}

#[test]
fn setproxy_only_declares_yarn_and_never_probes_the_network() {
    use shine_core::runtime::RuntimePlatform;
    for platform in RuntimePlatform::ALL {
        let runtime = super::support::runtime(platform);
        let categories = runtime.shell_categories(Some("proxy")).unwrap();
        let entry = categories[0]
            .files
            .iter()
            .find(|f| f.command_name == "setproxy")
            .unwrap();
        let permissions = entry.permissions.as_ref().unwrap();
        assert!(permissions.network.is_empty(), "{platform:?}");
        assert_eq!(permissions.commands, ["yarn"], "{platform:?}");
        let script = rendered_setproxy(entry.source_rel.to_str().unwrap());
        for obsolete in [
            "auto",
            "nc -z",
            "lsof",
            "netstat",
            "telnet",
            "TcpClient",
            "Test-ShineTcpPort",
            "Test-NetConnection",
        ] {
            assert!(
                !script.contains(obsolete),
                "{platform:?} still references {obsolete}"
            );
        }
    }
}

fn rendered_setproxy(file: &str) -> String {
    let script = cli::presets::read_embedded_asset_bytes(&format!("shell/proxy/{file}")).unwrap();
    std::str::from_utf8(&script)
        .unwrap()
        .replace("@@PROXY_HOST@@", "127.0.0.1")
        .replace("@@HTTP_PROXY_PORT@@", "8180")
        .replace("@@SOCKS5_PROXY_PORT@@", "8181")
        .replace("@@PROXY_NO_PROXY@@", "localhost,::1")
}

#[cfg(unix)]
#[test]
fn proxy_commands_preserve_shell_state_and_report_yarn_failures() {
    use std::{fs, process::Command};

    let root = std::env::temp_dir().join(format!("shine-setproxy-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    fs::write(root.join("setproxy"), rendered_setproxy("set_proxy.sh")).unwrap();
    fs::write(root.join("usetproxy"), rendered_setproxy("uset_proxy.sh")).unwrap();

    for shell in ["/bin/bash", "/bin/zsh"] {
        if shell == "/bin/zsh" && !std::path::Path::new(shell).exists() {
            continue;
        }
        let output = Command::new(shell)
            .current_dir(&root)
            .env_clear()
            .env("HOME", &root)
            .env("PATH", &root)
            .env("SHINE_CONFIG_DIR", root.join("state"))
            .args(["-f", "-c", r#"
set -e
fail() { echo "$*" >&2; exit 1; }
setproxy() { source ./setproxy "$@"; }
usetproxy() { source ./usetproxy; }
nc() { echo nc >>calls; }
lsof() { echo lsof >>calls; }
netstat() { echo netstat >>calls; }
telnet() { echo telnet >>calls; }
timeout() { echo timeout >>calls; }
yarn() {
    echo "yarn $*" >>calls
    if [ "$1" = --version ]; then echo "$version"; fi
    if [ "$1" = "$broken" ] || [ "${3-}" = "$broken" ]; then
        echo mock-denied >&2
        return 17
    fi
}
version=4.6.0 broken=none

export MODE=before PROXY_HOST=caller HTTP_PROXY_PORT=9 SOCKS5_PROXY_PORT=10
PROXY_NO_PROXY=keep SOCKS5_PROXY=old yarn_version=mine
snapshot() {
    for key in "$@"; do
        typeset -p "$key" 2>/dev/null || echo "unset $key"
    done
}
internals() {
    snapshot MODE PROXY_HOST HTTP_PROXY_PORT SOCKS5_PROXY_PORT PROXY_NO_PROXY SOCKS5_PROXY \
        mode proxy_host http_port socks_port bypass host port \
        yarn_version yarn_configured proxy_address proxy_type tool_proxy
}
proxies() {
    snapshot http_proxy HTTP_PROXY https_proxy HTTPS_PROXY all_proxy ALL_PROXY no_proxy NO_PROXY \
        npm_config_proxy npm_config_https_proxy npm_config_registry \
        NPM_CONFIG_PROXY NPM_CONFIG_HTTPS_PROXY NPM_CONFIG_REGISTRY
}
original=$(internals)
clean() {
    [ "$(internals)" = "$original" ] || fail "caller variables changed"
    for fn in check_socks5_proxy set_proxy _shine_setproxy_main _shine_setproxy_finish _shine_usetproxy_main; do
        if command -v "$fn" >/dev/null; then fail "leaked function: $fn"; fi
    done
}
invalid() {
    before=$(proxies)
    : >calls
    if setproxy "$@" >out 2>err; then fail "accepted $*"; else [ "$?" = 1 ]; fi
    [ ! -s calls ] || fail "unexpected tools: $(<calls)"
    [ ! -s out ] && [ -s err ] || fail "expected diagnostic on stderr only"
    [ "$(proxies)" = "$before" ] || fail "proxy state changed after $*"
    clean
}
valid() {
    expected=$1
    shift
    : >calls
    setproxy "$@" >/dev/null
    clean
    /bin/sh -ec '
        for value in "$http_proxy" "$HTTP_PROXY" "$https_proxy" "$HTTPS_PROXY" "$all_proxy" "$ALL_PROXY"; do
            [ "$value" = "$1" ]
        done
        [ "$no_proxy" = localhost,::1 ]
        [ "$NO_PROXY" = "$no_proxy" ]
        for value in "$npm_config_proxy" "$NPM_CONFIG_PROXY" "$npm_config_https_proxy" "$NPM_CONFIG_HTTPS_PROXY"; do
            [ "$value" = http://127.0.0.1:8180 ]
        done
        [ "$npm_config_registry" = https://registry.npmjs.org/ ]
        [ "$NPM_CONFIG_REGISTRY" = "$npm_config_registry" ]
    ' check "$expected"
    log=$(<calls)
    [ "$log" = "yarn --version
yarn config set httpProxy http://127.0.0.1:8180
yarn config set httpsProxy http://127.0.0.1:8180" ] || fail "unexpected tool calls: $log"
}
empty=$(proxies)
invalid auto
invalid socks5
invalid http extra
export HTTP_PROXY=http://custom https_proxy= ALL_PROXY=socks5://old npm_config_registry=custom
invalid socks5
valid socks5://127.0.0.1:8181 sock5
invalid socks5
invalid auto
valid http://127.0.0.1:8180
valid http://127.0.0.1:8180 http
invalid socks5
valid socks5://127.0.0.1:8181 sock5
valid http://127.0.0.1:8180

for broken in --version httpProxy httpsProxy; do
    for action in setproxy usetproxy; do
        : >calls
        if "$action" >out 2>err; then fail "$action ignored $broken failure"; else [ "$?" = 17 ]; fi
        case "$(<out)" in
            *"setup complete"*|*"was updated"*|*"have been removed"*|*"was not set"*) fail "false success" ;;
        esac
        case "$(<err)" in
            *mock-denied*Yarn*) ;;
            *) fail "missing failure diagnostic: $(<err)" ;;
        esac
        if [ "$broken" = --version ]; then [ "$(<calls)" = "yarn --version" ]; fi
        if [ "$action" = setproxy ]; then
            [ "$HTTP_PROXY" = http://127.0.0.1:8180 ]
        else
            [ "$(proxies)" = "$empty" ] || fail "session cleanup failed"
        fi
        clean
    done
done
broken=none
set -u
export HTTP_PROXY=http://old
: >calls
usetproxy >/dev/null
[ "$(proxies)" = "$empty" ]
[ "$(<calls)" = "yarn --version
yarn config unset httpProxy
yarn config unset httpsProxy" ] || fail "wrong Yarn cleanup: $(<calls)"
version=1.22.22
: >calls
setproxy sock5 >/dev/null
usetproxy >/dev/null
[ "$(<calls)" = "yarn --version
yarn config set proxy http://127.0.0.1:8180
yarn config set https-proxy http://127.0.0.1:8180
yarn --version
yarn config delete proxy
yarn config delete https-proxy" ] || fail "wrong Classic calls: $(<calls)"
unset -f yarn
setproxy >/dev/null
usetproxy >/dev/null
export https_proxy=http://user:private-marker@example.invalid
usetproxy >out 2>&1
case "$(<out)" in *private-marker*) fail "printed proxy credentials" ;; esac
usetproxy >/dev/null
[ "$(proxies)" = "$empty" ]
clean
"#])
            .output()
            .unwrap();
        assert!(output.status.success(), "{shell}: {output:?}");
    }
    fs::remove_dir_all(root).unwrap();
}

#[cfg(windows)]
#[test]
fn powershell_proxy_commands_validate_input_and_report_yarn_failures() {
    use std::{fs, process::Command};

    let root = std::env::temp_dir().join(format!("shine-setproxy-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    fs::write(
        root.join("setproxy.ps1"),
        rendered_setproxy("set_proxy.ps1"),
    )
    .unwrap();
    fs::write(
        root.join("usetproxy.ps1"),
        rendered_setproxy("uset_proxy.ps1"),
    )
    .unwrap();
    let output = Command::new("powershell.exe")
        .current_dir(&root)
        .env("SHINE_CONFIG_DIR", root.join("state"))
        .args(["-NoProfile", "-NonInteractive", "-Command", r#"
$ErrorActionPreference = 'Stop'
$env:PATH = $PWD.Path
function setproxy { . .\setproxy.ps1 @args }
function usetproxy { . .\usetproxy.ps1 }
$version = '4.6.0'
$broken = 'none'
function yarn {
    $global:calls += ,($args -join ' ')
    $global:LASTEXITCODE = if ($args -contains $broken) { 17 } else { 0 }
    if ($args[0] -eq '--version') { $version }
}
function Test-NetConnection { throw 'unexpected network probe' }
function Get-NetTCPConnection { throw 'unexpected network probe' }
$keys = 'HTTP_PROXY','HTTPS_PROXY','ALL_PROXY','NO_PROXY','NPM_CONFIG_PROXY','NPM_CONFIG_HTTPS_PROXY','NPM_CONFIG_REGISTRY'
foreach ($key in $keys) { [Environment]::SetEnvironmentVariable($key, $null) }
function state {
    foreach ($key in $keys) { "$key=$([Environment]::GetEnvironmentVariable($key))" }
}
function invalid {
    $before = (state) -join '|'
    $global:calls = @()
    try { setproxy @args; throw 'invalid mode accepted' } catch {
        if ($_.Exception.Message -notlike 'Invalid argument:*') { throw }
    }
    if ($global:calls.Count -or ((state) -join '|') -ne $before) { throw 'invalid mode had side effects' }
}
function valid($expected) {
    $global:calls = @()
    setproxy @args
    $http = 'http://127.0.0.1:8180'
    $wanted = @($expected,$expected,$expected,'localhost,::1',$http,$http,'https://registry.npmjs.org/')
    for ($i = 0; $i -lt $keys.Count; $i++) {
        if ([Environment]::GetEnvironmentVariable($keys[$i]) -ne $wanted[$i]) { throw "wrong $($keys[$i])" }
    }
    if (($global:calls -join '|') -ne "--version|config set httpProxy $http|config set httpsProxy $http") {
        throw 'unexpected Yarn arguments'
    }
}
$empty = (state) -join '|'
$env:HTTP_PROXY = 'http://user:private-marker@example.invalid'
if ((usetproxy *>&1 | Out-String) -match 'private-marker') { throw 'printed proxy credentials' }
invalid auto
$env:HTTP_PROXY = 'http://custom'
invalid socks5
valid 'http://127.0.0.1:8180'
valid 'socks5://127.0.0.1:8181' sock5
invalid auto
invalid http extra
valid 'http://127.0.0.1:8180' http
foreach ($broken in '--version','httpProxy','httpsProxy') {
    foreach ($command in 'setproxy','usetproxy') {
        $global:calls = @()
        try { & $command; throw "ignored failure in $command" } catch {
            if ($_.Exception.Message -notlike 'Session proxies *but Yarn*') { throw }
        }
        if ($broken -eq '--version' -and $global:calls.Count -ne 1) { throw 'wrote after version failure' }
        if ($command -eq 'setproxy' -and $env:HTTP_PROXY -ne 'http://127.0.0.1:8180') { throw 'not set' }
        if ($command -eq 'usetproxy' -and ((state) -join '|') -ne $empty) { throw 'not cleared' }
    }
}
$broken = 'none'
foreach ($version in '4.6.0','1.22.22') {
    $global:calls = @()
    usetproxy
    $expected = if ($version -like '1.*') { 'config delete proxy|config delete https-proxy' }
                else { 'config unset httpProxy|config unset httpsProxy' }
    if (($global:calls -join '|') -ne "--version|$expected") { throw 'wrong Yarn cleanup' }
}
"#])
        .output()
        .unwrap();
    fs::remove_dir_all(root).unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[tokio::test]
async fn shipped_proxy_templates_report_missing_inputs_on_each_platform() {
    use shine_core::runtime::{RealHost, RuntimePlatform, plan_preset_path};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("presets");
    for platform in RuntimePlatform::ALL {
        let report = plan_preset_path(&RealHost, &root, &root.join("shell/proxy"), platform).await;
        assert!(report.valid && !report.ready, "{platform:?}: {report:?}");
        assert!(
            report
                .plans
                .iter()
                .flat_map(|plan| &plan.steps)
                .any(|step| step.target == "shell/proxy/setproxy"
                    && step.diagnostic_codes == ["shell_template_inputs_missing"])
        );
    }
}
