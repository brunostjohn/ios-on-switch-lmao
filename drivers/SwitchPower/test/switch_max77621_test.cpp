// SwitchMax77621.h against hekate's MAX77621 table (max7762x.c: 606250 uV + 6250 uV per step, mask 0x7F).
#include "drivers/SwitchPower/SwitchMax77621.h"

#include <gtest/gtest.h>

#include <stddef.h>

namespace {
using namespace switch_max77621;

TEST(SwitchMax77621, DecodesHekatesSteps)
{
    EXPECT_EQ(microVolts(0x00), 606250u);
    EXPECT_EQ(microVolts(0x3F), 1000000u);  // hekate's max77621_CPU default
    EXPECT_EQ(microVolts(0x5F), 1200000u);  // hekate's max77621_GPU default
    EXPECT_EQ(microVolts(0x7F), 1400000u);  // hekate's ceiling for both
    EXPECT_EQ(microVolts(kEnable | 0x3F), 1000000u);
}

TEST(SwitchMax77621, ReadsEachRegisterOnce)
{
    unsigned reads = 0;
    auto read = [&reads](unsigned bus, uint8_t address, uint8_t reg, void *buffer, size_t length) {
        EXPECT_EQ(bus, kBus);
        EXPECT_EQ(address, kCpuAddress);
        EXPECT_EQ(length, 1u);
        EXPECT_EQ(reg, reads);
        *static_cast<uint8_t *>(buffer) = static_cast<uint8_t>(0xA0 + reg);
        ++reads;
        return 0;
    };
    Rail rail{};
    ASSERT_EQ(readRail(read, kCpuAddress, &rail), 0);
    EXPECT_EQ(reads, kRegisters);
    EXPECT_EQ(rail.vout, 0xA0);
    EXPECT_EQ(rail.chipId2, 0xA5);
}

TEST(SwitchMax77621, StopsAtTheFirstError)
{
    unsigned reads = 0;
    auto read = [&reads](unsigned, uint8_t, uint8_t reg, void *, size_t) {
        ++reads;
        return reg == 2 ? -5 : 0;
    };
    Rail rail{};
    EXPECT_EQ(readRail(read, kGpuAddress, &rail), -5);
    EXPECT_EQ(reads, 3u);
}
}  // namespace
