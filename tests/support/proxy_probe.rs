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
        print!("PRIVATE_CANARY_USER");
        return;
    }

    let target = exe.parent().unwrap().file_name().unwrap().to_str().unwrap();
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
