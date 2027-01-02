# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.54.4](https://github.com/emu198x/dragon/compare/emu198x-machine-dragon-64-v0.54.3...emu198x-machine-dragon-64-v0.54.4) - 2027-01-02

### Fixed

- give the Dragon 32 32 KiB of RAM, not 64 KiB
- ignore the SAM's page bit in the all-RAM map

## [0.54.3](https://github.com/emu198x/dragon/compare/emu198x-machine-dragon-64-v0.54.2...emu198x-machine-dragon-64-v0.54.3) - 2027-01-02

### Dependencies

- updated the following local packages: emu198x-common-dragon

## [0.54.2](https://github.com/emu198x/dragon/compare/emu198x-machine-dragon-64-v0.54.1...emu198x-machine-dragon-64-v0.54.2) - 2027-01-01

### Fixed

- ignore the SAM's page bit on a 32K Dragon

## [0.54.1](https://github.com/emu198x/dragon/compare/emu198x-machine-dragon-64-v0.54.0...emu198x-machine-dragon-64-v0.54.1) - 2027-01-01

### Dependencies

- updated the following local packages: emu198x-common-dragon

## [0.54.0](https://github.com/emu198x/dragon/compare/emu198x-machine-dragon-64-v0.53.6...emu198x-machine-dragon-64-v0.54.0) - 2026-12-24

### Added

- [**breaking**] end support for Intel Macs

## [0.53.6](https://github.com/emu198x/dragon/compare/emu198x-machine-dragon-64-v0.53.5...emu198x-machine-dragon-64-v0.53.6) - 2026-12-22

### Added

- recognise the Dragon's ROMs by checksum

## [0.53.5](https://github.com/emu198x/dragon/compare/emu198x-machine-dragon-64-v0.53.4...emu198x-machine-dragon-64-v0.53.5) - 2026-12-18

### Dependencies

- updated the following local packages: emu198x-common-dragon

## [0.53.4](https://github.com/emu198x/dragon/compare/emu198x-machine-dragon-64-v0.53.3...emu198x-machine-dragon-64-v0.53.4) - 2026-12-10

### Changed

- Uses `emu198x-common-dragon` 0.54.0, which takes its disk image type from
  `format198x-dragon-data-dragon-disk` 0.2.0. This crate's own API does not
  change.

## [0.53.3] - 2026-12-09

### Changed

- First release under the `emu198x-machine-dragon-64` name. Until now the crate was
  `machine-dragon-64`, versioned with the Emu198x suite and unpublished.
