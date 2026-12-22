//! The published dumps of the Dragon firmware, by chip, size and SHA-1.
//!
//! The names and checksums are those of MAME's ROM sets `dragon32`, `dragon64` and `tanodr64`. `emu198x-shell` finds
//! a chip by them whatever its file is called, on its own or in a set's zip.

use emu198x_shell::{DumpPart, KnownFirmware};

use crate::profiles::Model;

const D32_LOW: DumpPart = DumpPart::whole(
    "dragon_data_ltd_1-0.ic18",
    0x2000,
    "9fbba5128b8a53c65ee0586c10513a0a6fb05a7d",
);
const D32_HIGH: DumpPart = DumpPart::whole(
    "dragon_data_ltd_1-1.ic17",
    0x2000,
    "7088d75995cc2ec80a7eed9b9cc3d62f0f820a43",
);
const D64_COMPATIBLE: DumpPart = DumpPart::whole(
    "d64_1.rom",
    0x4000,
    "f119506eaa3b4b70b9aa0dd83761e8cbe043d042",
);
/// The compatible-mode ROM of the Tano Dragon 64 and the Dragon 200.
const TANO_COMPATIBLE: DumpPart = DumpPart::whole(
    "tano_1.ic18",
    0x4000,
    "1983b4fb398e3dd9668d424c666c5a0b3f1e2b69",
);
const D64_MODE: DumpPart = DumpPart::whole(
    "d64_2.rom",
    0x4000,
    "e3c8986bb1d44269c4587b04f1ca27a70b0aaa2e",
);

/// The Dragon 32's BASIC is in two 8 KiB chips.
const DRAGON_32: &[KnownFirmware] = &[KnownFirmware::new(
    Model::Dragon32Pal.firmware_id(),
    &[D32_LOW, D32_HIGH],
)];

const DRAGON_64: &[KnownFirmware] = &[
    KnownFirmware::new(Model::Dragon64Pal.firmware_id(), &[D64_COMPATIBLE]),
    KnownFirmware::new(Model::Dragon64Pal.firmware_id(), &[TANO_COMPATIBLE]),
    KnownFirmware::new("dragon64-basic-rom", &[D64_MODE]),
];

pub(crate) const fn known_firmware(model: Model) -> &'static [KnownFirmware] {
    match model {
        Model::Dragon32Pal => DRAGON_32,
        Model::Dragon64Pal => DRAGON_64,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_dump_is_for_an_image_its_model_takes() {
        for model in Model::ALL {
            let sources = model.firmware_sources();
            for entry in known_firmware(model) {
                assert!(
                    sources.iter().any(|source| source.id == entry.id),
                    "{model:?}: {}",
                    entry.id
                );
                assert_eq!(entry.image_size(), 0x4000, "{model:?}: {}", entry.id);
                for part in entry.parts {
                    assert!(part.offset + part.length <= part.size, "{}", part.chip);
                    assert_eq!(part.sha1.len(), 40, "{}", part.chip);
                }
            }
        }
    }
}
