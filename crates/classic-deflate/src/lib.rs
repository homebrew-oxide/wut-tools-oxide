// SPDX-License-Identifier: Zlib
// Copyright (C) 1995-2017 Jean-loup Gailly and Mark Adler

//! The compressor of zlib 1.2.11 for its lazy matching levels, with a 32 KiB window and memory
//! level 8. The output matches zlib byte for byte, which other deflate implementations do not.

#![forbid(unsafe_code)]

mod matcher;
mod trees;

use matcher::Config;

/// A compression level of zlib.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Level 6, the default of zlib.
    Default,
    /// Level 9.
    Best,
}

impl Level {
    fn config(self) -> Config {
        match self {
            Self::Default => Config {
                good: 8,
                lazy: 16,
                nice: 128,
                chain: 128,
            },
            Self::Best => Config {
                good: 32,
                lazy: 258,
                nice: 258,
                chain: 4096,
            },
        }
    }
}

/// Compresses into the zlib format, like `compress2`.
pub fn zlib(data: &[u8], level: Level) -> Vec<u8> {
    let header: [u8; 2] = match level {
        Level::Default => [0x78, 0x9c],
        Level::Best => [0x78, 0xda],
    };
    let mut out = matcher::deflate(data, level.config(), header.to_vec());
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

/// Compresses into the gzip format, like `deflate` with a window of `15 | 16`.
///
/// `os` is the byte that zlib takes from the system it was built for.
pub fn gzip(data: &[u8], level: Level, os: u8) -> Vec<u8> {
    let extra = match level {
        Level::Default => 0,
        Level::Best => 2,
    };
    let header = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, extra, os];
    let mut out = matcher::deflate(data, level.config(), header);
    out.extend_from_slice(&crc32fast::hash(data).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out
}

fn adler32(data: &[u8]) -> u32 {
    const MODULUS: u32 = 65521;
    let (mut a, mut b) = (1u32, 0u32);
    // The largest run that cannot overflow `b`.
    for chunk in data.chunks(5552) {
        for &byte in chunk {
            a += u32::from(byte);
            b += a;
        }
        a %= MODULUS;
        b %= MODULUS;
    }
    b << 16 | a
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(len: usize, values: u32) -> Vec<u8> {
        let mut state = 1u32;
        (0..len)
            .map(|_| {
                state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
                ((state >> 16) % values) as u8
            })
            .collect()
    }

    /// Length and CRC of the streams that zlib makes of these inputs at the levels 6 and 9.
    #[test]
    fn matches_zlib() {
        for (data, plain, best) in [
            (Vec::new(), (8, 0xc36c_0b3c), (20, 0x2ad5_ee64)),
            (
                b"hello hello hello".to_vec(),
                (16, 0xc651_e464),
                (28, 0x1158_397b),
            ),
            (vec![0; 70000], (91, 0x424b_9be3), (103, 0x28cc_5b91)),
            (
                noise(70000, 256),
                (70031, 0x3f17_d6ff),
                (70043, 0xb46c_b5ca),
            ),
            (
                noise(200_000, 5),
                (67924, 0xb3a2_bbd8),
                (67227, 0x37b4_acd8),
            ),
        ] {
            let out = zlib(&data, Level::Default);
            assert_eq!((out.len(), crc32fast::hash(&out)), plain);
            let out = gzip(&data, Level::Best, 3);
            assert_eq!((out.len(), crc32fast::hash(&out)), best);
        }
    }

    #[test]
    fn inflates_again() {
        use std::io::Read;

        let mut data = noise(1000, 7);
        // Matches at the longest distance and beyond it, across several windows and blocks.
        for distance in [1, 258, 32_505, 32_506, 32_507, 32_768, 40_000] {
            data.extend(noise(distance, 3));
            data.extend_from_within(data.len() - distance..);
        }
        for level in [Level::Default, Level::Best] {
            let mut out = Vec::new();
            flate2::read::ZlibDecoder::new(&zlib(&data, level)[..])
                .read_to_end(&mut out)
                .unwrap();
            assert!(out == data);
            out.clear();
            flate2::read::GzDecoder::new(&gzip(&data, level, 3)[..])
                .read_to_end(&mut out)
                .unwrap();
            assert!(out == data);
        }
    }
}
