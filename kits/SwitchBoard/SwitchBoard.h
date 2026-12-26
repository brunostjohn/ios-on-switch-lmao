// SPDX-License-Identifier: BSD-2-Clause-Patent
// The console this build is for (//bazel:board) and the SoC check that keeps a build off the other one. Aula (Switch
// OLED) has a T210B01, Icosa (Switch v1, HAC-001) a T210: different power parts, clock tables, pad values and panel, so
// a driver that programs any of them refuses when switch_board_soc_matches() is false instead of writing the other
// board's values.
#ifndef SWITCH_BOARD_H
#define SWITCH_BOARD_H

#include <stdbool.h>
#include <stdint.h>

#ifndef SWITCH_BOARD_ICOSA
#define SWITCH_BOARD_ICOSA 0
#endif

#if SWITCH_BOARD_ICOSA
#define SWITCH_BOARD_NAME    "icosa"
#define SWITCH_BOARD_T210B01 0
#else
#define SWITCH_BOARD_NAME    "aula"
#define SWITCH_BOARD_T210B01 1
#endif

#define SWITCH_APB_MISC_GP_HIDREV_PA UINT64_C(0x70000804)

#ifdef __cplusplus
extern "C" {
#endif

// APB_MISC_GP_HIDREV: chip id in bits 15:8 (0x21 for both), major revision in 7:4. L4T's t210b01_compatible is major
// 2 or later; the T210 is major 1 (hekate GP_HIDREV_MAJOR_T210).
static inline bool switch_board_hidrev_tegra210(uint32_t hidrev)
{
    return ((hidrev >> 8) & 0xff) == 0x21;
}

static inline bool switch_board_hidrev_t210b01(uint32_t hidrev)
{
    return switch_board_hidrev_tegra210(hidrev) && ((hidrev >> 4) & 0xf) >= 2;
}

static inline bool switch_board_soc_matches(uint32_t hidrev)
{
    return switch_board_hidrev_tegra210(hidrev) && switch_board_hidrev_t210b01(hidrev) == (bool)SWITCH_BOARD_T210B01;
}

#ifdef __cplusplus
}
#endif
#endif
