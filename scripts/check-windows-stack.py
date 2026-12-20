"""Check stack reserve and static allocations in a Windows x64 release EXE without a PDB."""

import argparse
import struct
from pathlib import Path

KIB = 1024
MIN_RESERVE = 8 * 1024 * KIB
# Descending UWOP_ALLOC_LARGE sizes above 512 KiB in the pre-fix 1.0.63
# CLI build. RVAs change on relink. Lower these ceilings as outliers disappear.
LIMITS = (1045160, 732920, 638160, 574080)


def inspect_stack(data):
    def read(fmt, offset):
        return struct.unpack_from("<" + fmt, data, offset)

    pe, = read("I", 60)
    signature, machine, count = read("4sHH", pe)
    optional = pe + 24
    if (signature, machine, read("H", optional)[0]) != (b"PE\0\0", 0x8664, 0x20B):
        raise ValueError("Expected a Windows AMD64 PE32+ executable")
    # PE32+ SizeOfStackReserve, distinct from the initial commit at offset 80.
    reserve, = read("Q", optional + 72)
    frames = []
    sections = optional + read("H", pe + 20)[0]
    ranges = [read("III", sections + 40 * i + 12) for i in range(count)]

    def offset(rva, size):
        for start, length, raw in ranges:
            if start <= rva and rva + size <= start + length:
                return raw + rva - start
        raise ValueError(f"Unmapped PE data at RVA {rva:#x}")

    # IMAGE_DIRECTORY_ENTRY_EXCEPTION contains 12-byte RUNTIME_FUNCTION entries.
    table, length = read("II", optional + 112 + 3 * 8)
    if not length or length % 12:
        raise ValueError("Missing or invalid exception directory")
    base = offset(table, length)
    for entry in range(base, base + length, 12):
        start, _, unwind = read("III", entry)
        header = offset(unwind, 4)
        if data[header] & 7 not in (1, 2):
            raise ValueError(f"Unsupported unwind version at RVA {unwind:#x}")
        slots = data[header + 2]
        cursor = offset(unwind, 4 + slots * 2) + 4
        end = cursor + slots * 2
        while cursor < end:
            code = data[cursor + 1]
            op, info = code & 15, code >> 4
            cursor += 2
            if op == 1:  # UWOP_ALLOC_LARGE, scaled u16 or unscaled u32
                if info > 1 or cursor + 2 + info * 2 > end:
                    raise ValueError(f"Invalid allocation at RVA {start:#x}")
                size = read("I", cursor)[0] if info else read("H", cursor)[0] * 8
                if size >= 64 * KIB:
                    frames.append((size, start))
                break
            # SAVE_NONVOL and SAVE_XMM128 have one extra slot, FAR forms two.
            if op in (4, 8):
                cursor += 2
            elif op in (5, 9):
                cursor += 4
    return reserve, sorted(frames, reverse=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    args = parser.parse_args()
    reserve, frames = inspect_stack(args.exe.read_bytes())
    print(f"SizeOfStackReserve: {reserve:,} bytes")
    failed = reserve < MIN_RESERVE
    if failed:
        print(f"::error::Windows stack reserve is {reserve:,} bytes, expected at least 8 MiB")
    large = [(size, rva) for size, rva in frames if size > 512 * KIB]
    review = sum(size >= 256 * KIB for size, _ in frames) - len(large)
    if frames:
        print(f"::warning::Static stack allocations: {len(frames) - review - len(large)} "
              f"at 64 to <256 KiB, {review} at 256 to 512 KiB, {len(large)} above 512 KiB")
    for rank, (size, rva) in enumerate(frames):
        if size < 256 * KIB:
            break
        limit = LIMITS[rank] if rank < len(LIMITS) else 512 * KIB
        print(f"#{rank + 1} RVA {rva:#010x}: {size:,} bytes")
        if size > limit:
            print(f"::error::Stack allocation #{rank + 1} exceeds {limit:,} bytes at RVA {rva:#x}")
            failed = True
    return int(failed)


if __name__ == "__main__":
    raise SystemExit(main())
