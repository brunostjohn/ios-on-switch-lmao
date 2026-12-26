# Erista (Switch v1, HAC-001, unpatched) port

Upstream targets one board: Aula (Switch OLED), SoC T210B01. The Erista Switch is a T210 on the Icosa board. Both
have the same CPU cores, the same GM20B GPU and 4 GiB of LPDDR4. The silicon, the power parts, the memory clock path
and the panel are different, and most drivers program B01 values or refuse anything that isn't one.

The port is Justin Theberge's [ios-on-switch-v1](https://github.com/justinthebergejr/ios-on-switch-v1), merged here onto
upstream `main` as of 9 December 2026. The hardware results below come from that repository, on the older base. The
merged tree has not booted on a console yet. Start with the first boot arguments.

## Approach

Pick the board at build time: `--config=icosa` sets `//bazel:board=icosa` and `SWITCH_BOARD_ICOSA`. It works the
same way the per-iOS-version tables do. The ADT, the DTB, the boot script and the per-board constants are already
fixed at build time, so a runtime switch would only put Aula code paths at risk. Each driver ported to Icosa also
checks HIDREV (`switch_board_soc_matches`) and refuses the wrong chip, so an Icosa build on an OLED (or the reverse)
stops before it writes a register. The DFLL and SwitchThermal already refuse anything that isn't a T210B01.

Bring-up order: get a lit console with everything risky held at hekate's settings first. Then turn subsystems on one
at a time, each behind its existing `switch-no-*` boot-arg until it is proven.

## What differs

| Area | Aula (today) | Icosa (needed) | Where |
|---|---|---|---|
| Boot gate | `t210b01=1`, `sku=3` | `t210b01=0`, `sku=0` | `boot/u-boot-script.txt` |
| Board identity | `nintendo,aula`, `nvidia,tegra210b01` | `nintendo,icosa`, `nvidia,tegra210` | `tools/package/native_oled_adt.py`, DTB |
| DRAM at handoff | 204 MHz, BPMP-FW does DVFS | hekate's Minerva trains and leaves 800 MHz; table at `MTCTABLE_BASE`; no BPMP-FW | `boot/loader/emc.c`, `drivers/TegraBPMP`, `drivers/SwitchPower/SwitchEMC*` |
| VDD_CPU | MAX77812 M4 (0x31/0x33) | MAX77621 on I2C5 0x1b | `drivers/TegraDFLL`, `SwitchThermal.cpp`, `SwitchClocks.h` |
| VDD_GPU | MAX77812 M1 | MAX77621 on I2C5 0x1c | `drivers/TegraGM20B/platform.c`, `gpu_power.c` |
| CPU DVFS | B01 CVB tables, A01 only | T210 CVB tables (L4T `tegra210_cpu_cvb_tables`), lower ceiling | `drivers/TegraDFLL` |
| GPU DVFS | B01 NA-PLL / voltage tables | T210 GPCPLL tables, 921 MHz ceiling | `drivers/TegraGM20B/gpu_clock.c` |
| Panel | Samsung AMS699VC01, DCS brightness | JDI / InnoLux / AUO 6.2" LCD (several IDs), PWM0 backlight, LCD AVDD rails | `drivers/NativeMobileDisplay/TegraDisplayPower.*`, `drivers/SwitchBrightness` |
| PCIe / USB pads | B01 UPHY, PLLE, prod values | T210 values (the PCIe code started from a verified Erista sequence) | `drivers/SwitchWLAN/TegraPCIe.cpp`, `drivers/SwitchUSB/Xusb*` |
| Security engine | SE1 + SE2 | SE1 only | `drivers/TegraSE` |
| Thermal limits, fan | B01 SOC_THERM, speedo | T210 limits, speedo and fuse layout | `drivers/SwitchPower/SwitchSocTherm*`, `SwitchThermal.cpp` |
| SC7 sleep | B01 warmboot | T210 warmboot (hekate's L4T path differs) | `drivers/SwitchSuspend` |
| Tuning | OLED tables | Icosa ALS table (hekate `bdk/input/als.c`), Icosa charge table, LCD speaker EQ | `SwitchBrightness`, `SwitchBattery`, `SwitchAudio` |

Touch (STM FTM4, I2C3 0x49), Joy-Con, Bluetooth and the BCM4356 Wi-Fi chip are the same part on both. They need their
GPIO/pinmux checked against `tegra210-icosa.dts` and nothing else.

## The test console

From hekate's HW & Fuses Info and its switchroot boot log. Phase 4 needs the panel; the rest pins what the tables in
phases 6–8 must cover.

| What | Value |
|---|---|
| SoC | T210 (Erista) A02, SKU 0x83, Icosa / Odin retail |
| Speedo (CPU / GPU / SoC) | 2096 / 2093 / 1989; L4T: CPU speedo ID 3, CPU process 0, SoC process 1 |
| DRAM | DRAM ID 0, Samsung K4F6E304HB-MGCH, 4 GiB LPDDR4; L4T caps EMC at 1600 MHz |
| Panel | AUO A062TAN01, hekate `PANEL_AUO_A062TAN01` (0x0F30): PWM0 on LCD_BL_PWM (PV0), WLED enable PV1, reset PV2, AVDD PI0/PI1 |
| Touch | Nissha NFT-K12D, STM FTM4CD60D (chip id 0x3670, what SwitchTouch checks) |
| Regulators | MAX77620 (I2C5 0x3c), MAX77621 for VDD_CPU and VDD_GPU |

For the AUO panel, hekate (`bdk/display/di.c`) does this on init: sleep out (180 ms), unlock the extended commands
(`B9 FF 83 94`), then power control (`B1 48 11 71 09 32 14`). On deinit it applies `_di_dsi_panel_deinit_config_auo`,
then sleep in (50 ms). PLLD's T210 settings differ from the B01's (`clock_enable_plld`).

## Building for Icosa

```text
bazel build //:boot --config=icosa
```

`bazel/pinned/firmware/icosa-sku0.dtb` is entry 0 (ODIN rev 0) of switchroot's `nx-plat.dtimg`, extracted with
`bazel run //tools/package:dtimg -- extract <nx-plat.dtimg> 0 <out.dtb>`.

First boot args, in `switchroot/ios/bootargs.txt`:

```text
-v switch-no-gpu switch-no-sleep switch-no-wlan switch-no-bt switch-no-audio switch-no-nvdec switch-no-dfll
```

U-Boot prints each refusal on screen. `WRONG_BOARD` means U-Boot's `${t210b01}`/`${sku}` aren't `0`/`0`
(`tools/package/boot_script.py` `BOARDS`).

New since the hardware runs, and untested on a T210: GPU rail gating at idle, the A57 and MSELECT tuning, compressed
display surfaces, and the DFLL's exit, which now parks the CPU on `pll_p_out4` (the occasional freeze may be that bug).
If a boot that used to work fails, try `switch-no-a57-tune`, `switch-no-gpu-compression`, `switch-no-tiled-cache` and
`switch-no-cde` before digging further.

XNU's idle path still flushes the caches before WFI on the v1: `switch_idle_board()` (`osfmk/arm64/cpu.c`) names only
`nintendo,aula`.

Installing:

```text
bazel run //:image --config=icosa
bazel run //:image_to_card --config=icosa -- diskN --yes
```

`//:image_to_card` copies what `//:image` left in `out/sd`, `install-ios.bin` included, so run `//:image` again after
changing the installer. Hekate's partition manager writes a GPT, which the installer needs, only when the layout has
an Android partition: an Android-only layout works, and iOS goes into its `userdata`. On an Icosa the installer ends
in RCM, since a plain reboot of an unpatched console starts Horizon instead of hekate.

## Phases

Done: 1 to 3, the brightness of 4, 6, 8 and most of 9. On 30 November 2026 the test console booted iPadOS 17.7.11 to the
Home Screen with the first-boot arguments; by 3 December the GPU (768 MHz), the CPU on the DFLL (1785 MHz), audio,
Bluetooth, rotation and USB to a Mac work, booted with `-v switch-no-sleep switch-no-nvdec switch-no-wlan`. Open:
Wi-Fi on a cold boot (9), the memory clock (7), sleep (10), Shut Down, which hangs at the end, an occasional freeze of
the DFLL's closed loop (then `switch-no-dfll`), USB host mode, NVDEC, and a speaker EQ for the v1. The OLED's boot script
and ADT come out byte-identical.

1. **Build host.** A Mac with the pinned Xcode. Nothing below builds without it.
2. **Board flag.** `//bazel:board`, `--config=icosa`, `SWITCH_BOARD_ICOSA` for drivers and the loader, and
   `kits/SwitchBoard` (the HIDREV decode SwitchCAR now uses too).
3. **First boot, held settings.** Get the boot gate, ADT and DTB to the Icosa values. In the loader, skip the EMC
   raise on T210 (it already stops on `LOADER_EMC_NO_FIRMWARE`, but it shouldn't ring a BPMP that isn't there).
   SwitchPMIC: skip the BPMP EMC step. The boot report's MAX77812 read only gets a NACK on Icosa ("VDD_CPU
   unreadable") until phase 6 reads the MAX77621. The DFLL and the fixed PLL ladder already
   refuse a non-B01 chip, so the CPU stays at hekate's clock. Boot with `-v switch-no-gpu switch-no-sleep switch-no-wlan
   switch-no-bt switch-no-audio switch-no-nvdec switch-no-dfll`. The goal is the Home Screen on hekate's scanout.
4. **Panel and backlight.** Brightness is PWM0's duty (`drivers/SwitchBrightness/TegraPanelPwm.h`), which hekate
   leaves clocked and muxed. Lock and shutdown send display off and sleep in over the same DCS engine, and wake sends
   sleep out and display on; the panel keeps its registers in sleep mode. Still to do: the cold init/deinit for SC7
   (`bdk/display/di.c`, the non-AMS699VC01 branches, picked by the `SECURE_SCRATCH113` panel ID), and
   `backlight-calibration-parameters` for the LCD's luminance (`SwitchBacklightMath.h` assumes 400 nits).
5. **USB, touch, buttons.** Use the T210 XUSB pad values. Charging comes before any long session.
6. **CPU DVFS.** On the DFLL, as L4T runs the T210: its `CPU_CVB_TABLE_ODN` rows (speedo ID 3, 825..1257 mV) over
   VDD_CPU's MAX77621 at 0x1B, which the DFLL writes through VOUT_DVS (0x01; the enable bit is VOUT's and never
   written). The DFLL node and regulator are `icosa-sku0.dtb`'s (`//drivers/TegraDFLL/test:icosa_dt_test`), the
   thermal floor and caps L4T's T210 ones (950 mV below 15 C, 1170 mV from 66 C, 1132 mV from 86 C). SwitchThermal
   checks the rail first (output on, CONTROL1 0xb0, a code inside the ODN range) and has no PLL ladder on the T210:
   `switch-no-dfll` keeps the CPU at hekate's clock. 1224 MHz held on the test console (landed 1198 MHz at 931 mV,
   SoC 21 C, 9 minutes); the cap is now 1785 MHz (1225 mV in the table), Horizon's boost clock, the same
   `TEGRA_DFLL_CPU_MAX_HZ` as the OLED's.
7. **DRAM 1600 MHz.** hekate's L4T launch (`minerva_prep_boot_l4t`) trains every rate it keeps (204, 408, 800 MHz,
   1333 MHz up), leaves the EMC at 800 MHz and copies the trained table to 0xFFE80000 (`MTCTABLE_BASE`, kept from XNU
   by the loader). `drivers/TegraMinerva` runs hekate's own Minerva cell (`hekate/`, vendored from 8e1392d, its
   register bases mapped) on the CPU: boot-arg `switch-emc-khz=1600000` makes SwitchEMC's fixed-rate setup switch to
   that row first (refused unless the row is trained and VDD_CORE, hekate's 1125 mV, meets its `min_volt`), then run
   the cell's periodic training every 100 ms and its over-temperature refresh every second, as hekate's GUI does.
   Every cell entry runs with interrupts masked (erratum 832075: the cell's register loads are plain). Opt-in until it
   has held on hardware. `//drivers/TegraMinerva/test:tegra_minerva_table_test`.
8. **GPU.** VDD_GPU is the MAX77621 at 0x1C (`drivers/TegraGM20B/rail_icosa.c`): MAX77620 GPIO6 high (its enable pin,
   as L4T's probe leaves it), hekate's HOS CONTROL1/2, voltage through VOUT_DVS, on and off with VOUT bit 7. L4T's
   `NA_FREQ_CVB_TABLE` row for speedo ID 3 (810..1150 mV, 921.6 MHz top; `icosa_gpu_table_test`), the GPU speedo
   converted as L4T does on a T210. First runs cap VDD_GPU at 968.75 mV, where the table rates 768 MHz at GPU speedo 2093; the B1 runs the fixed
   PLL (the NAPLL is C1-only). 614.4 MHz, 20% below that in frequency (`tgm_fixed_select_rate_khz`), held through HW
   Test on 1 December; since 3 December the v1 takes no margin and runs 768 MHz at that voltage. The first hardware
   runs (1 December 2026) stayed at 76.8 MHz: the OLED's picker took the 20% on the voltage, which no T210 row fits.
   At 76.8 MHz HW Test's heavy GPU tests ran into context-switch timeouts, and the recovery left a present waiting
   on a killed channel: three SwitchDisplay "not completed in 10000 ms" panics. Then drop `switch-no-gpu`.
9. **Wi-Fi, Bluetooth, audio, video engines.** Bluetooth needed nothing. Audio: PLLA_MISC0 takes the T210 default
   (0x12000020), not the B01's lock-enable value. Rotation: the v1's motion sensor is ST's LSM6DS3H, whose mount
   matrix is X = -y, Y = +x. Wi-Fi (`drivers/SwitchWLAN/TegraPCIe.cpp`, BCM4356 on port 1, lane pcie-0): the
   T210's UPHY PLL calibration and DCO controls and root port tuning (ECTL, clamp threshold, PCA, ERPT) are nxk's; the
   rest was matched against switchroot Ubuntu's registers read on the test console with Wi-Fi up (2 December):
   MSELECT bit 24 off and 28 on, `AFI_PEX_CTRL` CLKREQ_EN off (0x19), the CLKREQ pad a tristated input, PH0 ("Wi-Fi
   RF Disable") driven low, port 0 given its clock and PERST# pulse and then disabled before enumeration, PCIEXCLK
   held while the AFI is programmed, and L4T's full root port setup, completion timeout included. Without MSELECT
   and CLKREQ_EN as Linux has them, the first configuration read of the endpoint never completed. It still doesn't on
   most cold boots (3 December): the link trains, then the first read is retried for about 40 s and ends in an SError,
   so the chip looks to answer "not ready" without end. The PMIC (all 96 registers), the lanes' IDDQ and PCA were
   compared with Linux and ruled out; boot with `switch-no-wlan` meanwhile. `switch-wlan-dump` prints the PCIe-side
   registers just before that read and panics, for a diff against switchroot Linux. The PCIe bring-up
   also calibrates the UPHY PLL that USB's SuperSpeed lane runs on. NVDEC is untested (`switch-no-nvdec`).
10. **Sleep (SC7).** Last, because it depends on the panel cold init and T210 warmboot.

## Risk

Phases 6–8 write regulator voltages and clock tables. A wrong entry can damage the SoC or the DRAM. Each one lands
with a unit test that checks the table against its L4T source, and it runs on hardware first with a conservative cap.
