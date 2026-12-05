// SPDX-License-Identifier: BSD-2-Clause-Patent
// SwitchThermalRungGate.h: SwitchThermal's state to the interaction rung's gate. Either sensor at its cap trip closes
// it, PLLX with the DT's 1 C hysteresis; the fan must be not needed or proven; anything unknown is closed.
#include <gtest/gtest.h>

#include "../SwitchThermalRungGate.h"

namespace {
constexpr unsigned kTachMin = 51;  // SwitchThermal.cpp kTachMinDrive

switch_rung_thermal cool()
{
    return {false, true, 45000, 102, kTachMin, true, false};
}

bool open(const switch_rung_thermal &in, bool *pllxHot)
{
    *pllxHot = switch_rung_pllx_hot(*pllxHot, in.pllx_read, in.pllx_millic);
    return switch_rung_thermal_open(&in, *pllxHot);
}
}  // namespace

// SwitchThermal starts PLLX hot (unknown): a first reading inside the hysteresis band keeps it closed.
TEST(SwitchThermalRungGate, CoolWithTheFanProvenIsOpen)
{
    bool hot = true;
    EXPECT_TRUE(open(cool(), &hot));
    hot = true;
    switch_rung_thermal in = cool();
    in.pllx_millic = 62500;
    EXPECT_FALSE(open(in, &hot));
}

TEST(SwitchThermalRungGate, TheDiodesCapTripCloses)
{
    bool hot = true;
    switch_rung_thermal in = cool();
    in.diode_capped = true;
    EXPECT_FALSE(open(in, &hot));
}

TEST(SwitchThermalRungGate, PllxClosesAtTheDtTripAndReopensBelowItsHysteresis)
{
    bool hot = false;
    switch_rung_thermal in = cool();
    in.pllx_millic = 62999;
    EXPECT_TRUE(open(in, &hot));
    in.pllx_millic = 63000;
    EXPECT_FALSE(open(in, &hot));
    in.pllx_millic = 62000;
    EXPECT_FALSE(open(in, &hot)) << "within the 1 C hysteresis";
    in.pllx_millic = 61999;
    EXPECT_TRUE(open(in, &hot));
}

// The diode reading 7.5 C under PLLX (boot 5860740C): PLLX alone closes it.
TEST(SwitchThermalRungGate, PllxClosesItWhileTheDiodeIsCooler)
{
    bool hot = false;
    switch_rung_thermal in = cool();
    in.pllx_millic = 64000;
    EXPECT_FALSE(open(in, &hot));
}

TEST(SwitchThermalRungGate, AnUnreadPllxIsClosed)
{
    bool hot = false;
    switch_rung_thermal in = cool();
    in.pllx_read = false;
    EXPECT_FALSE(open(in, &hot));
}

// After boot and wake the tachometer has seen no pulse yet: closed while the curve drives the fan at a checked speed,
// open while it does not need the fan at all, and open once a pulse proves it.
TEST(SwitchThermalRungGate, TheFanIsNotNeededOrProven)
{
    bool hot = true;
    switch_rung_thermal in = cool();
    in.fan_proven = false;
    in.drive = 153;  // SwitchThermal's kSafeDrive until the first reading
    EXPECT_FALSE(open(in, &hot));
    in.drive = kTachMin - 1;
    EXPECT_TRUE(open(in, &hot));
    in.drive = kTachMin;
    EXPECT_FALSE(open(in, &hot));
    in.fan_proven = true;
    EXPECT_TRUE(open(in, &hot));
}

TEST(SwitchThermalRungGate, AStalledFanCloses)
{
    bool hot = true;
    switch_rung_thermal in = cool();
    in.fan_stalled = true;
    EXPECT_FALSE(open(in, &hot));
    in.drive = 0;
    EXPECT_FALSE(open(in, &hot));
}

// PLLX is read only while SOC_THERM calls back on each degree: with no listener nothing re-reads it as the die heats.
TEST(SwitchThermalRungGate, PllxUnwatchedIsUnread)
{
    EXPECT_TRUE(switch_rung_pllx_known(true, 0));
    EXPECT_FALSE(switch_rung_pllx_known(false, 0)) << "switch_soctherm_listen failed";
    EXPECT_FALSE(switch_rung_pllx_known(true, -1)) << "SOC_THERM not up";
    bool hot = false;
    const switch_rung_inputs unwatched = {true, switch_rung_pllx_known(false, 0), 40000, 102, true, false};
    const switch_rung_thermal view = switch_rung_view(&unwatched, false, kTachMin);
    hot = switch_rung_pllx_hot(hot, view.pllx_read, view.pllx_millic);
    EXPECT_FALSE(switch_rung_thermal_open(&view, hot));
}

// The perf thread's view of the work loop's hand-over: nothing handed over yet (start, after sleep) is closed; what was
// handed over is used as is.
TEST(SwitchThermalRungGate, TheViewOfInputsNotHandedOverIsClosed)
{
    switch_rung_inputs in = {false, true, 40000, 102, true, false};
    bool hot = false;
    switch_rung_thermal view = switch_rung_view(&in, false, kTachMin);
    hot = switch_rung_pllx_hot(hot, view.pllx_read, view.pllx_millic);
    EXPECT_FALSE(switch_rung_thermal_open(&view, hot));
    in.valid = true;
    hot = false;
    view = switch_rung_view(&in, false, kTachMin);
    hot = switch_rung_pllx_hot(hot, view.pllx_read, view.pllx_millic);
    EXPECT_TRUE(switch_rung_thermal_open(&view, hot));
    view = switch_rung_view(&in, true, kTachMin);
    EXPECT_FALSE(switch_rung_thermal_open(&view, hot)) << "the perf thread's own diode cap index";
}
