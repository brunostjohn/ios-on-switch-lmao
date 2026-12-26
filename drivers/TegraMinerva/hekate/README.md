# hekate's Minerva Training Cell

From [CTCaer/hekate](https://github.com/CTCaer/hekate) `8e1392d`, `modules/hekate_libsys_minerva` (GPL-2.0), the code
hekate runs on the BPMP to train and switch the T210's LPDDR4 clock. Here it runs on the CPU in the kernel, for the
Switch v1 only (`drivers/TegraMinerva`).

- `sys_sdrammtc.c`, `mtc_table.h`, `mtc_mc_emc_regs.h`, `types.h`: verbatim.
- `mtc.h`: verbatim but for its "Address bases" block, which its own comment says to change for mapped access: the
  bases are the kernel's mappings (`tegra_minerva_base`, filled by `TegraMinerva.cpp`).
- `mtc_switch_tables.h`: a stand-in. hekate's built-in tables only seed a fresh cell; this one is handed the table
  hekate already trained (see the file).

To update: copy the four verbatim files from a newer hekate and keep the `mtc.h` block.
