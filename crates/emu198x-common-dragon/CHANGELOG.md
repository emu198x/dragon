# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.55.4](https://github.com/emu198x/dragon/compare/emu198x-common-dragon-v0.55.3...emu198x-common-dragon-v0.55.4) - 2027-01-02

### Fixed

- give the Dragon 32 32 KiB of RAM, not 64 KiB
- ignore the SAM's page bit in the all-RAM map

## [0.55.3](https://github.com/emu198x/dragon/compare/emu198x-common-dragon-v0.55.2...emu198x-common-dragon-v0.55.3) - 2027-01-02

### Fixed

- run DragonDOS disks at their real speed

## [0.55.2](https://github.com/emu198x/dragon/compare/emu198x-common-dragon-v0.55.1...emu198x-common-dragon-v0.55.2) - 2027-01-01

### Fixed

- ignore the SAM's page bit on a 32K Dragon

## [0.55.1](https://github.com/emu198x/dragon/compare/emu198x-common-dragon-v0.55.0...emu198x-common-dragon-v0.55.1) - 2027-01-01

### Fixed

- start a loaded program after an opcode has hung the CPU
- *(runtime)* start a new save version for the 6809's corrected bus timing

## [0.55.0](https://github.com/emu198x/dragon/compare/emu198x-common-dragon-v0.54.2...emu198x-common-dragon-v0.55.0) - 2026-12-24

### Added

- [**breaking**] end support for Intel Macs

## [0.54.2](https://github.com/emu198x/dragon/compare/emu198x-common-dragon-v0.54.1...emu198x-common-dragon-v0.54.2) - 2026-12-22

### Added

- recognise the Dragon's ROMs by checksum

## [0.54.1](https://github.com/emu198x/dragon/compare/emu198x-common-dragon-v0.54.0...emu198x-common-dragon-v0.54.1) - 2026-12-18

### Fixed

- start a loaded program at its first instruction

## [0.54.0](https://github.com/emu198x/dragon/compare/emu198x-common-dragon-v0.53.3...emu198x-common-dragon-v0.54.0) - 2026-12-10

### Changed

- **Breaking:** the disk image type in this crate's API,
  `DragonDiskImage`, now comes from `format198x-dragon-data-dragon-disk`
  0.2.0, so callers need that version too. Its `to_vdk_bytes` returns a
  `Result` and refuses a geometry a VDK file cannot record.

### Removed

- The Tandy CoCo hardware models: `DragonHardwareModel::CoCo` and `CoCo64k`,
  `MatrixKey::from_coco_key`, and the `CoCo1` and `CoCo2` board identities.
  They live on in `emu198x-common-tandy-coco`.

## [0.53.3] - 2026-12-09

### Changed

- First release under the `emu198x-common-dragon` name. Until now the crate was
  `common-dragon`, versioned with the Emu198x suite and unpublished.
