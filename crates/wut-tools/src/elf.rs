// SPDX-License-Identifier: GPL-2.0-or-later

//! The parts of the ELF format that the tools use. All values are big endian.

pub const MAGIC: u32 = 0x7f45_4c46;
pub const HEADER_SIZE: usize = 0x34;
pub const SECTION_HEADER_SIZE: usize = 0x28;
pub const SYMBOL_SIZE: usize = 0x10;
pub const RELA_SIZE: usize = 0x0c;
pub const FILE_INFO_SIZE: usize = 0x60;

pub const EM_PPC: u16 = 20;
pub const EABI_CAFE: u16 = 0xcafe;
pub const ET_CAFE_RPL: u16 = 0xfe01;

pub const SHF_WRITE: u32 = 0x1;
pub const SHF_ALLOC: u32 = 0x2;
pub const SHF_EXECINSTR: u32 = 0x4;
pub const SHF_DEFLATED: u32 = 0x0800_0000;

pub const SHT_NULL: u32 = 0;
pub const SHT_PROGBITS: u32 = 1;
pub const SHT_SYMTAB: u32 = 2;
pub const SHT_STRTAB: u32 = 3;
pub const SHT_RELA: u32 = 4;
pub const SHT_NOBITS: u32 = 8;
pub const SHT_RPL_EXPORTS: u32 = 0x8000_0001;
pub const SHT_RPL_IMPORTS: u32 = 0x8000_0002;
pub const SHT_RPL_CRCS: u32 = 0x8000_0003;
pub const SHT_RPL_FILEINFO: u32 = 0x8000_0004;

pub const STT_OBJECT: u8 = 1;
pub const STT_FUNC: u8 = 2;
pub const STT_SECTION: u8 = 3;
pub const STT_FILE: u8 = 4;

pub const R_PPC_REL32: u8 = 26;
pub const R_PPC_GHS_REL16_HA: u8 = 251;
pub const R_PPC_GHS_REL16_HI: u8 = 252;
pub const R_PPC_GHS_REL16_LO: u8 = 253;

/// The relocation types that the loader of the console applies, without the GHS ones.
pub const LOADER_RELOCATIONS: [u8; 17] = [
    0, 1, 4, 5, 6, 10, 11, 68, 78, 109, 116, 180, 181, 182, 183, 184, 185,
];

pub fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([bytes[at], bytes[at + 1]])
}

pub fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

pub fn put_u16(bytes: &mut [u8], at: usize, value: u16) {
    bytes[at..at + 2].copy_from_slice(&value.to_be_bytes());
}

pub fn put_u32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_be_bytes());
}

/// The bytes from `at` up to the next zero or the end, or `None` if `at` is outside.
pub fn c_str(bytes: &[u8], at: usize) -> Option<&[u8]> {
    let rest = bytes.get(at..)?;
    Some(rest.split(|&c| c == 0).next().unwrap_or(rest))
}

/// The header of a section, its fields in file order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SectionHeader {
    pub name: u32,
    pub kind: u32,
    pub flags: u32,
    pub addr: u32,
    pub offset: u32,
    pub size: u32,
    pub link: u32,
    pub info: u32,
    pub addralign: u32,
    pub entsize: u32,
}

impl SectionHeader {
    /// Reads the header at `at`, if the file holds all of it.
    pub fn read(file: &[u8], at: usize) -> Option<Self> {
        let bytes = file.get(at..at.checked_add(SECTION_HEADER_SIZE)?)?;
        let field = |i: usize| u32_at(bytes, i * 4);
        Some(Self {
            name: field(0),
            kind: field(1),
            flags: field(2),
            addr: field(3),
            offset: field(4),
            size: field(5),
            link: field(6),
            info: field(7),
            addralign: field(8),
            entsize: field(9),
        })
    }

    pub fn write(&self, out: &mut [u8]) {
        for (i, value) in [
            self.name,
            self.kind,
            self.flags,
            self.addr,
            self.offset,
            self.size,
            self.link,
            self.info,
            self.addralign,
            self.entsize,
        ]
        .into_iter()
        .enumerate()
        {
            put_u32(out, i * 4, value);
        }
    }
}
