use std::{path::PathBuf, process::ExitCode};

use clap::{Parser, Subcommand};
use wepelocal_core::{
    errors::{Error, Result},
    runtime::Manifest,
    storage::Store,
};

#[cfg(windows)]
mod manage;

#[derive(Parser)]
#[command(version, about = "Inspect WepeLocal sites and runtime artifacts")]
struct Cli {
    #[arg(long, global = true)]
    data_root: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    List,
    #[cfg(windows)]
    Create {
        slug: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        user: String,
        #[arg(long)]
        email: String,
        #[arg(long)]
        download: bool,
    },
    #[cfg(windows)]
    Start {
        slug: String,
    },
    #[cfg(windows)]
    Stop {
        slug: String,
    },
    #[cfg(windows)]
    StopAll,
    Status {
        slug: String,
    },
    /// Fetch a pinned runtime artifact into the portable cache without installing it.
    #[cfg(windows)]
    FetchRuntime {
        id: String,
    },
    /// Install a pinned runtime into the portable data root.
    #[cfg(windows)]
    InstallRuntime {
        id: String,
        /// Use an existing artifact instead of downloading from the pinned source.
        #[arg(long)]
        from: Option<PathBuf>,
    },
    /// Verify that a running local supervisor responds for this data root.
    #[cfg(windows)]
    SupervisorPing,
    /// Check an existing local artifact against the pinned manifest.
    VerifyRuntime {
        id: String,
        file: PathBuf,
        /// Also validate and extract a ZIP into a temporary directory, then discard it.
        #[arg(long)]
        check_zip: bool,
    },
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            if matches!(err, Error::NotFound) {
                ExitCode::from(3)
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

fn run(cli: Cli) -> Result<()> {
    if let Command::VerifyRuntime {
        id,
        file,
        check_zip,
    } = &cli.command
    {
        let manifest = Manifest::builtin()?;
        let artifact = manifest.find(id)?;
        if *check_zip {
            let _staged = artifact.stage_zip(file, &std::env::temp_dir())?;
            println!("Verified {id} (size, SHA-256, ZIP contents and entrypoints).");
        } else {
            artifact.verify_file(file)?;
            println!("Verified {id} (size and SHA-256).");
        }
        return Ok(());
    }
    let root = match cli.data_root {
        Some(path) => std::path::absolute(path)?,
        None => {
            let executable = std::env::current_exe()?;
            let dir = executable
                .parent()
                .ok_or(Error::Invalid("executable directory unavailable"))?;
            if dir.ends_with("bin") {
                dir.parent()
                    .ok_or(Error::Invalid("portable root unavailable"))?
                    .to_path_buf()
            } else {
                dir.to_path_buf()
            }
        }
    };
    #[cfg(windows)]
    if let Command::FetchRuntime { id } = &cli.command {
        let path = wepelocal_core::runtime::RuntimeCache::new(&root)?.fetch(id)?;
        println!("Verified cache artifact: {}", path.display());
        return Ok(());
    }
    #[cfg(windows)]
    if let Command::InstallRuntime { id, from } = &cli.command {
        let path =
            wepelocal_core::runtime::RuntimeStore::new(root)?.prepare(id, from.as_deref())?;
        println!("Runtime ready: {}", path.display());
        return Ok(());
    }
    #[cfg(windows)]
    if matches!(cli.command, Command::SupervisorPing) {
        wepelocal_supervisor::control::probe(&root)?;
        println!("Supervisor is responding.");
        return Ok(());
    }
    #[cfg(windows)]
    if matches!(
        cli.command,
        Command::Create { .. }
            | Command::Start { .. }
            | Command::Stop { .. }
            | Command::StopAll
            | Command::Status { .. }
    ) {
        return manage::execute(&root, cli.command);
    }
    let store = Store::open(root)?;
    let sites = store.list_sites()?;
    match cli.command {
        Command::List => {
            if sites.is_empty() {
                println!("No sites configured.");
            }
            for site in sites {
                println!("{}\t{}\t{}", site.slug, site.display_name, site.url());
            }
        }
        #[cfg(windows)]
        Command::Create { .. }
        | Command::Start { .. }
        | Command::Stop { .. }
        | Command::StopAll
        | Command::FetchRuntime { .. }
        | Command::InstallRuntime { .. }
        | Command::SupervisorPing => {
            return Err(Error::Invalid("runtime fetch was not dispatched"));
        }
        Command::VerifyRuntime { .. } => {
            return Err(Error::Invalid("runtime verification was not dispatched"));
        }
        Command::Status { slug } => {
            wepelocal_core::model::validate_slug(&slug)?;
            let site = sites
                .into_iter()
                .find(|site| site.slug == slug)
                .ok_or(Error::NotFound)?;
            println!(
                "{}\t{}\tUnknown (supervisor unavailable)",
                site.slug,
                site.url()
            );
        }
    }
    Ok(())
}
