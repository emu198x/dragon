# dragon

The Dragon family: shared Dragon wiring, the Dragon 32 and 64 boards, and the headless runtime.

| Crate | Registry |
|---|---|
| [`emu198x-common-dragon`](crates/emu198x-common-dragon) | [crates.io](https://crates.io/crates/emu198x-common-dragon) |
| [`emu198x-machine-dragon-32`](crates/emu198x-machine-dragon-32) | [crates.io](https://crates.io/crates/emu198x-machine-dragon-32) |
| [`emu198x-machine-dragon-64`](crates/emu198x-machine-dragon-64) | [crates.io](https://crates.io/crates/emu198x-machine-dragon-64) |
| [`emu198x-runtime-dragon`](crates/emu198x-runtime-dragon) | [crates.io](https://crates.io/crates/emu198x-runtime-dragon) |

Part of [Emu198x](https://github.com/emu198x/emu198x), a family of
cycle-accurate retro-computing emulators. Used by the Emu198x Dragon binary and the browser fleet.

Each crate is versioned on its own and bumps only when it changes. Releases go
through release-plz: merging its release pull request tags the crate and
publishes it.

Licensed GPL-2.0-or-later.
