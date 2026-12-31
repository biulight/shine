use anyhow::{Context, Result, bail};
use clap::Parser;
use cli::commands::{Cli, Commands, CompletionShell};
use cli::completion;

fn main() -> std::process::ExitCode {
    match run_main() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            if !error.is::<cli::output::ReportedCommandFailure>() {
                eprintln!("{}", cli::output::command_error(&error));
            }
            std::process::ExitCode::FAILURE
        }
    }
}

fn run_main() -> Result<()> {
    completion::complete_from_env();

    let argv = std::env::args_os().collect::<Vec<_>>();
    let cli = Cli::try_parse_from(&argv).unwrap_or_else(|error| {
        use clap::error::{ContextKind, ErrorKind};
        // Never suggest dropping the old scope flag for a user-wide authorization.
        if error.kind() == ErrorKind::UnknownArgument
            && error.get(ContextKind::InvalidArg).is_some_and(|v| v.to_string() == "--project")
            && error.get(ContextKind::Usage).is_some_and(|v| v.to_string().contains(" env proxy install "))
        {
            clap::Error::raw(ErrorKind::UnknownArgument,
                "env proxy install --project was removed. Installation authorizes a user-wide wrapper. --source project only restricts where it reads values.\n").exit();
        }
        error.exit()
    });
    if let Commands::ShellLaunch { target, .. } = &cli.command
        && !argv
            .windows(2)
            .any(|pair| pair[0] == target.as_str() && pair[1] == "--")
    {
        bail!("__shell-launch requires -- immediately after the target");
    }

    if let Commands::Completions { command } = &cli.command
        && CompletionShell::from_command(command).is_some()
    {
        command.generate();
        return Ok(());
    }

    // SAFETY: no other threads exist before we start the Tokio runtime.
    unsafe {
        cli::config::anchor_path_overrides(cli.startup_config_dir()?.map(std::ffi::OsStr::new))?
    }

    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("failed to build async runtime")?
        .block_on(cli::dispatch::run(cli))
}
