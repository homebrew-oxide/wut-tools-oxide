// SPDX-License-Identifier: GPL-2.0-or-later

use std::io::{self, BufWriter, Write};
use std::process::ExitCode;
use std::{env, fs, path::Path};

use wut_tools::args::{Opt, Spec};
use wut_tools::readrpl::{self, Rpl, Show};
use wut_tools::{program_name, say};

const SPEC: Spec = Spec {
    options: &[
        Opt::flag('H', "help", "Show help."),
        Opt::flag('a', "all", "Equivalent to: -h -S -s -r -i -x -c -f"),
        Opt::flag('h', "file-header", "Display the ELF file header"),
        Opt::flag('S', "sections", "Display the sections' header"),
        Opt::flag('s', "symbols", "Display the symbol table"),
        Opt::flag('r', "relocs", "Display the relocations"),
        Opt::flag('i', "imports", "Display the RPL imports"),
        Opt::flag('x', "exports", "Display the RPL exports"),
        Opt::flag('c', "crc", "Display the RPL crc"),
        Opt::flag('f', "file-info", "Display the RPL file info"),
        Opt::value(
            "exports-def",
            "Generate exports.def for wut library linking",
        ),
    ],
    arguments: &["path"],
};

/// The file name without directories and its last extension.
fn base_name(path: &[u8]) -> &[u8] {
    let name = path
        .rsplit(|&c| c == b'/' || c == b'\\')
        .next()
        .unwrap_or(path);
    name.iter()
        .rposition(|&c| c == b'.')
        .map_or(name, |dot| &name[..dot])
}

fn main() -> ExitCode {
    let arguments: Vec<_> = env::args_os().collect();
    let matches = match SPEC.parse(arguments.get(1..).unwrap_or_default()) {
        Ok(matches) => matches,
        Err(error) => {
            say(format_args!("Error parsing options: {error}"));
            return ExitCode::from(255);
        }
    };
    let (Some(path), false) = (matches.get("path"), matches.has("help")) else {
        say(format_args!("{} <options> path", program_name(&arguments)));
        say(SPEC.help());
        return ExitCode::SUCCESS;
    };

    let all = matches.has("all");
    let chosen = |name| all || matches.has(name);
    let mut show = Show {
        header: chosen("file-header"),
        sections: chosen("sections"),
        symbols: chosen("symbols"),
        relocations: chosen("relocs"),
        imports: chosen("imports"),
        exports: chosen("exports"),
        crcs: chosen("crc"),
        file_info: chosen("file-info"),
    };
    // Only the path: a summary.
    if matches.count() == 1 {
        show.header = true;
        show.sections = true;
        show.file_info = true;
    }

    let Ok(file) = fs::read(path) else {
        let path = Path::new(path).display();
        say(format_args!("Could not open {path} for reading"));
        return ExitCode::from(255);
    };

    let mut out = BufWriter::new(io::stdout().lock());
    let result = Rpl::read(&file).and_then(|rpl| {
        rpl.verify(&mut out);
        rpl.print(show, &mut out)?;
        if let Some(output) = matches.get("exports-def") {
            let name = base_name(path.as_encoded_bytes());
            let def = readrpl::exports_def(&rpl, name)?;
            fs::write(output, def).map_err(|_| {
                let output = Path::new(output).display();
                format!("Failed to open {output} for writing!").into_bytes()
            })?;
        }
        Ok(())
    });
    let code = match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = out.write_all(&error);
            ExitCode::from(255)
        }
    };
    let _ = out.flush();
    code
}
