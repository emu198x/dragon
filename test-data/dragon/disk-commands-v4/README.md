# Saves made during a disk command

Version 4 saves from `emu198x-runtime-dragon` 0.56.2, whose disk ran one byte
every 32 CPU cycles with no search or gaps. Each was caught partway through a
command, to prove that later versions finish it. The firmware, the guest and the
disk are project-written.

`crates/emu198x-runtime-dragon/tests/disk_commands.rs` holds the guest and the
ignored capture helper, which I ran against 0.56.2's source. It writes to the
directory named by `EMU198X_DRAGON_DISK_CAPTURE`.

- `read.state`: Read Sector, 96 to 192 bytes in.
- `write.state`: Write Sector, 96 to 192 bytes in.
- `track.state`: Write Track, 1,536 to 3,072 bytes in.

- `read.state`: SHA-256 `01abcbb0ec8f17bc5eb291196cbd36ac1357a86c7d2483ee78ead56a69642f73`
- `track.state`: SHA-256 `055028c2c99bfc4814fa210b73cd70bd5b7e29dcd2d8a382a112cfa5be37acb8`
- `write.state`: SHA-256 `26abc7e2bb6406c1f81d232a418d6da1b8c7749aa669d997443e2c96b1b1443d`
