"""Checks that the 64-bit native code of an APK or AAB supports 16 KB memory pages.

Google Play refuses the app otherwise, and the published Termux AAR is only aligned on 4 KB: this makes
sure that our own build of libtermux.so is the one which is packaged.

Usage:  python android/check_page_size.py <file.apk|file.aab>...
"""

import struct
import sys
import zipfile

PAGE_SIZE = 16 * 1024
PT_LOAD = 1
EXPECTED = {"librsnake.so", "libtermux.so"}


def load_alignments(elf):
    """Alignment of each loadable segment of a little-endian ELF64 file."""
    (table,) = struct.unpack_from("<Q", elf, 32)
    entry_size, count = struct.unpack_from("<HH", elf, 54)
    for entry in range(table, table + entry_size * count, entry_size):
        if struct.unpack_from("<I", elf, entry)[0] == PT_LOAD:
            yield struct.unpack_from("<Q", elf, entry + 48)[0]


def check(path):
    valid, found = True, set()
    with zipfile.ZipFile(path) as package:
        for name in package.namelist():
            abi, _, library = name.rpartition("/")
            if not library.endswith(".so") or not abi.endswith(("/arm64-v8a", "/x86_64")):
                continue
            found.add(library)
            alignment = min(load_alignments(package.read(name)))
            aligned = alignment >= PAGE_SIZE
            valid &= aligned
            print(f"{'ok ' if aligned else 'BAD'} {alignment:>6}  {path}: {name}")
    if missing := EXPECTED - found:
        print(f"BAD missing in {path}: {', '.join(sorted(missing))}")
    return valid and not missing


if __name__ == "__main__":
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    sys.exit(0 if all([check(path) for path in sys.argv[1:]]) else 1)
