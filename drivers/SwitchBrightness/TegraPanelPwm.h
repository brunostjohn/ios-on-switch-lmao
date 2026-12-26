// SPDX-License-Identifier: BSD-2-Clause-Patent
// The Switch v1's LCD backlight (//bazel:board=icosa): the WLED driver's brightness is the duty of PWM channel 0 on the
// LCD_BL_PWM pin (PV0, function PWM0), which hekate's display_backlight_pwm_init leaves muxed, clocked and enabled
// (hekate bdk/display/di.c _display_pwm_backlight_brightness, bdk/soc/t210.h). Header-only so the host test runs it.
#ifndef TEGRA_PANEL_PWM_H
#define TEGRA_PANEL_PWM_H
#include <stdint.h>

namespace tegra_panel_pwm {

constexpr uint32_t kPwmPA = 0x7000A000;
constexpr uint32_t kCsr0 = 0x00;  // PWM_CONTROLLER_PWM_CSR_0, bytes
constexpr uint32_t kEnable = 1u << 31;
constexpr uint32_t kDutyShift = 16;  // 8-bit pulse width, out of 256
constexpr uint32_t kDutyMax = 255;   // hekate's ceiling
constexpr uint32_t kClockL = 1u << 17;  // CLK_L_PWM in CLK_OUT_ENB_L / RST_DEVICES_L

// A TegraPanel level (0..levelMax) as a duty, rounded; 0 stays 0.
constexpr uint32_t duty(unsigned level, unsigned levelMax)
{
    if (level >= levelMax)
        return kDutyMax;
    return (level * kDutyMax + levelMax / 2) / levelMax;
}

// hekate keeps the PWM enabled at duty 0 rather than disabling the channel, so the pin stays driven low.
constexpr uint32_t csr(uint32_t d)
{
    return kEnable | (d > kDutyMax ? kDutyMax : d) << kDutyShift;
}

// The level a CSR value shows, or -1 if the channel is off or dark (the boot chain left no level).
constexpr int level(uint32_t value, unsigned levelMax)
{
    const uint32_t d = (value >> kDutyShift) & 0xff;
    if (!(value & kEnable) || !d)
        return -1;
    return static_cast<int>(((d > kDutyMax ? kDutyMax : d) * levelMax + kDutyMax / 2) / kDutyMax);
}

}  // namespace tegra_panel_pwm
#endif
