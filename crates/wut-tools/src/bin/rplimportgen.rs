// SPDX-License-Identifier: GPL-2.0-or-later

use std::process::ExitCode;
use std::{env, fs, path::Path};

use wut_tools::{program_name, rplgen, say};

fn main() -> ExitCode {
    let arguments: Vec<_> = env::args_os().collect();
    let [_, input, output, rest @ ..] = arguments.as_slice() else {
        say(format_args!(
            "{} <exports.def> <output.S> [<output.ld>]",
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
    let imports = match rplgen::read_imports(&def) {
        Ok(imports) => imports,
        Err(message) => return error(format_args!("{message}")),
    };
    let mut files = vec![(output, imports.assembly())];
    if let Some(script) = rest.first() {
        files.push((script, imports.linker_script()));
    }
    for (path, contents) in files {
        if fs::write(path, contents).is_err() {
            let path = Path::new(path).display();
            return error(format_args!("Could not open file {path} for writing"));
        }
    }
    ExitCode::SUCCESS
}
