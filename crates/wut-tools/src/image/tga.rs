// SPDX-License-Identifier: GPL-2.0-or-later

//! TGA files of the types 1, 2, 3 and their run length encoded forms.

use super::{Error, Image};

fn color(bytes: &[u8], depth: u8) -> [u8; 4] {
    match depth {
        15 | 16 => {
            let value = u16::from_le_bytes([bytes[0], bytes[1]]);
            let five = |shift: u16| (u32::from(value >> shift & 0x1f) * 255 / 31) as u8;
            [five(10), five(5), five(0), 255]
        }
        24 => [bytes[2], bytes[1], bytes[0], 255],
        _ => [bytes[2], bytes[1], bytes[0], bytes[3]],
    }
}

pub(super) fn decode(file: &[u8]) -> Result<Option<Image>, Error> {
    let invalid = || Error::Broken("invalid TGA".to_owned());
    let header = file.get(..18).ok_or_else(invalid)?;
    let word = |at: usize| u16::from_le_bytes([header[at], header[at + 1]]);
    let kind = header[2];
    let (map_first, map_len, map_depth) = (word(3), word(5), header[7]);
    let (depth, descriptor) = (header[16], header[17]);
    let pixel = usize::from(depth).div_ceil(8);
    let mapped = matches!(kind, 1 | 9);
    let gray = matches!(kind, 3 | 11);
    let supported = match kind {
        1 | 9 => header[1] == 1 && depth == 8 && matches!(map_depth, 16 | 24 | 32),
        2 | 10 => matches!(depth, 15 | 16 | 24 | 32),
        3 | 11 => depth == 8,
        _ => false,
    };
    if !supported {
        return Err(Error::Unsupported(format!(
            "unsupported TGA type {kind} with {depth} bits"
        )));
    }
    let mut image = Image::new(word(12).into(), word(14).into())?;

    let mut at = 18 + usize::from(header[0]);
    let map_entry = usize::from(map_depth).div_ceil(8);
    let map_size = if header[1] == 1 {
        usize::from(map_len) * map_entry
    } else {
        0
    };
    let map = file.get(at..at + map_size).ok_or_else(invalid)?;
    at += map_size;

    let count = image.width * image.height;
    let mut pixels = Vec::with_capacity(count * pixel);
    if kind >= 9 {
        while pixels.len() < count * pixel {
            let packet = *file.get(at).ok_or_else(invalid)?;
            at += 1;
            let length = usize::from(packet & 0x7f) + 1;
            let repeated = packet & 0x80 != 0;
            let size = if repeated { pixel } else { length * pixel };
            let bytes = file.get(at..at + size).ok_or_else(invalid)?;
            at += size;
            for _ in 0..if repeated { length } else { 1 } {
                pixels.extend_from_slice(bytes);
            }
        }
    } else {
        pixels.extend_from_slice(file.get(at..at + count * pixel).ok_or_else(invalid)?);
    }

    let (from_top, from_right) = (descriptor & 0x20 != 0, descriptor & 0x10 != 0);
    for (i, bytes) in pixels.chunks_exact(pixel).take(count).enumerate() {
        let rgba = if mapped {
            let index = usize::from(bytes[0])
                .checked_sub(map_first.into())
                .ok_or_else(invalid)?;
            let entry = map
                .get(index * map_entry..(index + 1) * map_entry)
                .ok_or_else(invalid)?;
            color(entry, map_depth)
        } else if gray {
            [bytes[0], bytes[0], bytes[0], 255]
        } else {
            color(bytes, depth)
        };
        let (mut x, mut y) = (i % image.width, i / image.width);
        if from_right {
            x = image.width - 1 - x;
        }
        if from_top {
            y = image.height - 1 - y;
        }
        image.set(x, y, rgba);
    }
    Ok(Some(image))
}
