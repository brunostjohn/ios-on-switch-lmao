// SPDX-License-Identifier: BSD-2-Clause-Patent
// The Switch v1's CPU and GPU rails (//bazel:board=icosa): one MAX77621 each on I2C5, 0x1B for VDD_CPU and 0x1C for
// VDD_GPU (hekate bdk/power/max7762x.h, Linux max8973-regulator.c). VOUT (0x00) and VOUT_DVS (0x01) each hold a
// code in bits 6:0, 606.25 mV + 6.25 mV per step; which one drives the output depends on the DVS pin, and hekate
// writes the same code to both. Read-only here: the decode and a snapshot of what the boot chain left, for the boot
// report and the power journal.
#ifndef SWITCH_MAX77621_H
#define SWITCH_MAX77621_H
#include <stddef.h>
#include <stdint.h>
#if __has_include(<IOKit/IOLib.h>)
#include <IOKit/IOLib.h>  // the kernel's snprintf
#else
#include <stdio.h>
#endif

namespace switch_max77621 {

constexpr unsigned kBus = 5;
constexpr uint8_t kCpuAddress = 0x1B, kGpuAddress = 0x1C;
constexpr uint8_t kVout = 0x00;  // VOUT, VOUT_DVS, CONTROL1, CONTROL2, CHIPID1, CHIPID2: six bytes from here
constexpr unsigned kRegisters = 6;
constexpr uint8_t kVoltMask = 0x7F, kEnable = 1u << 7;

constexpr unsigned microVolts(uint8_t code)
{
    return 606250u + 6250u * (code & kVoltMask);
}

struct Rail {
    uint8_t vout, voutDvs, control1, control2, chipId1, chipId2;
};

// Every register named in Rail, read one at a time (nothing says the part auto-increments); 0 or the first
// TEGRA_I2C_* error. `read` is tegra_i2c_read's shape. Thread context.
template <typename Read> int readRail(Read read, uint8_t address, Rail *rail)
{
    uint8_t bytes[kRegisters];
    for (unsigned i = 0; i < kRegisters; ++i) {
        const int err = read(kBus, address, static_cast<uint8_t>(kVout + i), &bytes[i], 1);
        if (err)
            return err;
    }
    *rail = {bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5]};
    return 0;
}

// One rail as text for the boot report and the power journal: both voltage registers decoded, the rest raw.
template <typename Read> void describe(Read read, char *out, size_t size, const char *name, uint8_t address)
{
    Rail r{};
    const int err = readRail(read, address, &r);
    if (err) {
        snprintf(out, size, "%s unreadable (MAX77621 0x%02x, I2C5 %d)", name, address, err);
        return;
    }
    const unsigned vout = microVolts(r.vout), dvs = microVolts(r.voutDvs);
    snprintf(out, size, "%s %u.%02u mV, DVS %u.%02u mV (MAX77621 0x%02x: VOUT %#x DVS %#x CTRL %#x %#x ID %#x %#x)",
             name, vout / 1000, vout % 1000 / 10, dvs / 1000, dvs % 1000 / 10, address, r.vout, r.voutDvs, r.control1,
             r.control2, r.chipId1, r.chipId2);
}

}  // namespace switch_max77621
#endif
