use std::{
    io,
    path::{Component, Path},
    process::ExitCode,
};

use clap::{CommandFactory, FromArgMatches, error::ErrorKind, parser::ValueSource};
use ice_code_server::launch;

mod cli;
mod thread;

use cli::{Cli, Commands};

fn main() -> ExitCode {
    let mut command = Cli::command();
    let matches = command.get_matches_mut();
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|error| error.exit());

    if cli.global.version {
        println!("{} {}", command.get_name(), env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }

    if cli.global.wizard {
        eprintln!("ice: wizard mode is not implemented yet");
        return ExitCode::FAILURE;
    }

    if let Some(shell) = cli.global.completions {
        let name = command.get_name().to_owned();
        clap_complete::generate(
            clap_complete::Shell::from(shell),
            &mut command,
            name,
            &mut io::stdout().lock(),
        );
        return ExitCode::SUCCESS;
    }

    let subcommand = matches.subcommand_name();
    if let Some(name) = subcommand {
        let conflict = command
            .get_arguments()
            .filter(|argument| !argument.is_global_set())
            .find(|argument| {
                matches.value_source(argument.get_id().as_str()) == Some(ValueSource::CommandLine)
            })
            .map(|argument| format!("the argument '{argument}' cannot be used with '{name}'"));
        if let Some(message) = conflict {
            command.error(ErrorKind::ArgumentConflict, message).exit();
        }
    } else if let Some(cwd) = &cli.server.cwd
        && !looks_like_path(cwd)
    {
        command
            .error(
                ErrorKind::InvalidSubcommand,
                format!("unknown command {:?}", cwd.as_os_str()),
            )
            .exit();
    }

    let log_level = cli.global.log_level;
    let result = match cli.command {
        None => cli
            .server
            .launch_options(false, cli.auto_bootstrap_project_from_cwd, log_level)
            .and_then(launch::run),
        Some(Commands::Serve(args)) => args
            .launch_options(true, false, log_level)
            .and_then(launch::run),
        Some(Commands::Desktop(args)) => args.run(log_level),
        Some(Commands::App(args)) => args.run(log_level),
        Some(Commands::Pair {
            base_dir,
            probe,
            json,
        }) => launch::pair(base_dir, probe, json),
        Some(Commands::Thread(args)) => match args.run() {
            Ok(code) => return code,
            Err(error) => Err(error),
        },
        Some(Commands::Update) => {
            ice::update::run(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"))
        }
        Some(_) => {
            let name = subcommand.expect("parsed subcommand");
            eprintln!("ice: the '{name}' command is not implemented yet");
            return ExitCode::FAILURE;
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ice: {error}");
            ExitCode::FAILURE
        }
    }
}

fn looks_like_path(path: &Path) -> bool {
    let bytes = path.as_os_str().as_encoded_bytes();
    matches!(bytes, b"." | b".." | b"~")
        || bytes.contains(&b'/')
        || bytes.contains(&b'\\')
        || matches!(path.components().next(), Some(Component::Prefix(_)))
        || path.is_dir()
}
