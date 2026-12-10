# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.54.0](https://github.com/emu198x/dragon/compare/emu198x-common-dragon-v0.53.3...emu198x-common-dragon-v0.54.0) - 2026-12-10

### Fixed

- *(runtime)* [**breaking**] report a Dragon disk that a VDK file cannot hold

### Removed

- The Tandy CoCo hardware models: `DragonHardwareModel::CoCo` and `CoCo64k`,
  `MatrixKey::from_coco_key`, and the `CoCo1` and `CoCo2` board identities.
  They live on in `emu198x-common-tandy-coco`.

### Changed

- First release under the `emu198x-common-dragon` name. Until now the crate was
  `common-dragon`, versioned with the Emu198x suite and unpublished.
