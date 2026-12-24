// SPDX-License-Identifier: GPL-2.0-or-later

//! Reads an RPL or RPX file and prints what is in it.

mod exports_def;
mod print;
mod verify;

use std::io::Write;

use flate2::{Decompress, FlushDecompress, Status};

use crate::elf::*;

pub use exports_def::exports_def;

/// The most that the sections of one file may hold once inflated.
const MAX_INFLATED: usize = 1 << 30;

/// The message with which reading or printing stops.
pub type Error = Vec<u8>;

fn error(message: impl Into<String>) -> Error {
    message.into().into_bytes()
}

pub struct Section {
    pub header: SectionHeader,
    pub name: Vec<u8>,
    pub data: Vec<u8>,
}

pub struct Rpl {
    header: [u8; HEADER_SIZE],
    pub sections: Vec<Section>,
}

/// What [`Rpl::print`] shows.
#[derive(Clone, Copy, Debug, Default)]
pub struct Show {
    pub header: bool,
    pub sections: bool,
    pub symbols: bool,
    pub relocations: bool,
    pub imports: bool,
    pub exports: bool,
    pub crcs: bool,
    pub file_info: bool,
}

impl Rpl {
    /// Reads the file and inflates its sections.
    pub fn read(file: &[u8]) -> Result<Self, Error> {
        if file.len() < HEADER_SIZE || u32_at(file, 0) != MAGIC {
            return Err(error("Invalid ELF magic header\n"));
        }
        let mut header = [0; HEADER_SIZE];
        header.copy_from_slice(&file[..HEADER_SIZE]);

        let table = u32_at(file, 0x20) as usize;
        let entry = usize::from(u16_at(file, 0x2e));
        let count = usize::from(u16_at(file, 0x30));
        let mut sections = Vec::with_capacity(count);
        let mut budget = MAX_INFLATED;
        for i in 0..count {
            let section = read_section(file, table.saturating_add(entry * i), &mut budget)
                .ok_or_else(|| error(format!("Error reading section {i}")))?
                .map_err(|code| {
                    error(format!(
                        "Couldn't decompress .rpx section because inflate returned {code}\n\
                         Error reading section {i}"
                    ))
                })?;
            sections.push(section);
        }

        let names = sections
            .get(usize::from(u16_at(file, 0x32)))
            .ok_or_else(|| error("Invalid section name table\n"))?
            .data
            .clone();
        let mut budget = 16 * file.len();
        for section in &mut sections {
            let name = c_str(&names, section.header.name as usize)
                .filter(|name| name.len() <= budget)
                .ok_or_else(|| error("Invalid section name\n"))?;
            budget -= name.len();
            section.name = name.to_vec();
        }
        Ok(Self { header, sections })
    }

    /// The warnings of the checks that the loader of the console makes.
    pub fn verify(&self, out: &mut dyn Write) {
        verify::verify(self, out);
    }

    /// Prints the parts that `show` asks for.
    pub fn print(&self, show: Show, out: &mut dyn Write) -> Result<(), Error> {
        print::print(self, show, out)
    }
}

/// `None` if the file does not hold the section, `Err` with the code of zlib if it does not
/// inflate.
fn read_section(file: &[u8], at: usize, budget: &mut usize) -> Option<Result<Section, i32>> {
    let header = SectionHeader::read(file, at)?;
    let mut data = Vec::new();
    if header.kind != SHT_NOBITS && header.size != 0 {
        let start = header.offset as usize;
        let bytes = file.get(start..start.checked_add(header.size as usize)?)?;
        if header.flags & SHF_DEFLATED != 0 {
            if bytes.len() < 4 {
                return None;
            }
            let size = u32_at(bytes, 0) as usize;
            // Deflate cannot expand further than this.
            if size > (bytes.len() - 4).saturating_mul(1032) {
                return Some(Err(-3));
            }
            *budget = budget.checked_sub(size)?;
            data = match inflate(&bytes[4..], size) {
                Ok(data) => data,
                Err(code) => return Some(Err(code)),
            };
        } else {
            *budget = budget.checked_sub(bytes.len())?;
            data = bytes.to_vec();
        }
    }
    Some(Ok(Section {
        header,
        name: Vec::new(),
        data,
    }))
}

/// Inflates into `size` bytes, as one `inflate` call with `Z_FINISH`.
fn inflate(input: &[u8], size: usize) -> Result<Vec<u8>, i32> {
    let mut data = vec![0; size];
    match Decompress::new(true).decompress(input, &mut data, FlushDecompress::Finish) {
        Ok(Status::StreamEnd) => Ok(data),
        Ok(Status::Ok | Status::BufError) => Err(-5),
        Err(e) if e.needs_dictionary().is_some() => Err(2),
        Err(_) => Err(-3),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Section as Input, elf, program, words};

    const ALL: Show = Show {
        header: true,
        sections: true,
        symbols: true,
        relocations: true,
        imports: true,
        exports: true,
        crcs: true,
        file_info: true,
    };

    fn converted() -> Vec<u8> {
        crate::elf2rpl::convert(&program(), false, &mut Vec::new()).unwrap()
    }

    fn print(file: &[u8]) -> Result<String, Error> {
        let rpl = Rpl::read(file)?;
        let mut out = Vec::new();
        rpl.verify(&mut out);
        rpl.print(ALL, &mut out)?;
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    #[test]
    fn prints_a_converted_program() {
        let text = print(&converted()).unwrap();
        for line in [
            "  magic                = 0x7F454C46\n",
            "  type                 = 65025 0xFE01\n",
            "  02000004 000001FC GHS_REL16_HI     02000000 __rplwrap_main + 8\n",
            "  02000006 000001FD GHS_REL16_LO     02000000 __rplwrap_main + A\n",
            "  name                 = gx2\n",
            "  stackSize            = 0x00010000\n",
        ] {
            assert!(text.contains(line), "{line}{text}");
        }
        assert!(!text.contains("Unexpected crc"), "{text}");
    }

    #[test]
    fn writes_the_exports() {
        let mut data = words(&[3, 0, 0, 32, 0, 37, 0, 0x8000_0000 | 45]);
        data.extend_from_slice(b"main\0memcpy\0tls\0");
        let file = elf(vec![Input::new(
            ".fexports",
            SHT_RPL_EXPORTS,
            6,
            0xc000_0000,
            data,
        )]);
        let rpl = Rpl::read(&file).unwrap();
        assert_eq!(
            exports_def(&rpl, b"lib").unwrap(),
            b":NAME lib\n\n:TEXT\nmain\n//memcpy\n"
        );
    }

    #[test]
    fn damaged_files_do_not_panic() {
        let file = converted();
        for len in 0..file.len() {
            let _ = print(&file[..len]);
        }
        for at in 0..file.len() {
            for value in [0, 1, 7, 0x80, 0xff] {
                let mut file = file.clone();
                file[at] = value;
                let _ = print(&file);
                if let Ok(rpl) = Rpl::read(&file) {
                    let _ = exports_def(&rpl, b"lib");
                }
            }
        }
    }
}
