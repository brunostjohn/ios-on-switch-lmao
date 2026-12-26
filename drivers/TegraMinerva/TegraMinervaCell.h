// SPDX-License-Identifier: BSD-2-Clause-Patent
// hekate's Minerva cell (hekate/sys_sdrammtc.c) behind plain C, as hekate's bdk/mem/minerva.c drives it: one
// mtc_config_t over the trained table, minerva_entry with OP_SWITCH for a rate change, OP_PERIODIC_TRAIN every
// EMC_PERIODIC_TRAIN_MS (100 ms) at 1066 MHz and up, OP_TEMP_COMP for the DRAM's over-temperature refresh.
//
// The cell reads its registers with plain loads. Cortex-A57 erratum 832075 (kits/SwitchMMIO) needs a Device load kept
// apart from exclusives to Write-Back memory on the same core: the callers run every entry with interrupts masked
// (TegraMinerva.cpp), and the cell itself takes no lock and does no atomic.
#ifndef TEGRA_MINERVA_CELL_H
#define TEGRA_MINERVA_CELL_H

#ifdef __cplusplus
extern "C" {
#endif

// The cell's register bases (TMR, CAR, APB_MISC, FUSE, MC, EMC, EMC0, EMC1), mapped before any call.
extern volatile unsigned char *tegra_minerva_base[8];

// Hand the cell `rows` rows of the trained table at `table` (4928 bytes each, kept for the kernel's life: periodic
// training writes its results into the row) with the EMC at `from_khz`, a row's rate. 0, or -1 when no row has it.
int tegra_minerva_cell_setup(void *table, unsigned rows, unsigned from_khz);
// OP_SWITCH to the row of `to_khz`. 0 once the cell reports that row current, else -1 (the cell found no such row and
// changed nothing). Interrupts masked.
int tegra_minerva_cell_switch(unsigned to_khz);
// OP_PERIODIC_TRAIN at 1066 MHz and up (minerva_periodic_training); nothing below. Interrupts masked.
void tegra_minerva_cell_periodic(void);
// OP_TEMP_COMP: MR4's temperature, the refresh doubled or quadrupled above 85 C. Interrupts masked.
void tegra_minerva_cell_temp(void);
// The rate the cell holds current, kHz; 0 before setup.
unsigned tegra_minerva_cell_rate(void);

#ifdef __cplusplus
}
#endif

#endif
