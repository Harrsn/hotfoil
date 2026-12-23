//! The `hotfoil` command-line tool.

use std::process::ExitCode;

const USAGE: &str = "\
Usage: hotfoil <command>

Commands (not implemented yet, see ROADMAP.md):
  dev      Compile, serve and live-reload a site
  build    Compile a site to dist/

Options:
  -h, --help       Show this help
  -V, --version    Show the version";

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        Some("-V" | "--version") => {
            println!("hotfoil {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        None | Some("-h" | "--help") => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Some(cmd @ ("dev" | "build")) => {
            eprintln!("hotfoil: `{cmd}` arrives in Phase 1");
            ExitCode::from(2)
        }
        Some(other) => {
            eprintln!("hotfoil: unknown command `{other}`\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}
