// SPDX-License-Identifier: GPL-2.0-or-later

//! The checks of the loader that print something. The original also makes the checks of
//! `ELFFILE_ValidateAndPrepare`, but drops their messages.

use std::collections::HashSet;
use std::io::Write;

use super::Rpl;
use crate::elf::*;

pub(super) fn verify(rpl: &Rpl, out: &mut dyn Write) {
    crcs(rpl, out);
    file_bounds(rpl, out);
    relocation_types(rpl, out);
    alignment(rpl, out);
    order(rpl, out);
}

fn crcs(rpl: &Rpl, out: &mut dyn Write) {
    let Some(crcs) = rpl.sections.iter().find(|s| s.header.kind == SHT_RPL_CRCS) else {
        return;
    };
    for (i, (section, crc)) in rpl
        .sections
        .iter()
        .zip(crcs.data.as_chunks::<4>().0)
        .enumerate()
    {
        let calculated = if section.header.kind == SHT_RPL_CRCS {
            0
        } else {
            crc32fast::hash(&section.data)
        };
        let read = u32::from_be_bytes(*crc);
        if calculated != read {
            let _ = write!(
                out,
                "Unexpected crc for section {i}, read 0x{read:08X} but calculated 0x{calculated:08X}"
            );
        }
    }
}

/// `LiCheckFileBounds`: data, read only, code and unloaded sections follow each other.
fn file_bounds(rpl: &Rpl, out: &mut dyn Write) {
    let [mut data, mut read, mut text, mut temp] = [(u32::MAX, 0u32); 4];
    for section in &rpl.sections {
        let h = &section.header;
        if h.size == 0
            || matches!(
                h.kind,
                SHT_RPL_FILEINFO | SHT_RPL_CRCS | SHT_NOBITS | SHT_RPL_IMPORTS
            )
        {
            continue;
        }
        let range = if h.flags & SHF_EXECINSTR != 0 && h.kind != SHT_RPL_EXPORTS {
            &mut text
        } else if h.flags & SHF_ALLOC == 0 {
            &mut temp
        } else if h.flags & SHF_WRITE != 0 {
            &mut data
        } else {
            &mut read
        };
        range.0 = range.0.min(h.offset);
        range.1 = range.1.max(h.offset.wrapping_add(h.size));
    }

    let shoff = u32_at(&rpl.header, 0x20);
    let table_end = (u32::from(u16_at(&rpl.header, 0x30))
        .wrapping_mul(u32::from(u16_at(&rpl.header, 0x2e))))
    .wrapping_add(shoff);
    let mut previous = table_end;
    for range in [&mut data, &mut read, &mut text, &mut temp] {
        if range.0 == u32::MAX {
            *range = (previous, previous);
        }
        previous = range.1;
    }

    let mut ok = true;
    let mut check = |failed: bool, message: &str| {
        if failed {
            let _ = writeln!(out, "*** {message}");
            ok = false;
        }
    };
    check(
        data.0 < shoff,
        "SecHrs, FileInfo, or CRCs in bad spot in file. Return %d.",
    );
    check(data.0 > data.1, "DataMin > DataMax. break.");
    check(data.0 > read.0, "DataMin > ReadMin. break.");
    check(data.1 > read.0, "DataMax > ReadMin, break.");
    check(read.0 > read.1, "ReadMin > ReadMax. break.");
    check(read.0 > text.0, "ReadMin > TextMin. break.");
    check(read.1 > text.0, "ReadMax > TextMin. break.");
    check(text.0 > text.1, "TextMin > TextMax. break.");
    check(text.0 > temp.0, "TextMin > TempMin. break.");
    check(text.1 > temp.0, "TextMax > TempMin. break.");
    check(temp.0 > temp.1, "TempMin > TempMax. break.");
    if !ok {
        for (name, value) in [
            ("dataMin", data.0),
            ("dataMax", data.1),
            ("readMin", read.0),
            ("readMax", read.1),
            ("textMin", text.0),
            ("textMax", text.1),
            ("tempMin", temp.0),
            ("tempMax", temp.1),
        ] {
            let _ = writeln!(out, "{name} = 0x{value:08X}");
        }
    }
}

fn relocation_types(rpl: &Rpl, out: &mut dyn Write) {
    let mut unsupported = HashSet::new();
    // Sections may share their data, so one pass over the file is the limit of the work.
    let mut budget = 1usize << 26;
    for section in rpl.sections.iter().filter(|s| s.header.kind == SHT_RELA) {
        for rela in section.data.as_chunks::<RELA_SIZE>().0.iter().take(budget) {
            let kind = rela[7];
            let known = LOADER_RELOCATIONS.contains(&kind)
                || matches!(
                    kind,
                    R_PPC_GHS_REL16_HA | R_PPC_GHS_REL16_HI | R_PPC_GHS_REL16_LO
                );
            if !known && unsupported.insert(kind) {
                let _ = writeln!(out, "Unsupported relocation type {kind}");
            }
        }
        budget = budget.saturating_sub(section.data.len() / RELA_SIZE);
    }
}

fn alignment(rpl: &Rpl, out: &mut dyn Write) {
    for (i, section) in rpl.sections.iter().enumerate() {
        let h = &section.header;
        // As the original computes it in 64 bits: no alignment allows only the address zero.
        if u64::from(h.addr) & u64::from(h.addralign).wrapping_sub(1) != 0 {
            let _ = write!(
                out,
                "Unaligned section {i}, addr {}, addralign {}",
                h.addr, h.addralign
            );
        }
    }
}

fn order(rpl: &Rpl, out: &mut dyn Write) {
    let [.., crcs, info] = rpl.sections.as_slice() else {
        return;
    };
    for (section, position, kind) in [(info, 1, SHT_RPL_FILEINFO), (crcs, 2, SHT_RPL_CRCS)] {
        let h = &section.header;
        if h.kind != kind || h.flags & SHF_DEFLATED != 0 {
            let _ = writeln!(
                out,
                "***shnum-{position} section type = 0x{:08X}, flags=0x{:08X}",
                h.kind, h.flags
            );
        }
    }
}
