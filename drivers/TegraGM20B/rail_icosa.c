// SPDX-License-Identifier: MIT
/*
 * The Switch v1's GPU power and DVFS table (//bazel:board=icosa, T210); platform.c has the T210B01's. Sources:
 * "L4T" = CTCaer switch-l4t-kernel-4.9 2d0059fd, "DT" = bazel/pinned/firmware/icosa-sku0.dtb (nx-plat.dtimg entry 0).
 *   VDD_GPU  MAX77621 at I2C5 0x1C (DT max77621@1c: 810..1150 mV in the table's row, regulator-min 618.75 mV, max
 *            1.15 V, init 1 V, ramp 12 mV/us, enable ramp 500 us, maxim,dvs-default-state 1). L4T max8973-regulator.c
 *            drives its voltage through VOUT_DVS (0x01, bits 6:0, 606.25 mV + 6.25 mV per step) and switches it with
 *            VOUT (0x00) bit 7; its maxim,enable-gpio, MAX77620 GPIO6 (DT max77620@3c pinmux gpio5_6_7: function gpio,
 *            push-pull), is requested high once at probe (GPIOF_OUT_INIT_HIGH) and stays high.
 *   MAX77620 at I2C5 0x3C: CNFG_GPIO6 0x3C (GPIO0 0x36 + 6; bit 0 push-pull, bit 1 input, bit 3 output high),
 *            AME_GPIO 0x40 bit 6 = alternate function (L4T include/linux/mfd/max77620.h, gpio-max77620.c).
 *   Table    L4T tegra210-dvfs.c NA_FREQ_CVB_TABLE (CONFIG_TEGRA_USE_NA_GPCPLL=y in every L4T defconfig), the
 *            gpu_cvb_dvfs_table row for speedo ID 3 (pll_min_millivolts 810, max_mv 1150, max_freq 921600 kHz, which
 *            the DT's /dvfs nvidia,gpu-max-freq-khz repeats); thermal trips -25, 15, 30, 50, 70, 105 C (DT
 *            Tdiode_tegra gpu-scaling0..5) and the 950 mV floor below 15 C (DT vdd-gpu-scaling-cdev nvidia,trips).
 *   Speedo   L4T speedo-tegra210.c tegra210_init_speedo_data: the GPU's value is CPU_SPEEDO_2, converted by the
 *            speedo fusing revision (spare fuses 2..4) below 3.
 */
#include <stddef.h>
#include <stdint.h>
#include "shim/include/nvxnu.h"
#include "../TegraI2C/TegraI2C.h"

#if SWITCH_BOARD_ICOSA

#define PMIC_BUS 5
#define VDD_GPU_ADDR 0x1C
#define MAX77621_VOUT 0x00
#define MAX77621_VOUT_DVS 0x01
#define MAX77621_CONTROL1 0x02
#define MAX77621_CONTROL2 0x03
#define MAX77621_CHIPID1 0x04
/* hekate bdk/power/max7762x.c configures both MAX77621s alike for HOS: MAX77621_CPU_CTRL1_HOS_DEFAULT (remote sense,
 * NFSR, active discharge, 12 mV/us) and _CTRL2_HOS_DEFAULT, the values the CPU's chip holds at boot (power.log) while
 * the GPU's is still at its power-on 0x02/0x9d. */
#define MAX77621_HOS_CONTROL1 0xb0
#define MAX77621_HOS_CONTROL2 0xc1
#define MAX77621_ENABLE 0x80u
#define MAX77621_VSEL 0x7Fu
#define MAX77621_UV_MIN 606250
#define MAX77621_UV_STEP 6250
#define MAX77621_CHIP_ID 0x12 /* what both MAX77621s of the test console report (power.log, 30 Nov 2026) */
#define MAX77620_ADDR 0x3C
#define MAX77620_CNFG_GPIO6 0x3C
#define MAX77620_AME_GPIO 0x40
#define GPIO6 0x40u
#define CNFG_PUSHPULL 0x01u
#define CNFG_INPUT 0x02u
#define CNFG_OUT_HIGH 0x08u

#define GPU_UV_FLOOR 810000 /* the speedo ID 3 row's pll_min_millivolts */
/* The first hardware runs stop at 768 MHz, whose worst voltage over the trips is 968.75 mV at GPU speedo 2093 (the test
 * console's); tgm_clk_raise sets VDD_GPU to this ceiling and runs the fastest rate under it. The table's 921.6 MHz top
 * (1050 mV there) and its 1150 mV max follow once it holds (ERISTA.md, phase 8). Above the 950 mV floor below 15 C. */
#define GPU_UV_CEIL 968750
#define GPU_VOUT_RAMP_US 1000
#define GPU_ENABLE_RAMP_US 500

static int rd(uint8_t addr, uint8_t reg, uint8_t *v)
{
	int ret = tegra_i2c_init(PMIC_BUS); /* idempotent; the first GPU access may precede every other I2C5 user */

	return ret ? ret : tegra_i2c_read(PMIC_BUS, addr, reg, v, 1);
}

static int wr(uint8_t addr, uint8_t reg, uint8_t v)
{
	return tegra_i2c_write(PMIC_BUS, addr, reg, &v, 1);
}

static int wr_checked(uint8_t addr, uint8_t reg, uint8_t v)
{
	uint8_t back = 0;
	int ret = wr(addr, reg, v);

	if (!ret)
		ret = rd(addr, reg, &back);
	if (!ret && back != v) {
		nvxnu_log("TegraGM20B: I2C5 0x%02x reg 0x%02x wrote %02x, reads %02x\n", addr, reg, v, back);
		ret = -71;
	}
	return ret;
}

/* Nothing is written to 0x1C unless it reads as the MAX77621 the CPU's twin is: anything else is the wrong device. */
static int gpu_pmic_present(void)
{
	uint8_t id = 0;
	int ret = rd(VDD_GPU_ADDR, MAX77621_CHIPID1, &id);

	if (!ret && id != MAX77621_CHIP_ID) {
		nvxnu_log("TegraGM20B: I2C5 0x%02x CHIPID1 %02x, not the MAX77621 (%02x): PMIC left untouched\n",
			  VDD_GPU_ADDR, id, MAX77621_CHIP_ID);
		ret = -71;
	}
	return ret;
}

/* The GPU's MAX77621 as hekate configures it for HOS, written only while its output is off and only if it differs. */
static int hos_configuration(void)
{
	uint8_t vout = 0;
	uint8_t c1 = 0;
	uint8_t c2 = 0;
	int ret = rd(VDD_GPU_ADDR, MAX77621_VOUT, &vout);

	if (!ret)
		ret = rd(VDD_GPU_ADDR, MAX77621_CONTROL1, &c1);
	if (!ret)
		ret = rd(VDD_GPU_ADDR, MAX77621_CONTROL2, &c2);
	if (ret || (c1 == MAX77621_HOS_CONTROL1 && c2 == MAX77621_HOS_CONTROL2) || (vout & MAX77621_ENABLE))
		return ret;
	nvxnu_step("tegra-gm20b: M1 step: MAX77621@0x%02x CONTROL1/2 %02x/%02x -> %02x/%02x (hekate's HOS values)\n",
		   VDD_GPU_ADDR, c1, c2, MAX77621_HOS_CONTROL1, MAX77621_HOS_CONTROL2);
	ret = wr_checked(VDD_GPU_ADDR, MAX77621_CONTROL1, MAX77621_HOS_CONTROL1);
	if (!ret)
		ret = wr_checked(VDD_GPU_ADDR, MAX77621_CONTROL2, MAX77621_HOS_CONTROL2);
	return ret;
}

/* MAX77620 GPIO6, the MAX77621's enable pin, high as L4T's probe leaves it; written only if it is not already. */
static int enable_pin_high(void)
{
	const uint8_t want = CNFG_PUSHPULL | CNFG_OUT_HIGH;
	uint8_t ame = 0;
	uint8_t cnfg = 0;
	int ret = rd(MAX77620_ADDR, MAX77620_AME_GPIO, &ame);

	if (!ret)
		ret = rd(MAX77620_ADDR, MAX77620_CNFG_GPIO6, &cnfg);
	if (ret)
		return ret;
	if (!(ame & GPIO6) && (cnfg & (CNFG_PUSHPULL | CNFG_INPUT | CNFG_OUT_HIGH)) == want)
		return 0;
	nvxnu_step("tegra-gm20b: M1 step: MAX77620 GPIO6 AME %02x CNFG %02x -> output high (VDD_GPU enable pin)\n",
		   ame, cnfg);
	ret = wr_checked(MAX77620_ADDR, MAX77620_CNFG_GPIO6,
			 (uint8_t)((cnfg & ~(CNFG_INPUT | CNFG_PUSHPULL | CNFG_OUT_HIGH)) | want));
	if (!ret && (ame & GPIO6))
		ret = wr_checked(MAX77620_ADDR, MAX77620_AME_GPIO, (uint8_t)(ame & ~GPIO6));
	return ret;
}

int tegra_gm20b_rail_get_uv(int *uv)
{
	uint8_t code = 0;
	int ret = rd(VDD_GPU_ADDR, MAX77621_VOUT_DVS, &code);

	if (!ret)
		*uv = MAX77621_UV_MIN + MAX77621_UV_STEP * (code & MAX77621_VSEL);
	return ret;
}

int tegra_gm20b_rail_set_uv(int uv)
{
	uint8_t code = 0;
	int ret = 0;

	if (uv < GPU_UV_FLOOR)
		uv = GPU_UV_FLOOR;
	if (uv > GPU_UV_CEIL)
		uv = GPU_UV_CEIL;
	code = (uint8_t)((uv - MAX77621_UV_MIN + MAX77621_UV_STEP - 1) / MAX77621_UV_STEP);
	ret = gpu_pmic_present();
	nvxnu_step("tegra-gm20b: M1 step: MAX77621@0x%02x VOUT_DVS -> %02x (%d uV) (ret %d)\n", VDD_GPU_ADDR, code,
		   uv, ret);
	if (!ret)
		ret = wr_checked(VDD_GPU_ADDR, MAX77621_VOUT_DVS, code);
	if (!ret)
		nvxnu_usleep(GPU_VOUT_RAMP_US);
	return ret;
}

int tegra_gm20b_rail_enable(int on)
{
	uint8_t vout = 0;
	int ret = gpu_pmic_present();

	if (!ret && on)
		ret = hos_configuration();
	if (!ret && on)
		ret = enable_pin_high();
	if (!ret)
		ret = rd(VDD_GPU_ADDR, MAX77621_VOUT, &vout);
	if (ret)
		return ret;
	if (!!(vout & MAX77621_ENABLE) == !!on)
		return 0;
	nvxnu_step("tegra-gm20b: M1 step: MAX77621@0x%02x VOUT %02x -> %02x (vdd-gpu %s)\n", VDD_GPU_ADDR, vout,
		   on ? (vout | MAX77621_ENABLE) : (vout & ~MAX77621_ENABLE), on ? "on" : "off");
	ret = wr_checked(VDD_GPU_ADDR, MAX77621_VOUT,
			 (uint8_t)(on ? (vout | MAX77621_ENABLE) : (vout & ~MAX77621_ENABLE)));
	if (!ret && on)
		nvxnu_usleep(GPU_ENABLE_RAMP_US);
	return ret;
}

int tegra_gm20b_rail_max_uv(void)
{
	return GPU_UV_CEIL;
}

int tegra_gm20b_rail_boot_uv(void)
{
	return GPU_UV_CEIL;
}

/* L4T tegra210-dvfs.c NA_FREQ_CVB_TABLE (kHz; c0..c5 of its pll column), rows up to the speedo ID 3 row's max_freq. */
static const struct {
	uint32_t khz;
	int c0, c1, c2, c3, c4, c5;
} gpu_t210_cvb[] = {
	{76800, 814294, 8144, -940, 808, -21583, 226},	 {153600, 856185, 8144, -940, 808, -21583, 226},
	{230400, 898077, 8144, -940, 808, -21583, 226},	 {307200, 939968, 8144, -940, 808, -21583, 226},
	{384000, 981860, 8144, -940, 808, -21583, 226},	 {460800, 1023751, 8144, -940, 808, -21583, 226},
	{537600, 1065642, 8144, -940, 808, -21583, 226}, {614400, 1107534, 8144, -940, 808, -21583, 226},
	{691200, 1149425, 8144, -940, 808, -21583, 226}, {768000, 1191317, 8144, -940, 808, -21583, 226},
	{844800, 1233208, 8144, -940, 808, -21583, 226}, {921600, 1275100, 8144, -940, 808, -21583, 226},
};

static const int gpu_t210_trips_c[] = {-25, 15, 30, 50, 70, 105};

static int div_round_closest(int x, int d) /* Linux DIV_ROUND_CLOSEST, d > 0 */
{
	return x > 0 ? (x + d / 2) / d : (x - d / 2) / d;
}

uint32_t tegra_gm20b_dvfs_khz(int row)
{
	return row >= 0 && row < (int)(sizeof(gpu_t210_cvb) / sizeof(gpu_t210_cvb[0])) ? gpu_t210_cvb[row].khz : 0;
}

/* As platform.c's T210B01 version: L4T cvb.c tegra_get_cvb_voltage + tegra_get_cvb_t_voltage at each trip, rounded up
 * to the rail's 6.25 mV step, floored at the row's 810 mV, worst case over the trips. */
int tegra_gm20b_dvfs_na_uv(uint32_t khz, int speedo)
{
	unsigned int i = 0;
	unsigned int j = 0;
	int worst = GPU_UV_FLOOR;

	for (i = 0; i < sizeof(gpu_t210_cvb) / sizeof(gpu_t210_cvb[0]) && gpu_t210_cvb[i].khz != khz; i++)
		;
	if (i == sizeof(gpu_t210_cvb) / sizeof(gpu_t210_cvb[0]) || speedo <= 0)
		return -22;
	for (j = 0; j < sizeof(gpu_t210_trips_c) / sizeof(gpu_t210_trips_c[0]); j++) {
		int t = gpu_t210_trips_c[j];
		int uv = div_round_closest(gpu_t210_cvb[i].c2 * speedo, 100);
		int tv = 0;

		uv = div_round_closest((uv + gpu_t210_cvb[i].c1) * speedo, 100) + gpu_t210_cvb[i].c0;
		tv = div_round_closest(gpu_t210_cvb[i].c3 * speedo, 100) + gpu_t210_cvb[i].c4 +
		     div_round_closest(gpu_t210_cvb[i].c5 * t, 10);
		uv += div_round_closest(tv * t, 10);
		uv = uv > 0 ? (uv + MAX77621_UV_STEP - 1) / MAX77621_UV_STEP * MAX77621_UV_STEP : 0;
		if (uv > worst)
			worst = uv;
	}
	return worst;
}

/* L4T tegra210_init_speedo_data's GPU value on a T210: CPU_SPEEDO_2 as fused from speedo fusing revision 3, converted
 * at revision 2, and below that the raw value less 75. The revision is spare fuses 2..4 (get_speedo_revision). */
int tegra_gm20b_gpu_speedo(void)
{
	const int raw = (int)tegra_gm20b_fuse_read(0x030);
	const unsigned int rev = (tegra_gm20b_fuse_read(0x280 + 4 * 4) & 1) << 2 |
				 (tegra_gm20b_fuse_read(0x280 + 3 * 4) & 1) << 1 |
				 (tegra_gm20b_fuse_read(0x280 + 2 * 4) & 1);

	if (rev >= 3)
		return raw;
	if (rev == 2)
		return (-1662 + (1082 * raw / 100)) / 10;
	return raw - 75;
}

#endif
