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

A firmware image that fills the display, a control image that spins
immediately without touching any hardware, and a prompt image that stands in
for BASIC as far as the headless harness looks.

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


def dragon_32_prompt() -> bytes:
    """Dragon 32, 16 KiB ROM at `$8000`: a stand-in for BASIC's prompt.

    The runtime decides the machine has booted when a text row reads `OK`,
    and the harness types its commands at that prompt. This image selects
    the `$0400` text screen (SAM F1) and alphanumeric mode (PIA1 port B),
    clears the screen, prints `OK` on the top row, then scans the keyboard
    with every column driven low. While any key is held it turns the
    cassette motor on (PIA1 CA2) and increments the bottom-right cell,
    `$05FF`, so a test can see that typed input reached the machine and
    that a tape plays. The joystick fire buttons share the row inputs, so
    they count as keys too.
    """
    code = bytes([
        0x1A, 0x50,              # orcc #$50     mask interrupts
        0xB7, 0xFF, 0xC9,        # sta $FFC9     SAM F1: text screen at $0400
        0x7F, 0xFF, 0x23,        # clr $FF23     PIA1 CRB: select DDRB
        0x86, 0xF8,              # lda #$F8
        0xB7, 0xFF, 0x22,        # sta $FF22     VDG mode lines are outputs
        0x86, 0x04,              # lda #$04
        0xB7, 0xFF, 0x23,        # sta $FF23     select port B
        0x7F, 0xFF, 0x22,        # clr $FF22     alphanumeric mode
        0x7F, 0xFF, 0x03,        # clr $FF03     PIA0 CRB: select DDRB
        0x86, 0xFF,              # lda #$FF
        0xB7, 0xFF, 0x02,        # sta $FF02     keyboard columns are outputs
        0x86, 0x04,              # lda #$04
        0xB7, 0xFF, 0x03,        # sta $FF03     select port B
        0x7F, 0xFF, 0x02,        # clr $FF02     drive every column low
        0x86, 0x04,              # lda #$04
        0xB7, 0xFF, 0x01,        # sta $FF01     PIA0 CRA: select port A
        0x86, 0x34,              # lda #$34
        0xB7, 0xFF, 0x21,        # sta $FF21     PIA1 CRA: cassette motor off
        0x8E, 0x04, 0x00,        # ldx #$0400
        0x86, 0x60,              # lda #$60      a space
        0xA7, 0x80,              # clear: sta ,x+
        0x8C, 0x06, 0x00,        #       cmpx #$0600
        0x26, 0xF9,              #       bne clear
        0xCC, 0x0F, 0x0B,        # ldd #"OK"     VDG codes for O and K
        0xFD, 0x04, 0x00,        # std $0400
        0xB6, 0xFF, 0x00,        # scan: lda $FF00   keyboard rows
        0x84, 0x7F,              #       anda #$7F   drop the comparator
        0x81, 0x7F,              #       cmpa #$7F
        0x27, 0xF7,              #       beq scan    no key held
        0x86, 0x3C,              # lda #$3C
        0xB7, 0xFF, 0x21,        # sta $FF21     cassette motor on
        0x7C, 0x05, 0xFF,        # inc $05FF
        0x20, 0xED,              # bra scan
    ])
    rom = bytearray(b"\xFF" * 0x4000)
    rom[:len(code)] = code
    rom[0x3FFE:0x4000] = bytes([0x80, 0x00])
    return bytes(rom)


# name -> builder.
IMAGES = {
    "dragon-32.rom": dragon_32,
    "dragon-32-control.rom": dragon_32_control,
    "dragon-32-prompt.rom": dragon_32_prompt,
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
