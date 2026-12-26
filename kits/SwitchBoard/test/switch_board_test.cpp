// The HIDREV decode against both consoles' values, and the build's board against each.
#include "kits/SwitchBoard/SwitchBoard.h"

#include <gtest/gtest.h>

namespace {
// APB_MISC_GP_HIDREV: minor revision 19:16, chip id 15:8, major revision 7:4.
constexpr uint32_t hidrev(uint32_t chip, uint32_t major, uint32_t minor)
{
    return minor << 16 | chip << 8 | major << 4;
}

constexpr uint32_t kT210 = hidrev(0x21, 1, 2);     // T210 A02, the Switch v1's
constexpr uint32_t kT210B01 = hidrev(0x21, 2, 1);  // T210B01 A01, the OLED's
constexpr uint32_t kT186 = hidrev(0x18, 1, 2);

TEST(SwitchBoard, DecodesTheSoc)
{
    EXPECT_TRUE(switch_board_hidrev_tegra210(kT210));
    EXPECT_TRUE(switch_board_hidrev_tegra210(kT210B01));
    EXPECT_FALSE(switch_board_hidrev_tegra210(kT186));
    EXPECT_FALSE(switch_board_hidrev_t210b01(kT210));
    EXPECT_TRUE(switch_board_hidrev_t210b01(kT210B01));
}

TEST(SwitchBoard, MatchesOnlyItsOwnSoc)
{
    EXPECT_EQ(switch_board_soc_matches(kT210), SWITCH_BOARD_ICOSA == 1);
    EXPECT_EQ(switch_board_soc_matches(kT210B01), SWITCH_BOARD_ICOSA == 0);
    EXPECT_FALSE(switch_board_soc_matches(kT186));
    EXPECT_FALSE(switch_board_soc_matches(0));
}
}  // namespace
