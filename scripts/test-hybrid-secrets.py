#!/usr/bin/env python3
"""Controlled hybrid CLI regressions; no real keys or non-stdlib Python dependencies.

Build Shine first, then run: python3 scripts/test-hybrid-secrets.py [path/to/shine]
All config, identities, tool stand-ins, caches and source fixtures use a disposable
sandbox. The fake wrappers are intentionally plaintext and must never be used with
real secrets. For real GPG/age interoperability use the ignored Rust test.
"""

import base64
import hashlib
import json
import os
import pathlib
import re
import select
import subprocess
import sys
import tempfile

if os.name != "posix":
    raise SystemExit("This test requires POSIX shell tool stand-ins.")

binary = str(
    pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else "target/debug/shine").resolve()
)
with tempfile.TemporaryDirectory(prefix="shine-hybrid-cli-") as tmp:
    root = pathlib.Path(tmp)
    tools = root / "tools"
    tools.mkdir()
    config = root / "config"
    config.mkdir()
    workspace = root / "shine.workspace.toml"
    identity = root / "identity"
    identity.write_text("test identity")
    trace = root / "trace"
    counter = root / "counter"
    script = r"""#!/bin/sh
tool=${0##*/}
if [ "$1" = --version ]; then
 if [ "$tool" = gpg ]; then printf 'gpg (GnuPG) 2.4.7\n'; else printf 'v1.3.2\n'; fi
 exit 0
fi
operation=encrypt
for arg in "$@"; do
 case "$arg" in --list-keys) operation=list;; --decrypt|-d) operation=decrypt;; esac
 last=$arg
done
if [ "$operation" = list ]; then
 printf 'pub:u:2048:1:0000000000000000:0:0:::::e:\nfpr:::::::::AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA:\n'
 exit 0
fi
if [ "$operation" = decrypt ]; then
 printf 'decrypt-%s\n' "$tool" >> "$TRACE"
 if [ "$DIAGNOSTIC_HANDSHAKE" = 1 ]; then
  printf 'SCAN_NOW\n' >&2
  read acknowledgement
 fi
 if [ "$DIAGNOSTIC_BYTES" != 0 ]; then
  /usr/bin/head -c "$DIAGNOSTIC_BYTES" /dev/zero | /usr/bin/tr '\000' D >&2
 fi
 if [ "$CASE" = diagnostic-fail ]; then exit 24; fi
 if [ "$CASE" = fail-decrypt ]; then exit 24; fi
 /bin/cat "$last"
 exit 0
fi
input=$(/bin/cat)
if [ "$input" = 'shine hybrid recipient preflight v1' ]; then
 printf 'probe-%s\n' "$tool" >> "$TRACE"
 printf probe
 exit 0
fi
printf 'encrypt-%s\n' "$tool" >> "$TRACE"
if [ "$tool" = age ]; then
 case "$CASE" in
 fail-age) exit 23;;
 edit-workspace) printf '\n# concurrent policy edit\n' >> "$WORKSPACE";;
 edit-source) printf '# external source edit\n' > "$SOURCE";;
 remove-source) /bin/rm "$SOURCE";;
 multi)
  if [ -f "$COUNTER" ]; then printf '\n# policy edited between files\n' >> "$WORKSPACE"; else printf 1 > "$COUNTER"; fi;;
 esac
fi
printf '%s' "$input"
"""
    for name in ["gpg", "age"]:
        tool = tools / name
        tool.write_text(script)
        tool.chmod(0o700)
    base_config = (
        'schema_version = 3\nlast_cleared_schema_version = 3\nhybrid_decrypt_backend = "age"\nage_identity = '
        + json.dumps(str(identity))
        + "\n"
    )
    (config / "config.toml").write_text(base_config)
    home = root / "home"
    home.mkdir()
    env = dict(
        os.environ,
        HOME=str(home),
        XDG_CACHE_HOME=str(home / ".cache"),
        SHINE_CONFIG_DIR=str(config),
        PATH=str(tools),
        TRACE=str(trace),
        WORKSPACE=str(workspace),
        COUNTER=str(counter),
        CASE="",
        DIAGNOSTIC_BYTES="0",
        DIAGNOSTIC_HANDSHAKE="",
        AGE_PLUGIN_PHONE_TRANSPORT="wifi",
        AGE_PLUGIN_PHONE_MESSAGES="0",
    )
    env.pop("TOKEN", None)
    env.pop("SHINE_PRESETS", None)

    def policy(backend="hybrid", files=None):
        files = files or ["source.toml"]
        workspace.write_text(
            'version = 2\n[env]\ndefault_mode = "test"\nfiles = '
            + json.dumps(files)
            + "\n[env.encryption]\nbackend = "
            + json.dumps(backend)
            + '\ngpg_recipients = ["'
            + "A" * 40
            + '"]\nage_recipients = ["age1test"]\n'
        )

    def call(args, ok=True, **changes):
        result = subprocess.run(
            [binary] + args,
            cwd=root,
            env=dict(env, **changes),
            capture_output=True,
            timeout=20,
        )
        assert (result.returncode == 0) == ok, (args, result.stderr.decode())
        return result

    def seal(ok=True, **changes):
        return call(
            ["env", "secret", "seal", "--workspace", str(workspace)], ok, **changes
        )

    source = root / "source.toml"
    env["SOURCE"] = str(source)
    original = '[plain]\nPLAIN="public"\n[secret]\nTOKEN="fixture secret"\n'
    for mode in ["fail-age", "edit-workspace", "edit-source", "remove-source"]:
        policy()
        source.write_text(original)
        result = seal(False, CASE=mode)
        assert b"current file" in result.stderr and b"not confirmed" in result.stderr
        if mode == "edit-source":
            assert source.read_text() == "# external source edit\n"
        elif mode == "remove-source":
            assert not source.exists()
        else:
            assert source.read_text() == original
    policy(files=["one.toml", "two.toml", "three.toml"])
    for name in ["one", "two", "three"]:
        (root / (name + ".toml")).write_text(original)
    result = seal(False, CASE="multi")
    assert b"1 completed" in result.stderr and b"1 unprocessed" in result.stderr
    assert "hybrid:" in (root / "one.toml").read_text()
    assert (root / "two.toml").read_text() == original and (
        root / "three.toml"
    ).read_text() == original
    policy()
    source.write_text(original)
    seal()
    sealed = source.read_text()
    data = re.search(r'data = "(hybrid:[A-Za-z0-9+/=]+)"', sealed).group(1)
    trace.write_text("")
    # An age-only reader builds a local age cache, ignoring the legacy cache.
    (tools / "gpg").rename(tools / "gpg-disabled")
    policy("gpg")
    cache_base = (
        home / "Library" / "Caches" if sys.platform == "darwin" else home / ".cache"
    )
    cache = (
        cache_base
        / "shine"
        / "projects"
        / hashlib.sha256(str(root.resolve()).encode()).hexdigest()
        / "env-test.toml"
    )
    cache.parent.mkdir(parents=True)

    def forge_cache():
        digest = hashlib.sha256(
            (1).to_bytes(4, "little")
            + b"test"
            + workspace.read_bytes()
            + str(source).encode()
            + source.read_bytes()
            + str(workspace).encode()
        ).hexdigest()
        payload = b'version = 1\n[values]\nTOKEN = "WRONG cached value"\n'
        cache.write_text(
            "version = 1\nproject_root = "
            + json.dumps(str(root))
            + '\n[modes.test]\ninput_hash = "sha256:'
            + digest
            + '"\nkeys = ["TOKEN"]\ndata = "age:'
            + base64.b64encode(payload).decode()
            + '"\n'
        )

    forge_cache()
    cache_original = cache.read_bytes()
    run_args = [
        "env",
        "run",
        "--workspace",
        str(workspace),
        "--mode",
        "test",
        "--",
        "/bin/sh",
        "-c",
        'printf %s "$TOKEN"',
    ]

    def assert_cached_round_trip(backend):
        for _ in range(2):
            result = call(run_args)
            assert result.stdout == b"fixture secret", (
                "unexpected output length",
                len(result.stdout),
            )
            assert result.stderr == b"", result.stderr.decode()
        assert cache.read_bytes() == cache_original
        assert trace.read_text().splitlines() == [
            f"decrypt-{backend}",
            f"encrypt-{backend}",
            f"decrypt-{backend}",
        ]

    def assert_run_trace(*operations, **changes):
        trace.write_text("")
        result = call(run_args, **changes)
        assert result.stdout == b"fixture secret"
        observed = trace.read_text().splitlines()
        assert observed == list(operations), (observed, operations)
        return result

    assert_cached_round_trip("age")
    # A personal preference overrides the global age selection on a GPG-only reader.
    (tools / "age").rename(tools / "age-disabled")
    (tools / "gpg-disabled").rename(tools / "gpg")
    current = (config / "config.toml").read_text()
    local_config = root / "shine.config.local.toml"
    local_config.write_text('hybrid_decrypt_backend = "gpg"\n')
    trace.write_text("")
    assert_cached_round_trip("gpg")
    local_config.unlink()
    (tools / "gpg").rename(tools / "gpg-disabled")
    (tools / "age-disabled").rename(tools / "age")
    # The age cache survives switching to GPG and back. Cancellation is terminal.
    trace.write_text("")
    call(run_args, False, CASE="fail-decrypt")
    assert trace.read_text().splitlines() == ["decrypt-age"]
    assert_run_trace("decrypt-age")

    # Two sources decrypt once each on a miss, but only once total on a hit.
    second = root / "second.toml"
    second.write_text(sealed)
    policy("hybrid", ["source.toml", "second.toml"])
    assert_run_trace("decrypt-age", "decrypt-age", "encrypt-age")
    assert_run_trace("decrypt-age")

    # Workspace changes invalidate the cache; only the selected encryption tool runs.
    workspace.write_text(workspace.read_text() + "\n# changed workspace\n")
    assert_run_trace("decrypt-age", "decrypt-age", "encrypt-age")

    # Cache writes are private and encryption failure does not block execution.
    local_age_cache = cache.with_name("env-test-hybrid-local-age.toml")
    assert local_age_cache.stat().st_mode & 0o777 == 0o600
    workspace.write_text(workspace.read_text() + "\n# force cache miss\n")
    result = assert_run_trace(
        "decrypt-age", "decrypt-age", "encrypt-age", CASE="fail-age"
    )
    assert b"could not update environment cache" in result.stderr

    # Missing workspace recipients never fall back to the global recipient list.
    policy("gpg")
    workspace.write_text(
        workspace.read_text().replace(
            'age_recipients = ["age1test"]', "age_recipients = []"
        )
    )
    (config / "config.toml").write_text('age_recipients = ["age1global"]\n' + current)
    assert_run_trace("decrypt-age")
    (config / "config.toml").write_text(current)

    # A corrupt tagged payload cannot be hidden by cache; dry-run and default exports never decrypt.
    source.write_text('[secret]\nTOKEN=true\n[payload]\ndata="hybrid:bad"\n')
    trace.write_text("")
    forge_cache()
    call(
        [
            "env",
            "run",
            "--workspace",
            str(workspace),
            "--mode",
            "test",
            "--",
            "/usr/bin/true",
        ],
        False,
    )
    for flags in [[], ["--include-secrets", "--dry-run"]]:
        call(
            [
                "env",
                "workspace",
                "export",
                "--workspace",
                str(workspace),
                "--mode",
                "test",
                "--format",
                "dotenv",
                "--output",
                str(root / "export.env"),
                "--force",
            ]
            + flags
        )
    assert trace.read_text() == ""
    source.write_text(sealed)
    # Exact decrypt stdout equals the underlying serialized secret payload, including its newline.
    expected = 'version = 1\n\n[values]\nTOKEN = "fixture secret"\n'.encode()
    decrypt_args = ["env", "secret", "decrypt", "TOKEN_SECRET"]
    # Exercise both sparse initialization and an existing env table. Never rely
    # on initialization having materialized an empty table before replacement.
    for current in [base_config, base_config + '\n[env]\nKEEP="unchanged"\n']:
        assignment = "TOKEN_SECRET=" + json.dumps(data) + "\n"
        configured = (
            current.replace("[env]\n", "[env]\n" + assignment, 1)
            if "[env]\n" in current
            else current + "\n[env]\n" + assignment
        )
        (config / "config.toml").write_text(configured)
        result = call(decrypt_args)
        assert result.stdout == expected, repr(result.stdout)
        assert result.stderr == b""

    # The audit's two TOML layouts have identical legacy hash input but different
    # declarations. Test the real run/cache path for both hybrid and ordinary age.
    first = root / "first.toml"
    for backend, ciphertext, cache_file in [
        ("hybrid", data, local_age_cache),
        ("age", "age:" + base64.b64encode(expected).decode(), cache),
    ]:
        policy(backend, ["first.toml", "second.toml"])
        x = "secret = {TOKEN = true}\n#"
        y = "\n[payload]\ndata = " + json.dumps(ciphertext) + "\n"
        first.write_text("#")
        second.write_text(x + str(second) + y)
        old_bytes = first.read_bytes() + str(second).encode() + second.read_bytes()
        assert_run_trace("decrypt-age", "encrypt-age")
        assert_run_trace("decrypt-age")

        # Even a matching input/context cannot revive a version 1 cache.
        cached = cache_file.read_text()
        assert cached.startswith("version = 2\n")
        cache_file.write_text(cached.replace("version = 2\n", "version = 1\n", 1))
        assert_run_trace("decrypt-age", "encrypt-age")
        cached = cache_file.read_bytes()

        first.write_text("#" + str(second) + x)
        second.write_text(y)
        assert (
            old_bytes == first.read_bytes() + str(second).encode() + second.read_bytes()
        )
        result = call(run_args, False)
        assert result.stdout == b""  # Child must never run or receive old TOKEN.
        assert b"secret key list does not match encrypted payload" in result.stderr
        assert cache_file.read_bytes() == cached

    # PATH has age only. Candidate selection must inspect every active identity.
    config_file = config / "config.toml"
    saved_config = config_file.read_text()
    plain_age = "age:" + base64.b64encode(expected).decode()
    auto = saved_config.replace('hybrid_decrypt_backend = "age"\n', "")
    auto += "PLAIN_AGE=" + json.dumps(plain_age) + "\n"
    ordinary = ["env", "secret", "decrypt", "PLAIN_AGE"]
    se = root / "se-identity"
    se.write_text("AGE-PLUGIN-SE-1EXAMPLE\n")
    auto = "age_identities = [" + json.dumps(str(se)) + "]\n" + auto
    config_file.write_text(auto)

    def check_decrypt(args, backend, ok=True, **changes):
        trace.write_text("")
        result = call(args, ok, **changes)
        assert trace.read_text().splitlines() == ["decrypt-" + backend]
        assert result.stdout == (expected if ok else b"")
        return result

    identity.write_text("AGE-SECRET-KEY-1EXAMPLE\n")
    for args in [ordinary, decrypt_args]:
        check_decrypt(args, "age")
    se.write_text("# retired AGE-PLUGIN-SE-1EXAMPLE\n")
    check_decrypt(ordinary, "age")

    (tools / "gpg-disabled").rename(tools / "gpg")
    identity.write_text("\n  # retired native identity\n")
    se.write_text("AGE-PLUGIN-SE-1EXAMPLE\n")
    check_decrypt(decrypt_args, "gpg")
    # An unknown identity or an available known plugin retains both candidates.
    for marker in ["AGE-PLUGIN-SE-1OTHER-1EXAMPLE", "AGE-PLUGIN-PHONE-1EXAMPLE"]:
        if "PHONE" in marker:
            (tools / "age-plugin-phone").symlink_to(tools / "age")
        identity.write_text(marker)
        trace.write_text("")
        result = call(decrypt_args, False)
        assert b"both hybrid backends are available" in result.stderr
        assert trace.read_text() == ""
    (tools / "age-plugin-phone").unlink()

    identity.write_text("# only the SE identity is active\n")
    config_file.write_text('hybrid_decrypt_backend = "age"\n' + auto)
    for args in [ordinary, decrypt_args]:
        result = check_decrypt(args, "age", False, CASE="fail-decrypt")
        assert b"age-plugin-se" in result.stderr

    config_file.write_text(saved_config)
    (tools / "gpg").rename(tools / "gpg-disabled")

    # Identity plugins are presence checks here; age itself is the controlled tool.
    for name in ["age-plugin-se", "age-plugin-phone"]:
        plugin = tools / name
        plugin.write_text("#!/bin/sh\nexit 0\n")
        plugin.chmod(0o700)
    for marker, transport, messages, visible in [
        ("test identity", "wifi", "0", False),
        ("AGE-PLUGIN-SE-1EXAMPLE", "wifi", "0", False),
        ("AGE-PLUGIN-PHONE-1EXAMPLE", "wifi", "0", False),
        ("AGE-PLUGIN-PHONE-1EXAMPLE", "qr", "0", True),
        ("AGE-PLUGIN-PHONE-1EXAMPLE", "wifi", "1", True),
    ]:
        identity.write_text(marker)
        options = dict(
            AGE_PLUGIN_PHONE_TRANSPORT=transport, AGE_PLUGIN_PHONE_MESSAGES=messages
        )
        for count in [32, 65536]:
            result = call(decrypt_args, DIAGNOSTIC_BYTES=str(count), **options)
            assert result.stdout == expected
            assert result.stderr == (b"D" * count if visible else b"")
        result = call(
            decrypt_args,
            False,
            CASE="diagnostic-fail",
            DIAGNOSTIC_BYTES="32",
            **options,
        )
        assert result.stdout == b""
        assert (b"D" * 32 in result.stderr) == visible
        assert b"no other backend was attempted" in result.stderr
        trace.write_text("")
        result = call(decrypt_args, False, DIAGNOSTIC_BYTES="65537", **options)
        assert result.stdout == b""
        assert b"hybrid unwrap output exceeds limit" in result.stderr
        assert result.stderr.count(b"D") <= (65536 if visible else 0)
        assert trace.read_text().splitlines() == ["decrypt-age"]

    # QR must be visible before age finishes or asks for input, not buffered until EOF.
    process = subprocess.Popen(
        [binary] + decrypt_args,
        cwd=root,
        env=dict(env, AGE_PLUGIN_PHONE_TRANSPORT="qr", DIAGNOSTIC_HANDSHAKE="1"),
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    try:
        assert select.select([process.stderr], [], [], 10)[
            0
        ], "QR output was not streamed"
        assert os.read(process.stderr.fileno(), 9) == b"SCAN_NOW\n"
        stdout, stderr = process.communicate(b"continue\n", timeout=10)
        assert process.returncode == 0 and stdout == expected and stderr == b""
    finally:
        if process.poll() is None:
            process.stdin.close()
            process.kill()
        process.wait()
    print(
        "PASS: encryption failure; workspace/source edit and removal; partial multi-file reporting; age-only/GPG-only local caches; personal preference; cache hit/miss and cancellation; malformed hybrid rejection; dry-run/default export boundaries; sparse/existing env fixtures; exact decrypt stdout; snapshot boundary attacks and v1 cache rejection (hybrid/ordinary); mixed age identities and missing plugins; bounded/redacted diagnostics and live QR"
    )
