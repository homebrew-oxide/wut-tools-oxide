// SPDX-License-Identifier: GPL-2.0-or-later

//! Writes the assembly of import and export tables from a `.def` file.

use std::fmt::Write as _;

const RPLWRAP_PREFIX: &[u8] = b"__rplwrap_";

/// `isspace` of the C locale.
fn trim(line: &[u8]) -> &[u8] {
    let space = |c: &u8| matches!(c, b' ' | b'\t'..=b'\r');
    let start = line.iter().position(|c| !space(c)).unwrap_or(line.len());
    let end = line
        .iter()
        .rposition(|c| !space(c))
        .map_or(start, |i| i + 1);
    &line[start..end]
}

/// The lines of a `.def` file without comments, outer spaces and empty lines.
fn lines(def: &[u8]) -> impl Iterator<Item = &[u8]> {
    def.split(|&c| c == b'\n').filter_map(|line| {
        let end = line.windows(2).position(|w| w == b"//");
        let line = trim(&line[..end.unwrap_or(line.len())]);
        (!line.is_empty()).then_some(line)
    })
}

/// Joins text and names, which need not be UTF-8.
fn put(out: &mut Vec<u8>, parts: &[&[u8]]) {
    for part in parts {
        out.extend_from_slice(part);
    }
    out.push(b'\n');
}

/// The symbols of one library.
#[derive(Debug, Default)]
pub struct Imports<'a> {
    module: &'a [u8],
    functions: Vec<Vec<u8>>,
    data: Vec<Vec<u8>>,
}

/// Reads a `.def` file as `rplimportgen` does.
pub fn read_imports(def: &[u8]) -> Result<Imports<'_>, &'static str> {
    let mut imports = Imports::default();
    let mut section: Option<(bool, bool)> = None;
    for line in lines(def) {
        if let Some(name) = line.strip_prefix(b":") {
            section = match name {
                b"TEXT" => Some((false, false)),
                b"TEXT_WRAP" => Some((false, true)),
                b"DATA" => Some((true, false)),
                b"DATA_WRAP" => Some((true, true)),
                _ if name.starts_with(b"NAME") => {
                    // The original crashes on a line that is only `:NAME`.
                    imports.module = name.get(5..).ok_or("Missing module name")?;
                    continue;
                }
                _ => return Err("Unexpected section type"),
            };
            continue;
        }
        let (data, wrap) = section.ok_or("Unexpected section data")?;
        let prefix = if wrap { RPLWRAP_PREFIX } else { b"" };
        let list = if data {
            &mut imports.data
        } else {
            &mut imports.functions
        };
        list.push([prefix, line].concat());
    }
    Ok(imports)
}

impl Imports<'_> {
    fn table(&self, out: &mut Vec<u8>, data: bool, names: &[Vec<u8>]) {
        let (section, flags, kind): (&[u8], &[u8], &[u8]) = if data {
            (b".section .dimport_", b"a", b"@object")
        } else {
            (b".section .fimport_", b"ax", b"@function")
        };
        let attributes = [b", \"", flags, b"\", @0x80000002"].concat();
        put(out, &[section, self.module, &attributes]);
        // The symbol count and the CRC. The loader checks neither, and a count of one lets the
        // linker drop unused imports.
        out.extend_from_slice(b".align 4\n\n.long 1\n.long 0x00000000\n\n");

        // The name of the library, padded with zeros to a multiple of eight bytes.
        let mut name = self.module.to_vec();
        name.resize((self.module.len() + 8) & !7, 0);
        for word in name.as_chunks::<4>().0 {
            let word = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
            put(out, &[format!(".long 0x{word:x}").as_bytes()]);
        }
        out.push(b'\n');

        for name in names {
            put(out, &[section, self.module, b".", name, &attributes]);
            put(out, &[b".global ", name]);
            put(out, &[b".type ", name, b", ", kind]);
            put(out, &[name, b":"]);
            out.extend_from_slice(b".long 0x0\n.long 0x0\n\n");
        }
    }

    /// The assembly file.
    pub fn assembly(&self) -> Vec<u8> {
        let mut out = Vec::new();
        if !self.functions.is_empty() {
            self.table(&mut out, false, &self.functions);
        }
        if !self.data.is_empty() {
            self.table(&mut out, true, &self.data);
        }
        out
    }

    /// The linker script that places the sections of the library.
    pub fn linker_script(&self) -> Vec<u8> {
        let mut out = b"SECTIONS\n{\n".to_vec();
        for section in [b".fimport_".as_slice(), b".dimport_"] {
            put(&mut out, &[b"   ", section, self.module, b" ALIGN(16) : {"]);
            put(
                &mut out,
                &[b"      KEEP ( *(", section, self.module, b") )"],
            );
            put(&mut out, &[b"      *(", section, self.module, b".*)"]);
            out.extend_from_slice(b"   } > loadmem\n");
        }
        out.extend_from_slice(b"}\n");
        out
    }
}

/// The assembly of the export tables for a `.def` file, as `rplexportgen` writes it.
pub fn exports(def: &[u8]) -> Result<Vec<u8>, &'static str> {
    let mut section = None;
    let (mut functions, mut data) = (Vec::new(), Vec::new());
    for line in lines(def) {
        if let Some(name) = line.strip_prefix(b":") {
            section = match name {
                b"TEXT" => Some(Some(false)),
                b"DATA" => Some(Some(true)),
                _ if name.starts_with(b"NAME") => Some(None),
                _ => return Err("Unexpected section type"),
            };
            continue;
        }
        match section.ok_or("Unexpected section data")? {
            Some(false) => functions.push(line),
            Some(true) => data.push(line),
            None => {}
        }
    }

    let mut out = Vec::new();
    for (is_data, names) in [(false, &mut functions), (true, &mut data)] {
        if names.is_empty() {
            continue;
        }
        // The loader searches the names with a binary search.
        names.sort_unstable();
        let mut crc = crc32fast::Hasher::new();
        for name in names.iter() {
            crc.update(name);
            crc.update(&[0]);
        }
        for name in names.iter() {
            put(&mut out, &[b".extern ", name]);
        }
        let header: &[u8] = if is_data {
            b".section .dexports, \"a\", @0x80000001"
        } else {
            b".section .fexports, \"ax\", @0x80000001"
        };
        out.push(b'\n');
        put(&mut out, &[header]);
        out.extend_from_slice(b".align 4\n\n");

        // The original leaves its stream in hexadecimal after the first table, so the count of the
        // second one lacks its prefix and reads as another number. Decimal here.
        let mut text = format!(".long {}\n.long 0x{:x}\n\n", names.len(), crc.finalize());
        out.extend_from_slice(text.as_bytes());
        let mut offset = 8 + 8 * names.len();
        for name in names.iter() {
            put(&mut out, &[b".long ", name]);
            text.clear();
            let _ = write!(text, ".long 0x{offset:x}");
            put(&mut out, &[text.as_bytes()]);
            offset += name.len() + 1;
        }
        out.push(b'\n');
        for name in names.iter() {
            put(&mut out, &[b".string \"", name, b"\""]);
        }
        out.push(b'\n');
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports() {
        let imports = read_imports(
            b":NAME gx2\n\n:TEXT\n  GX2Init // comment\n:TEXT_WRAP\nexit\n:DATA\n\tvalue\r\n",
        )
        .unwrap();
        let text = String::from_utf8(imports.assembly()).unwrap();
        assert!(text.starts_with(
            ".section .fimport_gx2, \"ax\", @0x80000002\n.align 4\n\n.long 1\n\
             .long 0x00000000\n\n.long 0x67783200\n.long 0x0\n\n"
        ));
        assert!(text.contains(".global GX2Init\n.type GX2Init, @function\nGX2Init:\n"));
        assert!(text.contains("\n__rplwrap_exit:\n.long 0x0\n.long 0x0\n\n"));
        assert!(text.contains(".section .dimport_gx2.value, \"a\", @0x80000002\n"));
        assert!(
            imports
                .linker_script()
                .starts_with(b"SECTIONS\n{\n   .fimport_gx2 ALIGN(16) : {\n")
        );
    }

    #[test]
    fn sorted_exports() {
        let text = exports(b":TEXT\nb\na\n").unwrap();
        let crc = crc32fast::hash(b"a\0b\0");
        assert_eq!(
            String::from_utf8(text).unwrap(),
            format!(
                ".extern a\n.extern b\n\n.section .fexports, \"ax\", @0x80000001\n.align 4\n\n\
                 .long 2\n.long 0x{crc:x}\n\n.long a\n.long 0x18\n.long b\n.long 0x1a\n\n\
                 .string \"a\"\n.string \"b\"\n\n"
            )
        );
    }

    #[test]
    fn second_table_counts_in_decimal() {
        let def = format!(":TEXT\nf\n:DATA\n{}", "d\n".repeat(16));
        let text = String::from_utf8(exports(def.as_bytes()).unwrap()).unwrap();
        assert!(text.contains(".long 16\n"));
    }

    #[test]
    fn broken_files() {
        assert_eq!(exports(b"a").unwrap_err(), "Unexpected section data");
        assert_eq!(exports(b":BSS").unwrap_err(), "Unexpected section type");
        assert_eq!(read_imports(b":NAME").unwrap_err(), "Missing module name");
        assert_eq!(read_imports(b"a").unwrap_err(), "Unexpected section data");
    }
}
