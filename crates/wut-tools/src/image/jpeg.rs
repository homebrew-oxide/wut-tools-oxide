// SPDX-License-Identifier: GPL-2.0-or-later

//! Huffman coded JPEG files of eight bits, sequential and progressive.
//!
//! FreeImage reads them with the fast integer transform of libjpeg and without smoothing the chroma,
//! so the pixels differ from those of other decoders. Both are done the same way here.

use super::{Error, Image};

/// The position of each coefficient in zigzag order.
const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// A file has a handful of scans, progressive ones about ten.
const MAX_SCANS: usize = 100;

fn broken(what: &str) -> Error {
    Error::Broken(format!("invalid JPEG: {what}"))
}

/// A Huffman table as the file holds it: the number of codes of each length and their symbols.
#[derive(Clone, Default)]
struct Huffman {
    counts: [u16; 17],
    symbols: Vec<u8>,
}

/// The entropy coded data of one scan.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    buffer: u32,
    left: u32,
    /// Bits taken from behind the data of the segment.
    missing: u32,
}

impl Bits<'_> {
    fn bit(&mut self) -> Result<u32, Error> {
        if self.left == 0 {
            let byte = match self.data.get(self.at..) {
                Some([0xff, 0, ..]) => {
                    self.at += 2;
                    0xff
                }
                Some([0xff, ..] | []) | None => {
                    // libjpeg reads zeros behind the end of a segment.
                    self.missing += 1;
                    if self.missing > 64 {
                        return Err(broken("data ends early"));
                    }
                    0
                }
                Some([byte, ..]) => {
                    self.at += 1;
                    *byte
                }
            };
            self.buffer = byte.into();
            self.left = 8;
        }
        self.left -= 1;
        Ok(self.buffer >> self.left & 1)
    }

    fn take(&mut self, count: u32) -> Result<i32, Error> {
        let mut value = 0;
        for _ in 0..count {
            value = value << 1 | self.bit()? as i32;
        }
        Ok(value)
    }

    /// A value of `size` bits, where those with a clear top bit are negative.
    fn signed(&mut self, size: u32) -> Result<i32, Error> {
        let value = self.take(size)?;
        Ok(if size != 0 && value < 1 << (size - 1) {
            value - (1 << size) + 1
        } else {
            value
        })
    }

    fn symbol(&mut self, table: &Huffman) -> Result<u8, Error> {
        let (mut code, mut first, mut index) = (0u32, 0u32, 0usize);
        for length in 1..=16 {
            code |= self.bit()?;
            let count = u32::from(table.counts[length]);
            if code - first < count {
                let symbol = table.symbols.get(index + (code - first) as usize);
                return symbol.copied().ok_or_else(|| broken("bad Huffman table"));
            }
            index += count as usize;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(broken("bad Huffman code"))
    }

    /// Skips to the data behind the next restart marker.
    fn restart(&mut self) -> Result<(), Error> {
        self.left = 0;
        self.missing = 0;
        match self.data.get(self.at..) {
            Some([0xff, 0xd0..=0xd7, ..]) => {
                self.at += 2;
                Ok(())
            }
            _ => Err(broken("missing restart marker")),
        }
    }
}

struct Component {
    id: u8,
    horizontal: usize,
    vertical: usize,
    table: usize,
    /// The blocks that hold samples of the image.
    columns: usize,
    rows: usize,
    /// The blocks in a row, with those that fill the last unit.
    stride: usize,
    coefficients: Vec<[i16; 64]>,
    quantization: Option<[u16; 64]>,
    previous: i32,
}

struct Frame {
    width: usize,
    height: usize,
    units: (usize, usize),
    most: (usize, usize),
    components: Vec<Component>,
}

struct Scan {
    /// Component with its DC and AC table.
    parts: Vec<(usize, usize, usize)>,
    start: usize,
    end: usize,
    high: u8,
    low: u8,
}

fn frame(segment: &[u8]) -> Result<Frame, Error> {
    let [8, h1, h0, w1, w0, count, rest @ ..] = segment else {
        return Err(Error::Unsupported("unsupported JPEG frame".to_owned()));
    };
    let height = usize::from(u16::from_be_bytes([*h1, *h0]));
    let width = usize::from(u16::from_be_bytes([*w1, *w0]));
    if !matches!(count, 1 | 3) {
        return Err(Error::Unsupported(format!(
            "unsupported JPEG with {count} components"
        )));
    }
    // Also limits what the coefficients take.
    Image::new(width as u32, height as u32)?;
    let entries = rest
        .get(..usize::from(*count) * 3)
        .ok_or_else(|| broken("short frame"))?;
    let entries = entries.as_chunks::<3>().0;
    let factors = |e: &[u8; 3]| (usize::from(e[1] >> 4), usize::from(e[1] & 15));
    let most = entries
        .iter()
        .map(factors)
        .fold((1, 1), |most, f| (most.0.max(f.0), most.1.max(f.1)));
    let units = (width.div_ceil(8 * most.0), height.div_ceil(8 * most.1));
    let components = entries
        .iter()
        .map(|entry| {
            let (horizontal, vertical) = factors(entry);
            // Every factor libjpeg can replicate from is a divisor of the largest one.
            if !(1..=4).contains(&horizontal)
                || !(1..=4).contains(&vertical)
                || most.0 % horizontal != 0
                || most.1 % vertical != 0
            {
                return Err(Error::Unsupported("unsupported JPEG sampling".to_owned()));
            }
            let stride = units.0 * horizontal;
            Ok(Component {
                id: entry[0],
                horizontal,
                vertical,
                table: usize::from(entry[2] & 3),
                columns: (width * horizontal).div_ceil(most.0).div_ceil(8),
                rows: (height * vertical).div_ceil(most.1).div_ceil(8),
                stride,
                coefficients: vec![[0; 64]; stride * units.1 * vertical],
                quantization: None,
                previous: 0,
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(Frame {
        width,
        height,
        units,
        most,
        components,
    })
}

fn scan_header(segment: &[u8], frame: &Frame, progressive: bool) -> Result<Scan, Error> {
    let invalid = || broken("bad scan header");
    let (&count, rest) = segment.split_first().ok_or_else(invalid)?;
    let count = usize::from(count);
    if !(1..=frame.components.len()).contains(&count) || rest.len() < count * 2 + 3 {
        return Err(invalid());
    }
    let parts = rest[..count * 2]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&[id, tables]| {
            let component = frame.components.iter().position(|c| c.id == id);
            let tables = (usize::from(tables >> 4), usize::from(tables & 15));
            match component {
                Some(component) if tables.0 < 4 && tables.1 < 4 => {
                    Ok((component, tables.0, tables.1))
                }
                _ => Err(invalid()),
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    let [start, end, approximation] = [0, 1, 2].map(|i| rest[count * 2 + i]);
    let mut scan = Scan {
        parts,
        start: start.into(),
        end: end.into(),
        high: approximation >> 4,
        low: approximation & 15,
    };
    if !progressive {
        (scan.start, scan.end, scan.high, scan.low) = (0, 63, 0, 0);
    } else if scan.end > 63
        || scan.start > scan.end
        || (scan.start == 0) != (scan.end == 0)
        || (scan.start != 0 && count != 1)
        || scan.low > 13
    {
        return Err(invalid());
    }
    Ok(scan)
}

/// What the tables hold at the time of a scan.
#[derive(Default)]
struct Tables {
    dc: [Huffman; 4],
    ac: [Huffman; 4],
}

/// Reads the part of one block that a scan holds.
#[allow(clippy::too_many_arguments)]
fn block(
    bits: &mut Bits,
    scan: &Scan,
    progressive: bool,
    (dc, ac): (&Huffman, &Huffman),
    previous: &mut i32,
    run: &mut u32,
    block: &mut [i16; 64],
) -> Result<(), Error> {
    let bit = 1i16 << scan.low;
    if scan.start == 0 {
        if scan.high == 0 {
            let size = u32::from(bits.symbol(dc)?);
            if size > 15 {
                return Err(broken("bad DC size"));
            }
            *previous = previous.wrapping_add(bits.signed(size)?);
            block[0] = (*previous << scan.low) as i16;
        } else if bits.bit()? != 0 {
            block[0] |= bit;
        }
        if progressive {
            return Ok(());
        }
    }
    let mut k = scan.start.max(1);
    // Adds the next bit to a coefficient that earlier scans found.
    let refine = |bits: &mut Bits, value: &mut i16| -> Result<(), Error> {
        if bits.bit()? != 0 && *value & bit == 0 {
            *value = value.wrapping_add(if *value >= 0 { bit } else { -bit });
        }
        Ok(())
    };
    if scan.high == 0 {
        if *run > 0 {
            *run -= 1;
            return Ok(());
        }
        while k <= scan.end {
            let symbol = bits.symbol(ac)?;
            let (zeros, size) = (u32::from(symbol >> 4), u32::from(symbol & 15));
            if size != 0 {
                k += zeros as usize;
                let value = bits.signed(size)?;
                if k > 63 {
                    return Err(broken("coefficient outside of the block"));
                }
                block[ZIGZAG[k]] = (value << scan.low) as i16;
                k += 1;
            } else if zeros == 15 {
                k += 16;
            } else {
                if progressive {
                    *run = (1 << zeros) + bits.take(zeros)? as u32 - 1;
                }
                break;
            }
        }
        return Ok(());
    }
    if *run == 0 {
        while k <= scan.end {
            let symbol = bits.symbol(ac)?;
            let (mut zeros, size) = (u32::from(symbol >> 4), symbol & 15);
            let mut value = 0;
            if size != 0 {
                value = if bits.bit()? != 0 { bit } else { -bit };
            } else if zeros != 15 {
                *run = (1 << zeros) + bits.take(zeros)? as u32;
                break;
            }
            // Passes `zeros` coefficients that are still zero, refining the others on the way.
            while k <= scan.end {
                let coefficient = &mut block[ZIGZAG[k]];
                if *coefficient != 0 {
                    refine(bits, coefficient)?;
                } else if zeros == 0 {
                    break;
                } else {
                    zeros -= 1;
                }
                k += 1;
            }
            if value != 0 && k <= scan.end {
                block[ZIGZAG[k]] = value;
            }
            k += 1;
        }
    }
    if *run > 0 {
        while k <= scan.end {
            let coefficient = &mut block[ZIGZAG[k]];
            if *coefficient != 0 {
                refine(bits, coefficient)?;
            }
            k += 1;
        }
        *run -= 1;
    }
    Ok(())
}

/// Reads one scan and returns where its data ends.
fn decode_scan(
    file: &[u8],
    at: usize,
    frame: &mut Frame,
    scan: &Scan,
    progressive: bool,
    tables: &Tables,
    restart: usize,
) -> Result<usize, Error> {
    let mut bits = Bits {
        data: file,
        at,
        buffer: 0,
        left: 0,
        missing: 0,
    };
    let single = scan.parts.len() == 1;
    let (columns, rows) = if single {
        let component = &frame.components[scan.parts[0].0];
        (component.columns, component.rows)
    } else {
        frame.units
    };
    for &(index, ..) in &scan.parts {
        frame.components[index].previous = 0;
    }
    let mut run = 0;
    for unit in 0..columns * rows {
        if restart != 0 && unit != 0 && unit % restart == 0 {
            bits.restart()?;
            run = 0;
            for &(index, ..) in &scan.parts {
                frame.components[index].previous = 0;
            }
        }
        let (x, y) = (unit % columns, unit / columns);
        for &(index, dc, ac) in &scan.parts {
            let component = &mut frame.components[index];
            let (width, height) = if single {
                (1, 1)
            } else {
                (component.horizontal, component.vertical)
            };
            for j in 0..height {
                for i in 0..width {
                    let at = (y * height + j) * component.stride + x * width + i;
                    block(
                        &mut bits,
                        scan,
                        progressive,
                        (&tables.dc[dc], &tables.ac[ac]),
                        &mut component.previous,
                        &mut run,
                        &mut component.coefficients[at],
                    )?;
                }
            }
        }
    }
    Ok(bits.at)
}

/// One pass of the fast AAN transform over eight values.
fn transform(input: [i32; 8]) -> [i32; 8] {
    let multiply = |value: i32, constant: i32| value.wrapping_mul(constant) >> 8;
    let add = i32::wrapping_add;
    let sub = i32::wrapping_sub;

    let [i0, i1, i2, i3, i4, i5, i6, i7] = input;
    let (tmp10, tmp11) = (add(i0, i4), sub(i0, i4));
    let tmp13 = add(i2, i6);
    let tmp12 = sub(multiply(sub(i2, i6), 362), tmp13);
    let (tmp0, tmp3) = (add(tmp10, tmp13), sub(tmp10, tmp13));
    let (tmp1, tmp2) = (add(tmp11, tmp12), sub(tmp11, tmp12));

    let (z13, z10) = (add(i5, i3), sub(i5, i3));
    let (z11, z12) = (add(i1, i7), sub(i1, i7));
    let tmp7 = add(z11, z13);
    let tmp11 = multiply(sub(z11, z13), 362);
    let z5 = multiply(add(z10, z12), 473);
    let tmp10 = sub(z5, multiply(z12, 277));
    let tmp12 = sub(z5, multiply(z10, 669));
    let tmp6 = sub(tmp12, tmp7);
    let tmp5 = sub(tmp11, tmp6);
    let tmp4 = sub(tmp10, tmp5);
    [
        add(tmp0, tmp7),
        add(tmp1, tmp6),
        add(tmp2, tmp5),
        add(tmp3, tmp4),
        sub(tmp3, tmp4),
        sub(tmp2, tmp5),
        sub(tmp1, tmp6),
        sub(tmp0, tmp7),
    ]
}

/// The multipliers of `jddctmgr.c`: quantization and the scale factors of the AAN transform.
fn multipliers(quantization: &[u16; 64]) -> [i32; 64] {
    const SCALE: [f64; 8] = [
        1.0,
        1.387_039_845,
        1.306_562_965,
        1.175_875_602,
        1.0,
        0.785_694_958,
        0.541_196_100,
        0.275_899_379,
    ];
    std::array::from_fn(|i| {
        let scale = (SCALE[i / 8] * SCALE[i % 8] * 16384.0).round() as i64;
        ((i64::from(quantization[i]) * scale + (1 << 11)) >> 12) as i32
    })
}

/// The samples of a component, `8 * stride` in a row.
fn samples(component: &Component) -> Result<Vec<u8>, Error> {
    let quantization = component
        .quantization
        .as_ref()
        .ok_or_else(|| broken("component without data"))?;
    let multipliers = multipliers(quantization);
    let width = component.stride * 8;
    let mut samples = vec![0; component.coefficients.len() * 64];
    for (index, block) in component.coefficients.iter().enumerate() {
        let mut work = [0i32; 64];
        for x in 0..8 {
            let column = transform(std::array::from_fn(|y| {
                i32::from(block[y * 8 + x]).wrapping_mul(multipliers[y * 8 + x])
            }));
            for (y, value) in column.into_iter().enumerate() {
                work[y * 8 + x] = value;
            }
        }
        let (left, top) = (index % component.stride * 8, index / component.stride * 8);
        for (y, row) in work.as_chunks::<8>().0.iter().enumerate() {
            for (x, value) in transform(*row).into_iter().enumerate() {
                samples[(top + y) * width + left + x] =
                    ((value.wrapping_add(16) >> 5) + 128).clamp(0, 255) as u8;
            }
        }
    }
    Ok(samples)
}

/// The fixed point conversion of `jdcolor.c`.
fn to_rgb(y: u8, cb: u8, cr: u8) -> [u8; 4] {
    let (y, cb, cr) = (i32::from(y), i32::from(cb) - 128, i32::from(cr) - 128);
    let clamp = |v: i32| v.clamp(0, 255) as u8;
    [
        clamp(y + ((91_881 * cr + 32_768) >> 16)),
        clamp(y + ((-22_553 * cb - 46_802 * cr + 32_768) >> 16)),
        clamp(y + ((116_130 * cb + 32_768) >> 16)),
        255,
    ]
}

fn assemble(frame: &Frame, is_rgb: bool) -> Result<Image, Error> {
    let planes = frame
        .components
        .iter()
        .map(samples)
        .collect::<Result<Vec<_>, _>>()?;
    let mut image = Image::new(frame.width as u32, frame.height as u32)?;
    for y in 0..frame.height {
        for x in 0..frame.width {
            // Without smoothing, a sample is repeated over the pixels it stands for.
            let sample = |i: usize| {
                let component = &frame.components[i];
                let x = x / (frame.most.0 / component.horizontal);
                let y = y / (frame.most.1 / component.vertical);
                planes[i][y * component.stride * 8 + x]
            };
            let rgba = match planes.len() {
                1 => [sample(0), sample(0), sample(0), 255],
                _ if is_rgb => [sample(0), sample(1), sample(2), 255],
                _ => to_rgb(sample(0), sample(1), sample(2)),
            };
            image.set(x, frame.height - 1 - y, rgba);
        }
    }
    Ok(image)
}

pub(super) fn decode(file: &[u8]) -> Result<Option<Image>, Error> {
    if !file.starts_with(&[0xff, 0xd8]) {
        return Err(broken("no start marker"));
    }
    let mut at = 2;
    let mut quantization = [None; 4];
    let mut tables = Tables::default();
    let mut current: Option<Frame> = None;
    let mut progressive = false;
    let (mut restart, mut scans) = (0, 0);
    let (mut jfif, mut adobe) = (false, None);
    loop {
        // Anything between two segments is skipped, as libjpeg does.
        while file.get(at).is_some_and(|&b| b != 0xff) {
            at += 1;
        }
        while file.get(at) == Some(&0xff) {
            at += 1;
        }
        let Some(&marker) = file.get(at) else {
            break;
        };
        at += 1;
        match marker {
            0xd9 => break,
            0 | 0x01 | 0xd0..=0xd8 => continue,
            _ => {}
        }
        let length = file
            .get(at..at + 2)
            .map(|b| usize::from(u16::from_be_bytes([b[0], b[1]])))
            .ok_or_else(|| broken("short segment"))?;
        let mut segment = file
            .get(at + 2..at + length.max(2))
            .ok_or_else(|| broken("short segment"))?;
        at += length.max(2);
        match marker {
            0xc0..=0xc2 => {
                progressive = marker == 0xc2;
                current = Some(frame(segment)?);
            }
            0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                return Err(Error::Unsupported("unsupported kind of JPEG".to_owned()));
            }
            0xc4 => {
                while let Some((&id, rest)) = segment.split_first() {
                    let counts = rest.get(..16).ok_or_else(|| broken("short table"))?;
                    let total = counts.iter().map(|&c| usize::from(c)).sum();
                    let symbols = rest[16..]
                        .get(..total)
                        .ok_or_else(|| broken("short table"))?;
                    let mut table = Huffman {
                        counts: [0; 17],
                        symbols: symbols.to_vec(),
                    };
                    for (length, &count) in counts.iter().enumerate() {
                        table.counts[length + 1] = count.into();
                    }
                    let set = if id >> 4 == 0 {
                        &mut tables.dc
                    } else {
                        &mut tables.ac
                    };
                    set[usize::from(id & 3)] = table;
                    segment = &rest[16 + total..];
                }
            }
            0xdb => {
                while let Some((&id, rest)) = segment.split_first() {
                    let wide = usize::from(id >> 4 != 0) + 1;
                    let values = rest.get(..64 * wide).ok_or_else(|| broken("short table"))?;
                    let mut table = [0u16; 64];
                    for (i, value) in values.chunks_exact(wide).enumerate() {
                        table[ZIGZAG[i]] = value.iter().fold(0, |v, &b| v << 8 | u16::from(b));
                    }
                    quantization[usize::from(id & 3)] = Some(table);
                    segment = &rest[64 * wide..];
                }
            }
            0xdd => {
                if let [a, b, ..] = segment {
                    restart = usize::from(u16::from_be_bytes([*a, *b]));
                }
            }
            0xe0 => jfif |= segment.starts_with(b"JFIF\0"),
            0xee if segment.starts_with(b"Adobe") => adobe = segment.get(11).copied(),
            0xda => {
                let frame = current
                    .as_mut()
                    .ok_or_else(|| broken("scan before the frame"))?;
                let scan = scan_header(segment, frame, progressive)?;
                scans += 1;
                if scans > MAX_SCANS {
                    return Err(broken("too many scans"));
                }
                // A component keeps the table that was there when its first scan began.
                for &(index, ..) in &scan.parts {
                    let component = &mut frame.components[index];
                    if component.quantization.is_none() {
                        component.quantization = quantization[component.table];
                    }
                }
                at = decode_scan(file, at, frame, &scan, progressive, &tables, restart)?;
            }
            _ => {}
        }
    }
    let frame = current.ok_or_else(|| broken("no frame"))?;
    let is_rgb = !jfif
        && match adobe {
            Some(transform) => transform == 0,
            None => frame.components.iter().map(|c| c.id).eq(*b"RGB"),
        };
    assemble(&frame, is_rgb).map(Some)
}
