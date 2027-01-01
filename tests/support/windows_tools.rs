use std::{env, process::Command};

// An older mise shim can select itself after LOCALAPPDATA changes. Resolve
// tools with mise exec in the calling shell, before entering an isolated HOME.
pub fn isolate_path(command: &mut Command) {
    let path = match command
        .get_envs()
        .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
    {
        Some((_, value)) => value.map(ToOwned::to_owned),
        None => env::var_os("PATH"),
    };
    let Some(path) = path else { return };
    let filtered = env::join_paths(env::split_paths(&path).filter(|dir| {
        !dir.file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case("shims"))
            || !dir
                .parent()
                .and_then(|p| p.file_name())
                .is_some_and(|s| s.eq_ignore_ascii_case("mise"))
    }))
    .expect("invalid Windows fixture PATH");
    command.env("PATH", filtered);
}
