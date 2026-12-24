// SPDX-License-Identifier: GPL-2.0-or-later

use std::process::ExitCode;
use std::{env, fs, path::Path};

use wut_tools::{program_name, rplgen, say};

fn main() -> ExitCode {
    let arguments: Vec<_> = env::args_os().collect();
    let [_, input, output, ..] = arguments.as_slice() else {
        say(format_args!(
            "{} <exports.def> <output.S>",
            program_name(&arguments)
        ));
        return ExitCode::SUCCESS;
    };
    let error = |message: std::fmt::Arguments| {
        say(message);
        ExitCode::from(255)
    };

    let Ok(def) = fs::read(input) else {
        let input = Path::new(input).display();
        return error(format_args!("Could not open file {input} for reading"));
    };
    let assembly = match rplgen::exports(&def) {
        Ok(assembly) => assembly,
        Err(message) => return error(format_args!("{message}")),
    };
    if fs::write(output, assembly).is_err() {
        let output = Path::new(output).display();
        return error(format_args!("Could not open file {output} for writing"));
    }
    ExitCode::SUCCESS
}
