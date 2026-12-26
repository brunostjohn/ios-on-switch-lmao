// SPDX-License-Identifier: BSD-2-Clause-Patent
// hekate's trained EMC table as its L4T launch leaves it (bootloader/l4t/l4t.c): minerva_prep_boot_l4t trims the
// table to 204, 408, 800 MHz and 1333 MHz up, trains every row, leaves the EMC at 800 MHz, and the launch copies the
// rows back to back to MTCTABLE_BASE (SECFW_BASE 0xFFE00000 + 512 KiB) for bl31. Each row is a Minerva emc_table_t
// (mtc_table.h, revision 7, 4928 bytes); the offsets below are checked against it in TegraMinervaCell.c.
//
// Pure functions over a copy of those bytes: the kernel reads the rows out of RAM the loader keeps from XNU
// (tools/package/loader_abi.py: 0xF0000000 up, or the full-RAM profile's secure-low-tail) and the host test feeds rows
// it builds.
#ifndef TEGRA_MINERVA_TABLE_H
#define TEGRA_MINERVA_TABLE_H

#include <stddef.h>
#include <stdint.h>

#define TEGRA_MINERVA_TABLE_PA     0xFFE80000ull
#define TEGRA_MINERVA_ROW_BYTES    4928u
#define TEGRA_MINERVA_MAX_ROWS     8u /* hekate's trimmed table: 5 rows, 6 with ram_oc */
#define TEGRA_MINERVA_REV          7u
#define TEGRA_MINERVA_OFF_REV      0u
#define TEGRA_MINERVA_OFF_RATE     64u
#define TEGRA_MINERVA_OFF_MIN_MV   68u
#define TEGRA_MINERVA_OFF_CLK_SRC  108u
#define TEGRA_MINERVA_OFF_TRAINED  120u
#define TEGRA_MINERVA_OFF_PERIODIC 124u

#ifdef __cplusplus
extern "C" {
#endif

struct tegra_minerva_row {
    uint32_t khz, min_mv, clk_src, trained, periodic;
};

static inline uint32_t tegra_minerva_le32(const uint8_t *p)
{
    return (uint32_t)p[0] | (uint32_t)p[1] << 8 | (uint32_t)p[2] << 16 | (uint32_t)p[3] << 24;
}

// The rows from the start of `table`: each revision 7, a rate between 200 and 3200 MHz above the row before it, and a
// clock source. The first row that is not ends the table. Returns how many.
static inline unsigned tegra_minerva_scan(const uint8_t *table, size_t bytes, struct tegra_minerva_row *rows,
                                          unsigned max)
{
    unsigned n = 0;
    uint32_t last = 0;

    while (n < max && (size_t)(n + 1) * TEGRA_MINERVA_ROW_BYTES <= bytes) {
        const uint8_t *row = table + (size_t)n * TEGRA_MINERVA_ROW_BYTES;
        const struct tegra_minerva_row r = {
            tegra_minerva_le32(row + TEGRA_MINERVA_OFF_RATE),     tegra_minerva_le32(row + TEGRA_MINERVA_OFF_MIN_MV),
            tegra_minerva_le32(row + TEGRA_MINERVA_OFF_CLK_SRC),  tegra_minerva_le32(row + TEGRA_MINERVA_OFF_TRAINED),
            tegra_minerva_le32(row + TEGRA_MINERVA_OFF_PERIODIC),
        };
        if (tegra_minerva_le32(row + TEGRA_MINERVA_OFF_REV) != TEGRA_MINERVA_REV || r.khz < 200000u ||
            r.khz > 3200000u || r.khz <= last || !r.clk_src)
            break;
        rows[n++] = r;
        last = r.khz;
    }
    return n;
}

// The row a clock reading belongs to: CLK_SOURCE_EMC's divider makes the CAR's rate land within 1% of the table's
// (800000 for 800 MHz, 1600000 for 1600 MHz), never exactly on a neighbour. -1 when no row is that close.
static inline int tegra_minerva_row_of(const struct tegra_minerva_row *rows, unsigned n, uint32_t khz)
{
    for (unsigned i = 0; i < n; i++) {
        const uint32_t d = rows[i].khz > khz ? rows[i].khz - khz : khz - rows[i].khz;
        if ((uint64_t)d * 100u <= rows[i].khz)
            return (int)i;
    }
    return -1;
}

// Why a switch from `from` to `to` (both rows of `rows`) may not run, or NULL: the destination must be trained (hekate
// trains every row it keeps; an untrained one means the table is not what its L4T launch left) and VDD_CORE must be at
// least the row's minimum (hekate leaves 1125 mV on the T210; 1600 MHz asks 887).
static inline const char *tegra_minerva_refusal(const struct tegra_minerva_row *rows, unsigned n, int from, int to,
                                                uint32_t core_mv)
{
    if (from < 0 || (unsigned)from >= n)
        return "the EMC's rate is not a row of hekate's table";
    if (to < 0 || (unsigned)to >= n)
        return "the rate asked is not a row of hekate's table";
    if (!rows[to].trained)
        return "hekate did not train that row";
    if (!core_mv || core_mv < rows[to].min_mv)
        return "VDD_CORE is below the row's minimum";
    return 0;
}

#ifdef __cplusplus
}
#endif

#endif
