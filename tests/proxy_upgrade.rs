//! Exercise installed proxy state in place. Only explicitly selected tests run the
//! independently built v2.14.2 binary. Never download or discover it on PATH.
#[path = "support/upgrade_case.rs"]
mod fixture;
use fixture::{CURRENT, Case, isolated_parent};
#[cfg(unix)]
use std::io::ErrorKind;
#[cfg(windows)]
use std::process::Command;
use std::{fs, path::Path};

#[path = "support/proxy_history.rs"]
mod history;

#[test]
fn temporary_parent_checks_both_discovery_walks() {
    let case = Case::new();
    let nested = case.0.join("parent/tmp");
    fs::create_dir_all(&nested).unwrap();
    let alias = case.0.join("link/alias");
    fs::create_dir(case.0.join("link")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(nested, &alias).unwrap();
    #[cfg(windows)]
    assert!(
        Command::new("cmd.exe")
            .current_dir(&case.0)
            .args(["/d", "/c", "mklink", "/J", r"link\alias", r"parent\tmp"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(isolated_parent(&alias).is_ok());
    for dir in [
        "parent",
        #[cfg(windows)]
        "link",
    ] {
        for name in ["shine.config.toml", "shine.workspace.toml"] {
            let path = case.0.join(dir).join(name);
            fs::write(&path, "").unwrap();
            assert!(isolated_parent(&alias).is_err());
            fs::remove_file(path).unwrap();
        }
    }
}

#[cfg(unix)]
#[test]
fn temporary_parent_rejects_lossy_overrides_and_extra_path_entries() {
    use std::os::unix::ffi::OsStrExt;
    let case = Case::new();
    for name in [b"bad\xff".as_slice(), b"bad:dir"] {
        let path = case.0.join(std::ffi::OsStr::from_bytes(name));
        // Some filesystems cannot even create a non-Unicode directory.
        if path.to_str().is_some() {
            fs::create_dir(&path).unwrap();
        }
        assert_eq!(
            isolated_parent(&path).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }
}

#[test]
fn isolated_cli_uses_fixture_runtime_and_project() {
    Case::new().check_scopes(Path::new(CURRENT));
}

#[test]
#[ignore = "requires SHINE_TEST_V2142 built from the trusted v2.14.2 tag"]
fn both_cli_generations_read_the_same_isolated_inputs() {
    let case = Case::new();
    let old = case.old_cli();
    case.check_scopes(&old);
    case.check_scopes(Path::new(CURRENT));
}
