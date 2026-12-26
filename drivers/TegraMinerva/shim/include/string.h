/* SPDX-License-Identifier: BSD-2-Clause-Patent */
/* Switch: the two libc calls hekate's Minerva cell makes, from the kernel's own. */
#ifndef TEGRA_MINERVA_STRING_H
#define TEGRA_MINERVA_STRING_H
void *memcpy(void *dst, const void *src, unsigned long n);
void *memset(void *dst, int c, unsigned long n);
#endif
