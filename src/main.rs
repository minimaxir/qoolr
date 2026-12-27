//! Creates and reads color codes from the command line.

use std::process::ExitCode;

fn main() -> ExitCode {
    qoolr::cli::run(std::env::args_os()).into()
}
