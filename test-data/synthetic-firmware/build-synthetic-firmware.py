#!/usr/bin/env python3
"""Build synthetic, fully-free firmware images that prove a machine boots.

Most machines here need their manufacturer's ROM to reach a prompt, and that
ROM cannot be copied to a public CI runner. So the claim that matters most —
"does this machine start at all" — is the one public CI can least often
check.

A synthetic firmware image answers a weaker but real version of it. Every
machine crate takes its ROM as bytes, so the ROM socket can hold code this
project wrote. That proves the reset vector is fetched, the ROM is readable
where the memory map says it is, the CPU executes, the video chip takes its
programming, and a frame reaches the framebuffer.

**It does not prove the manufacturer's firmware boots.** That is a different
and stronger claim, available only where the real ROM may be distributed —
the Sinclair and Amstrad line, which boots its own firmware in CI. The two
should be worded differently wherever they are reported.

## The Dragon 32 images

A firmware image that fills the display, and a control image that spins
immediately without touching any hardware.

`--check` rebuilds the images and compares them with the committed files
instead of writing, for CI.
"""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

HERE = Path(__file__).parent

def dragon_32() -> bytes:
    """Dragon 32, 16 KiB ROM at `$8000`, MC6809.

    Two things about this machine cost several attempts, and both are
    recorded here because neither is guessable from the outside.

    **The VDG is in a graphics mode at reset, not a text mode.** The SAM
    display base is `$0000` (real firmware moves it to `$0400`), and the mode
    selected by PIA1's port B needs 6144 bytes, not the 512 a 32x16 text
    screen would. Filling 512 bytes fills an eighth of the display and looks
    exactly like a broken renderer.

    **The fill loop needs time.** 6144 iterations of `sta ,x+` outruns ten
    frames, so a run that is too short leaves the screen part-filled — which
    also looks like a broken renderer. The test runs 200 frames; the fill
    completes by about 120.
    """
    code = bytes([
        0x1A, 0x50,              # orcc #$50     mask interrupts
        0x86, 0xFF,              # lda #$FF      every pixel set
        0x8E, 0x00, 0x00,        # ldx #$0000    SAM display base at reset
        0xA7, 0x80,              # loop: sta ,x+
        0x8C, 0x18, 0x00,        #       cmpx #$1800   6144 bytes
        0x26, 0xF9,              #       bne loop
        0x20, 0xFE,              # bra $
    ])
    rom = bytearray(b"\xFF" * 0x4000)
    rom[:len(code)] = code
    rom[0x3FFE:0x4000] = bytes([0x80, 0x00])   # 6809 reset vector is at $FFFE
    return bytes(rom)


def dragon_32_control() -> bytes:
    rom = bytearray(b"\xFF" * 0x4000)
    rom[:4] = bytes([0x1A, 0x50, 0x20, 0xFE])
    rom[0x3FFE:0x4000] = bytes([0x80, 0x00])
    return bytes(rom)


# name -> builder.
IMAGES = {
    "dragon-32.rom": dragon_32,
    "dragon-32-control.rom": dragon_32_control,
}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out-dir", type=Path, default=HERE)
    parser.add_argument(
        "--check",
        action="store_true",
        help="rebuild and compare with the committed images instead of writing",
    )
    args = parser.parse_args()

    drifted = []
    for name, builder in sorted(IMAGES.items()):
        path = args.out_dir / name
        image = builder()
        if args.check:
            current = path.read_bytes() if path.exists() else b""
            if current != image:
                drifted.append(name)
        else:
            path.write_bytes(image)
            print(f"wrote {path} ({len(image)} bytes)")

    if drifted:
        print(f"synthetic firmware images have drifted: {', '.join(drifted)}", file=sys.stderr)
        print(
            "Run `python3 test-data/synthetic-firmware/build-synthetic-firmware.py` and commit.",
            file=sys.stderr,
        )
        return 1
    if args.check:
        print(f"synthetic firmware images are current ({len(IMAGES)})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
