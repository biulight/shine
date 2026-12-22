//! Standalone target and GPG stand-in. Record the route, never the value.
use std::{env, fs, io::Write};

fn main() {
    let exe = env::current_exe().unwrap();
    let mut log = fs::OpenOptions::new()
        .append(true)
        .open(env::var_os("PROXY_TEST_EVENTS").unwrap())
        .unwrap();
    if exe.file_stem().unwrap() == "gpg" {
        writeln!(log, "gpg").unwrap();
        assert!(env::args_os().any(|arg| arg == "--decrypt"));
        assert!(fs::read(env::args_os().next_back().unwrap()).unwrap() == b"a");
        if let Some(resume) = env::var_os("PROXY_TEST_RESUME") {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while !std::path::Path::new(&resume).exists() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "rebind did not finish"
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        if env::var_os("PROXY_TEST_FAIL").is_some() {
            std::process::exit(9);
        }
        print!("PRIVATE_CANARY_USER");
        return;
    }

    let target = exe.parent().unwrap().file_name().unwrap().to_str().unwrap();
    #[cfg(windows)]
    if let Some(cwd) = env::var_os("PROXY_TEST_CWD") {
        writeln!(log, "{target} {}", windows_route()).unwrap();
        assert_eq!(
            fs::canonicalize(".").unwrap(),
            fs::canonicalize(cwd).unwrap()
        );
        let mut expected = vec!["--", "--target", "--config-dir", "other", "", "a b"];
        if env::var_os("PROXY_TEST_PS").is_some() {
            if env::var_os("PROXY_TEST_LEGACY").is_some() {
                expected = vec!["first", "--target", "--config-dir", "other", "a b"];
            } else {
                expected.extend(["quote\"value", "trailing\\", "slash\\\"quote"]);
            }
        }
        assert_eq!(env::args().skip(1).collect::<Vec<_>>(), expected);
        std::io::copy(&mut std::io::stdin(), &mut std::io::stdout()).unwrap();
        std::io::stderr().write_all(b"probe\0\xff\n").unwrap();
        std::process::exit(37);
    }
    if env::var_os("OTHER").is_some() || env::var_os("TOKEN_SECRET").is_some() {
        writeln!(log, "{target} unexpected").unwrap();
        return;
    }
    let route = match (
        env::var("TOKEN").ok().as_deref(),
        env::var("VALUE").ok().as_deref(),
    ) {
        (None, None) => "pass",
        (Some("PRIVATE_CANARY_USER"), None) => "plain-name",
        (None, Some("PRIVATE_CANARY_USER")) => "alias",
        (None, Some("PRIVATE_CANARY_PROJECT")) => "project",
        (None, Some("PRIVATE_CANARY_COMPANY")) => "company",
        _ => "unexpected",
    };
    writeln!(log, "{target} {route}").unwrap();
}

#[cfg(windows)]
fn windows_route() -> &'static str {
    if ["TOKEN", "TOKEN_SECRET", "URL", "OTHER"]
        .iter()
        .any(|key| env::var_os(key).is_some())
    {
        return "unexpected";
    }
    match (
        env::var_os("PROXY_TEST_SINGLE").is_some(),
        env::var("VALUE").as_deref(),
        env::var("MIRROR").as_deref(),
        env::var("ENDPOINT").as_deref(),
    ) {
        (false, Ok("PRIVATE_CANARY_USER"), Ok("PRIVATE_CANARY_USER"), Ok("user"))
        | (true, Ok("PRIVATE_CANARY_USER"), Ok("original"), Ok("parent")) => "user",
        (false, Ok("PRIVATE_CANARY_PROJECT"), Ok("PRIVATE_CANARY_PROJECT"), Ok("project"))
        | (true, Ok("PRIVATE_CANARY_PROJECT"), Ok("original"), Ok("parent")) => "project",
        (true, Ok("PRIVATE_CANARY_LEGACY"), Ok("original"), Ok("parent")) => "legacy",
        (_, Ok("parent"), Ok("original"), Ok("parent")) => "pass",
        _ => "unexpected",
    }
}
