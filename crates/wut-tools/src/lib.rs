// SPDX-License-Identifier: GPL-2.0-or-later

//! The work of the programs of wut-tools. Each program in `src/bin` reads its arguments and files
//! and calls one of these modules.

#![forbid(unsafe_code)]

pub mod args;
pub mod elf;
pub mod elf2rpl;
pub mod image;
pub mod readrpl;
pub mod rplgen;
#[cfg(test)]
mod testing;
pub mod wuhb;

use std::io::{self, Write};

/// Prints a line. A closed pipe does not end the program with a panic.
pub fn say(line: impl std::fmt::Display) {
    let _ = writeln!(io::stdout(), "{line}");
}

/// The name the program was started with, for usage messages.
pub fn program_name(arguments: &[std::ffi::OsString]) -> String {
    arguments
        .first()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}
