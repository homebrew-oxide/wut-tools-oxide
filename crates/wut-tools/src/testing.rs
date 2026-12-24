// SPDX-License-Identifier: GPL-2.0-or-later

//! A small program as a linker would write it, for the tests.

use crate::elf::*;

pub struct Section {
    pub name: &'static str,
    pub kind: u32,
    pub flags: u32,
    pub addr: u32,
    pub link: u32,
    pub info: u32,
    pub data: Vec<u8>,
}

impl Section {
    pub fn new(name: &'static str, kind: u32, flags: u32, addr: u32, data: Vec<u8>) -> Self {
        Self {
            name,
            kind,
            flags,
            addr,
            link: 0,
            info: 0,
            data,
        }
    }
}

pub fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

/// An ELF file with the sections behind the null section, and the name table as the last one.
pub fn elf(mut sections: Vec<Section>) -> Vec<u8> {
    sections.insert(0, Section::new("", SHT_NULL, 0, 0, Vec::new()));
    sections.push(Section::new(".shstrtab", SHT_STRTAB, 0, 0, Vec::new()));
    let mut names = vec![0];
    let offsets: Vec<u32> = sections
        .iter()
        .map(|s| {
            let at = names.len() as u32;
            names.extend_from_slice(s.name.as_bytes());
            names.push(0);
            at
        })
        .collect();
    let count = sections.len();
    sections[count - 1].data = names;

    let mut file = vec![0; HEADER_SIZE];
    let mut headers = Vec::new();
    for (section, name) in sections.iter().zip(offsets) {
        let mut header = [0; SECTION_HEADER_SIZE];
        SectionHeader {
            name,
            kind: section.kind,
            flags: section.flags,
            addr: section.addr,
            offset: file.len() as u32,
            size: section.data.len() as u32,
            link: section.link,
            info: section.info,
            addralign: 4,
            entsize: 0,
        }
        .write(&mut header);
        headers.extend_from_slice(&header);
        file.extend_from_slice(&section.data);
    }
    put_u32(&mut file, 0, MAGIC);
    file[4..7].copy_from_slice(&[1, 2, 1]);
    put_u16(&mut file, 0x10, 2);
    put_u16(&mut file, 0x12, EM_PPC);
    put_u32(&mut file, 0x14, 1);
    put_u32(&mut file, 0x18, 0x0200_0000);
    let table = file.len() as u32;
    put_u32(&mut file, 0x20, table);
    put_u16(&mut file, 0x28, HEADER_SIZE as u16);
    put_u16(&mut file, 0x2e, SECTION_HEADER_SIZE as u16);
    put_u16(&mut file, 0x30, count as u16);
    put_u16(&mut file, 0x32, count as u16 - 1);
    file.extend(headers);
    file
}

/// Code, data, zeroed memory, an import table, symbols with a wrapped name and relocations.
pub fn program() -> Vec<u8> {
    let symbol = |name, value, info: u8, shndx: u16| {
        let mut entry = words(&[name, value, 4]);
        entry.extend_from_slice(&[info, 0]);
        entry.extend_from_slice(&shndx.to_be_bytes());
        entry
    };
    let symbols = [
        symbol(0, 0, 0, 0),
        symbol(1, 0x0200_0000, 0x12, 1),
        symbol(6, 0x1000_0000, 0x11, 2),
        symbol(12, 0x0200_0010, 0x12, 1),
    ]
    .concat();
    let relocations = [
        words(&[0x0200_0000, 2 << 8 | 6, 0]),
        words(&[0x0200_0004, 1 << 8 | u32::from(R_PPC_REL32), 8]),
    ]
    .concat();
    let mut table = Section::new(".symtab", SHT_SYMTAB, 0, 0, symbols);
    table.link = 7;
    let mut rela = Section::new(".rela.text", SHT_RELA, 0x40, 0, relocations);
    (rela.link, rela.info) = (6, 1);
    elf(vec![
        Section::new(".text", SHT_PROGBITS, 6, 0x0200_0000, vec![0x60; 64]),
        Section::new(".data", SHT_PROGBITS, 3, 0x1000_0000, vec![1; 8]),
        Section::new(".bss", SHT_NOBITS, 3, 0x1000_0008, vec![0; 32]),
        Section::new(".debug_info", SHT_PROGBITS, 0, 0, vec![7; 40]),
        rela,
        table,
        Section::new(
            ".strtab",
            SHT_STRTAB,
            0,
            0,
            b"\0main\0value\0__rplwrap_main\0".to_vec(),
        ),
        Section::new(
            ".fimport_gx2",
            SHT_RPL_IMPORTS,
            6,
            0xc000_0000,
            words(&[1, 0, 0x6778_3200, 0]),
        ),
    ])
}
