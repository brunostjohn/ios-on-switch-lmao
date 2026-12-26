#!/usr/bin/env python3
"""One device tree out of an Android DT table image (switchroot's nx-plat.dtimg), for bazel/pinned/firmware.

    dtimg.py list IMAGE                  every entry: index, id, rev, size
    dtimg.py extract IMAGE INDEX OUT     entry INDEX's DTB, checked to be one

switchroot's entries: 0 is Icosa (Switch v1), 3 is Aula (Switch OLED); `list` shows the id of each.
"""

import argparse
import struct
from pathlib import Path
from typing import NamedTuple

DT_TABLE_MAGIC = 0xD7B7AB1E
FDT_MAGIC = 0xD00DFEED
HEADER = struct.Struct('>8I')
ENTRY = struct.Struct('>4I4I')


class Entry(NamedTuple):
    offset: int
    size: int
    id: int
    rev: int


def entries(image: bytes) -> list[Entry]:
    if len(image) < HEADER.size:
        raise SystemExit('not a DT table image: too short')
    magic, total, header_size, entry_size, count, entries_offset, _, _ = HEADER.unpack_from(image)
    if magic != DT_TABLE_MAGIC or total > len(image) or header_size < HEADER.size or entry_size < ENTRY.size:
        raise SystemExit('not a DT table image')
    out = []
    for i in range(count):
        at = entries_offset + i * entry_size
        if at + ENTRY.size > total:
            raise SystemExit(f'entry {i} runs past the image')
        size, offset, id_, rev, *_ = ENTRY.unpack_from(image, at)
        if offset + size > total:
            raise SystemExit(f'entry {i} points past the image')
        out.append(Entry(offset, size, id_, rev))
    return out


def extract(image: bytes, index: int) -> bytes:
    table = entries(image)
    if not 0 <= index < len(table):
        raise SystemExit(f'no entry {index}: the image has {len(table)}')
    entry = table[index]
    dtb = image[entry.offset : entry.offset + entry.size]
    if len(dtb) < 8 or struct.unpack_from('>I', dtb)[0] != FDT_MAGIC:
        raise SystemExit(f'entry {index} is not a DTB')
    if struct.unpack_from('>I', dtb, 4)[0] != len(dtb):
        raise SystemExit(f'entry {index}: its totalsize is not its table size')
    return dtb


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest='command', required=True)
    commands.add_parser('list').add_argument('image', type=Path)
    extract_parser = commands.add_parser('extract')
    extract_parser.add_argument('image', type=Path)
    extract_parser.add_argument('index', type=int)
    extract_parser.add_argument('out', type=Path)
    args = parser.parse_args()
    image = args.image.read_bytes()
    if args.command == 'list':
        for i, entry in enumerate(entries(image)):
            print(f'{i}  id {entry.id:#x}  rev {entry.rev:#x}  {entry.size} bytes')
    else:
        args.out.write_bytes(extract(image, args.index))


if __name__ == '__main__':
    main()
