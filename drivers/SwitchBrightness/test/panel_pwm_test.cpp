// TegraPanelPwm.h against hekate's PWM_CSR_0 encoding (EN bit 31, 8-bit duty at 16, 255 ceiling).
#include "drivers/SwitchBrightness/TegraPanelPwm.h"

#include <gtest/gtest.h>

namespace {
using namespace tegra_panel_pwm;
constexpr unsigned kMax = 2047;  // TEGRA_PANEL_BRIGHTNESS_MAX

TEST(PanelPwm, LevelsMapOntoTheDuty)
{
    EXPECT_EQ(duty(0, kMax), 0u);
    EXPECT_EQ(duty(kMax, kMax), 255u);
    EXPECT_EQ(duty(kMax + 1, kMax), 255u);
    EXPECT_EQ(duty(64, kMax), 8u);  // SwitchBacklightMath kFloorRaw: dim, not dark
    for (unsigned l = 1; l < kMax; ++l)
        EXPECT_LE(duty(l - 1, kMax), duty(l, kMax));
}

TEST(PanelPwm, TheCsrIsHekates)
{
    EXPECT_EQ(csr(0), 0x80000000u);
    EXPECT_EQ(csr(255), 0x80FF0000u);
    EXPECT_EQ(csr(999), 0x80FF0000u);
}

TEST(PanelPwm, TheBootLevelRoundTrips)
{
    EXPECT_EQ(level(0, kMax), -1);
    EXPECT_EQ(level(csr(0), kMax), -1);
    EXPECT_EQ(level(0x00800000u, kMax), -1);  // duty without EN: the channel is off
    EXPECT_EQ(level(csr(255), kMax), static_cast<int>(kMax));
    for (uint32_t d = 1; d <= 255; ++d)
        EXPECT_EQ(duty(static_cast<unsigned>(level(csr(d), kMax)), kMax), d);
}
}  // namespace
