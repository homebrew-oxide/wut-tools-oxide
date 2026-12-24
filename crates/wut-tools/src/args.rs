// SPDX-License-Identifier: GPL-2.0-or-later

//! The command line rules of the `excmd` library, which the original programs use.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};

/// An option such as `-r --rpl` or `--name=<name>`.
pub struct Opt {
    pub short: Option<char>,
    pub long: &'static str,
    pub value: bool,
    pub help: &'static str,
}

impl Opt {
    pub const fn flag(short: char, long: &'static str, help: &'static str) -> Self {
        Self {
            short: Some(short),
            long,
            value: false,
            help,
        }
    }

    pub const fn value(long: &'static str, help: &'static str) -> Self {
        Self {
            short: None,
            long,
            value: true,
            help,
        }
    }
}

/// The options and the named positional arguments of a program.
pub struct Spec {
    pub options: &'static [Opt],
    pub arguments: &'static [&'static str],
}

/// What a command line holds. Options and arguments are found by their long name.
#[derive(Debug, Default)]
pub struct Matches {
    set: BTreeMap<&'static str, OsString>,
    positionals: usize,
}

impl Matches {
    pub fn is_empty(&self) -> bool {
        self.set.is_empty() && self.positionals == 0
    }

    pub fn has(&self, name: &str) -> bool {
        self.set.contains_key(name)
    }

    pub fn get(&self, name: &str) -> Option<&OsStr> {
        self.set.get(name).map(OsString::as_os_str)
    }

    /// The number of different options and arguments that were given.
    pub fn count(&self) -> usize {
        self.set.len()
    }
}

#[cfg(unix)]
fn os_string(bytes: &[u8]) -> OsString {
    use std::os::unix::ffi::OsStringExt;
    OsString::from_vec(bytes.to_vec())
}

#[cfg(not(unix))]
fn os_string(bytes: &[u8]) -> OsString {
    String::from_utf8_lossy(bytes).into_owned().into()
}

enum Token<'a> {
    Positional,
    Short(&'a [u8]),
    Long(&'a [u8], Option<&'a [u8]>),
}

/// The pattern `--([[:alnum:]][-_[:alnum:]]+)(=(.*))?|-([a-zA-Z]+)`.
fn token(argument: &[u8]) -> Token<'_> {
    if let Some(rest) = argument.strip_prefix(b"--") {
        let end = rest.iter().position(|&c| c == b'=').unwrap_or(rest.len());
        let (name, value) = rest.split_at(end);
        let value = value.get(1..);
        let valid = name.len() >= 2
            && name[0].is_ascii_alphanumeric()
            && name
                .iter()
                .all(|&c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
            && !value.is_some_and(|v| v.contains(&b'\n') || v.contains(&b'\r'));
        if valid {
            return Token::Long(name, value);
        }
    } else if let Some(rest) = argument.strip_prefix(b"-")
        && !rest.is_empty()
        && rest.iter().all(u8::is_ascii_alphabetic)
    {
        return Token::Short(rest);
    }
    Token::Positional
}

impl Spec {
    /// Reads the arguments that follow the program name. The error is the message of `excmd`.
    pub fn parse(&self, arguments: &[OsString]) -> Result<Matches, String> {
        let mut matches = Matches::default();
        let mut remaining = arguments.iter();
        while let Some(argument) = remaining.next() {
            match token(argument.as_encoded_bytes()) {
                Token::Positional => {
                    if let Some(name) = self.arguments.get(matches.positionals) {
                        matches.set.insert(name, argument.clone());
                    }
                    matches.positionals += 1;
                }
                Token::Short(letters) => {
                    // None of the programs has a short option that takes a value.
                    for &letter in letters {
                        let letter = char::from(letter);
                        let option = self
                            .options
                            .iter()
                            .find(|o| o.short == Some(letter))
                            .ok_or_else(|| format!("Option {letter} does not exist"))?;
                        matches.set.insert(option.long, OsString::new());
                    }
                }
                Token::Long(name, value) => {
                    let option = self
                        .options
                        .iter()
                        .find(|o| {
                            o.long.as_bytes() == name || o.short.is_some_and(|s| name == [s as u8])
                        })
                        .ok_or_else(|| {
                            format!("Option {} does not exist", String::from_utf8_lossy(name))
                        })?;
                    // An empty value after `=` counts as none.
                    let value = match value.filter(|v| !v.is_empty()) {
                        Some(_) if !option.value => {
                            return Err(format!(
                                "Option {} was not expecting a value",
                                option.long
                            ));
                        }
                        Some(value) => os_string(value),
                        None if !option.value => OsString::new(),
                        None => remaining
                            .next()
                            .filter(|v| v.as_encoded_bytes().first() != Some(&b'-'))
                            .ok_or_else(|| format!("Option {} is missing a value", option.long))?
                            .clone(),
                    };
                    matches.set.insert(option.long, value);
                }
            }
        }
        if matches.positionals > 0
            && let Some(name) = self.arguments.get(matches.positionals)
        {
            return Err(format!("Command  expected argument {name}"));
        }
        Ok(matches)
    }

    /// The help text, as `format_help` writes it.
    pub fn help(&self) -> String {
        let mut help = String::from("Global Options:\n");
        for option in self.options {
            help.push_str("  ");
            if let Some(short) = option.short {
                help.push('-');
                help.push(short);
                help.push(' ');
            }
            help.push_str("--");
            help.push_str(option.long);
            if option.value {
                help.push_str("=<");
                help.push_str(option.long);
                help.push('>');
            }
            help.push_str("\n    ");
            help.push_str(option.help);
            help.push('\n');
        }
        help.push('\n');
        help
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: Spec = Spec {
        options: &[Opt::flag('r', "rpl", "Library"), Opt::value("name", "Name")],
        arguments: &["src", "dst"],
    };

    fn parse(arguments: &[&str]) -> Result<Matches, String> {
        SPEC.parse(&arguments.iter().map(OsString::from).collect::<Vec<_>>())
    }

    #[test]
    fn options_and_arguments() {
        let matches = parse(&["-r", "a", "--name=x", "b", "c"]).unwrap();
        assert!(matches.has("rpl"));
        assert_eq!(matches.get("src"), Some(OsStr::new("a")));
        assert_eq!(matches.get("dst"), Some(OsStr::new("b")));
        assert_eq!(matches.get("name"), Some(OsStr::new("x")));
        assert_eq!(matches.count(), 4);
        let matches = parse(&["--name=", "y", "-", "--x"]).unwrap();
        assert_eq!(matches.get("name"), Some(OsStr::new("y")));
        assert_eq!(matches.get("dst"), Some(OsStr::new("--x")));
    }

    #[test]
    fn errors() {
        for (arguments, message) in [
            (&["-rq"][..], "Option q does not exist"),
            (&["--nope"], "Option nope does not exist"),
            (&["--rpl=1"], "Option rpl was not expecting a value"),
            (&["--name"], "Option name is missing a value"),
            (&["--name", "-r"], "Option name is missing a value"),
            (&["a"], "Command  expected argument dst"),
        ] {
            assert_eq!(parse(arguments).unwrap_err(), message);
        }
    }

    #[test]
    fn help_text() {
        assert_eq!(
            SPEC.help(),
            "Global Options:\n  -r --rpl\n    Library\n  --name=<name>\n    Name\n\n"
        );
    }
}
