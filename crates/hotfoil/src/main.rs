//! The `hotfoil` command-line tool.

mod build;
mod catalog;
mod config;
mod deploy;
mod dev;
mod dynamic;
mod lsp;
mod parallel;
mod project;
mod serve;

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

/// Compile, serve and build `.foil` sites.
#[derive(Parser)]
#[command(name = "hotfoil", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Serve a site and reload the browser on every save
    Dev {
        /// The directory that holds index.foil
        #[arg(default_value = ".")]
        dir: PathBuf,
        /// The port on 127.0.0.1, or 0 for any free one
        #[arg(long, default_value_t = 4600)]
        port: u16,
    },
    /// Write a site to a directory
    Build {
        /// The directory that holds index.foil
        #[arg(default_value = ".")]
        dir: PathBuf,
        /// The directory to write, replaced as a whole
        #[arg(long, default_value = "dist")]
        out: PathBuf,
        /// Also write a Brotli and a gzip version of each text file
        #[arg(long)]
        compress: bool,
    },
    /// Serve built sites in production, or preview one
    Serve {
        /// A directory that `hotfoil build` wrote, to preview it
        #[arg(default_value = "dist", conflicts_with = "config")]
        dir: PathBuf,
        /// The port on 127.0.0.1 for the preview, or 0 for any free one
        #[arg(long, default_value_t = 4601, conflicts_with = "config")]
        port: u16,
        /// Serve the sites in this configuration file instead
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// Build a site and make it live on a server
    Deploy {
        #[command(flatten)]
        target: TargetArguments,
        /// Make a preview with an address of its own instead
        #[arg(long)]
        preview: bool,
    },
    /// Make an earlier release live again
    Rollback {
        #[command(flatten)]
        target: TargetArguments,
        /// The release, or else the one before the current one
        #[arg(long)]
        release: Option<String>,
    },
    /// List the releases on a server
    Releases {
        #[command(flatten)]
        target: TargetArguments,
    },
    /// Answer an editor, over standard input and output
    Lsp,
    /// Show the public key for deploying, and make one if there is none
    Key,
    /// Print what visitors sent with forms, as JSON
    #[cfg(feature = "forms")]
    Submissions {
        /// The `database` in the configuration of the server
        database: PathBuf,
    },
}

#[derive(clap::Args)]
struct TargetArguments {
    /// The directory that holds index.foil
    #[arg(default_value = ".")]
    dir: PathBuf,
    /// The address of the site. The default is in its hotfoil.toml
    #[arg(long, value_name = "URL")]
    to: Option<String>,
    /// Trust this root certificate instead of those of the system
    #[arg(long, value_name = "FILE")]
    ca: Option<PathBuf>,
}

impl From<TargetArguments> for deploy::Target {
    fn from(TargetArguments { dir, to, ca }: TargetArguments) -> Self {
        Self { dir, to, ca }
    }
}

fn main() -> ExitCode {
    let result = match Cli::parse().command {
        Command::Dev { dir, port } => dev::run(&dir, port),
        Command::Build { dir, out, compress } => build::run(&dir, &out, compress),
        Command::Serve {
            config: Some(path), ..
        } => serve::configured(&path),
        Command::Serve { dir, port, .. } => serve::preview(&dir, port),
        Command::Deploy { target, preview } => deploy::deploy(&target.into(), preview),
        Command::Rollback { target, release } => deploy::roll_back(&target.into(), release),
        Command::Releases { target } => deploy::releases(&target.into()),
        Command::Key => deploy::key(),
        Command::Lsp => lsp::run(),
        #[cfg(feature = "forms")]
        Command::Submissions { database } => dynamic::submissions(&database),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            complain(&message);
            ExitCode::FAILURE
        }
    }
}

/// Prints to stdout. Unlike `println!`, survives a closed pipe.
fn say(message: &str) {
    let _ = writeln!(std::io::stdout(), "{message}");
}

/// Prints to stderr.
fn complain(message: &str) {
    let _ = writeln!(std::io::stderr(), "{message}");
}
