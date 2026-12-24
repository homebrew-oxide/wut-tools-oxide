// SPDX-License-Identifier: GPL-2.0-or-later

use std::io::Write;

use super::{Error, Rpl, Section, Show, error};
use crate::elf::*;

fn known(value: u32, names: &[(u32, &'static str)]) -> String {
    names
        .iter()
        .find(|(known, _)| *known == value)
        .map_or_else(|| value.to_string(), |(_, name)| (*name).to_owned())
}

fn file_type(value: u16) -> String {
    known(
        value.into(),
        &[
            (0, "ET_NONE"),
            (1, "ET_REL"),
            (2, "ET_EXEC"),
            (3, "ET_DYN"),
            (4, "ET_CORE"),
            // The original names this value, not the 0xfe01 that RPL files have.
            (0xff01, "ET_CAFE_RPL"),
        ],
    )
}

fn section_type(value: u32) -> String {
    known(
        value,
        &[
            (SHT_NULL, "SHT_NULL"),
            (SHT_PROGBITS, "SHT_PROGBITS"),
            (SHT_SYMTAB, "SHT_SYMTAB"),
            (SHT_STRTAB, "SHT_STRTAB"),
            (SHT_RELA, "SHT_RELA"),
            (5, "SHT_HASH"),
            (6, "SHT_DYNAMIC"),
            (7, "SHT_NOTE"),
            (SHT_NOBITS, "SHT_NOBITS"),
            (9, "SHT_REL"),
            (10, "SHT_SHLIB"),
            (11, "SHT_DYNSYM"),
            (14, "SHT_INIT_ARRAY"),
            (15, "SHT_FINI_ARRAY"),
            (16, "SHT_PREINIT_ARRAY"),
            (17, "SHT_GROUP"),
            (18, "SHT_SYMTAB_SHNDX"),
            (0x7000_0000, "SHT_LOPROC"),
            (0x7fff_ffff, "SHT_HIPROC"),
            (0x8000_0000, "SHT_LOUSER"),
            (SHT_RPL_EXPORTS, "SHT_RPL_EXPORTS"),
            (SHT_RPL_IMPORTS, "SHT_RPL_IMPORTS"),
            (SHT_RPL_CRCS, "SHT_RPL_CRCS"),
            (SHT_RPL_FILEINFO, "SHT_RPL_FILEINFO"),
            (0xffff_ffff, "SHT_HIUSER"),
        ],
    )
}

fn section_flags(flags: u32) -> String {
    [
        (SHF_WRITE, 'W'),
        (SHF_ALLOC, 'A'),
        (SHF_EXECINSTR, 'X'),
        (SHF_DEFLATED, 'Z'),
    ]
    .iter()
    .filter(|(bit, _)| flags & bit != 0)
    .map(|(_, letter)| *letter)
    .collect()
}

fn relocation_type(value: u8) -> String {
    known(
        value.into(),
        &[
            (0, "NONE"),
            (1, "ADDR32"),
            (4, "ADDR16_LO"),
            (5, "ADDR16_HI"),
            (6, "ADDR16_HA"),
            (10, "REL24"),
            (11, "REL14"),
            (68, "DTPMOD32"),
            (78, "DTPREL32"),
            (109, "EMB_SDA21"),
            (116, "EMB_RELSDA"),
            (180, "DIAB_SDA21_LO"),
            (181, "DIAB_SDA21_HI"),
            (182, "DIAB_SDA21_HA"),
            (183, "DIAB_RELSDA_LO"),
            (184, "DIAB_RELSDA_HI"),
            (185, "DIAB_RELSDA_HA"),
            (R_PPC_GHS_REL16_HA.into(), "GHS_REL16_HA"),
            (R_PPC_GHS_REL16_HI.into(), "GHS_REL16_HI"),
            (R_PPC_GHS_REL16_LO.into(), "GHS_REL16_LO"),
        ],
    )
}

/// Writes a line with a name from the file, which need not be UTF-8.
fn line(out: &mut dyn Write, parts: &[&[u8]]) {
    for part in parts {
        let _ = out.write_all(part);
    }
    let _ = out.write_all(b"\n");
}

fn field(out: &mut dyn Write, name: &str, value: impl std::fmt::Display) {
    let _ = writeln!(out, "  {name:<20} = {value}");
}

/// Keeps a file whose sections point at the same data from printing without end.
struct Budget(usize);

impl Budget {
    fn take(&mut self, amount: usize) -> Result<(), Error> {
        self.0 = self
            .0
            .checked_sub(amount)
            .ok_or_else(|| error("Too much to print\n"))?;
        Ok(())
    }

    fn name<'a>(&mut self, table: &'a [u8], at: usize) -> Result<&'a [u8], Error> {
        let name = c_str(table, at).ok_or_else(|| error("Invalid name offset\n"))?;
        self.take(name.len() + 64)?;
        Ok(name)
    }
}

fn linked(rpl: &Rpl, index: u32) -> Result<&Section, Error> {
    rpl.sections
        .get(index as usize)
        .ok_or_else(|| error("Invalid section link\n"))
}

fn header(rpl: &Rpl, out: &mut dyn Write) {
    let h = &rpl.header;
    let _ = writeln!(out, "ElfHeader");
    field(out, "magic", format_args!("0x{:08X}", u32_at(h, 0)));
    field(out, "fileClass", h[4]);
    field(out, "encoding", h[5]);
    field(out, "elfVersion", h[6]);
    let abi = u16_at(h, 7);
    let name = known(abi.into(), &[(EABI_CAFE.into(), "EABI_CAFE")]);
    field(out, "abi", format_args!("{name} 0x{abi:04x}"));
    let kind = u16_at(h, 0x10);
    field(
        out,
        "type",
        format_args!("{} 0x{kind:04X}", file_type(kind)),
    );
    let machine = u16_at(h, 0x12);
    let name = known(machine.into(), &[(EM_PPC.into(), "EM_PPC")]);
    field(out, "machine", format_args!("{name} {machine}"));
    for (name, at) in [
        ("version", 0x14),
        ("entry", 0x18),
        ("phoff", 0x1c),
        ("shoff", 0x20),
        ("flags", 0x24),
    ] {
        let value = u32_at(h, at);
        if name == "entry" {
            field(out, name, format_args!("0x{value:08X}"));
        } else {
            field(out, name, format_args!("0x{value:X}"));
        }
    }
    for (name, at) in [
        ("ehsize", 0x28),
        ("phentsize", 0x2a),
        ("phnum", 0x2c),
        ("shentsize", 0x2e),
        ("shnum", 0x30),
        ("shstrndx", 0x32),
    ] {
        field(out, name, u16_at(h, at));
    }
}

fn summary(rpl: &Rpl, out: &mut dyn Write) {
    let _ = writeln!(out, "Sections:");
    let _ = writeln!(
        out,
        "  [Nr] Name                 Type             Addr     Off    Size   ES Flag Lk Info Align"
    );
    for (i, section) in rpl.sections.iter().enumerate() {
        let h = &section.header;
        let _ = write!(out, "  [{i:>2}] ");
        let _ = out.write_all(&section.name);
        let _ = writeln!(
            out,
            "{:pad$} {:<16} {:08X} {:06X} {:06X} {:02X} {:>4} {:>2} {:>4} {:>5}",
            "",
            section_type(h.kind),
            h.addr,
            h.offset,
            h.size,
            h.entsize,
            section_flags(h.flags),
            h.link,
            h.info,
            h.addralign,
            pad = 20usize.saturating_sub(section.name.len()),
        );
    }
}

fn file_info(section: &Section, out: &mut dyn Write, budget: &mut Budget) -> Result<(), Error> {
    let data = &section.data;
    if data.len() < FILE_INFO_SIZE {
        return Err(error("The file info section is too small\n"));
    }
    let word = |i: usize| u32_at(data, i * 4);
    let wide = |out: &mut dyn Write, name, i| field(out, name, format_args!("0x{:08X}", word(i)));
    let short = |out: &mut dyn Write, name, i| field(out, name, format_args!("0x{:X}", word(i)));
    wide(out, "version", 0);
    wide(out, "textSize", 1);
    short(out, "textAlign", 2);
    wide(out, "dataSize", 3);
    short(out, "dataAlign", 4);
    wide(out, "loadSize", 5);
    short(out, "loadAlign", 6);
    short(out, "tempSize", 7);
    short(out, "trampAdjust", 8);
    short(out, "trampAddition", 18);
    wide(out, "sdaBase", 9);
    wide(out, "sda2Base", 10);
    wide(out, "stackSize", 11);
    wide(out, "heapSize", 14);
    let filename = word(12);
    if filename != 0 {
        let name = budget.name(data, filename as usize)?;
        line(out, &[b"  filename             = ", name]);
    } else {
        field(out, "filename", 0);
    }
    short(out, "flags", 13);
    wide(out, "minSdkVersion", 16);
    field(out, "compressionLevel", word(17) as i32);
    short(out, "fileInfoPad", 19);
    short(out, "sdkVersion", 20);
    short(out, "sdkRevision", 21);
    let module = u16_at(data, 88);
    field(out, "tlsModuleIndex", format_args!("0x{module:X}"));
    let shift = u16_at(data, 90);
    field(out, "tlsAlignShift", format_args!("0x{shift:X}"));
    short(out, "runtimeFileInfoSize", 23);

    let mut at = word(15) as usize;
    if at != 0 {
        let _ = writeln!(out, "  Tags:");
        loop {
            let key = budget.name(data, at)?;
            if key.is_empty() {
                break;
            }
            at += key.len() + 1;
            let value = budget.name(data, at)?;
            at += value.len() + 1;
            line(out, &[b"    \"", key, b"\" = \"", value, b"\""]);
        }
    }
    Ok(())
}

/// The name, value and fields of the symbol at `at` in a symbol table.
fn symbol(data: &[u8], at: usize) -> (u32, u32, u32, u8, u16) {
    (
        u32_at(data, at),
        u32_at(data, at + 4),
        u32_at(data, at + 8),
        data[at + 12],
        u16_at(data, at + 14),
    )
}

fn relocations(
    rpl: &Rpl,
    section: &Section,
    out: &mut dyn Write,
    budget: &mut Budget,
) -> Result<(), Error> {
    let _ = writeln!(
        out,
        "  Offset   Info     Type             Value    Name + Addend"
    );
    let symbols = linked(rpl, section.header.link)?;
    let strings = linked(rpl, symbols.header.link)?;
    for rela in section.data.as_chunks::<RELA_SIZE>().0 {
        let (offset, info, addend) = (u32_at(rela, 0), u32_at(rela, 4), u32_at(rela, 8) as i32);
        let at = (info >> 8) as usize * SYMBOL_SIZE;
        if at + SYMBOL_SIZE > symbols.data.len() {
            return Err(error("Invalid symbol index\n"));
        }
        let (name, value, ..) = symbol(&symbols.data, at);
        let name = budget.name(&strings.data, name as usize)?;
        let _ = write!(
            out,
            "  {offset:08X} {info:08X} {:<16} {value:08X} ",
            relocation_type(info as u8)
        );
        let _ = out.write_all(name);
        let sign = if addend < 0 { "-" } else { "" };
        let _ = writeln!(out, " + {sign}{:X}", addend.unsigned_abs());
    }
    Ok(())
}

fn symbol_table(
    rpl: &Rpl,
    section: &Section,
    out: &mut dyn Write,
    budget: &mut Budget,
) -> Result<(), Error> {
    let strings = linked(rpl, section.header.link)?;
    let _ = writeln!(out, "  Num  Value    Size   Type     Bind     Ndx Name");
    for i in 0..section.data.len() / SYMBOL_SIZE {
        let (name, value, size, info, shndx) = symbol(&section.data, i * SYMBOL_SIZE);
        let name = budget.name(&strings.data, name as usize)?;
        let kind = known(
            u32::from(info & 0xf),
            &[
                (0, "NOTYPE"),
                (1, "OBJECT"),
                (2, "FUNC"),
                (3, "SECTION"),
                (4, "FILE"),
                (5, "COMMON"),
                (6, "TLS"),
                (7, "LOOS"),
                (8, "HIOS"),
                (10, "GNU_IFUNC"),
            ],
        );
        let binding = known(
            u32::from(info >> 4),
            &[(0, "LOCAL"), (1, "GLOBAL"), (2, "WEAK"), (10, "UNIQUE")],
        );
        let index = known(
            shndx.into(),
            &[
                (0, "UND"),
                (0xfff1, "ABS"),
                (0xfff2, "CMN"),
                (0xffff, "UND"),
            ],
        );
        let _ = write!(
            out,
            "  {i:>4} {value:08X} {size:>6} {kind:<8} {binding:<8} {index:>3} "
        );
        line(out, &[name]);
    }
    Ok(())
}

fn imports(
    rpl: &Rpl,
    index: usize,
    section: &Section,
    out: &mut dyn Write,
    budget: &mut Budget,
) -> Result<(), Error> {
    let data = &section.data;
    if data.len() < 8 {
        return Err(error("The import section is too small\n"));
    }
    let count = u32_at(data, 0);
    let name = budget.name(data, 8)?;
    line(out, &[b"  name                 = ", name]);
    field(out, "signature", format_args!("0x{:08X}", u32_at(data, 4)));
    field(out, "count", count);
    if count == 0 {
        return Ok(());
    }
    for table in &rpl.sections {
        if table.header.kind != SHT_SYMTAB {
            continue;
        }
        let strings = linked(rpl, table.header.link)?;
        budget.take(table.data.len())?;
        for i in 0..table.data.len() / SYMBOL_SIZE {
            let (name, _, _, info, shndx) = symbol(&table.data, i * SYMBOL_SIZE);
            if usize::from(shndx) == index && matches!(info & 0xf, STT_FUNC | STT_OBJECT) {
                let name = budget.name(&strings.data, name as usize)?;
                line(out, &[b"    ", name]);
            }
        }
    }
    Ok(())
}

/// The value and the name of each entry of an export section.
pub(super) fn export_entries(data: &[u8]) -> Result<impl Iterator<Item = (u32, u32)>, Error> {
    let too_small = || error("The export section is too small\n");
    if data.len() < 8 {
        return Err(too_small());
    }
    let entries = data
        .get(
            8..(u32_at(data, 0) as usize)
                .saturating_mul(8)
                .saturating_add(8),
        )
        .ok_or_else(too_small)?;
    Ok(entries
        .as_chunks::<8>()
        .0
        .iter()
        .map(|entry| (u32_at(entry, 0), u32_at(entry, 4))))
}

fn exports(section: &Section, out: &mut dyn Write, budget: &mut Budget) -> Result<(), Error> {
    let data = &section.data;
    let entries = export_entries(data)?;
    field(out, "signature", format_args!("0x{:08X}", u32_at(data, 4)));
    field(out, "count", u32_at(data, 0));
    for (value, name) in entries {
        // Thread local exports have the high bit of the name set.
        let name = budget.name(data, (name & 0x7fff_ffff) as usize)?;
        let _ = write!(out, "    0x{value:08X} ");
        line(out, &[name]);
    }
    Ok(())
}

pub(super) fn print(rpl: &Rpl, show: Show, out: &mut dyn Write) -> Result<(), Error> {
    let size: usize = rpl.sections.iter().map(|s| s.data.len()).sum();
    let mut budget = Budget(256 * size + (1 << 20));
    if show.header {
        header(rpl, out);
    }
    if show.sections {
        summary(rpl, out);
    }
    for (i, section) in rpl.sections.iter().enumerate() {
        let shown = match section.header.kind {
            SHT_RELA => show.relocations,
            SHT_SYMTAB => show.symbols,
            SHT_RPL_EXPORTS => show.exports,
            SHT_RPL_IMPORTS => show.imports,
            SHT_RPL_CRCS => show.crcs,
            SHT_RPL_FILEINFO => show.file_info,
            _ => false,
        };
        if !shown {
            continue;
        }
        budget.take(section.data.len() + 64)?;
        let _ = write!(out, "Section {i}: {}, ", section_type(section.header.kind));
        let _ = out.write_all(&section.name);
        let _ = writeln!(out, ", {} bytes", section.data.len());
        match section.header.kind {
            SHT_RELA => relocations(rpl, section, out, &mut budget)?,
            SHT_SYMTAB => symbol_table(rpl, section, out, &mut budget)?,
            SHT_RPL_EXPORTS => exports(section, out, &mut budget)?,
            SHT_RPL_IMPORTS => imports(rpl, i, section, out, &mut budget)?,
            SHT_RPL_CRCS => {
                for (i, crc) in section.data.as_chunks::<4>().0.iter().enumerate() {
                    let _ = write!(out, "  [{i:>2}] 0x{:08X} ", u32_at(crc, 0));
                    line(out, &[&section.name]);
                }
            }
            _ => file_info(section, out, &mut budget)?,
        }
    }
    Ok(())
}
