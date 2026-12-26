// SPDX-License-Identifier: GPL-2.0
// The one unit outside hekate/ that speaks the cell's types (it includes hekate's GPL-2.0 mtc.h): the mtc_config_t
// hekate's bdk/mem/minerva.c keeps, here over the table hekate trained for its L4T launch.
#include "TegraMinervaCell.h"
#include "TegraMinervaTable.h"
#undef NULL /* stddef.h's, through TegraMinervaTable.h; hekate's types.h defines its own */
#include "mtc.h"
#include <module.h>

_Static_assert(sizeof(emc_table_t) == EMC_TABLE_ENTRY_SIZE_R7, "Minerva's row is the R7 layout");
_Static_assert(sizeof(emc_table_t) == TEGRA_MINERVA_ROW_BYTES, "TegraMinervaTable.h's row size");
_Static_assert(__builtin_offsetof(emc_table_t, rev) == TEGRA_MINERVA_OFF_REV, "rev");
_Static_assert(__builtin_offsetof(emc_table_t, rate_khz) == TEGRA_MINERVA_OFF_RATE, "rate_khz");
_Static_assert(__builtin_offsetof(emc_table_t, min_volt) == TEGRA_MINERVA_OFF_MIN_MV, "min_volt");
_Static_assert(__builtin_offsetof(emc_table_t, clk_src_emc) == TEGRA_MINERVA_OFF_CLK_SRC, "clk_src_emc");
_Static_assert(__builtin_offsetof(emc_table_t, trained) == TEGRA_MINERVA_OFF_TRAINED, "trained");
_Static_assert(__builtin_offsetof(emc_table_t, periodic_training) == TEGRA_MINERVA_OFF_PERIODIC, "periodic_training");

/* hekate bdk/mem/minerva.h FREQ_1066: minerva_periodic_training's threshold */
#define PERIODIC_FROM_KHZ 1065600u

void minerva_entry(mtc_config_t *mtc_cfg, bdk_params_t *bp);

volatile unsigned char *tegra_minerva_base[8];
const unsigned char tegra_minerva_no_builtin_table[1];

static mtc_config_t cfg;

static emc_table_t *row_at(unsigned khz)
{
	for (u32 i = 0; i < cfg.table_entries; i++)
		if (cfg.mtc_table[i].rate_khz == khz)
			return &cfg.mtc_table[i];
	return NULL;
}

int tegra_minerva_cell_setup(void *table, unsigned rows, unsigned from_khz)
{
	cfg.mtc_table = (emc_table_t *)table;
	cfg.table_entries = rows;
	cfg.current_emc_table = row_at(from_khz);
	if (!cfg.current_emc_table) {
		cfg.init_done = 0;
		return -1;
	}
	cfg.rate_from = from_khz;
	cfg.rate_to = from_khz;
	cfg.train_mode = OP_SWITCH;
	cfg.sdram_id = 0;
	cfg.prev_temp = 0;
	cfg.train_ram_patterns = false; /* only training uses it, and the cell is never asked to train here */
	cfg.init_done = MTC_INIT_MAGIC;
	return 0;
}

int tegra_minerva_cell_switch(unsigned to_khz)
{
	if (cfg.init_done != MTC_INIT_MAGIC || !row_at(to_khz))
		return -1;
	cfg.rate_to = to_khz;
	cfg.train_mode = OP_SWITCH;
	minerva_entry(&cfg, NULL);
	return cfg.rate_from == to_khz ? 0 : -1;
}

void tegra_minerva_cell_periodic(void)
{
	if (cfg.init_done != MTC_INIT_MAGIC || cfg.rate_from < PERIODIC_FROM_KHZ)
		return;
	cfg.train_mode = OP_PERIODIC_TRAIN;
	minerva_entry(&cfg, NULL);
}

void tegra_minerva_cell_temp(void)
{
	if (cfg.init_done != MTC_INIT_MAGIC)
		return;
	cfg.train_mode = OP_TEMP_COMP;
	minerva_entry(&cfg, NULL);
}

unsigned tegra_minerva_cell_rate(void)
{
	return cfg.init_done == MTC_INIT_MAGIC ? cfg.rate_from : 0u;
}
