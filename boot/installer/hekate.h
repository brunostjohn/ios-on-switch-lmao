// SPDX-License-Identifier: GPL-2.0-only
#ifndef SWITCH_INSTALLER_HEKATE_H
#define SWITCH_INSTALLER_HEKATE_H

// Starts hekate again from its own copy on the card, bootloader/update.bin, the way hekate starts a payload. Needs the
// SD card mounted; ends it. Returns only if that file is missing, unreadable or too big for IRAM, with the card still
// mounted.
void hekate_return(void);

#endif
