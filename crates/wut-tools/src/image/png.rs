// SPDX-License-Identifier: GPL-2.0-or-later

//! PNG files as the PNG plugin of FreeImage reads them.

use std::io::Cursor;

use super::{Error, Image};

/// The exponent that libpng applies for a file gamma on a screen of 2.2, in units of 1/100000.
fn correction(file_gamma: u32) -> Option<f64> {
    // libpng drops values outside of this range.
    if !(16..=625_000_000).contains(&file_gamma) {
        return None;
    }
    let gamma = (1e15 / (f64::from(file_gamma) * 220_000.0) + 0.5).floor();
    // libpng leaves samples alone within 5 percent of no change.
    ((gamma - 100_000.0).abs() >= 5_000.0).then_some(gamma * 1e-5)
}

/// `None` for plain 16 bit gray, of which FreeImage makes no color image.
pub(super) fn decode(file: &[u8]) -> Result<Option<Image>, Error> {
    let broken = |what: &str| Error::Broken(format!("invalid PNG: {what}"));
    let invalid = |e: png::DecodingError| broken(&e.to_string());
    let mut decoder = png::Decoder::new(Cursor::new(file));
    decoder.set_transformations(png::Transformations::IDENTITY);
    let mut reader = decoder.read_info().map_err(invalid)?;
    let info = reader.info();
    let mut image = Image::new(info.width, info.height)?;
    let (color, depth) = (info.color_type, info.bit_depth as u8);
    // With a transparent color FreeImage reads 16 bit gray as color.
    if color == png::ColorType::Grayscale && depth == 16 && info.trns.is_none() {
        return Ok(None);
    }
    let palette = info.palette.as_deref().unwrap_or_default().to_vec();
    let transparency = info.trns.as_deref().unwrap_or_default().to_vec();
    // An sRGB chunk counts before a gAMA chunk.
    let file_gamma = match info.srgb {
        Some(_) => Some(45_455),
        None => info.gama_chunk.map(|g| g.into_scaled()),
    };
    let exponent = file_gamma.and_then(correction);

    let size = reader
        .output_buffer_size()
        .ok_or_else(|| broken("too large"))?;
    let mut data = vec![0; size];
    let frame = reader.next_frame(&mut data).map_err(invalid)?;
    let channels = color.samples();
    let max = f64::from((1u32 << depth) - 1);
    // A sample as eight bits, after the gamma correction of libpng.
    let convert = |sample: u16| -> u8 {
        let corrected =
            |to: f64, exponent: f64| (to * (f64::from(sample) / max).powf(exponent) + 0.5) as u16;
        match (depth, exponent) {
            (16, Some(exponent)) => (corrected(max, exponent) >> 8) as u8,
            (16, None) => (sample >> 8) as u8,
            // libpng widens two bit gray to eight bits before it corrects it.
            (2 | 8, Some(exponent)) => {
                let wide = sample * (255 / max as u16);
                (255.0 * (f64::from(wide) / 255.0).powf(exponent) + 0.5) as u8
            }
            // Gray of fewer bits is corrected as eight bits and cut to its own depth again.
            (_, Some(exponent)) => {
                let cut = corrected(255.0, exponent) >> (8 - depth);
                (f64::from(cut) * 255.0 / max) as u8
            }
            (_, None) => (f64::from(sample) * 255.0 / max) as u8,
        }
    };
    let plain = |sample: u16| match depth {
        16 => (sample >> 8) as u8,
        _ => (f64::from(sample) * 255.0 / max) as u8,
    };
    // The color that `tRNS` makes transparent in an image without an alpha channel. The decoder
    // shortens the values of an image with up to eight bits to one byte each.
    let key: Vec<u16> = if depth == 16 {
        let pairs = transparency.as_chunks::<2>().0;
        pairs.iter().map(|c| u16::from_be_bytes(*c)).collect()
    } else {
        transparency.iter().map(|&v| v.into()).collect()
    };

    let height = image.height;
    for (y, row) in data.chunks_exact(frame.line_size).take(height).enumerate() {
        let sample = |i: usize| -> u16 {
            match depth {
                16 => u16::from_be_bytes([row[i * 2], row[i * 2 + 1]]),
                8 => row[i].into(),
                _ => {
                    let bit = i * usize::from(depth);
                    u16::from(row[bit / 8] >> (8 - usize::from(depth) - bit % 8)) & max as u16
                }
            }
        };
        for x in 0..image.width {
            let at = x * channels;
            let pixel = match color {
                png::ColorType::Indexed => {
                    let index = usize::from(sample(x));
                    let entry = palette.get(index * 3..index * 3 + 3);
                    let entry = entry.ok_or_else(|| broken("index outside of the palette"))?;
                    // The palette holds eight bit colors, whatever the depth of the indices.
                    let color = |v: u8| match exponent {
                        Some(e) => (255.0 * (f64::from(v) / 255.0).powf(e) + 0.5) as u8,
                        None => v,
                    };
                    let alpha = transparency.get(index).copied().unwrap_or(255);
                    [color(entry[0]), color(entry[1]), color(entry[2]), alpha]
                }
                png::ColorType::Grayscale => {
                    let gray = convert(sample(at));
                    // Below eight bits FreeImage compares the widened value with the key, which
                    // only zero passes.
                    let value = match depth {
                        1 | 2 | 4 => sample(at) * (255 / max as u16),
                        _ => sample(at),
                    };
                    let alpha = if key.first() == Some(&value) { 0 } else { 255 };
                    [gray, gray, gray, alpha]
                }
                png::ColorType::GrayscaleAlpha => {
                    let gray = convert(sample(at));
                    [gray, gray, gray, plain(sample(at + 1))]
                }
                png::ColorType::Rgb => {
                    let rgb = [sample(at), sample(at + 1), sample(at + 2)];
                    let alpha = if key == rgb { 0 } else { 255 };
                    [convert(rgb[0]), convert(rgb[1]), convert(rgb[2]), alpha]
                }
                png::ColorType::Rgba => [
                    convert(sample(at)),
                    convert(sample(at + 1)),
                    convert(sample(at + 2)),
                    plain(sample(at + 3)),
                ],
            };
            image.set(x, height - 1 - y, pixel);
        }
    }
    Ok(Some(image))
}
