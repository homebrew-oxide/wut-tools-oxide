// SPDX-License-Identifier: Zlib
// Copyright (C) 1995-2017 Jean-loup Gailly and Mark Adler

//! The block writer of `trees.c`.

const LITERALS: usize = 256;
const END_BLOCK: usize = 256;
const LENGTH_CODES: usize = 29;
const L_CODES: usize = LITERALS + 1 + LENGTH_CODES;
const D_CODES: usize = 30;
const BL_CODES: usize = 19;
const HEAP_SIZE: usize = 2 * L_CODES + 1;
const MAX_BITS: usize = 15;
const MAX_BL_BITS: usize = 7;
const SYMBOLS_PER_BLOCK: usize = (1 << 14) - 1;

const REPEAT_3_6: usize = 16;
const REPEAT_ZERO_3_10: usize = 17;
const REPEAT_ZERO_11_138: usize = 18;

const LENGTH_EXTRA: [u8; LENGTH_CODES] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DISTANCE_EXTRA: [u8; D_CODES] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
const BL_EXTRA: [u8; BL_CODES] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 3, 7];
const BL_ORDER: [usize; BL_CODES] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// The code and the first value of it, for `value` in a table of codes with `extra` bits each.
fn code_of(value: usize, extra: &[u8]) -> (usize, usize) {
    let mut base = 0;
    for (code, &bits) in extra.iter().enumerate() {
        if value < base + (1 << bits) {
            return (code, base);
        }
        base += 1 << bits;
    }
    unreachable!("value beyond the last code")
}

fn length_code(length: usize) -> (usize, usize) {
    // The longest match has a code of its own instead of the last value of the one before.
    if length == 258 {
        (LENGTH_CODES - 1, 255)
    } else {
        code_of(length - 3, &LENGTH_EXTRA)
    }
}

#[derive(Clone, Copy, Default)]
struct Node {
    frequency: u32,
    code: u16,
    parent: u16,
    length: u8,
}

struct Alphabet<'a> {
    fixed: Option<&'a [Node]>,
    extra: &'a [u8],
    extra_base: usize,
    elements: usize,
    max_length: usize,
}

#[derive(Default)]
struct Cost {
    dynamic: usize,
    fixed: usize,
}

struct Bits {
    out: Vec<u8>,
    buffer: u64,
    count: u32,
}

impl Bits {
    fn put(&mut self, value: u32, length: u32) {
        self.buffer |= u64::from(value) << self.count;
        self.count += length;
        while self.count >= 8 {
            self.out.push(self.buffer as u8);
            self.buffer >>= 8;
            self.count -= 8;
        }
    }

    fn code(&mut self, node: Node) {
        self.put(u32::from(node.code), u32::from(node.length));
    }

    fn align(&mut self) {
        if self.count > 0 {
            self.put(0, 8 - self.count);
        }
    }
}

fn generate_codes(tree: &mut [Node], counts: &[u16; MAX_BITS + 1]) {
    let mut next = [0u16; MAX_BITS + 1];
    let mut code = 0;
    for bits in 1..=MAX_BITS {
        code = (code + counts[bits - 1]) << 1;
        next[bits] = code;
    }
    for node in tree {
        if node.length != 0 {
            let length = node.length;
            node.code = next[usize::from(length)].reverse_bits() >> (16 - length);
            next[usize::from(length)] += 1;
        }
    }
}

fn fixed_trees() -> (Vec<Node>, Vec<Node>) {
    let mut literals = vec![Node::default(); L_CODES + 2];
    let mut counts = [0; MAX_BITS + 1];
    for (symbol, node) in literals.iter_mut().enumerate() {
        node.length = match symbol {
            0..=143 => 8,
            144..=255 => 9,
            256..=279 => 7,
            _ => 8,
        };
        counts[usize::from(node.length)] += 1;
    }
    generate_codes(&mut literals, &counts);
    let distances = (0..D_CODES as u16)
        .map(|code| Node {
            code: code.reverse_bits() >> 11,
            length: 5,
            ..Node::default()
        })
        .collect();
    (literals, distances)
}

/// Builds the Huffman tree of `tree` and returns the highest symbol with a code.
fn build_tree(tree: &mut [Node], alphabet: &Alphabet, cost: &mut Cost) -> usize {
    let mut heap = [0usize; HEAP_SIZE];
    let mut depth = [0u8; HEAP_SIZE];
    let mut heap_len = 0;
    let mut heap_max = HEAP_SIZE;
    let mut max_code = None;

    for (n, node) in tree[..alphabet.elements].iter_mut().enumerate() {
        if node.frequency != 0 {
            heap_len += 1;
            heap[heap_len] = n;
            max_code = Some(n);
        } else {
            node.length = 0;
        }
    }
    // The format needs two codes, so unused symbols fill in.
    while heap_len < 2 {
        let n = match max_code {
            None => 0,
            Some(m) if m < 2 => m + 1,
            Some(_) => 0,
        };
        max_code = Some(max_code.map_or(n, |m| m.max(n)));
        heap_len += 1;
        heap[heap_len] = n;
        tree[n].frequency = 1;
        cost.dynamic = cost.dynamic.wrapping_sub(1);
        if let Some(fixed) = alphabet.fixed {
            cost.fixed = cost.fixed.wrapping_sub(usize::from(fixed[n].length));
        }
    }
    let max_code = max_code.unwrap_or(0);

    let smaller = |tree: &[Node], depth: &[u8], n: usize, m: usize| {
        (tree[n].frequency, depth[n]) <= (tree[m].frequency, depth[m])
    };
    let sift = |tree: &[Node], depth: &[u8], heap: &mut [usize], len: usize, mut k: usize| {
        let v = heap[k];
        let mut j = k * 2;
        while j <= len {
            if j < len && smaller(tree, depth, heap[j + 1], heap[j]) {
                j += 1;
            }
            if smaller(tree, depth, v, heap[j]) {
                break;
            }
            heap[k] = heap[j];
            k = j;
            j *= 2;
        }
        heap[k] = v;
    };

    for k in (1..=heap_len / 2).rev() {
        sift(tree, &depth, &mut heap, heap_len, k);
    }
    let mut node = alphabet.elements;
    loop {
        let n = heap[1];
        heap[1] = heap[heap_len];
        heap_len -= 1;
        sift(tree, &depth, &mut heap, heap_len, 1);
        let m = heap[1];

        heap_max -= 1;
        heap[heap_max] = n;
        heap_max -= 1;
        heap[heap_max] = m;

        tree[node].frequency = tree[n].frequency + tree[m].frequency;
        depth[node] = depth[n].max(depth[m]) + 1;
        tree[n].parent = node as u16;
        tree[m].parent = node as u16;
        heap[1] = node;
        node += 1;
        sift(tree, &depth, &mut heap, heap_len, 1);
        if heap_len < 2 {
            break;
        }
    }
    heap_max -= 1;
    heap[heap_max] = heap[1];

    let counts = code_lengths(tree, alphabet, &heap[heap_max..], max_code, cost);
    generate_codes(&mut tree[..=max_code], &counts);
    max_code
}

/// `gen_bitlen`. `sorted` holds the nodes from the root down in order of falling frequency.
fn code_lengths(
    tree: &mut [Node],
    alphabet: &Alphabet,
    sorted: &[usize],
    max_code: usize,
    cost: &mut Cost,
) -> [u16; MAX_BITS + 1] {
    let max_length = alphabet.max_length;
    let mut counts = [0u16; MAX_BITS + 1];
    let mut overflow = 0i32;

    tree[sorted[0]].length = 0;
    for &n in &sorted[1..] {
        let mut bits = usize::from(tree[usize::from(tree[n].parent)].length) + 1;
        if bits > max_length {
            bits = max_length;
            overflow += 1;
        }
        tree[n].length = bits as u8;
        if n > max_code {
            continue;
        }
        counts[bits] += 1;
        let extra = n
            .checked_sub(alphabet.extra_base)
            .map_or(0, |i| usize::from(alphabet.extra[i]));
        let frequency = tree[n].frequency as usize;
        cost.dynamic = cost.dynamic.wrapping_add(frequency * (bits + extra));
        if let Some(fixed) = alphabet.fixed {
            cost.fixed = cost
                .fixed
                .wrapping_add(frequency * (usize::from(fixed[n].length) + extra));
        }
    }
    if overflow == 0 {
        return counts;
    }

    while overflow > 0 {
        let mut bits = max_length - 1;
        while counts[bits] == 0 {
            bits -= 1;
        }
        counts[bits] -= 1;
        counts[bits + 1] += 2;
        counts[max_length] -= 1;
        overflow -= 2;
    }

    let mut h = sorted.len();
    for bits in (1..=max_length).rev() {
        let mut remaining = counts[bits];
        while remaining != 0 {
            h -= 1;
            let m = sorted[h];
            if m > max_code {
                continue;
            }
            let former = usize::from(tree[m].length);
            if former != bits {
                let change = (bits as isize - former as isize) * tree[m].frequency as isize;
                cost.dynamic = cost.dynamic.wrapping_add(change as usize);
                tree[m].length = bits as u8;
            }
            remaining -= 1;
        }
    }
    counts
}

/// Calls `emit` with the run-length symbols of the code lengths, each with its repeat count.
fn run_lengths(tree: &[Node], max_code: usize, mut emit: impl FnMut(usize, u32)) {
    let mut previous = None;
    let mut next = tree[0].length;
    let mut count = 0;
    let limits = |next: u8| if next == 0 { (138, 3) } else { (7, 4) };
    let (mut max, mut min) = limits(next);
    for n in 0..=max_code {
        let current = next;
        next = if n == max_code {
            u8::MAX
        } else {
            tree[n + 1].length
        };
        count += 1;
        if count < max && current == next {
            continue;
        }
        if count < min {
            for _ in 0..count {
                emit(usize::from(current), 0);
            }
        } else if current != 0 {
            if Some(current) != previous {
                emit(usize::from(current), 0);
                count -= 1;
            }
            emit(REPEAT_3_6, count - 3);
        } else if count <= 10 {
            emit(REPEAT_ZERO_3_10, count - 3);
        } else {
            emit(REPEAT_ZERO_11_138, count - 11);
        }
        count = 0;
        previous = Some(current);
        (max, min) = limits(next);
        if next != 0 && current == next {
            (max, min) = (6, 3);
        }
    }
}

pub(crate) struct Encoder {
    bits: Bits,
    fixed_literals: Vec<Node>,
    fixed_distances: Vec<Node>,
    literals: [Node; HEAP_SIZE],
    distances: [Node; 2 * D_CODES + 1],
    /// Distance and length of a match, or zero and a literal byte.
    symbols: Vec<(u16, u16)>,
}

impl Encoder {
    pub fn new(out: Vec<u8>) -> Self {
        let (fixed_literals, fixed_distances) = fixed_trees();
        let mut encoder = Self {
            bits: Bits {
                out,
                buffer: 0,
                count: 0,
            },
            fixed_literals,
            fixed_distances,
            literals: [Node::default(); HEAP_SIZE],
            distances: [Node::default(); 2 * D_CODES + 1],
            symbols: Vec::with_capacity(SYMBOLS_PER_BLOCK),
        };
        encoder.reset();
        encoder
    }

    fn reset(&mut self) {
        self.literals = [Node::default(); HEAP_SIZE];
        self.distances = [Node::default(); 2 * D_CODES + 1];
        self.literals[END_BLOCK].frequency = 1;
        self.symbols.clear();
    }

    /// Records a literal. Returns true if the block is full.
    pub fn literal(&mut self, byte: u8) -> bool {
        self.literals[usize::from(byte)].frequency += 1;
        self.symbols.push((0, u16::from(byte)));
        self.symbols.len() == SYMBOLS_PER_BLOCK
    }

    /// Records a match. Returns true if the block is full.
    pub fn match_(&mut self, distance: usize, length: usize) -> bool {
        self.literals[length_code(length).0 + LITERALS + 1].frequency += 1;
        self.distances[code_of(distance - 1, &DISTANCE_EXTRA).0].frequency += 1;
        self.symbols.push((distance as u16, length as u16));
        self.symbols.len() == SYMBOLS_PER_BLOCK
    }

    /// Writes the recorded symbols as the cheapest kind of block. `stored` is the input of the
    /// block if it can still be copied.
    pub fn flush_block(&mut self, stored: Option<&[u8]>, stored_len: usize, last: bool) {
        let mut cost = Cost::default();
        let literal_alphabet = Alphabet {
            fixed: Some(&self.fixed_literals),
            extra: &LENGTH_EXTRA,
            extra_base: LITERALS + 1,
            elements: L_CODES,
            max_length: MAX_BITS,
        };
        let max_literal = build_tree(&mut self.literals, &literal_alphabet, &mut cost);
        let distance_alphabet = Alphabet {
            fixed: Some(&self.fixed_distances),
            extra: &DISTANCE_EXTRA,
            extra_base: 0,
            elements: D_CODES,
            max_length: MAX_BITS,
        };
        let max_distance = build_tree(&mut self.distances, &distance_alphabet, &mut cost);

        let mut lengths = [Node::default(); 2 * BL_CODES + 1];
        for (tree, max_code) in [
            (&self.literals[..], max_literal),
            (&self.distances[..], max_distance),
        ] {
            run_lengths(tree, max_code, |symbol, _| lengths[symbol].frequency += 1);
        }
        let length_alphabet = Alphabet {
            fixed: None,
            extra: &BL_EXTRA,
            extra_base: 0,
            elements: BL_CODES,
            max_length: MAX_BL_BITS,
        };
        build_tree(&mut lengths, &length_alphabet, &mut cost);
        let mut last_length = BL_CODES - 1;
        while last_length >= 3 && lengths[BL_ORDER[last_length]].length == 0 {
            last_length -= 1;
        }
        cost.dynamic = cost.dynamic.wrapping_add(3 * (last_length + 1) + 5 + 5 + 4);

        let fixed_bytes = cost.fixed.wrapping_add(3 + 7) >> 3;
        let best_bytes = fixed_bytes.min(cost.dynamic.wrapping_add(3 + 7) >> 3);

        match stored {
            Some(input) if stored_len + 4 <= best_bytes => {
                self.bits.put(u32::from(last), 3);
                self.bits.align();
                let len = input.len() as u16;
                self.bits.out.extend_from_slice(&len.to_le_bytes());
                self.bits.out.extend_from_slice(&(!len).to_le_bytes());
                self.bits.out.extend_from_slice(input);
            }
            _ if fixed_bytes == best_bytes => {
                self.bits.put(2 + u32::from(last), 3);
                write_symbols(
                    &mut self.bits,
                    &self.symbols,
                    &self.fixed_literals,
                    &self.fixed_distances,
                );
            }
            _ => {
                self.bits.put(4 + u32::from(last), 3);
                self.bits.put((max_literal - LITERALS) as u32, 5);
                self.bits.put(max_distance as u32, 5);
                self.bits.put((last_length - 3) as u32, 4);
                for &symbol in &BL_ORDER[..=last_length] {
                    self.bits.put(u32::from(lengths[symbol].length), 3);
                }
                for (tree, max_code) in [
                    (&self.literals[..], max_literal),
                    (&self.distances[..], max_distance),
                ] {
                    run_lengths(tree, max_code, |symbol, repeat| {
                        self.bits.code(lengths[symbol]);
                        self.bits.put(repeat, u32::from(BL_EXTRA[symbol]));
                    });
                }
                write_symbols(
                    &mut self.bits,
                    &self.symbols,
                    &self.literals,
                    &self.distances,
                );
            }
        }
        self.reset();
        if last {
            self.bits.align();
        }
    }

    pub fn finish(self) -> Vec<u8> {
        self.bits.out
    }
}

fn write_symbols(bits: &mut Bits, symbols: &[(u16, u16)], literals: &[Node], distances: &[Node]) {
    for &(distance, value) in symbols {
        if distance == 0 {
            bits.code(literals[usize::from(value)]);
            continue;
        }
        let (code, base) = length_code(usize::from(value));
        bits.code(literals[code + LITERALS + 1]);
        bits.put(
            (usize::from(value) - 3 - base) as u32,
            u32::from(LENGTH_EXTRA[code]),
        );
        let distance = usize::from(distance) - 1;
        let (code, base) = code_of(distance, &DISTANCE_EXTRA);
        bits.code(distances[code]);
        bits.put((distance - base) as u32, u32::from(DISTANCE_EXTRA[code]));
    }
    bits.code(literals[END_BLOCK]);
}
