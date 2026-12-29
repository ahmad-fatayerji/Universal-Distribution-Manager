//! Makes the setup file from the built programs:
//! `udm-setup-pack <udm.exe> <setup.exe> <udm-cli.exe> <udm-updater.exe>`.

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let arguments: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [program, out, helpers @ ..] = arguments.as_slice() else {
        eprintln!("usage: udm-setup-pack <udm.exe> <setup.exe> <udm-cli.exe> <udm-updater.exe>");
        return ExitCode::FAILURE;
    };
    match udm_setup::package::pack(program, helpers, out) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
