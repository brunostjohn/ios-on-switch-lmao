// SPDX-License-Identifier: BSD-2-Clause-Patent
// SwitchThermal's side of the CPU governor's interaction rung (SwitchPerfGovernor.cpp): whether its temperatures and the
// fan allow it. Plain C for the host test (test/switch_thermal_rung_gate_test.cpp).
//
// Invariant: the rung is open only while neither L4T cap trip is in force on either sensor and the fan is either not
// needed at this temperature (the curve drives it below the tachometer's minimum) or commanded and proven spinning (a
// tachometer pulse since boot or wake, no stall seen since). Unknown counts as closed: PLLX unread, the fan unproven.
//   * The TMP451 remote diode: SwitchThermal's DFLL cap indices (64 C and 84 C, dt-bindings tegra210b01-trips.h).
//   * PLLX on SOC_THERM, where NVIDIA's device tree binds the same trips: the card's DTB (bazel/pinned/firmware/
//     oled-sku3.dtb thermal-zones/PLL-therm, thermal-sensors <3>) has dfll-cap-trip0 at 63 C with 1 C hysteresis. On boot
//     5860740C the diode read 7.5 C under PLLX.
#ifndef SWITCH_THERMAL_RUNG_GATE_H
#define SWITCH_THERMAL_RUNG_GATE_H

#include <stdbool.h>

#define SWITCH_RUNG_PLLX_TRIP_MILLIC       63000
#define SWITCH_RUNG_PLLX_HYSTERESIS_MILLIC 1000

struct switch_rung_thermal {
    bool diode_capped;  // a DFLL cap index in force from the TMP451 diode
    bool pllx_read;     // SOC_THERM answered
    int pllx_millic;
    unsigned drive;     // the fan's commanded drive, of 256
    unsigned tach_min;  // the least drive the tachometer is checked at
    bool fan_proven;
    bool fan_stalled;
};

// PLLX's trip with its hysteresis, from whether it was hot at the last call. Unread counts as hot.
static inline bool switch_rung_pllx_hot(bool was_hot, bool read, int millic)
{
    if (!read)
        return true;
    return millic >=
           (was_hot ? SWITCH_RUNG_PLLX_TRIP_MILLIC - SWITCH_RUNG_PLLX_HYSTERESIS_MILLIC : SWITCH_RUNG_PLLX_TRIP_MILLIC);
}

static inline bool switch_rung_thermal_open(const struct switch_rung_thermal *in, bool pllx_hot)
{
    const bool fan_ok = in->drive < in->tach_min || in->fan_proven;
    return !in->diode_capped && !pllx_hot && !in->fan_stalled && fan_ok;
}

// What SwitchThermal's work loop owns and hands to the perf thread, which alone evaluates and publishes the gate.
struct switch_rung_inputs {
    bool valid;  // the work loop has handed them over since start
    bool pllx_read;
    int pllx_millic;
    unsigned drive;
    bool fan_proven;
    bool fan_stalled;
};

// PLLX counts as read only while SOC_THERM calls back on each degree (its listener registered) and the read answered:
// with no callbacks nothing re-reads it as the die heats.
static inline bool switch_rung_pllx_known(bool listening, int read_err)
{
    return listening && !read_err;
}

// The perf thread's view: the work loop's inputs and its own diode cap index. Inputs not handed over yet are unknown,
// so closed.
static inline struct switch_rung_thermal switch_rung_view(const struct switch_rung_inputs *in, bool diode_capped,
                                                          unsigned tach_min)
{
    struct switch_rung_thermal view;
    view.diode_capped = diode_capped;
    view.pllx_read = in->valid && in->pllx_read;
    view.pllx_millic = in->pllx_millic;
    view.drive = in->valid ? in->drive : tach_min;
    view.tach_min = tach_min;
    view.fan_proven = in->valid && in->fan_proven;
    view.fan_stalled = in->fan_stalled;
    return view;
}

#endif
