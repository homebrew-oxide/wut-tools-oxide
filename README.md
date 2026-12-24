# wut-tools-oxide

[![Sponsor](https://img.shields.io/badge/Sponsor-DevYukine-EA4AAA?logo=githubsponsors&logoColor=white)](https://github.com/sponsors/DevYukine)

wut-tools-oxide is the set of build tools for Wii U homebrew, a Rust rewrite of [wut-tools](https://github.com/devkitPro/wut-tools).

[Programs](#programs) · [Install](#install) · [Quick start](#quick-start) · [Differences](#differences-from-wut-tools)

## Programs

The programs have the names and arguments of the originals.

| Program | What it does |
|---|---|
| `elf2rpl` | Converts a linked PowerPC ELF file to an RPX program or RPL library |
| `wuhbtool` | Packs a program with its name, images and data files into a `.wuhb` bundle |
| `readrpl` | Prints and checks RPX and RPL files |
| `rplimportgen` | Writes the import table of a system library from its `.def` file |
| `rplexportgen` | Writes the export table of your own library from a `.def` file |
| `udplogserver` | Prints the log messages that a console sends over the network |

## Install

You need [rustup](https://rustup.rs/). It reads `rust-toolchain.toml` and installs the toolchain that the project names.

```sh
# all programs, into ~/.cargo/bin
cargo install --locked --git https://github.com/homebrew-oxide/wut-tools-oxide wut-tools
```

devkitPro is not needed.

## Quick start

This packs the `basics` example of [wut-oxide](https://github.com/homebrew-oxide/wut-oxide). Install the tools and `wut-elf`, then run these commands:

```sh
# Sets the section types that the console needs, part of wut-oxide
cargo install --locked --git https://github.com/homebrew-oxide/wut-oxide wut-elf --features cli

# Get the example
git clone https://github.com/homebrew-oxide/wut-oxide
cd wut-oxide

# Build the example
cargo build-ppc -p basics --release

# Set the section types that the console needs
wut-elf target/powerpc-nintendo-eabi/release/basics basics.elf

# Convert to the program format of the console
elf2rpl basics.elf basics.rpx

# Optional: add a name and pack a bundle
wuhbtool basics.rpx basics.wuhb --name=Basics
```

Open `basics.rpx` or `basics.wuhb` in [Cemu](https://cemu.info/). [Getting started with wut-oxide](https://github.com/homebrew-oxide/wut-oxide/blob/main/docs/getting-started.md#run-in-cemu) says which version of Cemu to use.

Programs built with devkitPPC and wut need no `wut-elf` step.

## Options

| Option | Use it to |
|---|---|
| `elf2rpl --rpl in.elf out.rpl` | Make a library instead of a program |
| `wuhbtool --name`, `--short-name`, `--author` | Set the texts of the bundle |
| `wuhbtool --icon` | Set the icon, 128x128 |
| `wuhbtool --tv-image`, `--drc-image` | Set the start images, 1280x720 and 854x480 |
| `wuhbtool --content=dir` | Add the files of a folder |
| `readrpl -a file` | Print everything about a file |
| `readrpl --exports-def=out.def file` | Write the `.def` file of a library |
| `udplogserver 4405` | Listen on another UDP port than 4405 |

Every program but `udplogserver` prints its arguments when you run it with `--help` or with no arguments. Images with another size are scaled, and they can be PNG, JPEG, BMP or TGA.

## Differences from wut-tools

The output files are the same byte for byte, except here:

- `elf2rpl` converts a library without data. The original stops with an error.
- `rplexportgen` writes the number of data exports in decimal. The original writes it in hexadecimal, which the assembler rejects or misreads.
- Damaged input files end with an error message.

The programs are tested on macOS, and a packed example runs in the Cemu emulator. They have not run on Linux or Windows, and their output has not run on a real console.

`wuhbtool` does not read GIF and the other rarer image formats, compressed or 16-bit BMP files, TGA files with a 15-bit palette, or CMYK and arithmetic JPEG files. It stops with an error for them.

## Development

```sh
# Run the tests
cargo test
```

The tests compare the output with checksums of the files that wut-tools writes. `crates/wut-tools` has the programs, and `crates/classic-deflate` compresses with the same output as zlib.

## Built with

- **[png](https://crates.io/crates/png)** reads PNG files.
- **[flate2](https://crates.io/crates/flate2)** unpacks the sections of RPL files.
- **[crc32fast](https://crates.io/crates/crc32fast)** computes the checksums.

## Contributing

Issues are welcome, and so are changes with a test. Run `cargo test` first. Commit subjects follow [Conventional Commits](https://www.conventionalcommits.org/).

## License

[GPL-2.0-or-later](LICENSE), except `crates/classic-deflate`, which has the [zlib license](crates/classic-deflate/LICENSE). [NOTICE](NOTICE) names the upstream versions.

## Acknowledgments

The behavior and file formats come from [wut-tools](https://github.com/devkitPro/wut-tools) by devkitPro, and the compressor from [zlib](https://zlib.net/) by Jean-loup Gailly and Mark Adler.
