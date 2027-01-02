//! Disk commands driven by a project-written guest, with no DragonDOS ROM.
//!
//! The guest polls the WD2797's status register. It reads sector 1 to `$3000`,
//! writes sector 2 from `$3100`, seeks to track 1 and writes that track from
//! `$4000`. It leaves each command's final status at `$3FFD` to `$3FFF` and
//! `$AA` at `$3FFC` when it has finished. A is loaded before each poll, because a
//! written byte is late 32 microseconds after DRQ.
//!
//! `test-data/dragon/disk-commands-v4` holds saves of that guest partway
//! through each command, made by emu198x-runtime-dragon 0.56.2. See its README.

use std::path::{Path, PathBuf};

use emu198x_runtime_dragon::{DragonRuntime, Model};
use emu198x_shell::{
    HostIo, MachineCore, MachineTime, MediaImage, MediaKind, MediaSet, NullAudioSink,
    NullFrameSink, NullTraceSink,
};
use format198x_dragon_data_dragon_disk::{DragonDiskImage, parse_vdk};

const GUEST: u16 = 0x2000;
const READ_BUFFER: u16 = 0x3000;
const WRITE_SOURCE: u16 = 0x3100;
const FINISHED: u16 = 0x3ffc;
const STATUSES: u16 = 0x3ffd;
const TRACK_SOURCE: u16 = 0x4000;
const TRACK_FILL: u8 = 0x6b;

#[rustfmt::skip]
const GUEST_CODE: &[u8] = &[
    0x1a, 0x50,             //        orcc #$50
    0x10, 0xce, 0x70, 0x00, //        lds  #$7000
    0x7f, 0xff, 0x48,       //        clr  $ff48      drive 1, double density
    0x7f, 0xff, 0x41,       //        clr  $ff41      track 0
    0x86, 0x01,             //        lda  #1
    0xb7, 0xff, 0x42,       //        sta  $ff42      sector 1
    0x8e, 0x30, 0x00,       //        ldx  #$3000
    0x86, 0x88,             //        lda  #$88
    0xb7, 0xff, 0x40,       //        sta  $ff40      Read Sector
    0xf6, 0xff, 0x40,       // read   ldb  $ff40
    0xc5, 0x02,             //        bitb #2         DRQ?
    0x27, 0x07,             //        beq  rend
    0xb6, 0xff, 0x43,       //        lda  $ff43
    0xa7, 0x80,             //        sta  ,x+
    0x20, 0xf2,             //        bra  read
    0xc5, 0x01,             // rend   bitb #1         busy?
    0x26, 0xee,             //        bne  read
    0xf7, 0x3f, 0xfd,       //        stb  $3ffd
    0x86, 0x02,             //        lda  #2
    0xb7, 0xff, 0x42,       //        sta  $ff42      sector 2
    0x8e, 0x31, 0x00,       //        ldx  #$3100
    0xa6, 0x80,             //        lda  ,x+
    0xc6, 0xa8,             //        ldb  #$a8
    0xf7, 0xff, 0x40,       //        stb  $ff40      Write Sector
    0xf6, 0xff, 0x40,       // write  ldb  $ff40
    0xc5, 0x02,             //        bitb #2
    0x27, 0x07,             //        beq  wend
    0xb7, 0xff, 0x43,       //        sta  $ff43
    0xa6, 0x80,             //        lda  ,x+
    0x20, 0xf2,             //        bra  write
    0xc5, 0x01,             // wend   bitb #1
    0x26, 0xee,             //        bne  write
    0xf7, 0x3f, 0xfe,       //        stb  $3ffe
    0x86, 0x01,             //        lda  #1
    0xb7, 0xff, 0x43,       //        sta  $ff43
    0x86, 0x10,             //        lda  #$10
    0xb7, 0xff, 0x40,       //        sta  $ff40      Seek track 1
    0xf6, 0xff, 0x40,       // seek   ldb  $ff40
    0xc5, 0x01,             //        bitb #1
    0x26, 0xf9,             //        bne  seek
    0x8e, 0x40, 0x00,       //        ldx  #$4000
    0xa6, 0x80,             //        lda  ,x+
    0xc6, 0xf0,             //        ldb  #$f0
    0xf7, 0xff, 0x40,       //        stb  $ff40      Write Track
    0xf6, 0xff, 0x40,       // track  ldb  $ff40
    0xc5, 0x02,             //        bitb #2
    0x27, 0x07,             //        beq  tend
    0xb7, 0xff, 0x43,       //        sta  $ff43
    0xa6, 0x80,             //        lda  ,x+
    0x20, 0xf2,             //        bra  track
    0xc5, 0x01,             // tend   bitb #1
    0x26, 0xee,             //        bne  track
    0xf7, 0x3f, 0xff,       //        stb  $3fff
    0x86, 0xaa,             //        lda  #$aa
    0xb7, 0x3f, 0xfc,       //        sta  $3ffc
    0x20, 0xfe,             // done   bra  done
];

fn sector_one() -> Vec<u8> {
    (0..=255u8).map(|n| n.wrapping_mul(7) ^ 0x35).collect()
}

fn written_sector() -> Vec<u8> {
    (0..=255u8).map(|n| n.wrapping_mul(11) ^ 0xc3).collect()
}

/// The data register writes that lay out a track as DSKINIT does, filled with
/// [`TRACK_FILL`]. The bytes after the last sector run past the index hole.
fn track_source() -> Vec<u8> {
    let mut raw = [
        vec![0x4e; 54],
        vec![0x00; 9],
        vec![0xf6; 3],
        vec![0xfc],
        vec![0x4e; 32],
    ]
    .concat();
    for slot in 0..18u8 {
        let sector = slot / 2 + 1 + if slot % 2 == 1 { 9 } else { 0 };
        raw.extend([0x00; 8]);
        raw.extend([0xf5, 0xf5, 0xf5, 0xfe, 1, 0, sector, 1, 0xf7]);
        raw.extend([0x4e; 22]);
        raw.extend([0x00; 12]);
        raw.extend([0xf5, 0xf5, 0xf5, 0xfb]);
        raw.extend([TRACK_FILL; 256]);
        raw.push(0xf7);
        raw.extend([0x4e; 24]);
    }
    raw.resize(6_300, 0x4e);
    raw
}

fn started() -> DragonRuntime {
    let rom =
        std::fs::read(data("../synthetic-firmware/dragon-32-prompt.rom")).expect("own firmware");
    let mut runtime = DragonRuntime::new(Model::Dragon32Pal, &rom).expect("own firmware");

    let mut sectors = vec![0x11; 2 * 18 * 256];
    sectors[..256].copy_from_slice(&sector_one());
    let disk = DragonDiskImage::from_parts(2, 1, 18, 256, sectors)
        .expect("own disk")
        .to_vdk_bytes()
        .expect("standard geometry");

    let mut memory = vec![0; 0x3a00];
    let mut place = |address: u16, bytes: &[u8]| {
        let start = usize::from(address - GUEST);
        memory[start..start + bytes.len()].copy_from_slice(bytes);
    };
    place(GUEST, GUEST_CODE);
    place(WRITE_SOURCE, &written_sector());
    place(TRACK_SOURCE, &track_source());
    let mut program = vec![0x55, 0x02, 0x20, 0x00, 0x3a, 0x00, 0x20, 0x00, 0xaa];
    program.extend(memory);

    let mut media = MediaSet::new();
    media.push(MediaImage::new("drive-1", MediaKind::Disk, &disk));
    media.push(MediaImage::new("program-1", MediaKind::Program, &program));
    runtime.load_media(&media).expect("own media");
    runtime
}

fn data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../test-data/dragon")
        .join(name)
}

fn run(runtime: &mut DragonRuntime, cycles: u64) {
    let target = MachineTime::new(runtime.time().get() + cycles);
    runtime
        .run_until(
            target,
            &mut HostIo {
                input_events: &[],
                frame_sink: &mut NullFrameSink,
                audio_sink: &mut NullAudioSink,
                trace_sink: &mut NullTraceSink,
            },
        )
        .expect("the guest runs");
}

fn finish(runtime: &mut DragonRuntime) {
    for _ in 0..400 {
        if runtime.machine().peek(FINISHED) == 0xaa {
            return;
        }
        run(runtime, 5_000);
    }
    panic!("the guest is stuck at ${:04x}", runtime.machine().pc());
}

fn assert_finished_whole(runtime: &DragonRuntime, what: &str) {
    let memory = |start: u16, length: u16| -> Vec<u8> {
        (start..start + length)
            .map(|address| runtime.machine().peek(address))
            .collect()
    };
    assert!(memory(READ_BUFFER, 256) == sector_one(), "{what}: sector 1");
    assert_eq!(memory(STATUSES, 3), [0, 0, 0], "{what}: final statuses");
    let vdk = runtime
        .export_drive_vdk(0)
        .expect("standard geometry")
        .expect("mounted disk");
    let disk = parse_vdk(&vdk).expect("exported disk");
    assert!(
        disk.sector(0, 0, 2) == Some(&written_sector()[..]),
        "{what}: sector 2"
    );
    for sector in 1..=18 {
        assert!(
            disk.sector(1, 0, sector) == Some(&[TRACK_FILL; 256][..]),
            "{what}: formatted sector {sector}"
        );
    }
}

#[test]
fn a_polling_guest_reads_writes_and_formats() {
    let mut runtime = started();
    finish(&mut runtime);
    assert_finished_whole(&runtime, "whole run");
}

/// A save anywhere in the guest's commands carries on exactly.
#[test]
fn a_save_during_a_disk_command_continues_identically() {
    let mut runtime = started();
    for point in 0..60 {
        // Half a turn, less a little, so the saves fall all over the commands.
        run(&mut runtime, 9_001);
        let saved = runtime.snapshot().expect("save");
        let mut restored = DragonRuntime::blank(Model::Dragon32Pal);
        restored.restore(&saved).expect("load");
        assert!(restored.snapshot().expect("save") == saved, "save {point}");
        run(&mut runtime, 1_000);
        run(&mut restored, 1_000);
        assert!(
            restored.snapshot().expect("save") == runtime.snapshot().expect("save"),
            "save {point} continues"
        );
    }
    finish(&mut runtime);
    assert_finished_whole(&runtime, "run with saves");
}

#[test]
fn older_saves_made_during_a_disk_command_finish_it() {
    for (name, address) in [
        ("read", READ_BUFFER),
        ("write", 0x3100),
        ("track", TRACK_SOURCE),
    ] {
        let saved = std::fs::read(data(&format!("disk-commands-v4/{name}.state")))
            .expect("save from 0.56.2");
        assert_eq!(saved[0], 4, "{name} is a version 4 save");
        let mut runtime = DragonRuntime::blank(Model::Dragon32Pal);
        runtime.restore(&saved).expect("older save loads");
        let x = runtime.machine().cpu().regs.x;
        assert!(
            x > address + 0x40,
            "{name} was caught partway: X is ${x:04x}"
        );
        assert_ne!(runtime.machine().peek(FINISHED), 0xaa);
        finish(&mut runtime);
        assert_finished_whole(&runtime, name);
    }
}

#[test]
#[ignore = "DIAGNOSTIC: writes saves partway through each command to EMU198X_DRAGON_DISK_CAPTURE"]
fn capture_saves_during_disk_commands() {
    let root = PathBuf::from(
        std::env::var_os("EMU198X_DRAGON_DISK_CAPTURE").expect("explicit output directory"),
    );
    let mut runtime = started();
    for (name, from, to) in [
        ("read", READ_BUFFER + 0x60, READ_BUFFER + 0xc0),
        ("write", WRITE_SOURCE + 0x60, WRITE_SOURCE + 0xc0),
        ("track", TRACK_SOURCE + 0x600, TRACK_SOURCE + 0xc00),
    ] {
        for _ in 0..200_000 {
            let x = runtime.machine().cpu().regs.x;
            if (from..to).contains(&x) {
                break;
            }
            run(&mut runtime, 50);
        }
        let x = runtime.machine().cpu().regs.x;
        assert!((from..to).contains(&x), "{name}: X is ${x:04x}");
        std::fs::write(
            root.join(format!("{name}.state")),
            runtime.snapshot().expect("save"),
        )
        .expect("write the save");
    }
}
