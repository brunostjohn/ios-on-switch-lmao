// SPDX-License-Identifier: BSD-2-Clause-Patent
// The Switch v1's DRAM clock from the CPU: hekate trains every EMC rate it keeps for its L4T launch, leaves the EMC at
// 800 MHz and the trained table in RAM (TegraMinervaTable.h); this switches to another of its rows with hekate's own
// Minerva cell (hekate/, run on the CPU), then keeps the row's periodic training going as hekate's GUI does
// (EMC_PERIODIC_TRAIN_MS, 100 ms) and its over-temperature refresh (EMC_TEMP_COMP_MS, 1 s).
//
// T210 only (the T210B01 runs its EMC through the BPMP firmware: drivers/TegraBPMP). Thread context; the callers
// serialize every call (SwitchEMC's work loop).
#ifndef TEGRA_MINERVA_H
#define TEGRA_MINERVA_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

// Read hekate's table and switch the EMC from `now_khz` (CLK_SOURCE_EMC's rate) to the row nearest `want_khz` at or
// below it. 0 with the EMC at that row; else a negative errno with the reason in `why` and the EMC as it was (every
// refusal comes before the cell runs). `rows` (may be NULL) receives the table's rates, comma separated.
int tegra_minerva_switch(uint32_t now_khz, uint32_t want_khz, char *why, size_t len, char *rows, size_t rows_len);
// The rate the cell holds current (kHz), 0 when tegra_minerva_switch never ran or failed.
uint32_t tegra_minerva_rate(void);
// Every 100 ms while tegra_minerva_rate() is 1066 MHz or more: the row's periodic training. Every tenth call also
// the over-temperature refresh.
void tegra_minerva_tick(void);

#ifdef __cplusplus
}
#endif

#endif
