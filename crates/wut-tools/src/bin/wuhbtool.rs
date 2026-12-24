// SPDX-License-Identifier: GPL-2.0-or-later

use std::ffi::OsStr;
use std::process::ExitCode;
use std::{env, fs, io, path::Path};

use wut_tools::args::{Matches, Opt, Spec};
use wut_tools::image::{self, Target};
use wut_tools::wuhb::{self, Node, Source};
use wut_tools::{program_name, say};

const SPEC: Spec = Spec {
    options: &[
        Opt::flag('H', "help", "Show help."),
        Opt::value("content", "Path to the /content directory"),
        Opt::value("name", "Long name of the application"),
        Opt::value("short-name", "Short name of the application"),
        Opt::value("author", "Author of the application"),
        Opt::value("icon", "Application icon (128x128)"),
        Opt::value("tv-image", "Splash Screen image shown on the TV (1280x720)"),
        Opt::value(
            "drc-image",
            "Splash Screen image shown on the DRC (854x480)",
        ),
    ],
    arguments: &["rpx-file", "output"],
};

const IMAGES: [(&str, &str, Target); 3] = [
    (
        "icon",
        "iconTex.tga.gz",
        Target {
            width: 128,
            height: 128,
            depth: 32,
        },
    ),
    (
        "tv-image",
        "bootTvTex.tga.gz",
        Target {
            width: 1280,
            height: 720,
            depth: 24,
        },
    ),
    (
        "drc-image",
        "bootDrcTex.tga.gz",
        Target {
            width: 854,
            height: 480,
            depth: 24,
        },
    ),
];

/// The name of a program without `--name`: the file name of the RPX without its extension.
fn default_name(rpx: &[u8]) -> &[u8] {
    let start = rpx.iter().rposition(|&c| c == b'/').map_or(0, |i| i + 1);
    // The original takes the last dot of the whole path. One in a directory cuts nothing.
    let end = rpx
        .iter()
        .rposition(|&c| c == b'.')
        .filter(|&dot| dot >= start)
        .unwrap_or(rpx.len());
    &rpx[start..end]
}

fn meta_ini(matches: &Matches, rpx: &[u8]) -> Vec<u8> {
    let given = |first, second| {
        matches
            .get(first)
            .or_else(|| matches.get(second))
            .map_or(&[][..], OsStr::as_encoded_bytes)
    };
    let mut long = given("name", "short-name");
    let mut short = given("short-name", "name");
    let author = matches
        .get("author")
        .map_or(&b"Built with devkitPPC & wut"[..], OsStr::as_encoded_bytes);
    if long.is_empty() || short.is_empty() {
        long = default_name(rpx);
        short = long;
    }
    [
        b"[menu]\nlongname=",
        long,
        b"\nshortname=",
        short,
        b"\nauthor=",
        author,
        b"\n",
    ]
    .concat()
}

/// The image of one option, or `None` where the original leaves it out.
fn image_file(path: &OsStr, name: &str, target: Target) -> Result<Option<Node>, String> {
    let shown = Path::new(path).display();
    let file = fs::read(path);
    let contents = file.as_deref().unwrap_or_default();
    match image::tga_gz(path.as_encoded_bytes(), contents, target) {
        Ok((data, resized)) => {
            if resized {
                eprintln!(
                    "Warning: Image {shown} has incorrect size (expected {}x{}), resizing...",
                    target.width, target.height
                );
            }
            Ok(Some(Node::File(
                name.as_bytes().to_vec(),
                Source::Bytes(data),
            )))
        }
        Err(image::Error::Unknown) => {
            eprintln!("Unknown or unsupported image format: {shown}");
            Ok(None)
        }
        Err(image::Error::Unsupported(why)) if file.is_ok() => Err(format!("{shown}: {why}")),
        Err(_) => {
            eprintln!("Failed to load image: {shown}");
            Ok(None)
        }
    }
}

fn run(matches: &Matches) -> Result<(), String> {
    let rpx = matches.get("rpx-file").unwrap_or_default();
    let code = vec![wuhb::file_from_disk(Path::new(rpx), "root.rpx")?];

    let ini = meta_ini(matches, rpx.as_encoded_bytes());
    let mut meta = vec![Node::File(b"meta.ini".to_vec(), Source::Bytes(ini))];
    for (option, name, target) in IMAGES {
        if let Some(path) = matches.get(option) {
            meta.extend(image_file(path, name, target)?);
        }
    }

    let mut root = vec![
        Node::Dir(b"code".to_vec(), code),
        Node::Dir(b"meta".to_vec(), meta),
    ];
    if let Some(content) = matches.get("content") {
        let children = wuhb::folder_from_path(Path::new(content), "content")?;
        if !children.is_empty() {
            root.push(Node::Dir(b"content".to_vec(), children));
        }
    }
    let output = matches.get("output").unwrap_or_default();
    wuhb::write(root, Path::new(output), &mut io::stdout())
}

fn main() -> ExitCode {
    let arguments: Vec<_> = env::args_os().collect();
    let matches = match SPEC.parse(arguments.get(1..).unwrap_or_default()) {
        Ok(matches) => matches,
        Err(error) => {
            eprintln!("Error parsing options: {error}");
            return ExitCode::FAILURE;
        }
    };
    if matches.is_empty() || matches.has("help") {
        let name = program_name(&arguments);
        say(format_args!("{name} <rpx-file> <output> [options]\n"));
        say(SPEC.help());
        return ExitCode::SUCCESS;
    }
    match run(&matches) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
