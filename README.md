# dragon

A Dragon 32 and Dragon 64 emulator for macOS, Linux and Windows, and the Rust
crates it is built from: the shared wiring, a fixed board for each machine, and
a headless runtime.

## Running the emulator

With [Homebrew](https://brew.sh/), on macOS or Linux:

```sh
brew install emu198x/tap/emu198x-dragon
```

Or take an archive for macOS, Linux or Windows from the
[downloads page](https://emu198x.github.io/downloads/).

The Mac version is for Apple silicon, and is supported on macOS 15 and later.
The last version for Intel Macs is
[0.67.0](https://github.com/emu198x/dragon/releases/tag/emu198x-dragon-v0.67.0).

You supply the Dragon's own ROMs. Put them in `~/.emu198x/roms/dragon/` as
`dragon32.rom`, and for the Dragon 64 `dragon64-compat.rom` and `dragon64.rom`.
MAME's `dragon32` and `dragon64` sets work too, as zips or loose files under any
name: known ROMs are recognised by checksum. Then:

```sh
emu198x-dragon --model dragon64 --tape game.cas --autoload
```

`--cart`, `--disk`, `--bin` and `--snapshot` load the other media. `--help`
lists the rest, including scripts, screenshots and the headless checks.

## The crates

| Crate | What it is | Registry |
|---|---|---|
| [`emu198x-common-dragon`](https://github.com/emu198x/dragon/tree/main/crates/emu198x-common-dragon) | The shared machine: memory map, PIAs, SAM, keyboard, video, cassette and disk | [crates.io](https://crates.io/crates/emu198x-common-dragon) |
| [`emu198x-machine-dragon-32`](https://github.com/emu198x/dragon/tree/main/crates/emu198x-machine-dragon-32) | The fixed Dragon 32 PAL board | [crates.io](https://crates.io/crates/emu198x-machine-dragon-32) |
| [`emu198x-machine-dragon-64`](https://github.com/emu198x/dragon/tree/main/crates/emu198x-machine-dragon-64) | The fixed Dragon 64 PAL board | [crates.io](https://crates.io/crates/emu198x-machine-dragon-64) |
| [`emu198x-runtime-dragon`](https://github.com/emu198x/dragon/tree/main/crates/emu198x-runtime-dragon) | Family metadata, snapshots, media and the headless runtime wrapper | [crates.io](https://crates.io/crates/emu198x-runtime-dragon) |

Part of [Emu198x](https://emu198x.github.io/), a family of cycle-accurate
retro-computing emulators. The emulator here and Emu198x's browser players use
these crates.

## What it models

The common crate holds the machine. The two machine crates fix one physical
board over it, and the runtime crate wraps both for the shell.

- **Models:** the Dragon 32 and the Dragon 64, both PAL. The Dragon 64 has a
  Dragon 32-compatible mode after a cold reset, a 64K mode with 48 KiB of
  RAM, and an onboard 6551 serial port.
- **Chips:** a 6809, two 6821 PIAs, a 6883 SAM and a 6847 video generator,
  with the video drawn per byte along the beam.
- **Memory:** a mirrored 16 KiB BASIC ROM and SAM-backed paging over 32 KiB of
  RAM on the Dragon 32 and 64 KiB on the Dragon 64. The Dragon 32 is the board
  with two banks of 16K chips. It has nothing extra to find: in the SAM's
  all-RAM map, the upper half repeats the lower.
- **Input:** the keyboard matrix and analogue joysticks.
- **Media:** plain ROM and Games Master cartridges, CAS tapes with cassette
  save recorded and exported as CAS, and DragonDOS disks read as VDK.
- **Runtime:** snapshots, headless sessions and a debug target.

The crates ship no ROM. You supply it.

The 6809, 6821, 6883, 6847 and 6551 are separate crates with their own
pages. This repository wires them together.

The boards are the two PAL machines. The source names no other board or chip
revision, and I have not checked whether there were any.

## Using it

```rust
use emu198x_machine_dragon_32::{Dragon32, ROM_SIZE};

// The 16 KiB BASIC ROM.
let image = std::fs::read("dragon32.rom").expect("ROM image");
let rom: [u8; ROM_SIZE] = image.try_into().expect("a 16 KiB ROM");
let mut dragon = Dragon32::new(&rom);

// Run one video frame, with no trace entries kept.
let (report, frame_done) = dragon.run_frame(0);
let _ = (report, frame_done);
```

The [API documentation](https://docs.rs/emu198x-machine-dragon-32) is on
docs.rs. The Dragon 64 is
[the same call](https://docs.rs/emu198x-machine-dragon-64) in its own crate,
and the [runtime crate](https://docs.rs/emu198x-runtime-dragon) is the one
the shell drives.

## How it is checked

Each row is a group of tests in the crates'
[`tests/`](https://github.com/emu198x/dragon/tree/main/crates) directories
or in the common crate's `src/lib.rs`. The ROMs are copyrighted and not in
the repository. Tests that need a real ROM skip themselves, or are
`#[ignore]`d, on a machine that has none, so they do not run on the public CI.

| Area | Checked against |
|---|---|
| Start-up with project-written firmware, both boards | That the 6809 fetches its reset vector, runs, fills display RAM and the video draws a frame. The test says it does not show the real firmware boots |
| Board identity | That each fixed board owns its decode and video and keeps native frame boundaries |
| Real ROM: BASIC prompt, keyboard, 64K mode, CAS loading | The real firmware reaching the behaviour. The prompt test also compares a stored golden image that the test can regenerate. These are the project's own captures, not photographs of hardware |
| Dragon 64 serial port | The Dragon 64 ROM's own RS-232 routines, run against a host loopback: "The ROM is the oracle; the host side only moves bytes" |
| Cassette save and export | A real-ROM test saves 600 bytes, exports CAS and reloads it, including a restore partway through the save |
| Frame sync timing, Dragon 64 serial decode and interrupt wiring | MAME and XRoar, named in source comments. They are implementations, not measurements of hardware |
| Disk timing | Western Digital's WD279X-02 data sheet (*1986 Storage Management Products Handbook*) and Dragon Data's DragonDOS cartridge circuit, by unit tests. I also compared every controller command of a DragonDOS 1.0 `LOAD`, `SAVE` and `DSKINIT` with XRoar by hand |
| Disk contents | A project-written program that reads, writes and formats. Real-ROM tests run DragonDOS `DIR` and `SAVE` |
| SAM page bit | Motorola's SN74LS783/MC6883 and SN74LS785 data sheet: P1 picks a 32 KiB page only when the SAM is set for 64 KiB of RAM, and not in the all-RAM map. XRoar lets P1 page there too; I follow the data sheet, as MAME does. |
| Dragon 32 RAM in the all-RAM map | Motorola's data sheet: with 16K chips the SAM puts out no A15. Dragon Data's 1982 "C.P.U. Siemens" schematics: two 16K x 1 banks and PIA1 PB2 tied high. Checked with the real Dragon 32 and Dragon 64 ROMs |
| Save and restore | The repository's own earlier saved states and frames, captured from project-written firmware and media. The tests also check that two CoCo saves are refused |
| Debug target | A blank runtime: peek, poke, program counter, disassembly and step |

No test here compares the crates with a recording from a real Dragon.

## Known accuracy bugs

Every Emu198x chip shares one issue tracker, in the
[emulator's repository](https://github.com/emu198x/emu198x/issues?q=is%3Aissue%20is%3Aopen%20label%3Achip%3Adragon),
where this repository's issues carry the `chip:dragon` label. This list was
last checked against it on 10 December 2026.

No accuracy bugs are open against these crates.

## Uncertainties

These are places where I don't know that the crates are right.

- **Disk timing.** The disk runs at 250 kbit/s and 300 rpm from the
  controller's own 1 MHz clock. I have not compared it with a real Dragon.
  These parts rest on a choice:
  ([emu198x#333](https://github.com/emu198x/emu198x/issues/333))
  - A VDK file holds no gaps or sector order, so every disk gets the track that
    DragonDOS 1.0's `DSKINIT` writes. A disk formatted another way would load
    faster or slower.
  - Write Track gives up if its first byte is three byte times late, as in the
    data sheet. XRoar allows six, because a CoCo NitrOS-9 needs them.
  - Restore over track 0 takes one step period, as in MAME and XRoar. The data
    sheet's flow chart shows no delay.
  - The index pulse lasts 4 ms. I have no source for its width, and no time for
    the motor to reach speed is modelled.
- **PAL overscan.** The display is calibrated to a 372 by 243 crop. It has
  not been checked against full PAL overscan or the reported 386 half-pixel
  span of the 6847.
  ([emu198x#2544](https://github.com/emu198x/emu198x/issues/2544))
- **Analogue audio.** Whether the real output filtering matters is still to
  be investigated.
  ([emu198x#2544](https://github.com/emu198x/emu198x/issues/2544))
- **Cassette leader.** A CAS file drops the tape's leader, so the runtime
  puts it back, only ahead of a block whose checksum verifies. The source's
  measurement over a 97-tape sample is that 96 bytes of leader loads 27 tapes,
  128 loads 90 and 192 loads 89. It does not say why the rest fail.

- **A Dragon 32 told it has 64K chips.** A program can set the SAM for 64K
  chips on a board that has 16K ones. The chips then see strobes they weren't
  wired for, and I have no source for the result. The emulator keeps the same
  32 KiB, repeated.
- **Writes over the ROM on a Dragon 32.** In the all-RAM map, a write to the
  ROM's addresses leaves the ROM driving the bus as well, so two bytes fight.
  The emulator stores the processor's byte. A modified board gated the ROM off.

## Not modelled

- **A Dragon 32 with 32K chips.** Dragon Data's other board could take eight
  chips that were often 64K ones with faults in one half. Some owners got most
  of 64 KiB from them. This one never does.
- **Cartridges other than plain ROM and Games Master.** The issue says to
  wait until there is a named board and a runnable guest.
  ([emu198x#336](https://github.com/emu198x/emu198x/issues/336))
- **The controller's Read Track command and deleted data marks.** A VDK file
  holds neither. Read Track ends at once without data.
- **JVC sector images and DMK raw tracks.** Disks are VDK only.
  ([emu198x#335](https://github.com/emu198x/emu198x/issues/335))
- **Expansion hardware beyond the sound-enable line.** It is still to be
  investigated.
  ([emu198x#2544](https://github.com/emu198x/emu198x/issues/2544))

## Reporting a difference from real hardware

Open an issue on
[emu198x/emu198x](https://github.com/emu198x/emu198x/issues/new/choose),
whether you use these crates on their own or inside the emulator. This
repository takes pull requests but not issues, so that every report is in
one place and nobody has to know which chip is at fault before filing.

The most useful reports name the Dragon model, include the program or
register sequence, and say what real hardware does and how you know: a manual
page, a recording, or a test from a suite.

## Contributing

See the [contributing guide](https://github.com/emu198x/.github/blob/main/CONTRIBUTING.md).
A fix should cite the hardware source it follows and come with a test that
fails without it.

## Releases and licence

Each crate is versioned on its own and bumps only when it changes; see the
changelog in each crate's directory, such as
[the emulator's](https://github.com/emu198x/dragon/blob/main/crates/emu198x-dragon/CHANGELOG.md)
or the
[common crate's](https://github.com/emu198x/dragon/blob/main/crates/emu198x-common-dragon/CHANGELOG.md).
Releases go through release-plz: merging its release pull request tags the
crates and publishes them. The emulator's tag builds its downloads and its
Homebrew formula.

Licensed GPL-2.0-or-later.
