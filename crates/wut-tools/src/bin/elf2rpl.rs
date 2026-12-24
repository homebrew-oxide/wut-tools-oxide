// SPDX-License-Identifier: GPL-2.0-or-later

use std::process::ExitCode;
use std::{env, fs, io, path::Path};

use wut_tools::args::{Opt, Spec};
use wut_tools::{elf2rpl, program_name, say};

const SPEC: Spec = Spec {
    options: &[
        Opt::flag('H', "help", "Show help."),
        Opt::flag('r', "rpl", "Generate an RPL instead of an RPX"),
    ],
    arguments: &["src", "dst"],
};

fn main() -> ExitCode {
    let arguments: Vec<_> = env::args_os().collect();
    let matches = match SPEC.parse(arguments.get(1..).unwrap_or_default()) {
        Ok(matches) => matches,
        Err(error) => {
            say(format_args!("Error parsing options: {error}"));
            return ExitCode::from(255);
        }
    };
    let (Some(src), Some(dst), false) =
        (matches.get("src"), matches.get("dst"), matches.has("help"))
    else {
        say(format_args!(
            "{} <options> src dst",
            program_name(&arguments)
        ));
        say(SPEC.help());
        return ExitCode::SUCCESS;
    };

    let failed = |step: &str| {
        say(format_args!("ERROR: {step} failed."));
        ExitCode::from(255)
    };
    let Ok(input) = fs::read(src) else {
        let src = Path::new(src).display();
        say(format_args!("Could not open {src} for reading"));
        return failed("readElf");
    };
    let output = match elf2rpl::convert(&input, matches.has("rpl"), &mut io::stdout()) {
        Ok(output) => output,
        Err(elf2rpl::Failed(step)) => return failed(step),
    };
    if fs::write(dst, output).is_err() {
        let dst = Path::new(dst).display();
        say(format_args!("Could not open {dst} for writing"));
        return failed("writeRpl");
    }
    ExitCode::SUCCESS
}
