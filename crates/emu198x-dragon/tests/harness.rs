//! The headless harness, driven end to end through the binary on
//! synthetic firmware, so it runs without any proprietary ROM.
//!
//! The firmware is the synthetic prompt image, which stands in for Dragon
//! BASIC only as far as the harness looks: it selects the `$0400` text
//! screen, prints `OK` on the top row (the runtime's boot signal) and then
//! scans the keyboard. While any key is held it turns the cassette motor
//! on and bumps the bottom-right screen cell, so a test can see that typed
//! input reached the machine.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use format198x_dragon_data_dragon_cas::{CasBlock, encode_cas};
use format198x_dragon_data_dragon_pak::{
    PcDragonPeripherals, PcDragonRegisters, PcDragonSnapshot, encode_pcdragon_snapshot,
};
use serde_json::Value;

const ROM_SIZE: usize = 0x4000;
/// The cell the synthetic firmware increments while a key is held.
const KEY_COUNTER: usize = 0x05FF;
/// A blank cell on the MC6847 text screen.
const SPACE: u8 = 0x60;

/// The prompt firmware, built by
/// `test-data/synthetic-firmware/build-synthetic-firmware.py`.
fn prompt_rom() -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../test-data/synthetic-firmware/dragon-32-prompt.rom");
    let rom = std::fs::read(&path).expect("synthetic prompt firmware");
    assert_eq!(rom.len(), ROM_SIZE);
    rom
}

/// A DragonDOS `.BIN` that fills the first text row with solid blocks.
fn visible_bin() -> Vec<u8> {
    let mut payload = vec![0x86, 0xBF]; // lda #$BF
    for addr in 0x0400_u16..0x0420 {
        let [hi, lo] = addr.to_be_bytes();
        payload.extend_from_slice(&[0xB7, hi, lo]); // sta addr
    }
    payload.extend_from_slice(&[0x20, 0xFE]); // bra *
    let len = u16::try_from(payload.len()).expect("payload fits");
    let [len_hi, len_lo] = len.to_be_bytes();
    let mut bytes = vec![0x55, 0x02, 0x28, 0x00, len_hi, len_lo, 0x28, 0x00, 0xAA];
    bytes.extend_from_slice(&payload);
    bytes
}

/// A PC-Dragon snapshot of a program at `$2000` that writes `H` to the
/// second text row, with the screen at `$0400` in text mode.
fn snapshot_pak() -> Vec<u8> {
    let mut ram = vec![0; 0x8000];
    ram[0x0400..0x0600].fill(SPACE);
    ram[0x2000..0x2007].copy_from_slice(&[0x86, 0x08, 0xB7, 0x04, 0x20, 0x20, 0xFE]);
    encode_pcdragon_snapshot(&PcDragonSnapshot {
        ram: ram.into_boxed_slice(),
        load_address: 0,
        registers: PcDragonRegisters {
            pc: 0x2000,
            x: 0,
            y: 0,
            u: 0,
            s: 0x7F00,
            dp: 0,
            b: 0,
            a: 0,
            cc: 0x50,
        },
        peripherals: Some(PcDragonPeripherals {
            ff02: 0x00,
            ff03: 0x04,
            ff22: 0x00,
        }),
        display_base: Some(0x0400),
    })
    .expect("snapshot encodes")
}

/// A short CAS tape: a namefile of `file_type` (0 BASIC, 1 data, 2 machine
/// code), one data block and the end-of-file block.
fn cas(name: &str, file_type: u8) -> Vec<u8> {
    let mut header = format!("{name:<8}").into_bytes();
    header.extend_from_slice(&[file_type, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
    encode_cas(&[
        CasBlock::new(0x00, header, 16),
        CasBlock::new(0x01, vec![0x80; 8], 16),
        CasBlock::new(0xFF, Vec::new(), 0),
    ])
    .expect("CAS encodes")
}

/// A blank single-sided 40-track VDK, with DragonDOS directory entries.
fn vdk(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut bytes = vec![0; 12 + 40 * 18 * 256];
    bytes[..3].copy_from_slice(&[b'd', b'k', 12]);
    bytes[8] = 40;
    bytes[9] = 1;
    for (index, (name, extension)) in entries.iter().enumerate() {
        let offset = 12 + index * 25;
        bytes[offset..offset + 8].copy_from_slice(format!("{name:<8}").as_bytes());
        bytes[offset + 8..offset + 11].copy_from_slice(extension.as_bytes());
        bytes[offset + 11] = 0x01;
    }
    bytes
}

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "dragon-harness-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("fixture directory");
        let fixture = Self(dir);
        fixture.write("dragon32.rom", &prompt_rom());
        fixture.write("dragon64-compat.rom", &prompt_rom());
        // The Dragon 64 refuses a 64-mode ROM identical to its other ROM.
        let mut mode_rom = prompt_rom();
        mode_rom[0x2000] = 0x64;
        fixture.write("dragon64.rom", &mode_rom);
        fixture
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn arg(&self, name: &str) -> String {
        self.path(name).display().to_string()
    }

    fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.path(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("fixture subdirectory");
        }
        std::fs::write(&path, bytes).expect("fixture file");
        path
    }

    fn run(&self, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_emu198x-dragon"));
        // No HOME and no installed ROMs: only the fixture's firmware. Keep
        // the coverage profile path so the launch is measured.
        command.env_clear();
        if let Some(profile) = std::env::var_os("LLVM_PROFILE_FILE") {
            command.env("LLVM_PROFILE_FILE", profile);
        }
        command.env("EMU198X_DRAGON_ROM_DIR", &self.0);
        command.current_dir(&self.0);
        command.args(args).output().expect("launch dragon")
    }

    /// Runs and expects success; returns stdout.
    fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(
            output.status.success(),
            "{args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).expect("UTF-8 stdout")
    }

    /// Runs and expects failure; returns stderr.
    fn fails(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(
            !output.status.success(),
            "{args:?} should fail; stdout: {}",
            String::from_utf8_lossy(&output.stdout)
        );
        String::from_utf8(output.stderr).expect("UTF-8 stderr")
    }

    /// One MCP session: each request on its own line, one response each.
    fn mcp(&self, args: &[&str], requests: &[Value]) -> Vec<Value> {
        let mut command = Command::new(env!("CARGO_BIN_EXE_emu198x-dragon"));
        command.env_clear();
        if let Some(profile) = std::env::var_os("LLVM_PROFILE_FILE") {
            command.env("LLVM_PROFILE_FILE", profile);
        }
        let mut child = command
            .env("EMU198X_DRAGON_ROM_DIR", &self.0)
            .current_dir(&self.0)
            .arg("--mcp")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("MCP");
        let mut stdin = child.stdin.take().expect("stdin");
        for request in requests {
            writeln!(stdin, "{request}").expect("request");
        }
        drop(stdin);
        let output = child.wait_with_output().expect("MCP output");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout)
            .expect("UTF-8")
            .lines()
            .map(|line| serde_json::from_str(line).expect("JSON-RPC response"))
            .collect()
    }

    fn json(&self, name: &str) -> Value {
        serde_json::from_slice(&std::fs::read(self.path(name)).expect("report"))
            .expect("JSON report")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn png_size(path: &Path) -> (u32, u32) {
    let file = std::fs::File::open(path).expect("PNG file");
    let reader = png::Decoder::new(std::io::BufReader::new(file))
        .read_info()
        .expect("PNG header");
    let info = reader.info();
    (info.width, info.height)
}

/// The text screen rows the harness prints between `|` marks.
fn screen_rows(stdout: &str) -> Vec<&str> {
    stdout
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix('|')?.strip_suffix('|'))
        .collect()
}

#[test]
fn direct_harness_reports_the_prompt_and_a_held_key() {
    let fixture = Fixture::new();
    let rom = fixture.arg("dragon32.rom");
    let held = fixture.ok(&[
        "--rom",
        &rom,
        "--cycles",
        "200000",
        "--press",
        "A",
        "--dump-text",
        "--trace-limit",
        "4",
        "--watch-fetch",
        "0x804F",
        "--watch-write",
        "0x05FF",
        "--dump-ram",
        "held.ram",
    ]);
    assert!(held.contains("dragon harness summary"), "{held}");
    assert!(held.contains("status: cycle-limit"), "{held}");
    assert!(held.contains("text screen base: $0400"), "{held}");
    assert_eq!(screen_rows(&held)[0].trim(), "OK");
    assert!(held.contains("pc=$804F opcode=$7C"), "{held}");
    assert!(held.contains("addr=$05FF"), "{held}");
    assert!(held.contains("write pia1 addr=$FF21 value=$3C"), "{held}");
    let ram = std::fs::read(fixture.path("held.ram")).expect("RAM dump");
    assert_eq!(ram.len(), 0x8000);
    assert_eq!(&ram[0x0400..0x0402], &[0x0F, 0x0B]);
    assert_ne!(ram[KEY_COUNTER], SPACE, "the held key reached the ROM");

    let idle = fixture.ok(&[
        "--rom",
        &rom,
        "--cycles",
        "200000",
        "--dump-ram",
        "idle.ram",
    ]);
    assert!(!idle.contains("value=$3C"), "no key, no motor: {idle}");
    let ram = std::fs::read(fixture.path("idle.ram")).expect("RAM dump");
    assert_eq!(ram[KEY_COUNTER], SPACE);
}

#[test]
fn direct_harness_holds_a_raw_matrix_key() {
    let fixture = Fixture::new();
    fixture.ok(&[
        "--rom",
        &fixture.arg("dragon32.rom"),
        "--cycles",
        "100000",
        "--press-matrix",
        "0,0",
        "--dump-ram",
        "matrix.ram",
    ]);
    let ram = std::fs::read(fixture.path("matrix.ram")).expect("RAM dump");
    assert_ne!(ram[KEY_COUNTER], SPACE);
}

#[test]
fn direct_harness_writes_text_and_screenshot_pngs() {
    let fixture = Fixture::new();
    let rom = fixture.arg("dragon32.rom");
    let stdout = fixture.ok(&[
        "--rom",
        &rom,
        "--cycles",
        "100000",
        "--dump-text-png",
        "text.png",
        "--screenshot",
        "beam.png",
    ]);
    assert!(stdout.contains("text png: "), "{stdout}");
    assert!(stdout.contains("screenshot: "), "{stdout}");
    assert!(stdout.contains("text framebuffer: "), "{stdout}");
    let text = png_size(&fixture.path("text.png"));
    let beam = png_size(&fixture.path("beam.png"));
    assert!(
        text.0 > 256 && text.1 > 192,
        "text PNG keeps its border: {text:?}"
    );
    assert!(beam.0 >= 256 && beam.1 >= 192, "{beam:?}");

    let stdout = fixture.ok(&[
        "--rom",
        &rom,
        "--cycles",
        "100000",
        "--screenshot",
        "zoomed.png",
        "--screenshot-format",
        "xroar-zoomed",
        "--screenshot-phase",
        "completed-frame",
        "--screenshot-source",
        "static",
    ]);
    assert!(stdout.contains("framebuffer master ticks: "), "{stdout}");
    assert_eq!(png_size(&fixture.path("zoomed.png")), (512, 384));
}

#[test]
fn direct_harness_loads_a_binary_program_after_the_prompt() {
    let fixture = Fixture::new();
    let program = visible_bin();
    fixture.write("visible.bin", &program);
    let stdout = fixture.ok(&[
        "--rom",
        &fixture.arg("dragon32.rom"),
        "--bin",
        &fixture.arg("visible.bin"),
        "--cycles",
        "50000",
        "--dump-ram",
        "bin.ram",
    ]);
    let ram = std::fs::read(fixture.path("bin.ram")).expect("RAM dump");
    assert_eq!(&ram[0x2800..0x2800 + program.len() - 9], &program[9..]);
    assert_eq!(&ram[0x009D..0x009F], &[0x28, 0x00], "EXEC address");
    let pc = stdout
        .lines()
        .find_map(|line| line.strip_prefix("pc: $"))
        .and_then(|pc| u16::from_str_radix(pc, 16).ok())
        .expect("pc line");
    assert!(
        (0x2800..0x2864).contains(&pc),
        "the program is running: pc ${pc:04X}"
    );
}

#[test]
fn direct_harness_resumes_a_snapshot() {
    let fixture = Fixture::new();
    fixture.write("game.pak", &snapshot_pak());
    let stdout = fixture.ok(&[
        "--rom",
        &fixture.arg("dragon32.rom"),
        "--snapshot",
        &fixture.arg("game.pak"),
        "--cycles",
        "20000",
        "--dump-text",
    ]);
    assert_eq!(screen_rows(&stdout)[1].trim(), "H");
    assert!(stdout.contains("pc=$2005 opcode=$20"), "{stdout}");
}

#[test]
fn direct_harness_exports_the_mounted_disk() {
    let fixture = Fixture::new();
    let disk = vdk(&[("GAME", "BIN")]);
    fixture.write("game.vdk", &disk);
    let stdout = fixture.ok(&[
        "--rom",
        &fixture.arg("dragon32.rom"),
        "--disk",
        &fixture.arg("game.vdk"),
        "--cycles",
        "1000",
        "--disk-output",
        "out.vdk",
    ]);
    assert!(stdout.contains("disk: "), "{stdout}");
    let exported = std::fs::read(fixture.path("out.vdk")).expect("exported VDK");
    let original = format198x_dragon_data_dragon_disk::parse_vdk(&disk).expect("VDK");
    let reparsed = format198x_dragon_data_dragon_disk::parse_vdk(&exported).expect("VDK");
    assert_eq!(reparsed.data(), original.data());

    let stderr = fixture.fails(&[
        "--rom",
        &fixture.arg("dragon32.rom"),
        "--cycles",
        "1000",
        "--disk-output",
        "none.vdk",
    ]);
    assert!(stderr.contains("no DragonDOS disk is mounted"), "{stderr}");
}

#[test]
fn direct_harness_accepts_a_cartridge_and_a_zipped_rom() {
    let fixture = Fixture::new();
    fixture.write("cart.rom", &[0x5A; 0x2000]);
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file("readme.txt", zip::write::SimpleFileOptions::default())
        .expect("zip entry");
    std::io::Write::write_all(&mut zip, b"not a ROM").expect("zip write");
    zip.start_file("d32.rom", zip::write::SimpleFileOptions::default())
        .expect("zip entry");
    std::io::Write::write_all(&mut zip, &prompt_rom()).expect("zip write");
    fixture.write("bios.zip", &zip.finish().expect("zip").into_inner());

    let stdout = fixture.ok(&[
        "--rom",
        &fixture.arg("bios.zip"),
        "--cart",
        &fixture.arg("cart.rom"),
        "--cycles",
        "100000",
        "--dump-text",
    ]);
    assert_eq!(screen_rows(&stdout)[0].trim(), "OK");
}

#[test]
fn direct_harness_rejects_bad_firmware_and_media() {
    let fixture = Fixture::new();
    let rom = fixture.arg("dragon32.rom");
    fixture.write("short.rom", &[0; 100]);
    fixture.write("empty.dgn", &[]);
    fixture.write("bad.bin", &[0x00, 0x01, 0x02]);
    fixture.write("bad.pak", &[0x01]);
    fixture.write("bad.vdk", b"not a disk");
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file("readme.txt", zip::write::SimpleFileOptions::default())
        .expect("zip entry");
    std::io::Write::write_all(&mut zip, b"no ROM here").expect("zip write");
    fixture.write("norom.zip", &zip.finish().expect("zip").into_inner());

    for (args, expected) in [
        (vec!["--rom", "missing.rom", "--cycles", "1"], "missing.rom"),
        (
            vec!["--rom", &fixture.arg("short.rom"), "--cycles", "1"],
            "short.rom",
        ),
        (
            vec!["--rom", &fixture.arg("norom.zip"), "--cycles", "1"],
            "norom.zip",
        ),
        (
            vec![
                "--rom",
                &rom,
                "--cart",
                &fixture.arg("empty.dgn"),
                "--cycles",
                "1",
            ],
            "failed to parse Dragon cartridge",
        ),
        (
            vec![
                "--rom",
                &rom,
                "--bin",
                &fixture.arg("bad.bin"),
                "--cycles",
                "1",
            ],
            "failed to parse Dragon binary program",
        ),
        (
            vec![
                "--rom",
                &rom,
                "--snapshot",
                &fixture.arg("bad.pak"),
                "--cycles",
                "1",
            ],
            "failed to parse Dragon snapshot",
        ),
        (
            vec![
                "--rom",
                &rom,
                "--disk",
                &fixture.arg("bad.vdk"),
                "--cycles",
                "1",
            ],
            "failed to parse Dragon disk",
        ),
        (
            vec!["--rom", &rom, "--disk", "missing.vdk", "--cycles", "1"],
            "failed to load Dragon disk",
        ),
        (
            vec!["--model", "dragon64", "--cycles", "1"],
            "low-level Dragon 32 harness",
        ),
        (
            vec!["--rom", &rom, "--xroar-snapshot-out", "out.sna"],
            "--xroar-snapshot-out requires --snapshot",
        ),
        (
            vec!["--rom", &rom, "--smoke-root", ".", "--bin-smoke-root", "."],
            "cannot be combined",
        ),
        (
            vec!["--rom", &rom, "--smoke-root", ".", "--xroar-bin", "xroar"],
            "--xroar-reference-dir is required with --xroar-bin",
        ),
        (
            vec![
                "--rom",
                &rom,
                "--smoke-root",
                ".",
                "--xroar-reference-dir",
                "refs",
            ],
            "--xroar-bin is required with --xroar-reference-dir",
        ),
        (
            vec!["--rom", &rom, "--smoke-root", "missing-dir"],
            "failed to read",
        ),
    ] {
        let stderr = fixture.fails(&args);
        assert!(stderr.contains(expected), "{args:?}: {stderr}");
    }
}

#[test]
fn bin_smoke_matrix_reports_each_program() {
    let fixture = Fixture::new();
    fixture.write("bins/a/visible.bin", &visible_bin());
    fixture.write("bins/b/second.BIN", &visible_bin());
    fixture.write("bins/broken.bin", &[0x55, 0x02]);
    fixture.write("bins/notes.txt", b"not a program");
    fixture.ok(&[
        "--rom",
        &fixture.arg("dragon32.rom"),
        "--bin-smoke-root",
        &fixture.arg("bins"),
        "--smoke-run-limit",
        "1",
        "--cycles",
        "20000",
        "--screenshot-phase",
        "completed-frame",
        "--smoke-screenshot-dir",
        "shots",
        "--smoke-report",
        "bins.json",
    ]);
    let report = fixture.json("bins.json");
    assert_eq!(report["program_count"], 3);
    assert_eq!(report["runtime_smokes"], 1);
    let rows = report["rows"].as_array().expect("rows");
    assert!(
        rows[0]["path"]
            .as_str()
            .expect("path")
            .ends_with("visible.bin")
    );
    assert_eq!(rows[0]["parse_status"], "ok");
    assert_eq!(rows[0]["load_address"], 0x2800);
    assert_eq!(rows[0]["exec_address"], 0x2800);
    assert_eq!(rows[0]["len"], 100);
    let runtime = &rows[0]["runtime"];
    assert_eq!(runtime["stop_reason"], "cycle-limit");
    assert_eq!(runtime["classification"], "running-visible");
    assert_eq!(runtime["screen_text"][0].as_str().map(str::len), Some(32));
    let shot = fixture.path(runtime["screenshot"].as_str().expect("screenshot"));
    assert!(shot.starts_with(fixture.path("shots")), "{shot:?}");
    assert!(png_size(&shot).0 > 0);
    assert_eq!(rows[1]["parse_status"], "ok");
    assert!(rows[1].get("runtime").is_none(), "past the run limit");
    assert_eq!(rows[2]["parse_status"], "parse-error");
    assert!(rows[2]["error"].is_string());
}

#[test]
fn bin_smoke_matrix_on_the_dragon64_uses_the_runtime() {
    let fixture = Fixture::new();
    fixture.write("bins/visible.bin", &visible_bin());
    let stdout = fixture.ok(&[
        "--model",
        "dragon64",
        "--bin-smoke-root",
        &fixture.arg("bins"),
        "--cycles",
        "20000",
        "--smoke-screenshot-dir",
        "shots",
        "--smoke-screenshot-format",
        "xroar-zoomed",
    ]);
    let report: Value = serde_json::from_str(&stdout).expect("JSON report");
    let runtime = &report["rows"][0]["runtime"];
    assert!(runtime.get("error").is_none(), "{runtime}");
    assert_eq!(runtime["stop_reason"], "reached-target");
    assert!(runtime["cycles"].as_u64().expect("cycles") >= 20000);
    let shot = fixture.path(runtime["screenshot"].as_str().expect("screenshot"));
    assert_eq!(png_size(&shot), (512, 384));
}

#[test]
fn snapshot_smoke_matrix_runs_snapshots_and_reports_a_missing_xroar() {
    let fixture = Fixture::new();
    fixture.write("paks/game.pak", &snapshot_pak());
    fixture.write("paks/short.pak", &[0x01]);
    let stdout = fixture.ok(&[
        "--rom",
        &fixture.arg("dragon32.rom"),
        "--snapshot-smoke-root",
        &fixture.arg("paks"),
        "--cycles",
        "20000",
        "--smoke-screenshot-dir",
        "shots",
        "--xroar-bin",
        &fixture.arg("no-such-xroar"),
        "--xroar-reference-dir",
        "refs",
    ]);
    let report: Value = serde_json::from_str(&stdout).expect("JSON report");
    assert_eq!(report["snapshot_count"], 2);
    assert_eq!(report["runtime_smokes"], 1);
    let rows = report["rows"].as_array().expect("rows");
    let runtime = &rows[0]["runtime"];
    assert_eq!(runtime["classification"], "running-visible");
    assert_eq!(runtime["load_address"], 0);
    assert_eq!(runtime["ram_len"], 0x8000);
    assert_eq!(runtime["screen_text"][1].as_str().map(str::trim), Some("H"));
    assert!(runtime["trace_signature"].is_object(), "{runtime}");
    let error = runtime["xroar_reference_error"]
        .as_str()
        .expect("XRoar error");
    assert!(error.contains("no-such-xroar"), "{error}");
    assert!(fixture.path("refs").is_dir());
    assert_eq!(rows[1]["parse_status"], "parse-error");
}

#[test]
fn snapshot_smoke_matrix_on_the_dragon64_uses_the_runtime() {
    let fixture = Fixture::new();
    fixture.write("paks/game.pak", &snapshot_pak());
    fixture.ok(&[
        "--model",
        "dragon64",
        "--snapshot-smoke-root",
        &fixture.arg("paks"),
        "--cycles",
        "20000",
        "--smoke-report",
        "paks.json",
    ]);
    let report = fixture.json("paks.json");
    let runtime = &report["rows"][0]["runtime"];
    assert!(runtime.get("error").is_none(), "{runtime}");
    assert_eq!(runtime["screen_text"][1].as_str().map(str::trim), Some("H"));
    assert_eq!(runtime["classification"], "running-visible");
}

#[test]
fn smoke_matrices_refuse_xroar_references_on_the_dragon64() {
    let fixture = Fixture::new();
    for root in ["--smoke-root", "--snapshot-smoke-root"] {
        let stderr = fixture.fails(&[
            "--model",
            "dragon64",
            root,
            ".",
            "--xroar-bin",
            "xroar",
            "--xroar-reference-dir",
            "refs",
        ]);
        assert!(
            stderr.contains("does not support XRoar references"),
            "{stderr}"
        );
    }
}

#[test]
fn disk_smoke_matrix_reports_disks_it_cannot_run() {
    let fixture = Fixture::new();
    fixture.write("disks/blank.vdk", &vdk(&[]));
    fixture.write("disks/junk.vdk", b"not a disk");
    fixture.ok(&[
        "--rom",
        &fixture.arg("dragon32.rom"),
        "--disk-smoke-root",
        &fixture.arg("disks"),
        "--smoke-report",
        "dir.json",
    ]);
    let report = fixture.json("dir.json");
    assert_eq!(report["disk_count"], 2);
    let rows = report["rows"].as_array().expect("rows");
    assert_eq!(rows[0]["parse_status"], "ok");
    assert_eq!(rows[0]["tracks"], 40);
    assert_eq!(rows[0]["sides"], 1);
    assert_eq!(rows[0]["directory_entries"], 0);
    let runtime = &rows[0]["runtime"];
    assert_eq!(runtime["classification"], "error");
    assert_eq!(runtime["command"], "DIR");
    assert!(
        runtime["error"]
            .as_str()
            .expect("error")
            .contains("requires --cart"),
        "{runtime}"
    );
    assert_eq!(rows[1]["parse_status"], "parse-error");

    fixture.ok(&[
        "--rom",
        &fixture.arg("dragon32.rom"),
        "--disk-smoke-root",
        &fixture.arg("disks/blank.vdk"),
        "--disk-smoke-launch",
        "--smoke-report",
        "launch.json",
    ]);
    let runtime = &fixture.json("launch.json")["rows"][0]["runtime"];
    assert_eq!(runtime["classification"], "no-launch-candidate");
    assert_eq!(runtime["command"], "AUTO");
}

#[test]
fn tape_smoke_matrix_loads_and_starts_a_tape() {
    let fixture = Fixture::new();
    fixture.write("tapes/game.cas", &cas("GAME", 0x00));
    fixture.write("tapes/data.cas", &cas("DATA", 0x01));
    fixture.write("tapes/noise.cas", &[0x12; 64]);
    let rom = fixture.arg("dragon32.rom");
    let tapes = fixture.arg("tapes");
    let mut args = vec![
        "--rom",
        &rom,
        "--smoke-root",
        &tapes,
        "--smoke-report",
        "tapes.json",
        "--smoke-screenshot-dir",
        "shots",
        "--smoke-screenshot-format",
        "xroar-zoomed",
        "--smoke-audio-dir",
        "audio",
        "--smoke-idle-after-start",
        "2",
        "--smoke-joystick",
        "1,fire,2",
        "--smoke-joystick-axis",
        "1,x,0.5,2",
        "--smoke-joystick-axis-sweep",
        "2,y,-1,1,2,1",
    ];
    #[cfg(unix)]
    let xroar = fake_xroar(&fixture);
    #[cfg(unix)]
    args.extend(["--xroar-bin", &xroar, "--xroar-reference-dir", "refs"]);
    fixture.ok(&args);
    let report = fixture.json("tapes.json");
    assert_eq!(report["tape_count"], 3);
    assert_eq!(report["runtime_smokes"], 1);
    assert_eq!(report["runtime_skipped"]["file type is not loadable"], 1);
    assert_eq!(report["runtime_skipped"]["tape could not be parsed"], 1);
    let rows = report["rows"].as_array().expect("rows");
    assert_eq!(rows[0]["header"]["name"], "DATA");
    assert_eq!(rows[0]["header"]["file_type"], "data");
    assert!(rows[0].get("runtime").is_none());
    assert_eq!(rows[2]["parse_status"], "parse-error");

    let game = &rows[1];
    assert_eq!(game["parse_status"], "ok");
    assert_eq!(game["blocks"], 3);
    assert_eq!(game["checksums_valid"], true);
    assert_eq!(game["header"]["file_type"], "basic");
    let runtime = &game["runtime"];
    assert!(runtime.get("error").is_none(), "{runtime}");
    assert_eq!(runtime["command"], "CLOAD");
    assert_eq!(runtime["load_result"], "ok");
    // The keys typed for CLOAD started the motor, and the tape played out.
    assert_eq!(runtime["tape_finished"], true);
    assert_eq!(runtime["tape_position_bits"], runtime["tape_length_bits"]);
    assert_eq!(runtime["start_command"], "RUN");
    // RUN's keys reached the ROM, which changed the screen.
    assert_eq!(runtime["start_result"], "visible-change");
    assert_eq!(runtime["classification"], "started-text-drawing");
    assert_eq!(
        runtime["screen_text"][0].as_str().map(str::trim),
        Some("OK")
    );
    assert_eq!(runtime["idle_after_start_frames"], 2);
    assert_eq!(runtime["joystick_steps"][0]["control"], "fire");
    assert_eq!(
        runtime["joystick_visible_change"], true,
        "fire is on the key rows"
    );
    let sweep = runtime["joystick_axis_sweep_results"]
        .as_array()
        .expect("sweep");
    assert_eq!(sweep.len(), 2);
    assert_eq!(sweep[0]["value"], -32768);
    assert_eq!(sweep[1]["value"], 32767);
    for key in [
        "load_screenshot",
        "start_screenshot",
        "idle_screenshot",
        "joystick_screenshot",
    ] {
        let path = fixture.path(runtime[key].as_str().expect(key));
        assert!(png_size(&path).0 > 0, "{key}");
    }
    for key in ["load_audio", "start_audio"] {
        let wav = std::fs::read(fixture.path(runtime[key].as_str().expect(key))).expect(key);
        assert_eq!(&wav[..4], b"RIFF", "{key}");
    }

    #[cfg(unix)]
    {
        // Without --xroar-motoroff the harness tries each candidate motor-off
        // and keeps the closest match to its own start screenshot.
        assert!(runtime.get("xroar_reference_error").is_none(), "{runtime}");
        let reference = fixture.path(
            runtime["xroar_reference_screenshot"]
                .as_str()
                .expect("XRoar reference"),
        );
        assert!(reference.starts_with(fixture.path("refs")), "{reference:?}");
        assert_eq!(png_size(&reference), (512, 384));
        assert!(
            runtime["xroar_reference_motoroff"]
                .as_u64()
                .expect("motoroff")
                > 0
        );
        let comparison = &runtime["xroar_reference_comparison"];
        assert_eq!(comparison["dimensions_match"], true, "{comparison}");
        assert_eq!(comparison["compared_pixels"], 512 * 384);
        let log = std::fs::read_to_string(fixture.path("xroar.log")).expect("XRoar log");
        assert!(log.contains("-machine dragon32"), "{log}");
        assert!(log.contains("-load-tape"), "{log}");
        assert!(log.contains("-type CLOAD"), "{log}");
        assert!(log.contains("-trap tape-motor-off"), "{log}");
    }
}

/// A stand-in for the patched XRoar the harness drives: it logs its
/// arguments and writes a blank 512x384 PNG wherever it is asked for a
/// screenshot, and junk wherever it is asked for a snapshot.
#[cfg(unix)]
fn fake_xroar(fixture: &Fixture) -> String {
    use std::os::unix::fs::PermissionsExt;

    let reference = fixture.path("reference.png");
    let file = std::fs::File::create(&reference).expect("reference PNG");
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), 512, 384);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("PNG header");
    writer
        .write_image_data(&vec![0; 512 * 384 * 4])
        .expect("PNG data");
    writer.finish().expect("PNG");

    let script = format!(
        "#!/bin/sh\n\
         echo \"$@\" >> '{log}'\n\
         while [ $# -gt 0 ]; do\n\
         \x20 case \"$1\" in\n\
         \x20   -trap-timeout-screenshot) /bin/cp '{png}' \"$2\" ;;\n\
         \x20   -trap-snap) echo 'not a snapshot' > \"$2\" ;;\n\
         \x20 esac\n\
         \x20 shift\n\
         done\n",
        log = fixture.path("xroar.log").display(),
        png = reference.display(),
    );
    let path = fixture.write("fake-xroar", script.as_bytes());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    path.display().to_string()
}

#[cfg(unix)]
#[test]
fn snapshot_smoke_reports_an_xroar_template_it_cannot_patch() {
    let fixture = Fixture::new();
    fixture.write("paks/game.pak", &snapshot_pak());
    let xroar = fake_xroar(&fixture);
    let stdout = fixture.ok(&[
        "--rom",
        &fixture.arg("dragon32.rom"),
        "--snapshot-smoke-root",
        &fixture.arg("paks"),
        "--cycles",
        "20000",
        "--xroar-bin",
        &xroar,
        "--xroar-reference-dir",
        "refs",
    ]);
    let report: Value = serde_json::from_str(&stdout).expect("JSON report");
    let runtime = &report["rows"][0]["runtime"];
    assert_eq!(runtime["classification"], "running-visible");
    let error = runtime["xroar_reference_error"]
        .as_str()
        .expect("XRoar error");
    assert!(error.contains("XRoar v2"), "{error}");
    let log = std::fs::read_to_string(fixture.path("xroar.log")).expect("XRoar log");
    assert!(log.contains("-trap immediate -trap-snap"), "{log}");

    let stderr = fixture.fails(&[
        "--rom",
        &fixture.arg("dragon32.rom"),
        "--snapshot",
        &fixture.arg("paks/game.pak"),
        "--xroar-bin",
        &xroar,
        "--xroar-snapshot-out",
        "out/game.sna",
    ]);
    assert!(stderr.contains("XRoar v2"), "{stderr}");
}

fn tool(id: u64, name: &str, arguments: Value) -> Value {
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {"name": name, "arguments": arguments},
    })
}

/// A tool call's text, and whether the server flagged it as an error.
fn tool_text(response: &Value) -> (&str, bool) {
    (
        response["result"]["content"][0]["text"]
            .as_str()
            .expect("tool text"),
        response["result"]["isError"] == true,
    )
}

fn tool_body(response: &Value) -> Value {
    let (text, error) = tool_text(response);
    assert!(!error, "{response}");
    serde_json::from_str(text).expect("tool body")
}

#[test]
fn mcp_mounts_every_medium_and_answers_every_query_path() {
    let fixture = Fixture::new();
    fixture.write("game.cas", &cas("GAME", 0x00));
    fixture.write("blank.vdk", &vdk(&[]));
    fixture.write("cart.rom", &[0x5A; 0x2000]);
    fixture.write("visible.bin", &visible_bin());

    let listed = fixture.mcp(&[], &[tool(1, "query_paths", serde_json::json!({}))]);
    let paths: Vec<String> = tool_body(&listed[0])["result"]["paths"]
        .as_array()
        .expect("paths")
        .iter()
        .map(|path| path.as_str().expect("path").to_owned())
        .collect();
    assert!(paths.iter().any(|path| path == "tape.length_bits"));

    let mut requests = vec![
        tool(
            1,
            "load_media",
            serde_json::json!({"slot": "tape-1", "kind": "tape", "path": fixture.arg("game.cas")}),
        ),
        tool(
            2,
            "load_media",
            serde_json::json!({"slot": "drive-1", "kind": "disk", "path": fixture.arg("blank.vdk"), "writable": true}),
        ),
        tool(
            3,
            "load_media",
            serde_json::json!({"slot": "cartridge-1", "kind": "cartridge", "path": fixture.arg("cart.rom")}),
        ),
        tool(
            4,
            "load_media",
            serde_json::json!({"slot": "program-1", "kind": "program", "path": fixture.arg("visible.bin")}),
        ),
        tool(5, "run_frames", serde_json::json!({"frames": 2})),
    ];
    let first_query = requests.len();
    for (index, path) in paths.iter().enumerate() {
        requests.push(tool(
            100 + index as u64,
            "query",
            serde_json::json!({"path": path}),
        ));
    }
    let responses = fixture.mcp(&[], &requests);
    for response in &responses[..first_query] {
        assert!(!tool_text(response).1, "{response}");
    }
    let mut values = std::collections::BTreeMap::new();
    for (path, response) in paths.iter().zip(&responses[first_query..]) {
        let body = tool_body(response);
        values.insert(path.as_str(), body["result"]["value"].clone());
    }
    assert_eq!(values["tape.blocks"], 3);
    assert_eq!(values["tape.checksums_valid"], true);
    assert_eq!(values["tape.header.name"], "GAME");
    assert_eq!(values["disk.drive1.inserted"], true);
    assert_eq!(values["disk.drive1.tracks"], 40);
    assert_eq!(values["disk.drive1.sides"], 1);
    assert_eq!(values["program.load_address"], 0x2800);
    assert_eq!(values["program.exec_address"], 0x2800);
    assert_eq!(values["machine.halted"], false);
}

#[test]
fn mcp_media_commands_report_what_they_cannot_do() {
    let fixture = Fixture::new();
    fixture.write("game.cas", &cas("GAME", 0x00));
    fixture.write("blank.vdk", &vdk(&[]));
    fixture.write("junk.cas", &[0x12; 16]);
    let responses = fixture.mcp(
        &["--tape", &fixture.arg("game.cas"), "--disk", &fixture.arg("blank.vdk")],
        &[
            tool(1, "media_transport", serde_json::json!({"slot": "tape-1", "transport": "stop"})),
            tool(2, "media_transport", serde_json::json!({"slot": "tape-1", "transport": "start"})),
            tool(3, "media_transport", serde_json::json!({"slot": "drive-1", "transport": "stop"})),
            tool(4, "export_media", serde_json::json!({"slot": "tape-1", "format": "cas", "path": fixture.arg("out.cas")})),
            tool(5, "export_media", serde_json::json!({"slot": "tape-1", "format": "wav", "path": fixture.arg("out.wav")})),
            tool(6, "export_media", serde_json::json!({"slot": "drive-1", "format": "vdk", "path": fixture.arg("out.vdk")})),
            tool(7, "load_media", serde_json::json!({"slot": "tape-2", "kind": "tape", "path": fixture.arg("game.cas")})),
            tool(8, "load_media", serde_json::json!({"slot": "tape-1", "kind": "tape", "path": fixture.arg("junk.cas")})),
            tool(9, "query", serde_json::json!({"path": "tape.header.name"})),
        ],
    );
    assert!(!tool_text(&responses[0]).1, "{}", responses[0]);
    assert!(!tool_text(&responses[1]).1, "{}", responses[1]);
    for (index, expected) in [
        (2, "drive-1"),
        (3, "no complete cassette recording"),
        (4, "cassette recordings export as cas"),
        (5, "drive-1"),
        (6, "tape-2"),
        (7, "tape-1"),
    ] {
        let (text, error) = tool_text(&responses[index]);
        assert!(error, "{}", responses[index]);
        assert!(text.contains(expected), "{text}");
    }
    assert!(!fixture.path("out.cas").exists());
    assert_eq!(
        tool_body(&responses[8])["result"]["value"],
        "GAME",
        "the bad tape left the mounted one"
    );
}

#[test]
fn mcp_state_survives_a_save_and_restore() {
    let fixture = Fixture::new();
    fixture.write("game.cas", &cas("GAME", 0x00));
    fixture.write("blank.vdk", &vdk(&[]));
    let responses = fixture.mcp(
        &[
            "--tape",
            &fixture.arg("game.cas"),
            "--disk",
            &fixture.arg("blank.vdk"),
        ],
        &[
            tool(1, "wait_for_boot", serde_json::json!({"max_frames": 5})),
            tool(
                2,
                "press_key",
                serde_json::json!({"key": "a", "hold_frames": 2}),
            ),
            tool(
                3,
                "memory_read",
                serde_json::json!({"addr": KEY_COUNTER, "len": 1}),
            ),
            tool(
                4,
                "save_snapshot",
                serde_json::json!({"path": fixture.arg("state.bin")}),
            ),
            tool(
                5,
                "press_key",
                serde_json::json!({"key": "b", "hold_frames": 2}),
            ),
            tool(
                6,
                "load_snapshot",
                serde_json::json!({"path": fixture.arg("state.bin")}),
            ),
            tool(
                7,
                "memory_read",
                serde_json::json!({"addr": KEY_COUNTER, "len": 1}),
            ),
            tool(8, "query", serde_json::json!({"path": "tape.blocks"})),
            tool(
                9,
                "query",
                serde_json::json!({"path": "disk.drive1.inserted"}),
            ),
            tool(10, "reset", serde_json::json!({"kind": "soft"})),
        ],
    );
    for response in &responses {
        assert!(!tool_text(response).1, "{response}");
    }
    let pressed = &tool_body(&responses[2])["bytes"];
    assert_ne!(
        pressed,
        &serde_json::json!([SPACE]),
        "the key reached the ROM"
    );
    assert_eq!(&tool_body(&responses[6])["bytes"], pressed, "restored");
    assert_eq!(tool_body(&responses[7])["result"]["value"], 3);
    assert_eq!(tool_body(&responses[8])["result"]["value"], true);
    assert_eq!(tool_body(&responses[9])["performed"], "soft");
}

/// Firmware whose first opcode is illegal, which halts the MC6809.
fn halting_rom() -> Vec<u8> {
    let mut rom = vec![0xFF; ROM_SIZE];
    rom[..2].copy_from_slice(&[0x10, 0x8D]);
    rom[ROM_SIZE - 2..].copy_from_slice(&[0x80, 0x00]);
    rom
}

#[test]
fn a_halted_cpu_is_reported_by_every_lane() {
    let fixture = Fixture::new();
    fixture.write("halt.rom", &halting_rom());
    fixture.write("dragon64-compat.rom", &halting_rom());
    fixture.write("bins/visible.bin", &visible_bin());
    fixture.write("tapes/game.cas", &cas("GAME", 0x02));

    let stdout = fixture.ok(&["--rom", &fixture.arg("halt.rom"), "--cycles", "1000"]);
    assert!(stdout.contains("status: cpu-halted"), "{stdout}");
    assert!(stdout.contains("pc=$8000 opcode=$10"), "{stdout}");

    let stdout = fixture.ok(&[
        "--model",
        "dragon64",
        "--bin-smoke-root",
        &fixture.arg("bins"),
    ]);
    let report: Value = serde_json::from_str(&stdout).expect("JSON report");
    let runtime = &report["rows"][0]["runtime"];
    assert_eq!(runtime["classification"], "error");
    assert_eq!(runtime["stop_reason"], "error");
    let error = runtime["error"].as_str().expect("error");
    assert!(
        error.contains("halted before direct program load"),
        "{error}"
    );

    fixture.ok(&[
        "--rom",
        &fixture.arg("halt.rom"),
        "--smoke-root",
        &fixture.arg("tapes"),
        "--smoke-report",
        "tapes.json",
    ]);
    let runtime = &fixture.json("tapes.json")["rows"][0]["runtime"];
    assert_eq!(runtime["command"], "CLOADM");
    assert_eq!(runtime["start_command"], "EXEC");
    assert_eq!(runtime["classification"], "error");
    assert_eq!(runtime["load_result"], "error");
    let error = runtime["error"].as_str().expect("error");
    assert!(error.contains("boot did not complete"), "{error}");
}

#[test]
fn a_screenshot_that_cannot_be_written_fails_its_row_only() {
    let fixture = Fixture::new();
    fixture.write("bins/visible.bin", &visible_bin());
    fixture.write("paks/game.pak", &snapshot_pak());
    // A directory where each screenshot file should go.
    std::fs::create_dir_all(fixture.path("shots/0000-visible.png")).expect("blocker");
    std::fs::create_dir_all(fixture.path("shots/0000-game.png")).expect("blocker");
    for (root, path) in [
        ("--bin-smoke-root", "bins"),
        ("--snapshot-smoke-root", "paks"),
    ] {
        let stdout = fixture.ok(&[
            "--rom",
            &fixture.arg("dragon32.rom"),
            root,
            &fixture.arg(path),
            "--cycles",
            "20000",
            "--smoke-screenshot-dir",
            "shots",
        ]);
        let report: Value = serde_json::from_str(&stdout).expect("JSON report");
        let runtime = &report["rows"][0]["runtime"];
        assert_eq!(runtime["classification"], "error", "{root}");
        assert_eq!(runtime["stop_reason"], "cycle-limit", "{root}");
        assert!(runtime.get("screenshot").is_none(), "{root}");
        let error = runtime["error"].as_str().expect("error");
        assert!(error.contains("0000-"), "{root}: {error}");
    }
}
