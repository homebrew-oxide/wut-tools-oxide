// SPDX-License-Identifier: GPL-2.0-or-later

//! Uncompressed BMP files.

use super::{Error, Image};

pub(super) fn decode(file: &[u8]) -> Result<Option<Image>, Error> {
    let invalid = || Error::Broken("invalid BMP".to_owned());
    let word = |at: usize| -> Result<u32, Error> {
        let bytes = file.get(at..at + 4).ok_or_else(invalid)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    };
    if !file.starts_with(b"BM") {
        return Err(invalid());
    }
    let (start, header) = (word(10)? as usize, word(14)? as usize);
    if header < 40 {
        return Err(Error::Unsupported("unsupported BMP header".to_owned()));
    }
    let (width, height) = (word(18)? as i32, word(22)? as i32);
    let depth = word(28)? as u16;
    let compression = word(30)?;
    // Bit fields that spell out the usual order of a 32 bit pixel change nothing.
    let usual_masks = compression == 3
        && depth == 32
        && word(54)? == 0x00ff_0000
        && word(58)? == 0x0000_ff00
        && word(62)? == 0x0000_00ff;
    if !(compression == 0 && matches!(depth, 1 | 4 | 8 | 24 | 32) || usual_masks) {
        return Err(Error::Unsupported(format!(
            "unsupported BMP with {depth} bits and compression {compression}"
        )));
    }
    let mut image = Image::new(width.unsigned_abs(), height.unsigned_abs())?;
    if width < 0 {
        return Err(invalid());
    }

    let colors = match word(46)? as usize {
        0 if depth <= 8 => 1 << depth,
        n => n.min(256),
    };
    let palette = if depth <= 8 {
        let at = header.saturating_add(14);
        file.get(at..at.saturating_add(colors * 4))
            .ok_or_else(invalid)?
    } else {
        &[]
    };
    let row = (image.width * usize::from(depth)).div_ceil(32) * 4;
    let pixels = file
        .get(start..start.saturating_add(row * image.height))
        .ok_or_else(invalid)?;
    let top_down = height < 0;
    for (y, line) in pixels.chunks_exact(row).enumerate() {
        let y = if top_down { image.height - 1 - y } else { y };
        for x in 0..image.width {
            let rgba = match depth {
                24 => [line[x * 3 + 2], line[x * 3 + 1], line[x * 3], 255],
                32 => [
                    line[x * 4 + 2],
                    line[x * 4 + 1],
                    line[x * 4],
                    line[x * 4 + 3],
                ],
                _ => {
                    let bit = x * usize::from(depth);
                    let shift = 8 - usize::from(depth) - bit % 8;
                    let index = usize::from(line[bit / 8] >> shift) & ((1 << depth) - 1);
                    let entry = palette.get(index * 4..index * 4 + 3).ok_or_else(invalid)?;
                    [entry[2], entry[1], entry[0], 255]
                }
            };
            image.set(x, y, rgba);
        }
    }
    Ok(Some(image))
}
