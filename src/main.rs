use clap::{Parser, Subcommand};
use std::{path::PathBuf, process::ExitCode};

#[derive(Parser)]
#[command(name = "miau", version, about = "Package manager of Michi Linux")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Build a recipe (a recipe.kdl file, or a directory holding one) into a .pur package
    Build {
        recipe: PathBuf,
        /// Skip the `check` stage
        #[arg(long)]
        skip_check: bool,
        /// Directory where the .pur is left
        #[arg(long, default_value = ".")]
        output: PathBuf,
        /// Parallel jobs (default: number of processors)
        #[arg(long)]
        jobs: Option<usize>,
    },
}

fn main() -> ExitCode {
    match Cli::parse().cmd {
        Cmd::Build { recipe, skip_check, output, jobs } => {
            let jobs = jobs.unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get())).max(1);
            match miau::build::build(&recipe, &miau::build::Opts { skip_check, output, jobs }) {
                Ok(_) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("miau: error: {e}");
                    ExitCode::from(1)
                }
            }
        }
    }
}
