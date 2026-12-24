// SPDX-License-Identifier: Zlib
// Copyright (C) 1995-2017 Jean-loup Gailly and Mark Adler

//! `deflate_slow`, `longest_match` and `fill_window` of `deflate.c`.
//!
//! zlib copies the input through a window of 64 KiB and slides it by half. Here the whole input is
//! at hand, so positions are absolute and only the start of the window moves. The moves still
//! matter: they decide which matches are found and whether a block can be stored.

use crate::trees::Encoder;

const WINDOW: usize = 1 << 15;
const MIN_MATCH: usize = 3;
const MAX_MATCH: usize = 258;
const MIN_LOOKAHEAD: usize = MAX_MATCH + MIN_MATCH + 1;
const MAX_DISTANCE: usize = WINDOW - MIN_LOOKAHEAD;
const TOO_FAR: usize = 4096;

#[derive(Clone, Copy)]
pub(crate) struct Config {
    pub good: usize,
    pub lazy: usize,
    pub nice: usize,
    pub chain: usize,
}

struct Matcher<'a> {
    data: &'a [u8],
    config: Config,
    /// Where the window starts. A position at or before this one ends a chain.
    base: usize,
    position: usize,
    lookahead: usize,
    head: Vec<usize>,
    previous: Vec<usize>,
}

impl Matcher<'_> {
    fn byte(&self, at: usize) -> u8 {
        self.data.get(at).copied().unwrap_or(0)
    }

    fn fill(&mut self) {
        if self.position - self.base >= WINDOW + MAX_DISTANCE {
            self.base += WINDOW;
        }
        self.lookahead = self.data.len().min(self.base + 2 * WINDOW) - self.position;
    }

    /// Puts the current position at the head of its chain and returns the former head.
    fn insert(&mut self) -> usize {
        let at = self.position;
        let hash = (usize::from(self.data[at]) << 10
            ^ usize::from(self.data[at + 1]) << 5
            ^ usize::from(self.data[at + 2]))
            & (WINDOW - 1);
        let former = self.head[hash];
        self.previous[at & (WINDOW - 1)] = former;
        self.head[hash] = at;
        former
    }

    /// The length and the start of the best match longer than `length`.
    fn longest_match(&self, mut candidate: usize, length: usize, start: usize) -> (usize, usize) {
        let scan = self.position;
        let mut chain = self.config.chain;
        let mut best = length;
        let mut best_start = start;
        let limit = self.base + (scan - self.base).saturating_sub(MAX_DISTANCE);
        let nice = self.config.nice.min(self.lookahead);
        if length >= self.config.good {
            chain >>= 2;
        }
        loop {
            if self.byte(candidate + best) == self.byte(scan + best)
                && self.byte(candidate + best - 1) == self.byte(scan + best - 1)
                && self.byte(candidate) == self.byte(scan)
                && self.byte(candidate + 1) == self.byte(scan + 1)
            {
                let available = (self.data.len() - scan).min(MAX_MATCH);
                let mut len = 2 + self.data[candidate + 2..]
                    .iter()
                    .zip(&self.data[scan + 2..scan + available])
                    .take_while(|(a, b)| a == b)
                    .count();
                // zlib compares into the zeros or old bytes behind the input. Such a match is
                // cut to the lookahead and ends the search, whatever its length is.
                if len >= available {
                    len = MAX_MATCH;
                }
                if len > best {
                    best_start = candidate;
                    best = len;
                    if len >= nice {
                        break;
                    }
                }
            }
            candidate = self.previous[candidate & (WINDOW - 1)];
            chain -= 1;
            if candidate <= limit || chain == 0 {
                break;
            }
        }
        (best.min(self.lookahead), best_start)
    }
}

/// Appends the deflate stream of `data` to `out`.
pub(crate) fn deflate(data: &[u8], config: Config, out: Vec<u8>) -> Vec<u8> {
    let mut m = Matcher {
        data,
        config,
        base: 0,
        position: 0,
        lookahead: 0,
        head: vec![0; WINDOW],
        previous: vec![0; WINDOW],
    };
    let mut encoder = Encoder::new(out);
    let mut block_start = 0;
    let mut length = MIN_MATCH - 1;
    let mut start = 0;
    let mut pending_literal = false;

    macro_rules! flush_block {
        ($last:expr) => {
            // A block that began before the window cannot be stored: zlib dropped its bytes.
            let stored = (block_start >= m.base).then(|| &data[block_start..m.position]);
            encoder.flush_block(stored, m.position - block_start, $last);
            block_start = m.position;
        };
    }

    loop {
        if m.lookahead < MIN_LOOKAHEAD {
            m.fill();
            if m.lookahead == 0 {
                break;
            }
        }
        let head = if m.lookahead >= MIN_MATCH {
            m.insert()
        } else {
            0
        };
        let (former_length, former_start) = (length, start);
        length = MIN_MATCH - 1;
        if head > m.base && former_length < config.lazy && m.position - head <= MAX_DISTANCE {
            (length, start) = m.longest_match(head, former_length, start);
            if length == MIN_MATCH && m.position - start > TOO_FAR {
                length = MIN_MATCH - 1;
            }
        }
        if former_length >= MIN_MATCH && length <= former_length {
            let max_insert = m.position + m.lookahead - MIN_MATCH;
            let full = encoder.match_(m.position - 1 - former_start, former_length);
            m.lookahead -= former_length - 1;
            for _ in 0..former_length - 2 {
                m.position += 1;
                if m.position <= max_insert {
                    m.insert();
                }
            }
            pending_literal = false;
            length = MIN_MATCH - 1;
            m.position += 1;
            if full {
                flush_block!(false);
            }
        } else {
            if pending_literal && encoder.literal(data[m.position - 1]) {
                flush_block!(false);
            }
            pending_literal = true;
            m.position += 1;
            m.lookahead -= 1;
        }
    }
    if pending_literal {
        encoder.literal(data[m.position - 1]);
    }
    let stored = (block_start >= m.base).then(|| &data[block_start..m.position]);
    encoder.flush_block(stored, m.position - block_start, true);
    encoder.finish()
}
