"""dtimg.py against a synthetic two-entry DT table image."""

import struct
import unittest

from dtimg import DT_TABLE_MAGIC, ENTRY, FDT_MAGIC, HEADER, entries, extract


def dtb(payload: bytes) -> bytes:
    return struct.pack('>II', FDT_MAGIC, 8 + len(payload)) + payload


def image(blobs: list[bytes]) -> bytes:
    offset = HEADER.size + ENTRY.size * len(blobs)
    table, data = b'', b''
    for i, blob in enumerate(blobs):
        table += ENTRY.pack(len(blob), offset + len(data), 0x100 + i, i, 0, 0, 0, 0)
        data += blob
    total = offset + len(data)
    return HEADER.pack(DT_TABLE_MAGIC, total, HEADER.size, ENTRY.size, len(blobs), HEADER.size, 2048, 0) + table + data


class DtImgTest(unittest.TestCase):
    def test_extracts_each_entry(self):
        blobs = [dtb(b'icosa'), dtb(b'aula!!')]
        img = image(blobs)
        self.assertEqual([e.id for e in entries(img)], [0x100, 0x101])
        self.assertEqual(extract(img, 0), blobs[0])
        self.assertEqual(extract(img, 1), blobs[1])

    def test_refuses_what_is_not_a_table_or_a_dtb(self):
        with self.assertRaises(SystemExit):
            entries(b'\0' * 64)
        with self.assertRaises(SystemExit):
            extract(image([dtb(b'x')]), 1)
        with self.assertRaises(SystemExit):
            extract(image([b'\0' * 16]), 0)


if __name__ == '__main__':
    unittest.main()
