// SPDX-License-Identifier: GPL-2.0-only
// hekate's bootloader/main.c _launch_payload (v6.5.4, the pinned BDK) for its own update.bin: the payload behind a copy
// of this payload's relocator, which hekate's start.S keeps in the first PATCHED_RELOC_SZ bytes, then hw_deinit and
// a jump. The relocator copies the payload to PATCHED_RELOC_ENTRY in IRAM and starts it there.
#include "hekate.h"

#include <bdk.h>
#include <string.h>

#define RELOC_META_OFF      0x7C
#define PATCHED_RELOC_SZ    0x94
#define PATCHED_RELOC_STACK 0x40007000
#define PATCHED_RELOC_ENTRY 0x40010000
#define EXT_PAYLOAD_ADDR    0xC0000000
#define RCM_PAYLOAD_ADDR    (EXT_PAYLOAD_ADDR + ALIGN(PATCHED_RELOC_SZ, 0x10))
#define IRAM_PAYLOAD_MAX    0x30000

void hekate_return(void)
{
    u32 size = 0;
    void *payload = sd_file_read("bootloader/update.bin", &size);
    if (!payload || !size || size > IRAM_PAYLOAD_MAX) {
        free(payload);
        return;
    }
    sd_end();
    memcpy((void *)RCM_PAYLOAD_ADDR, payload, size);
    memcpy((void *)EXT_PAYLOAD_ADDR, (void *)IPL_LOAD_ADDR, PATCHED_RELOC_SZ);
    volatile reloc_meta_t *reloc = (reloc_meta_t *)(EXT_PAYLOAD_ADDR + RELOC_META_OFF);
    reloc->start = PATCHED_RELOC_ENTRY - ALIGN(PATCHED_RELOC_SZ, 0x10);
    reloc->stack = PATCHED_RELOC_STACK;
    reloc->end = PATCHED_RELOC_ENTRY + ALIGN(size, 0x10);
    reloc->ep = PATCHED_RELOC_ENTRY;
    hw_deinit(false);
    ((void (*)(void))EXT_PAYLOAD_ADDR)();
}
