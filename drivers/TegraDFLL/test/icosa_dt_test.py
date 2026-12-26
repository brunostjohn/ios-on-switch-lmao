"""platform.c's Switch v1 DFLL node and VDD_CPU regulator against the pinned Icosa DTB (L4T's own values).

platform.c builds the DFLL's device tree node and the MAX77621 regulator by hand; this reads both back out of
bazel/pinned/firmware/icosa-sku0.dtb (switchroot nx-plat.dtimg entry 0) and checks every value that file states.
"""

import re
import struct
import sys
import unittest
from pathlib import Path

FDT_BEGIN_NODE, FDT_END_NODE, FDT_PROP, FDT_NOP, FDT_END = 1, 2, 3, 4, 9


def parse_dtb(blob: bytes) -> dict:
    """{path: {property: bytes}} of a flattened device tree."""
    magic, _, struct_off, strings_off = struct.unpack_from('>IIII', blob)
    if magic != 0xD00DFEED:
        raise ValueError('not a DTB')
    nodes, stack, at = {}, [], struct_off

    def string(off: int) -> str:
        end = blob.index(b'\0', strings_off + off)
        return blob[strings_off + off : end].decode()

    while True:
        (token,) = struct.unpack_from('>I', blob, at)
        at += 4
        if token == FDT_BEGIN_NODE:
            end = blob.index(b'\0', at)
            name = blob[at:end].decode()
            at = (end + 4) & ~3
            stack.append(name)
            nodes['/' + '/'.join(stack[1:])] = {}
        elif token == FDT_END_NODE:
            stack.pop()
        elif token == FDT_PROP:
            length, name_off = struct.unpack_from('>II', blob, at)
            at += 8
            nodes['/' + '/'.join(stack[1:])][string(name_off)] = blob[at : at + length]
            at = (at + length + 3) & ~3
        elif token == FDT_NOP:
            continue
        elif token == FDT_END:
            return nodes
        else:
            raise ValueError(f'bad FDT token {token}')


def u32(value: bytes) -> int:
    return struct.unpack('>I', value[:4])[0]


def strings(value: bytes) -> list[str]:
    return value.rstrip(b'\0').decode().split('\0')


def icosa_block(source: str, marker: str) -> str:
    """The `#if SWITCH_BOARD_ICOSA` branch that contains `marker`."""
    for match in re.finditer(r'#if SWITCH_BOARD_ICOSA\n(.*?)(?:#else|#endif)', source, re.S):
        if marker in match.group(1):
            return match.group(1)
    raise AssertionError(f'no SWITCH_BOARD_ICOSA branch holds {marker}')


def number(block: str, pattern: str) -> int:
    match = re.search(pattern, block)
    if not match:
        raise AssertionError(f'{pattern} not in the Icosa branch')
    return int(match.group(1), 0)


class IcosaDfllNode(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        dtb, platform = sys.argv[1], sys.argv[2]
        cls.dt = parse_dtb(Path(dtb).read_bytes())
        cls.source = Path(platform).read_text()
        cls.node = cls.dt['/clock@70110000']
        phandle = u32(cls.node['vdd-cpu-supply'])
        cls.pmic_path = next(
            p for p, props in cls.dt.items() if 'phandle' in props and u32(props['phandle']) == phandle
        )
        cls.pmic = cls.dt[cls.pmic_path]

    def test_the_node_is_the_t210_dfll(self):
        self.assertEqual(strings(self.node['compatible']), ['nvidia,tegra210-dfll'])
        self.assertEqual(strings(self.node['status']), ['okay'])
        block = icosa_block(self.source, 'dfll_compatible')
        self.assertIn('{"nvidia,tegra210-dfll"}', block)
        self.assertNotIn('nvidia,dfll-max-freq-khz', self.node)

    def test_every_loop_value_is_the_dtbs(self):
        icosa = icosa_block(self.source, 'v_align_step_uv')
        self.assertEqual(number(icosa, r'v_align_step_uv\[\] = \{(\d+)\}'), u32(self.node['nvidia,align-step-uv']))
        self.assertEqual(number(icosa, r'v_sample_rate\[\] = \{(\d+)\}'), u32(self.node['nvidia,sample-rate']))
        for prop, var in [
            ('nvidia,droop-ctrl', 'v_droop_ctrl'),
            ('nvidia,force-mode', 'v_force_mode'),
            ('nvidia,cf', 'v_cf'),
            ('nvidia,ci', 'v_ci'),
            ('nvidia,cg', 'v_cg'),
            ('nvidia,i2c-fs-rate', 'v_i2c_fs_rate'),
            ('nvidia,pmic-undershoot-gb', 'v_pmic_undershoot_gb'),
        ]:
            with self.subTest(prop=prop):
                self.assertEqual(number(self.source, var + r'\[\] = \{(0x[0-9a-f]+|\d+)\}'), u32(self.node[prop]))

    def test_vdd_cpu_is_the_max77621_at_0x1b(self):
        self.assertEqual(self.pmic_path, '/i2c@7000d000/max77621@1b')
        self.assertEqual(strings(self.pmic['compatible']), ['maxim,max77621'])
        self.assertEqual(u32(self.pmic['maxim,dvs-default-state']), 1, 'the DFLL writes VOUT_DVS only when DVS is high')
        icosa = icosa_block(self.source, 'VDD_CPU_ADDRESS')
        self.assertEqual(number(icosa, r'#define VDD_CPU_ADDRESS (0x[0-9A-Fa-f]+)'), u32(self.pmic['reg']))
        self.assertEqual(number(icosa, r'#define VDD_CPU_VSEL (0x[0-9A-Fa-f]+)'), 0x01)

    def test_the_regulator_is_l4ts_max77621(self):
        icosa = icosa_block(self.source, '.n_voltages = 0x80')
        # L4T max8973-regulator.c MAX8973_MIN_VOLATGE, _VOLATGE_STEP, _BUCK_N_VOLTAGE, MAX8973_VOUT_MASK
        self.assertEqual(number(icosa, r'\.min_uV = (\d+)'), 606250)
        self.assertEqual(number(icosa, r'\.uV_step = (\d+)'), 6250)
        self.assertEqual(number(icosa, r'\.vsel_mask = (0x[0-9a-f]+)'), 0x7F)
        self.assertEqual(number(icosa, r'\.constraint_min_uV = (\d+)'), u32(self.pmic['regulator-min-microvolt']))
        self.assertEqual(number(icosa, r'\.constraint_max_uV = (\d+)'), u32(self.pmic['regulator-max-microvolt']))


if __name__ == '__main__':
    unittest.main(argv=sys.argv[:1])
