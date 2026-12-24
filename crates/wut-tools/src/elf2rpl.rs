// SPDX-License-Identifier: GPL-2.0-or-later

//! Converts a linked program into an RPX or RPL file.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Write;

use classic_deflate::Level;

use crate::elf::*;

const DEFLATE_MIN_SECTION_SIZE: usize = 0x18;
const CODE_BASE: u32 = 0x0200_0000;
const DATA_BASE: u32 = 0x1000_0000;
const LOAD_BASE: u32 = 0xc000_0000;
const RPL_IS_RPX: u32 = 0x2;
const RPLWRAP_PREFIX: &[u8] = b"__rplwrap_";
/// A linker writes three. The limit keeps the work on made up files short.
const MAX_TABLES: usize = 256;

/// The step that failed. Its message was written to the output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Failed(pub &'static str);

struct Section {
    header: SectionHeader,
    name: Vec<u8>,
    data: Vec<u8>,
    /// The index in the output, or `None` for a discarded section.
    index: Option<u32>,
}

struct Elf {
    header: [u8; HEADER_SIZE],
    sections: Vec<Section>,
    discarded: usize,
}

type Step = Result<(), String>;

/// Converts `input`. An RPX is a program, an RPL (`rpl`) is a library.
///
/// Messages go to `out`, as the original writes them.
pub fn convert(input: &[u8], rpl: bool, out: &mut dyn Write) -> Result<Vec<u8>, Failed> {
    fn step<T>(
        out: &mut dyn Write,
        name: &'static str,
        result: Result<T, String>,
    ) -> Result<T, Failed> {
        result.map_err(|message| {
            // Some steps have written their messages already.
            if !message.is_empty() {
                let _ = writeln!(out, "{message}");
            }
            Failed(name)
        })
    }

    let result = read(input);
    let mut elf = step(out, "readElf", result)?;
    let result = fix_relocations(&mut elf, out);
    step(out, "fixRelocations", result)?;
    let result = rename_wrapped(&mut elf);
    step(out, "renameRplWrap", result)?;
    let result = move_tables_to_loader(&mut elf);
    step(out, "fixLoaderVirtualAddresses", result)?;
    add_file_info(&mut elf, if rpl { 0 } else { RPL_IS_RPX });
    add_crcs(&mut elf);
    fix_header(&mut elf);
    deflate(&mut elf);
    let result = place_sections(&mut elf);
    step(out, "calculateSectionOffsets", result)?;
    Ok(write(&elf))
}

fn read(input: &[u8]) -> Result<Elf, String> {
    let mut header = [0; HEADER_SIZE];
    let len = input.len().min(HEADER_SIZE);
    header[..len].copy_from_slice(&input[..len]);

    if u32_at(&header, 0) != MAGIC {
        return Err(format!("Invalid ELF magic header {MAGIC:08X}"));
    }
    for (name, value, expected) in [
        ("file class", u16::from(header[4]), 1),
        ("encoding", u16::from(header[5]), 2),
        ("machine type", u16_at(&header, 0x12), EM_PPC),
        ("version", u16::from(header[6]), 1),
    ] {
        if value != expected {
            return Err(format!(
                "Unexpected ELF {name} {value}, expected {expected}"
            ));
        }
    }
    let truncated = || "The ELF file is truncated".to_owned();
    if input.len() < HEADER_SIZE {
        return Err(truncated());
    }

    let table = u32_at(&header, 0x20) as usize;
    let count = usize::from(u16_at(&header, 0x30));
    let mut sections = Vec::with_capacity(count);
    // Sections of a linked file do not overlap, so their sum stays near the size of the file.
    let mut budget = 2 * input.len();
    for i in 0..count {
        let mut header = SectionHeader::read(input, table.saturating_add(i * SECTION_HEADER_SIZE))
            .ok_or_else(truncated)?;
        let mut data = Vec::new();
        if header.size != 0 && header.kind != SHT_NOBITS {
            if header.addr >= DATA_BASE && header.addr < LOAD_BASE {
                header.flags |= SHF_WRITE;
            }
            let start = header.offset as usize;
            let bytes = start
                .checked_add(header.size as usize)
                .and_then(|end| input.get(start..end))
                .ok_or_else(truncated)?;
            budget = budget
                .checked_sub(bytes.len())
                .ok_or("The sections are larger than the ELF file")?;
            data = bytes.to_vec();
        }
        sections.push(Section {
            header,
            name: Vec::new(),
            data,
            index: Some(0),
        });
    }

    let names = sections
        .get(usize::from(u16_at(&input[..HEADER_SIZE], 0x32)))
        .ok_or("Invalid section name table")?
        .data
        .clone();
    let mut name_budget = 16 * input.len();
    for section in &mut sections {
        let name = c_str(&names, section.header.name as usize).ok_or("Invalid section name")?;
        name_budget = name_budget
            .checked_sub(name.len())
            .ok_or("The section names are too long")?;
        section.name = name.to_vec();
    }

    let mut index = 0;
    let mut discarded = 0;
    for i in 0..sections.len() {
        let named = if sections[i].header.kind == SHT_RELA {
            sections
                .get(sections[i].header.info as usize)
                .ok_or("Invalid target of a relocation section")?
        } else {
            &sections[i]
        };
        let debug = named.name.starts_with(b".debug_");
        let section = &mut sections[i];
        if debug {
            section.header.kind = SHT_NULL;
            section.header.addr = 0;
            section.header.offset = 0;
            section.header.size = 0;
            section.data = Vec::new();
            section.index = None;
            discarded += 1;
        } else {
            section.index = Some(index);
            index += 1;
        }
    }

    let tables = sections
        .iter()
        .filter(|s| matches!(s.header.kind, SHT_SYMTAB | SHT_STRTAB))
        .count();
    if tables > MAX_TABLES {
        return Err("Too many symbol and string tables".to_owned());
    }
    Ok(Elf {
        header,
        sections,
        discarded,
    })
}

/// Replaces `R_PPC_REL32`, which the loader does not know, with two half relocations.
fn fix_relocations(elf: &mut Elf, out: &mut dyn Write) -> Step {
    let mut unsupported = HashSet::new();
    let mut failed = false;
    for i in 0..elf.sections.len() {
        if elf.sections[i].header.kind != SHT_RELA {
            continue;
        }
        elf.sections[i].header.flags = 0;
        let symbols = elf
            .sections
            .get(elf.sections[i].header.link as usize)
            .map_or(0, |s| s.data.len() / SYMBOL_SIZE);

        let data = &mut elf.sections[i].data;
        let mut added = Vec::new();
        for at in (0..data.len() / RELA_SIZE).map(|n| n * RELA_SIZE) {
            let offset = u32_at(data, at);
            let info = u32_at(data, at + 4);
            let addend = u32_at(data, at + 8);
            let index = info >> 8;
            let kind = info as u8;
            if kind == R_PPC_REL32 {
                if index as usize >= symbols {
                    let _ = writeln!(
                        out,
                        "ERROR: Could not find symbol {index} for fixing a R_PPC_REL32 relocation"
                    );
                    failed = true;
                    continue;
                }
                put_u32(data, at + 4, index << 8 | u32::from(R_PPC_GHS_REL16_HI));
                for value in [
                    offset.wrapping_add(2),
                    index << 8 | u32::from(R_PPC_GHS_REL16_LO),
                    addend.wrapping_add(2),
                ] {
                    added.extend_from_slice(&value.to_be_bytes());
                }
            } else if !LOADER_RELOCATIONS.contains(&kind) && unsupported.insert(kind) {
                let _ = writeln!(out, "ERROR: Unsupported relocation type {kind}");
            }
        }
        data.extend_from_slice(&added);
    }
    if failed || !unsupported.is_empty() {
        return Err(String::new());
    }
    Ok(())
}

/// Renames `__rplwrap_<name>` to `<name>`, and an existing `<name>` to `__rplwrap_<name>`.
fn rename_wrapped(elf: &mut Elf) -> Step {
    let strings = elf
        .sections
        .iter()
        .position(|s| s.index.is_some() && s.name == b".strtab")
        .ok_or_else(String::new)?;
    let strings = elf.sections[strings].data.clone();
    let invalid = || "Invalid symbol name".to_owned();

    for section in &mut elf.sections {
        if section.header.kind != SHT_SYMTAB {
            continue;
        }
        let data = &mut section.data;
        let symbols: Vec<usize> = (0..data.len() / SYMBOL_SIZE)
            .map(|n| n * SYMBOL_SIZE)
            .filter(|at| matches!(data[at + 12] & 0xf, STT_OBJECT | STT_FUNC))
            .collect();
        // The names are read through these, so that long names shared by many symbols stay cheap.
        let mut budget = 64 * strings.len() + 64 * data.len();
        let mut name_of = |at: u32| -> Result<&[u8], String> {
            let name = c_str(&strings, at as usize).ok_or_else(invalid)?;
            budget = budget
                .checked_sub(name.len())
                .ok_or("The symbol names are too long")?;
            Ok(name)
        };

        // Wrapped symbols that are still to rename, by the name behind the prefix.
        let mut wrapped: HashMap<Vec<u8>, VecDeque<usize>> = HashMap::new();
        for &at in &symbols {
            let offset = u32_at(data, at);
            let rest = strings.get(offset as usize..).ok_or_else(invalid)?;
            if rest.starts_with(RPLWRAP_PREFIX) {
                let base = name_of(offset)?[RPLWRAP_PREFIX.len()..].to_vec();
                wrapped.entry(base).or_default().push_back(at);
            }
        }
        if wrapped.is_empty() {
            continue;
        }
        for &at in &symbols {
            let name = name_of(u32_at(data, at))?.to_vec();
            let Some(list) = wrapped.remove(&name) else {
                continue;
            };
            for wrap in list {
                let former = u32_at(data, at);
                let other = u32_at(data, wrap);
                put_u32(data, at, other);
                put_u32(data, wrap, former);
            }
        }
        let mut left: Vec<usize> = wrapped.into_values().flatten().collect();
        left.sort_unstable();
        for at in left {
            let offset = u32_at(data, at);
            put_u32(data, at, offset.wrapping_add(RPLWRAP_PREFIX.len() as u32));
        }
    }
    Ok(())
}

/// `align_up` of the original, which computes in the width of `size_t`.
fn align_up(value: u32, alignment: u32) -> u32 {
    let mask = u64::from(alignment).wrapping_sub(1);
    (u64::from(value).wrapping_add(mask) & !mask) as u32
}

fn move_section(elf: &mut Elf, moved: usize, to: u32) {
    let section = &elf.sections[moved];
    let size = if section.data.is_empty() {
        section.header.size as u64
    } else {
        section.data.len() as u64
    };
    let from = section.header.addr;
    let inside = |value: u32| value >= from && u64::from(value) <= u64::from(from) + size;
    let new = |value: u32| (value - from).wrapping_add(to);

    for section in &mut elf.sections {
        let data = &mut section.data;
        if section.header.kind == SHT_SYMTAB {
            for at in (0..data.len() / SYMBOL_SIZE).map(|n| n * SYMBOL_SIZE) {
                let value = u32_at(data, at + 4);
                if matches!(data[at + 12] & 0xf, STT_OBJECT | STT_FUNC | STT_SECTION)
                    && inside(value)
                {
                    put_u32(data, at + 4, new(value));
                }
            }
        } else if section.header.kind == SHT_RELA && section.header.info as usize == moved {
            for at in (0..data.len() / RELA_SIZE).map(|n| n * RELA_SIZE) {
                let offset = u32_at(data, at);
                if inside(offset) {
                    put_u32(data, at, new(offset));
                }
            }
        }
    }
    elf.sections[moved].header.addr = to;
}

/// Gives the symbol and string tables addresses in the memory of the loader, which the linker
/// script cannot do.
fn move_tables_to_loader(elf: &mut Elf) -> Step {
    let mut end = LOAD_BASE;
    for section in &elf.sections {
        if section.header.addr >= end {
            end = section.header.addr.wrapping_add(section.data.len() as u32);
        }
    }
    for i in 0..elf.sections.len() {
        if matches!(elf.sections[i].header.kind, SHT_SYMTAB | SHT_STRTAB) {
            end = align_up(end, elf.sections[i].header.addralign);
            move_section(elf, i, end);
            elf.sections[i].header.flags |= SHF_ALLOC;
            end = end.wrapping_add(elf.sections[i].data.len() as u32);
        }
    }
    Ok(())
}

fn generated(kind: u32, entsize: u32, data: Vec<u8>) -> Section {
    Section {
        header: SectionHeader {
            kind,
            addralign: 4,
            entsize,
            ..SectionHeader::default()
        },
        name: Vec::new(),
        data,
        index: Some(0),
    }
}

fn add_file_info(elf: &mut Elf, flags: u32) {
    let (mut text, mut data, mut load, mut temp) = (0u32, 0u32, 0u32, 0u32);
    for section in elf.sections.iter().filter(|s| s.index.is_some()) {
        let header = &section.header;
        let end = |base: u32| header.addr.wrapping_add(header.size).wrapping_sub(base);
        if header.addr >= CODE_BASE && header.addr < DATA_BASE {
            text = text.max(end(CODE_BASE));
        } else if header.addr >= DATA_BASE && header.addr < LOAD_BASE {
            data = data.max(end(DATA_BASE));
        } else if header.addr >= LOAD_BASE {
            load = load.max(end(LOAD_BASE));
        } else if header.addr == 0 && !matches!(header.kind, SHT_RPL_CRCS | SHT_RPL_FILEINFO) {
            let size = if header.kind == SHT_NOBITS {
                header.size
            } else {
                section.data.len() as u32
            };
            temp = temp.wrapping_add(size.wrapping_add(128));
        }
    }
    let fields: [u32; 22] = [
        0xcafe_0402,
        align_up(text, 32),
        32,
        align_up(data, 4096),
        4096,
        align_up(load, 32),
        32,
        temp,
        0, // trampAdjust
        0, // sdaBase
        0, // sda2Base
        0x10000,
        0, // filename
        flags,
        0x8000,
        0, // tagOffset
        0x5078,
        6, // compressionLevel
        0, // trampAddition
        0, // fileInfoPad
        0x5335,
        0x10d4b,
    ];
    let mut info: Vec<u8> = fields.iter().flat_map(|v| v.to_be_bytes()).collect();
    // tlsModuleIndex, tlsAlignShift and runtimeFileInfoSize.
    info.resize(FILE_INFO_SIZE, 0);
    elf.sections.push(generated(SHT_RPL_FILEINFO, 0, info));
}

fn add_crcs(elf: &mut Elf) {
    let mut crcs: Vec<u32> = elf
        .sections
        .iter()
        .filter(|s| s.index.is_some())
        .map(|s| crc32fast::hash(&s.data))
        .collect();
    // The CRC section stands before the file info and has no CRC of its own.
    crcs.insert(crcs.len() - 1, 0);
    let data = crcs.iter().flat_map(|v| v.to_be_bytes()).collect();
    elf.sections
        .insert(elf.sections.len() - 1, generated(SHT_RPL_CRCS, 4, data));
}

fn fix_header(elf: &mut Elf) {
    let names = usize::from(u16_at(&elf.header, 0x32));
    let names = elf.sections[names].index.unwrap_or(u32::MAX) as u16;
    let count = (elf.sections.len() - elf.discarded) as u16;
    let header = &mut elf.header;
    header[4] = 1;
    header[5] = 2;
    header[6] = 1;
    put_u16(header, 7, EABI_CAFE);
    header[9..16].fill(0);
    put_u16(header, 0x10, ET_CAFE_RPL);
    put_u16(header, 0x12, EM_PPC);
    put_u32(header, 0x14, 1);
    put_u32(header, 0x1c, 0); // phoff
    put_u32(header, 0x20, 64); // shoff
    put_u32(header, 0x24, 0); // flags
    put_u16(header, 0x28, HEADER_SIZE as u16);
    put_u16(header, 0x2a, 0); // phentsize
    put_u16(header, 0x2c, 0); // phnum
    put_u16(header, 0x2e, SECTION_HEADER_SIZE as u16);
    put_u16(header, 0x30, count);
    put_u16(header, 0x32, names);
}

fn deflate(elf: &mut Elf) {
    for section in &mut elf.sections {
        if section.data.len() < DEFLATE_MIN_SECTION_SIZE
            || matches!(section.header.kind, SHT_RPL_CRCS | SHT_RPL_FILEINFO)
        {
            continue;
        }
        let mut deflated = (section.data.len() as u32).to_be_bytes().to_vec();
        deflated.extend(classic_deflate::zlib(&section.data, Level::Default));
        section.data = deflated;
        section.header.flags |= SHF_DEFLATED;
    }
}

/// Lays out the file in the order the loader asks for: CRCs, file info, data, read only, code and
/// the sections that are not loaded.
fn place_sections(elf: &mut Elf) -> Step {
    let count = (elf.sections.len() - elf.discarded) as u32;
    let mut offset = 64 + align_up(count * SECTION_HEADER_SIZE as u32, 64);

    for section in &mut elf.sections {
        section.header.offset = 0;
        if matches!(section.header.kind, SHT_NOBITS | SHT_NULL) {
            section.data = Vec::new();
        }
    }

    let is_table = |kind| {
        matches!(
            kind,
            SHT_RPL_FILEINFO | SHT_RPL_IMPORTS | SHT_RPL_CRCS | SHT_NOBITS
        )
    };
    let passes: [&dyn Fn(&SectionHeader) -> bool; 6] = [
        &|h| h.kind == SHT_RPL_CRCS,
        &|h| h.kind == SHT_RPL_FILEINFO,
        &|h| {
            h.size != 0
                && !is_table(h.kind)
                && h.flags & (SHF_EXECINSTR | SHF_WRITE | SHF_ALLOC) == SHF_WRITE | SHF_ALLOC
        },
        &|h| {
            h.size != 0
                && h.flags & SHF_ALLOC != 0
                && (matches!(h.kind, SHT_RPL_EXPORTS | SHT_RPL_IMPORTS)
                    || h.flags & (SHF_EXECINSTR | SHF_WRITE) == 0)
        },
        &|h| {
            h.size != 0
                && !is_table(h.kind)
                && h.flags & SHF_EXECINSTR != 0
                && h.kind != SHT_RPL_EXPORTS
        },
        &|h| h.size != 0 && !is_table(h.kind) && h.flags & (SHF_EXECINSTR | SHF_ALLOC) == 0,
    ];
    for pass in passes {
        for section in &mut elf.sections {
            if pass(&section.header) {
                section.header.offset = offset;
                section.header.size = section.data.len() as u32;
                offset = offset.wrapping_add(section.header.size);
            }
        }
    }

    for i in 0..elf.sections.len() {
        let section = &elf.sections[i];
        // The original also stops at an empty section, which every library without data has.
        // Nothing is loaded from such a section, so it keeps the offset zero.
        if section.header.offset == 0
            && section.header.size != 0
            && !matches!(section.header.kind, SHT_NULL | SHT_NOBITS)
        {
            return Err(format!(
                "Failed to calculate offset for section {} ({})",
                String::from_utf8_lossy(&section.name),
                section.index.unwrap_or(u32::MAX)
            ));
        }
        if section.index.is_none() {
            continue;
        }
        let index = |of: u32| {
            elf.sections
                .get(of as usize)
                .map(|s| s.index.unwrap_or(u32::MAX))
                .ok_or("Invalid section link")
        };
        let mut header = section.header;
        if header.link != 0 {
            header.link = index(header.link)?;
        }
        if header.kind == SHT_RELA {
            header.info = index(header.info)?;
        }
        elf.sections[i].header = header;
    }
    Ok(())
}

fn write(elf: &Elf) -> Vec<u8> {
    let mut out = elf.header.to_vec();
    let mut put = |at: usize, bytes: &[u8]| {
        if out.len() < at + bytes.len() {
            out.resize(at + bytes.len(), 0);
        }
        out[at..at + bytes.len()].copy_from_slice(bytes);
    };
    let kept = elf.sections.iter().filter(|s| s.index.is_some());
    for (i, section) in kept.enumerate() {
        let mut header = [0; SECTION_HEADER_SIZE];
        section.header.write(&mut header);
        put(64 + i * SECTION_HEADER_SIZE, &header);
    }
    for section in elf.sections.iter().filter(|s| !s.data.is_empty()) {
        put(section.header.offset as usize, &section.data);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Section as Input, elf, program};

    fn run(input: &[u8], rpl: bool) -> (Result<Vec<u8>, Failed>, String) {
        let mut messages = Vec::new();
        let result = convert(input, rpl, &mut messages);
        (result, String::from_utf8(messages).unwrap())
    }

    /// Length and CRC of the files that `elf2rpl` 1.3.5 makes of this program.
    #[test]
    fn matches_the_original() {
        for (rpl, expected) in [(false, (881, 0x332e_6dd9)), (true, (881, 0xc862_73fb))] {
            let out = run(&program(), rpl).0.unwrap();
            assert_eq!((out.len(), crc32fast::hash(&out)), expected);
        }
    }

    #[test]
    fn empty_sections_are_no_error() {
        let input = elf(vec![
            Input::new(".text", SHT_PROGBITS, 6, CODE_BASE, vec![0x60; 8]),
            Input::new(".rodata", SHT_PROGBITS, 3, DATA_BASE, Vec::new()),
            Input::new(".strtab", SHT_STRTAB, 0, 0, vec![0]),
        ]);
        let out = run(&input, true).0.unwrap();
        let section = SectionHeader::read(&out, 64 + 2 * SECTION_HEADER_SIZE).unwrap();
        assert_eq!((section.offset, section.size), (0, 0));
    }

    #[test]
    fn messages() {
        let (result, text) = run(b"", false);
        assert_eq!(result, Err(Failed("readElf")));
        assert_eq!(text, "Invalid ELF magic header 7F454C46\n");

        let mut input = program();
        input[4] = 2;
        assert_eq!(
            run(&input, false).1,
            "Unexpected ELF file class 2, expected 1\n"
        );

        let mut relocation = Input::new(
            ".rela.text",
            SHT_RELA,
            0,
            0,
            crate::testing::words(&[0, 2, 0, 0, 2, 0, 0, 0x100 | 26, 0]),
        );
        (relocation.link, relocation.info) = (0, 1);
        let (result, text) = run(&elf(vec![relocation]), false);
        assert_eq!(result, Err(Failed("fixRelocations")));
        assert_eq!(
            text,
            "ERROR: Unsupported relocation type 2\n\
             ERROR: Could not find symbol 1 for fixing a R_PPC_REL32 relocation\n"
        );

        let (result, text) = run(&elf(Vec::new()), false);
        assert_eq!(
            (result, text),
            (Err(Failed("renameRplWrap")), String::new())
        );
    }

    #[test]
    fn damaged_files_do_not_panic() {
        let input = program();
        for len in 0..input.len() {
            run(&input[..len], false).0.unwrap_err();
        }
        for at in 0..input.len() {
            for value in [0, 1, 7, 0x80, 0xff] {
                let mut input = input.clone();
                input[at] = value;
                let _ = run(&input, false);
            }
        }
    }
}
