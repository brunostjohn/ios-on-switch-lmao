/* SPDX-License-Identifier: GPL-2.0 */
/* Switch: stands in for hekate's mtc_switch_tables.h (its built-in ODINX02 tables, 3 x 34 KiB). Those only seed
 * _minerva_get_table, which runs when hekate first loads the cell (init_done MTC_NEW_MAGIC); TegraMinerva hands the cell
 * the table hekate already trained (init_done MTC_INIT_MAGIC), so that path never runs here. The DRAM IDs are hekate's
 * (same file, 8e1392d); the table names resolve to one zero-length symbol nothing reads. */
#ifndef _MTC_SWITCH_TABLES_H_
#define _MTC_SWITCH_TABLES_H_

#define DRAM_4GB_SAMSUNG_K4F6E304HB_MGCH       0
#define DRAM_4GB_HYNIX_H9HCNNNBPUMLHR_NLN      1
#define DRAM_4GB_MICRON_MT53B512M32D2NP_062_WT 2
#define DRAM_4GB_COPPER_SAMSUNG                3
#define DRAM_6GB_SAMSUNG_K4FHE3D4HM_MFCH       4
#define DRAM_4GB_COPPER_HYNIX                  5
#define DRAM_4GB_COPPER_MICRON                 6
#define DRAM_8GB_SAMSUNG_K4FBE3D4HM_MGXX       7

extern const unsigned char tegra_minerva_no_builtin_table[];
#define odinx02_a2_0_3_10NoCfgVersion_V9_8_7_V1_6 tegra_minerva_no_builtin_table
#define odinx02_a2_2_10NoCfgVersion_V9_8_7_V1_6   tegra_minerva_no_builtin_table
#define odinx02_a2_7_10NoCfgVersion_V9_8_7_V1_6   tegra_minerva_no_builtin_table

#endif
