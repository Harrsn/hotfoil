//! The `hotfoil` command-line tool.

mod build;
mod catalog;
mod config;
mod dev;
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
}

fn main() -> ExitCode {
    let result = match Cli::parse().command {
        Command::Dev { dir, port } => dev::run(&dir, port),
        Command::Build { dir, out, compress } => build::run(&dir, &out, compress),
        Command::Serve {
            config: Some(path), ..
        } => serve::configured(&path),
        Command::Serve { dir, port, .. } => serve::preview(&dir, port),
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
