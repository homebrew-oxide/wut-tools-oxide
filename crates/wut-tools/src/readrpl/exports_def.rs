// SPDX-License-Identifier: GPL-2.0-or-later

use std::collections::HashSet;

use super::print::export_entries;
use super::{Error, Rpl, error};
use crate::elf::*;

/// Symbols of the C runtime that programs must not import. They are written as comments.
const BLACKLIST: [&str; 39] = [
    "__get_eh_globals",
    "__get_eh_init_block",
    "__get_eh_mem_manage",
    "__get_eh_store_globals",
    "__get_eh_store_globals_tdeh",
    "__gh_errno_ptr",
    "__gh_get_errno",
    "__gh_iob_init",
    "__gh_lock_init",
    "__gh_set_errno",
    "__ghsLock",
    "__ghsUnlock",
    "__ghs_at_exit",
    "__ghs_at_exit_cleanup",
    "__ghs_flock_create",
    "__ghs_flock_destroy",
    "__ghs_flock_file",
    "__ghs_flock_ptr",
    "__ghs_ftrylock_file",
    "__ghs_funlock_file",
    "__ghs_mtx_dst",
    "__ghs_mtx_init",
    "__ghs_mtx_lock",
    "__ghs_mtx_unlock",
    "__tls_get_addr",
    "memclr",
    "memcpy",
    "memmove",
    "memset",
    "__atexit_cleanup",
    "__cpp_exception_cleanup_ptr",
    "__cpp_exception_init_ptr",
    "__gh_FOPEN_MAX",
    "__ghs_cpp_locks",
    "__stdio_cleanup",
    "_iob",
    "_iob_lock",
    "environ",
    "errno",
];

/// The `.def` file of the exports of a library called `name`. Thread local exports are left out.
pub fn exports_def(rpl: &Rpl, name: &[u8]) -> Result<Vec<u8>, Error> {
    let blacklist: HashSet<&[u8]> = BLACKLIST.iter().map(|s| s.as_bytes()).collect();
    let mut out = [b":NAME ", name, b"\n"].concat();
    for section in &rpl.sections {
        if section.header.kind != SHT_RPL_EXPORTS {
            continue;
        }
        let code = section.header.flags & SHF_EXECINSTR != 0;
        out.extend_from_slice(if code { b"\n:TEXT\n" } else { b"\n:DATA\n" });
        for (_, offset) in export_entries(&section.data)? {
            if offset & 0x8000_0000 != 0 {
                continue;
            }
            let symbol = c_str(&section.data, offset as usize)
                .ok_or_else(|| error("Invalid name offset\n"))?;
            if blacklist.contains(symbol) {
                out.extend_from_slice(b"//");
            }
            out.extend_from_slice(symbol);
            out.push(b'\n');
            if out.len() > 1 << 26 {
                return Err(error("Too many exports\n"));
            }
        }
    }
    Ok(out)
}
