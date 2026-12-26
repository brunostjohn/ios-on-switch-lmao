"""rail_icosa.c's GPU table, floor and trips against L4T's tegra210-dvfs.c excerpt and the pinned Icosa DTB.

Run as: icosa_gpu_table_test.py RAIL_ICOSA_C L4T_EXCERPT ICOSA_DTB
"""

import re
import struct
import sys
import unittest
from pathlib import Path


def dtb_nodes(blob: bytes) -> dict:
    """{path: {property: bytes}} of a flattened device tree."""
    _, _, struct_off, strings_off = struct.unpack_from('>IIII', blob)
    nodes, stack, at = {}, [], struct_off
    while True:
        (token,) = struct.unpack_from('>I', blob, at)
        at += 4
        if token == 1:
            end = blob.index(b'\0', at)
            stack.append(blob[at:end].decode())
            at = (end + 4) & ~3
            nodes['/' + '/'.join(stack[1:])] = {}
        elif token == 2:
            stack.pop()
        elif token == 3:
            length, name_off = struct.unpack_from('>II', blob, at)
            at += 8
            name = blob[strings_off + name_off : blob.index(b'\0', strings_off + name_off)].decode()
            nodes['/' + '/'.join(stack[1:])][name] = blob[at : at + length]
            at = (at + length + 3) & ~3
        elif token == 9:
            return nodes


def i32(value: bytes) -> int:
    return struct.unpack('>i', value[:4])[0]


class IcosaGpuTable(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rail = Path(sys.argv[1]).read_text()
        cls.l4t = Path(sys.argv[2]).read_text()
        cls.dt = dtb_nodes(Path(sys.argv[3]).read_bytes())

    def l4t_rows(self) -> list[tuple[int, ...]]:
        body = self.l4t[self.l4t.index('#define NA_FREQ_CVB_TABLE') :]
        rows = re.findall(r'\{\s*(\d+), \{ \}, \{\s*([-\d,\s]+?)\s*\}, \}', body)
        return [(int(khz), *(int(c) for c in coeffs.split(','))) for khz, coeffs in rows]

    def rail_rows(self) -> list[tuple[int, ...]]:
        body = self.rail[self.rail.index('gpu_t210_cvb[] = {') :]
        body = body[: body.index('};')]
        return [tuple(int(v) for v in row.split(',')) for row in re.findall(r'\{(-?\d+(?:,\s*-?\d+){6})\}', body)]

    def row_field(self, name: str) -> int:
        return int(re.search(rf'\.{name} = (\d+),', self.l4t).group(1))

    def test_rows_are_l4ts_up_to_the_rows_max_freq(self):
        l4t = [r for r in self.l4t_rows() if r[0] <= self.row_field('max_freq')]
        self.assertEqual(len(l4t), 12)
        self.assertEqual(self.rail_rows(), l4t)

    def test_floor_and_ceiling_fit_the_row(self):
        floor = int(re.search(r'#define GPU_UV_FLOOR (\d+)', self.rail).group(1))
        ceil = int(re.search(r'#define GPU_UV_CEIL (\d+)', self.rail).group(1))
        self.assertEqual(floor, self.row_field('pll_min_millivolts') * 1000)
        self.assertLessEqual(ceil, self.row_field('max_mv') * 1000)
        self.assertEqual((ceil - 606250) % 6250, 0, 'the ceiling is a MAX77621 step')
        floor_mv = i32(self.dt['/dvfs_rails/vdd-gpu-scaling-cdev@7']['nvidia,trips'][4:8])
        self.assertGreaterEqual(ceil, floor_mv * 1000, 'the ceiling covers the cold floor')

    def test_trips_are_the_dtbs(self):
        dt = [
            i32(self.dt[f'/thermal-zones/Tdiode_tegra/trips/gpu-scaling{i}']['temperature']) // 1000 for i in range(6)
        ]
        rail = [int(t) for t in re.search(r'gpu_t210_trips_c\[\] = \{([^}]*)\}', self.rail).group(1).split(',')]
        self.assertEqual(rail, dt)


if __name__ == '__main__':
    unittest.main(argv=sys.argv[:1])
