//! Decode the Dragon's motor-gated DAC waveform at the CAS export boundary.

use emu198x_common_dragon::{CassetteDacRun, CassetteRecording};
use format198x_dragon_data_dragon_cas::{CasBlockKind, LEADER_BYTE, encode_cas, parse_cas};

// Inside the Dragon, §8.4.4, describes one DAC sine cycle per bit, nominally
// 2400/1200 Hz. The stock ROM holds its DAC above the midpoint for 3,312
// or 6,336 SAM ticks. Byte and block housekeeping lengthens the low half.
const DAC_MIDPOINT: u8 = 0x80;

pub(crate) fn export_cas(recording: &CassetteRecording) -> Result<Vec<u8>, String> {
    if recording.is_active() {
        return Err("cassette recording is still active".into());
    }
    let mut blocks = Vec::new();
    let mut in_file = false;
    for window in recording.completed() {
        let bytes = decode_window(window)?;
        let image = parse_cas(&bytes).map_err(|error| error.to_string())?;
        if image.blocks.is_empty() {
            return Err("cassette signal does not contain a CAS block".into());
        }
        for block in image.blocks {
            if !block.checksum_valid {
                return Err("recorded CAS block has an invalid checksum".into());
            }
            match (in_file, block.kind) {
                (false, CasBlockKind::Header) if block.header.is_some() => in_file = true,
                (true, CasBlockKind::Data) => {}
                (true, CasBlockKind::EndOfFile) if block.data.is_empty() => in_file = false,
                _ => return Err("cassette recording has an unexpected CAS block".into()),
            }
            blocks.push(block);
        }
    }
    if blocks.is_empty() || in_file {
        return Err("no complete cassette recording".into());
    }
    encode_cas(&blocks).map_err(|error| error.to_string())
}

fn decode_window(window: &[CassetteDacRun]) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    let mut tick = 0u64;
    let mut rise = None;
    let mut high = window.first().is_some_and(|run| run.level >= DAC_MIDPOINT);
    let mut byte = 0u8;
    let mut bit_index = 0;
    for run in window {
        let next_high = run.level >= DAC_MIDPOINT;
        if next_high && !high {
            rise = Some(tick);
        } else if !next_high && let Some(start) = rise.take() {
            let bit = match tick - start {
                2_600..=4_200 => 1,
                5_200..=7_400 => 0,
                period => {
                    return Err(format!(
                        "cassette signal has an unsupported high pulse of {period} master ticks at byte {} bit {bit_index}",
                        bytes.len()
                    ));
                }
            };
            byte |= bit << bit_index;
            bit_index += 1;
            if bit_index == 8 {
                bytes.push(byte);
                byte = 0;
                bit_index = 0;
            }
        }
        high = next_high;
        tick = tick.saturating_add(run.ticks);
    }
    // An unfinished trailer may carry a partial leader byte.
    let trailer_mask = (1 << bit_index) - 1;
    if rise.is_some() || byte != LEADER_BYTE & trailer_mask {
        return Err("cassette signal ends in a partial byte".into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use format198x_dragon_data_dragon_cas::{CasBlock, parse_cas};

    const LOW: u8 = 0x00;
    const HIGH: u8 = 0xFC;
    /// The stock ROM's high half-cycles, in SAM master ticks.
    const ONE_TICKS: u64 = 3_312;
    const ZERO_TICKS: u64 = 6_336;

    /// The DAC runs the stock ROM would write for `bytes`, LSB first: each
    /// bit is a low half then a high half whose length gives the bit.
    fn waveform(bytes: &[u8]) -> Vec<CassetteDacRun> {
        let mut runs = Vec::new();
        for byte in bytes {
            for bit in 0..8 {
                runs.push(CassetteDacRun {
                    level: LOW,
                    ticks: 3_000,
                });
                runs.push(CassetteDacRun {
                    level: HIGH,
                    ticks: if byte >> bit & 1 == 1 {
                        ONE_TICKS
                    } else {
                        ZERO_TICKS
                    },
                });
            }
        }
        runs.push(CassetteDacRun {
            level: LOW,
            ticks: 3_000,
        });
        runs
    }

    fn recording(
        active: &[CassetteDacRun],
        completed: &[Vec<CassetteDacRun>],
    ) -> CassetteRecording {
        serde_json::from_value(serde_json::json!({
            "active": active,
            "completed": completed,
        }))
        .expect("recording")
    }

    fn header() -> CasBlock {
        let mut name = b"GAME    ".to_vec();
        name.extend_from_slice(&[0x02, 0, 0, 0x30, 0x00, 0x30, 0x00]);
        CasBlock::new(0x00, name, 4)
    }

    fn data() -> CasBlock {
        CasBlock::new(0x01, vec![0xA5, 0x5A, 0x00, 0xFF], 4)
    }

    fn end_of_file() -> CasBlock {
        CasBlock::new(0xFF, Vec::new(), 4)
    }

    fn signal(blocks: &[CasBlock]) -> Vec<CassetteDacRun> {
        waveform(&encode_cas(blocks).expect("CAS encodes"))
    }

    #[test]
    fn a_recorded_file_exports_as_the_blocks_that_were_written() {
        // The header in its own motor window, as CSAVE writes it.
        let recording = recording(
            &[],
            &[signal(&[header()]), signal(&[data(), end_of_file()])],
        );

        let exported = export_cas(&recording).expect("exports");

        let image = parse_cas(&exported).expect("exported CAS parses");
        let kinds: Vec<_> = image.blocks.iter().map(|block| block.kind).collect();
        assert_eq!(
            kinds,
            [
                CasBlockKind::Header,
                CasBlockKind::Data,
                CasBlockKind::EndOfFile
            ]
        );
        assert_eq!(image.first_header().map(|h| h.name.as_str()), Some("GAME"));
        assert_eq!(image.blocks[1].data, data().data);
        assert!(image.checksums_valid());
    }

    #[test]
    fn an_unfinished_or_unframed_recording_does_not_export() {
        let complete = signal(&[header(), data(), end_of_file()]);
        let bad_checksum = {
            let mut block = data();
            block.checksum ^= 0xFF;
            signal(&[header(), block, end_of_file()])
        };
        let mut long_pulse = complete.clone();
        long_pulse[1].ticks = 20_000;
        let mut partial = complete.clone();
        partial.extend_from_slice(&waveform(&[0x3C])[..6]);

        for (recording, expected) in [
            (
                recording(&complete[..2], std::slice::from_ref(&complete)),
                "cassette recording is still active",
            ),
            (recording(&[], &[]), "no complete cassette recording"),
            (
                recording(&[], &[signal(&[header()])]),
                "no complete cassette recording",
            ),
            (
                recording(&[], &[signal(&[data()])]),
                "cassette recording has an unexpected CAS block",
            ),
            (
                recording(&[], &[bad_checksum]),
                "recorded CAS block has an invalid checksum",
            ),
            (
                recording(&[], &[long_pulse]),
                "unsupported high pulse of 20000 master ticks at byte 0 bit 0",
            ),
            (
                recording(&[], &[partial]),
                "cassette signal ends in a partial byte",
            ),
            (
                recording(&[], &[waveform(&[LEADER_BYTE; 4])]),
                "cassette signal does not contain a CAS block",
            ),
        ] {
            let err = export_cas(&recording).expect_err("refused");
            assert!(err.contains(expected), "{err}");
        }
    }
}
