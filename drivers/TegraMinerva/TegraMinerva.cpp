// SPDX-License-Identifier: BSD-2-Clause-Patent
// TegraMinerva.h on the kernel: the mappings the cell needs, a copy of hekate's table, the checks before a switch, and
// every cell entry with interrupts masked (TegraMinervaCell.h).
#include <IOKit/IOLib.h>
#include <machine/machine_routines.h>
#include "../TegraI2C/TegraI2C.h"
#include "../../kits/SwitchMMIO/SwitchMMIOKernel.h"
#include "TegraMinerva.h"
#include "TegraMinervaCell.h"
#include "TegraMinervaTable.h"

namespace {
// hekate mtc.h's bases (TMR, CAR, APB_MISC, FUSE, MC, EMC, EMC0, EMC1), page-aligned: FUSE's 0x7000F800 is
// 0x800 into its page.
constexpr uint64_t kBasePA[8] = {0x60005000, 0x60006000, 0x70000000, 0x7000F000,
                                 0x70019000, 0x7001B000, 0x7001E000, 0x7001F000};
constexpr uint32_t kBaseIn[8] = {0, 0, 0, 0x800, 0, 0, 0, 0};
constexpr unsigned kPmicBus = 5;
constexpr uint8_t kMax77620 = 0x3c, kMax77620Sd0 = 0x16;  // VDD_CORE: 600 mV + 12.5 mV a code (TegraBPMP.c)

alignas(64) uint8_t gTable[TEGRA_MINERVA_MAX_ROWS * TEGRA_MINERVA_ROW_BYTES];
tegra_minerva_row gRows[TEGRA_MINERVA_MAX_ROWS];
unsigned gCount = 0, gTicks = 0;
bool gMapped = false;

bool mapBases()
{
    if (gMapped)
        return true;
    for (unsigned i = 0; i < 8; i++) {
        volatile uint8_t *page = switch_mmio_map(kBasePA[i], 0x1000);
        if (!page)
            return false;
        tegra_minerva_base[i] = page + kBaseIn[i];
    }
    gMapped = true;
    return true;
}

// Word by word out of the Device mapping (no memcpy: it may use unaligned or zeroing stores Device memory refuses).
bool copyTable()
{
    const auto *src = reinterpret_cast<const volatile uint32_t *>(
        ml_io_map(static_cast<uintptr_t>(TEGRA_MINERVA_TABLE_PA), sizeof(gTable)));
    if (!src)
        return false;
    auto *dst = reinterpret_cast<uint32_t *>(gTable);
    for (size_t i = 0; i < sizeof(gTable) / 4; i++)
        dst[i] = switch_mmio_read32(reinterpret_cast<const volatile uint8_t *>(src), static_cast<uint32_t>(i * 4));
    gCount = tegra_minerva_scan(gTable, sizeof(gTable), gRows, TEGRA_MINERVA_MAX_ROWS);
    return true;
}

uint32_t coreMv()
{
    uint8_t sd0 = 0;
    if (tegra_i2c_init(kPmicBus) || tegra_i2c_read(kPmicBus, kMax77620, kMax77620Sd0, &sd0, 1))
        return 0;
    return 600u + (sd0 & 0x7fu) * 25u / 2u;
}

int fail(char *why, size_t len, int err, const char *what)
{
    if (why && len)
        snprintf(why, len, "%s", what);
    return err;
}
}  // namespace

extern "C" int tegra_minerva_switch(uint32_t now_khz, uint32_t want_khz, char *why, size_t len, char *rows,
                                    size_t rows_len)
{
    if (!mapBases())
        return fail(why, len, -12, "no mapping for the EMC, MC, CAR or timer");
    if ((switch_mmio_read32(tegra_minerva_base[5], 0x104) & 3) != 1)  // EMC_FBIO_CFG5 DRAM_TYPE: LPDDR4
        return fail(why, len, -19, "the DRAM is not LPDDR4");
    if (!copyTable())
        return fail(why, len, -12, "no mapping for hekate's table at 0xFFE80000");
    if (rows && rows_len) {
        size_t n = 0;
        rows[0] = 0;
        for (unsigned i = 0; i < gCount && n < rows_len; i++)
            n += static_cast<size_t>(snprintf(rows + n, rows_len - n, i ? ",%u%s" : "%u%s", gRows[i].khz / 1000u,
                                              gRows[i].trained ? "" : "?"));
    }
    if (!gCount)
        return fail(why, len, -2, "no trained table at 0xFFE80000 (hekate's L4T launch leaves one there)");
    const int from = tegra_minerva_row_of(gRows, gCount, now_khz);
    int to = -1;
    for (unsigned i = 0; i < gCount; i++)
        if (gRows[i].khz <= want_khz)
            to = static_cast<int>(i);
    const uint32_t mv = coreMv();
    if (const char *no = tegra_minerva_refusal(gRows, gCount, from, to, mv)) {
        if (why && len)
            snprintf(why, len, "%s (EMC %u kHz, asked %u kHz, VDD_CORE %u mV)", no, now_khz, want_khz, mv);
        return -22;
    }
    if (from == to)
        return 0;
    if (tegra_minerva_cell_setup(gTable, gCount, gRows[from].khz))
        return fail(why, len, -22, "the cell found no row for the EMC's rate");
    const boolean_t was = ml_set_interrupts_enabled(FALSE);
    const int err = tegra_minerva_cell_switch(gRows[to].khz);
    ml_set_interrupts_enabled(was);
    if (err)
        return fail(why, len, -5, "the cell did not switch");
    gTicks = 0;
    return 0;
}

extern "C" uint32_t tegra_minerva_rate(void)
{
    return tegra_minerva_cell_rate();
}

extern "C" void tegra_minerva_tick(void)
{
    const boolean_t was = ml_set_interrupts_enabled(FALSE);
    tegra_minerva_cell_periodic();
    if (++gTicks % 10u == 0)
        tegra_minerva_cell_temp();
    ml_set_interrupts_enabled(was);
}
