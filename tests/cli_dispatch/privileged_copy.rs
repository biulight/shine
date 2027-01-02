use super::*;
use std::os::unix::fs::{MetadataExt, PermissionsExt};

// The test never runs system sudo. Model the loss of read access when a privileged
// install uses its default group instead of the original file's group.
fn fixture(source: &str) -> (Fixture, PathBuf) {
    let f = Fixture::with_cached_version();
    let path = f.0.join("state/presets/app/demo").join(source);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let meta = write_app_fixture(&f, "demo", "demo", &[source]);
    fs::write(&meta, fs::read_to_string(&meta).unwrap() + ADMIN_FILE).unwrap();
    let bin = f.0.join("bin");
    fs::create_dir(&bin).unwrap();
    let sudo = bin.join("sudo");
    fs::write(
        &sudo,
        r#"#!/bin/sh
set -eu
PATH=/usr/bin:/bin
[ "$1" = -n ]
shift
case "$1" in
    -v) exit 0 ;;
    mkdir|mv|link|rm) exec "$@" ;;
    install)
        [ "$2" = -m ]
        case "$3" in
            0644) [ "$4" = -- ] ;;
            0640)
                if [ "$4" = -- ]; then
                    "$@"
                    chmod 000 "$6"
                    exit 0
                fi
                [ "$4" = -g ] && [ "$5" = "$EXPECTED_GID" ] && [ "$6" = -- ] || exit 89
                if [ -f "$HOME/wrong-mode" ]; then
                    "$@"
                    chmod 0600 "$8"
                    exit 0
                fi
                ;;
            *) exit 90 ;;
        esac
        exec "$@" ;;
    *) exit 91 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&sudo, fs::Permissions::from_mode(0o700)).unwrap();
    (f, path)
}

fn run(f: &Fixture, op: &str, gid: u32, rc: i32) -> Output {
    let out = f
        .command()
        .env("PATH", f.0.join("bin"))
        .env("EXPECTED_GID", gid.to_string())
        .args([op, "app/demo", "--yes"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(rc), "{out:?}");
    out
}

#[test]
fn app_privileged_update_preserves_readable_group_and_refuses_unreadable_stage() {
    if !shine_core::runtime::RealHost::needs_unix_elevation() {
        return;
    }
    let (f, source) = fixture("sub//data");
    run(&f, "install", 0, 0);
    let first = app_receipts(&f);
    let entry = &first.entries[0];
    let target = &entry.destination;
    assert!(entry.requires_admin);
    let gid = fs::metadata(target).unwrap().gid();
    let receipt = f.0.join("state/app-manifest.toml");
    let clean = || {
        assert!(!f.0.join("state/app-operation-journal.toml").exists());
        assert_eq!(fs::read_dir(target.parent().unwrap()).unwrap().count(), 1);
        assert!(fs::read_dir(f.0.join("tmp")).unwrap().all(|p| {
            !p.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("shine-system-")
        }));
    };
    fs::write(&source, "new").unwrap();
    fs::set_permissions(target, fs::Permissions::from_mode(0o640)).unwrap();
    run(&f, "upgrade", gid, 0);
    let updated = fs::metadata(target).unwrap();
    assert_eq!(
        (updated.gid(), updated.mode() & 0o7777, updated.nlink()),
        (gid, 0o640, 1)
    );
    assert_eq!(fs::read(target).unwrap(), b"new");
    assert_ne!(app_receipts(&f).entries[0].content_hash, entry.content_hash);
    clean();

    let saved = fs::read(&receipt).unwrap();
    fs::set_permissions(target, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(&source, "next").unwrap();
    let denied = run(&f, "upgrade", gid, 1);
    assert!(
        combined_output(&denied).contains("read access"),
        "{denied:?}"
    );
    assert_eq!(fs::metadata(target).unwrap().ino(), updated.ino());
    assert_eq!(fs::read(target).unwrap(), b"new");
    assert_eq!(fs::read(receipt).unwrap(), saved);
    clean();
    fs::set_permissions(target, fs::Permissions::from_mode(0o640)).unwrap();
    run(&f, "uninstall", gid, 0);
    assert!(!target.exists());
}

#[test]
fn app_privileged_update_does_not_publish_an_unexpected_stage_mode() {
    if !shine_core::runtime::RealHost::needs_unix_elevation() {
        return;
    }
    let (f, source) = fixture("data");
    run(&f, "install", 0, 0);
    let original = app_receipts(&f);
    let target = &original.entries[0].destination;
    fs::set_permissions(target, fs::Permissions::from_mode(0o640)).unwrap();
    let old = fs::metadata(target).unwrap();
    fs::write(&source, "changed").unwrap();
    fs::write(f.0.join("home/wrong-mode"), "").unwrap();
    let error = run(&f, "upgrade", old.gid(), 1);
    assert!(
        combined_output(&error).contains("staging file group or mode changed"),
        "{error:?}"
    );
    assert!(!target.exists());
    assert_eq!(app_receipts(&f).entries, original.entries);
    let out = f
        .command()
        .env("PATH", f.0.join("bin"))
        .args(["app", "recover", "--yes"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(fs::metadata(target).unwrap().ino(), old.ino());
    assert_eq!(fs::read(target).unwrap(), b"managed");
    assert_eq!(fs::read_dir(target.parent().unwrap()).unwrap().count(), 1);
    assert!(!f.0.join("state/app-operation-journal.toml").exists());
}
