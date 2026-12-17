use clap::{Parser, Subcommand};
use miau::{error::Error, txn};
use std::{path::PathBuf, process::ExitCode};

#[derive(Parser)]
#[command(name = "miau", version, about = "Package manager of Michi Linux")]
struct Cli {
    /// Do not ask for confirmation
    #[arg(short = 'y', long, global = true)]
    yes: bool,
    /// Show the transaction without touching the system
    #[arg(long, global = true)]
    dry_run: bool,
    /// Operate on another tree: files, database and triggers live under DIR
    #[arg(long, global = true, default_value = "/")]
    root: PathBuf,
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
    /// Install local .pur files
    Install {
        #[arg(required = true)]
        packages: Vec<String>,
    },
    /// Remove installed packages
    Remove {
        #[arg(required = true)]
        packages: Vec<String>,
    },
    /// List installed packages
    List {
        /// Only the packages asked for by name, not those pulled in as dependencies
        #[arg(long)]
        explicit: bool,
    },
    /// Show the metadata of an installed package or of a local .pur file
    Info {
        package: String,
        /// Also show the file inventory
        #[arg(long)]
        files: bool,
    },
    /// Tell which package owns a file
    Owns {
        #[arg(required = true)]
        paths: Vec<String>,
    },
    /// Compare installed files with the inventory of their package
    Verify { packages: Vec<String> },
}

fn run(cli: Cli) -> Result<(), Error> {
    let opts = txn::Opts { root: cli.root, yes: cli.yes, dry_run: cli.dry_run, chroot: "chroot".into() };
    match cli.cmd {
        Cmd::Build { recipe, skip_check, output, jobs } => {
            let jobs = jobs.unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get())).max(1);
            miau::build::build(&recipe, &miau::build::Opts { skip_check, output, jobs })?;
            Ok(())
        }
        Cmd::Install { packages } => {
            if let Some(n) = packages.iter().find(|p| !p.ends_with(".pur") && !p.contains('/')) {
                return Err(Error::new(miau::error::NOT_FOUND, format!("{n}: package names need a repository, which is not implemented yet; pass a .pur file")));
            }
            txn::install(&packages.into_iter().map(PathBuf::from).collect::<Vec<_>>(), &opts)
        }
        Cmd::Remove { packages } => txn::remove(&packages, &opts),
        Cmd::List { explicit } => miau::query::list(&opts.root, explicit),
        Cmd::Info { package, files } => miau::query::info(&opts.root, &package, files),
        Cmd::Owns { paths } => miau::query::owns(&opts.root, &paths),
        Cmd::Verify { packages } => miau::query::verify(&opts.root, &packages),
    }
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("miau: error: {e}");
            ExitCode::from(e.code)
        }
    }
}
