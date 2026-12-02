//! Runs the checks on the computer that built them.
//!
//! `check-no-machine-code.sh` signs this program so that macOS refuses it unsigned executable
//! memory, which is the rule on an iPhone, and then runs each check in a process of its own.
//! macOS could kill the program for breaking that rule, and the other checks still have to be
//! reported.
//!
//!   checks <folder>           Runs every check in this process.
//!   checks <folder> <name>    Runs one check: a mode, BadSavedFiles or PulleyTimeLimit.

use std::path::Path;
use std::process::ExitCode;

use habitat_feasibility::{check_report, run_checks};

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(dir) = args.next() else {
        eprintln!("Usage: checks <folder> [name]");
        return ExitCode::from(2);
    };
    let dir = Path::new(&dir);
    let report = match args.next() {
        None => run_checks(dir),
        Some(name) => match check_report(dir, &name) {
            Some(line) => line,
            None => {
                eprintln!("This build has no check called {name}");
                return ExitCode::from(2);
            }
        },
    };
    println!("{report}");
    if report.lines().all(|line| line.starts_with("PASS ")) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
