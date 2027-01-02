# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.67.6](https://github.com/emu198x/dragon/compare/emu198x-dragon-v0.67.5...emu198x-dragon-v0.67.6) - 2027-01-02

### Fixed

- give the Dragon 32 32 KiB of RAM, not 64 KiB
- ignore the SAM's page bit in the all-RAM map

## [0.67.5](https://github.com/emu198x/dragon/compare/emu198x-dragon-v0.67.4...emu198x-dragon-v0.67.5) - 2027-01-02

### Fixed

- run DragonDOS disks at their real speed
- save a Dragon partway through a disk command

## [0.67.4](https://github.com/emu198x/dragon/compare/emu198x-dragon-v0.67.3...emu198x-dragon-v0.67.4) - 2027-01-01

### Fixed

- ignore the SAM's page bit on a 32K Dragon

## [0.67.3](https://github.com/emu198x/dragon/compare/emu198x-dragon-v0.67.2...emu198x-dragon-v0.67.3) - 2027-01-01

### Fixed

- *(runtime)* start a new save version for the 6809's corrected bus timing
- start a loaded program after an opcode has hung the CPU

## [0.67.2](https://github.com/emu198x/dragon/compare/emu198x-dragon-v0.67.1...emu198x-dragon-v0.67.2) - 2026-12-29

### Added

- separate Emu198x from the machine's name in window titles

## [0.67.1](https://github.com/emu198x/dragon/compare/emu198x-dragon-v0.67.0...emu198x-dragon-v0.67.1) - 2026-12-24

### Added

- [**breaking**] end support for Intel Macs

## [0.67.0](https://github.com/emu198x/dragon/compare/emu198x-dragon-v0.66.3...emu198x-dragon-v0.67.0) - 2026-12-22

### Added

- [**breaking**] move the runtime to shell 0.45

## [0.66.3](https://github.com/emu198x/dragon/compare/emu198x-dragon-v0.66.2...emu198x-dragon-v0.66.3) - 2026-12-22

### Added

- recognise the Dragon's ROMs by checksum

## [0.66.2](https://github.com/emu198x/dragon/compare/emu198x-dragon-v0.66.1...emu198x-dragon-v0.66.2) - 2026-12-19

### Fixed

- let the window's tape autoload finish before typing RUN

## [0.66.1](https://github.com/emu198x/dragon/compare/emu198x-dragon-v0.66.0...emu198x-dragon-v0.66.1) - 2026-12-18

### Fixed

- judge joystick checks by what the screen shows while the stick is held
- type the next command only after a tape load has finished

## [0.66.0](https://github.com/emu198x/dragon/releases/tag/emu198x-dragon-v0.66.0) - 2026-12-18

### Changed

- The Dragon emulator now has its own releases, so a Dragon fix no longer waits
  for a release of all of Emu198x. `brew install emu198x/tap/emu198x-dragon`
  still installs it.

### Fixed

- A machine-code program loaded to run at once starts at its first
  instruction. If the CPU was part-way through an instruction when the program
  loaded, that instruction read the program's first byte as its own, and the
  program started a byte late.

Versions up to 0.65 were released with the rest of Emu198x. Their changes are in
[its changelog](https://github.com/emu198x/emu198x/blob/main/CHANGELOG.md).
