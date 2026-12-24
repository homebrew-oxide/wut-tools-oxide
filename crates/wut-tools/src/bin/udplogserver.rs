// SPDX-License-Identifier: GPL-2.0-or-later

//! Prints what arrives on a UDP port, 4405 unless the only argument names another.

use std::io::{self, ErrorKind, Write};
use std::net::{Ipv4Addr, UdpSocket};
use std::process::ExitCode;

const PORT: u16 = 4405;

/// `atoi`: the leading number of the text, or zero.
fn number(text: &[u8]) -> u16 {
    let text = text.trim_ascii_start();
    let (negative, digits) = match text.first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let value = digits
        .iter()
        .take_while(|c| c.is_ascii_digit())
        .fold(0i32, |value, c| {
            value.wrapping_mul(10).wrapping_add((c - b'0').into())
        });
    if negative {
        value.wrapping_neg() as u16
    } else {
        value as u16
    }
}

fn main() -> ExitCode {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    let port = match arguments.as_slice() {
        [port] => number(port.as_encoded_bytes()),
        _ => PORT,
    };
    let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port)) else {
        return ExitCode::from(255);
    };
    let mut buffer = [0; 2048];
    let mut out = io::stdout();
    loop {
        let Ok(received) = socket.recv(&mut buffer) else {
            continue;
        };
        // The messages are C strings.
        let text = buffer[..received].split(|&c| c == 0).next().unwrap_or(&[]);
        let written = out.write_all(text).and_then(|()| out.flush());
        if written.is_err_and(|e| e.kind() == ErrorKind::BrokenPipe) {
            return ExitCode::FAILURE;
        }
    }
}
