// SPDX-License-Identifier: GPL-2.0-or-later
#include "stub_split.h"

#include "../a64x/a64x.h"

#include <stdbool.h>

int64_t a64x_branch_offset(uint32_t w, bool *is)
{
    *is = true;
    if ((w & 0x7C000000u) == 0x14000000u)
        return (int64_t)(int32_t)((w & 0x3FFFFFFu) << 6) >> 4;
    if ((w & 0x7E000000u) == 0x34000000u)
        return (int64_t)(int32_t)(((w >> 5) & 0x7FFFFu) << 13) >> 11;
    if ((w & 0xFF000010u) == 0x54000000u)
        return (int64_t)(int32_t)(((w >> 5) & 0x7FFFFu) << 13) >> 11;
    if ((w & 0x7E000000u) == 0x36000000u)
        return (int64_t)(int32_t)(((w >> 5) & 0x3FFFu) << 18) >> 16;
    *is = false;
    return 0;
}

static uint32_t with_offset(uint32_t w, int64_t off, bool *ok)
{
    *ok = true;
    if ((w & 0x7C000000u) == 0x14000000u) {
        if (off < -(1LL << 27) || off >= (1LL << 27)) {
            *ok = false;
            return 0;
        }
        return (w & 0xFC000000u) | (uint32_t)((off >> 2) & 0x3FFFFFF);
    }
    if ((w & 0x7E000000u) == 0x34000000u || (w & 0xFF000010u) == 0x54000000u) {
        if (off < -(1LL << 20) || off >= (1LL << 20)) {
            *ok = false;
            return 0;
        }
        return (w & 0xFF00001Fu) | (uint32_t)(((off >> 2) & 0x7FFFF) << 5);
    }
    if ((w & 0x7E000000u) == 0x36000000u) {
        if (off < -(1LL << 15) || off >= (1LL << 15)) {
            *ok = false;
            return 0;
        }
        return (w & 0xFFF8001Fu) | (uint32_t)(((off >> 2) & 0x3FFF) << 5);
    }
    *ok = false;
    return 0;
}

int a64x_stub_split(const uint32_t *st, int n, uint64_t laid, const uint64_t *addr, const uint64_t *links, int nlinks,
                    struct a64x_placed *out)
{
    int nout = 0, li = 0;
    for (int j = 0; j < n; j++) {
        bool is_branch, ok = true;
        int64_t off = a64x_branch_offset(st[j], &is_branch);
        uint32_t w = st[j];
        if (is_branch) {
            uint64_t target = laid + 4 * (uint64_t)j + (uint64_t)off;
            if (target >= laid && target < laid + 4 * (uint64_t)n)
                target = addr[(target - laid) / 4];
            w = with_offset(st[j], (int64_t)(target - addr[j]), &ok);
        }
        if (!ok)
            return -1;
        out[nout++] = (struct a64x_placed){addr[j], w};
        if (li < nlinks && j + 1 < n && addr[j + 1] != addr[j] + 4) {
            uint32_t b = a64x_branch(links[li], addr[j + 1]);
            if (!b)
                return -1;
            out[nout++] = (struct a64x_placed){links[li], b};
            li++;
        }
    }
    return nout;
}

static bool acquire_release(uint32_t w)
{
    switch (a64x_classify(w)) {
    case A64X_LSE_LDOP:
    case A64X_LSE_SWP:
        return ((w >> 22) & 3) == 3;
    case A64X_LSE_CAS:
    case A64X_LSE_CASP:
        return ((w >> 22) & 1) && ((w >> 15) & 1);
    default:
        return false;
    }
}

static bool store_exclusive(uint32_t w)
{
    return (w & 0x3FE07C00u) == 0x08007C00u || (w & 0xBFE00000u) == 0x88200000u;
}

static bool store_release_exclusive(uint32_t w)
{
    return (w & 0x3FE08000u) == 0x08008000u || (w & 0xBFE08000u) == 0x88208000u;
}

/* DMB or DSB over the outer-shareable, inner-shareable or full system domain, loads and stores */
static bool full_barrier(uint32_t w)
{
    uint32_t crm = (w >> 8) & 0xF;
    return (w & 0xFFFFF0DFu) == 0xD503309Fu && (crm == 0x3 || crm == 0xB || crm == 0xF);
}

bool a64x_inline_is_ldxr(uint32_t w)
{
    return (w & 0x3FFF7C00u) == 0x085F7C00u || (w & 0xBFFF0000u) == 0x887F0000u;
}

bool a64x_inline_is_start(uint32_t w)
{
    return a64x_inline_is_ldxr(w) || (w & 0xFFFFFFE0u) == 0xD53B4200u;
}

bool a64x_inline_follow(uint64_t win_lo, uint64_t win_hi, bool (*word_at)(const void *ctx, uint64_t at, uint32_t *w),
                        const void *ctx)
{
    if (win_hi <= win_lo || (win_hi - win_lo) % 4 || (win_hi - win_lo) / 4 > A64X_STUB_MAX)
        return false;
    uint64_t work[64], seen[A64X_STUB_MAX];
    int nw = 0, ns = 0;
    bool saw_ldxr = false, saw_stxr = false, saw_exit = false;
    work[nw++] = win_lo;
    while (nw) {
        uint64_t pc = work[--nw];
        for (;;) {
            if (pc == win_hi) {
                saw_exit = true;
                break;
            }
            if (pc < win_lo || pc > win_hi)
                return false;
            bool dup = false;
            for (int i = 0; i < ns && !dup; i++)
                dup = seen[i] == pc;
            if (dup)
                break;
            if (ns == A64X_STUB_MAX)
                return false;
            seen[ns++] = pc;
            uint32_t x;
            if (!word_at(ctx, pc, &x))
                return false;
            if (a64x_class_is_baseline(a64x_classify(x)))
                return false;
            if ((x & 0xFE000000u) == 0xD6000000u || (x & 0xFC000000u) == 0x94000000u)
                return false;
            saw_ldxr |= a64x_inline_is_ldxr(x);
            saw_stxr |= store_exclusive(x);
            bool isb;
            int64_t off = a64x_branch_offset(x, &isb);
            if (!isb) {
                pc += 4;
                continue;
            }
            uint64_t t = pc + (uint64_t)off;
            if (t < win_lo || t > win_hi)
                return false;
            bool uncond = (x & 0xFC000000u) == 0x14000000u || (x & 0xFF00000Fu) == 0x5400000Eu;
            if (!uncond) {
                if (nw == 64)
                    return false;
                work[nw++] = pc + 4;
            }
            pc = t;
        }
    }
    return saw_ldxr && saw_stxr && saw_exit;
}

bool a64x_inline_ordered(uint32_t was, uint64_t win_lo, uint64_t win_hi,
                         bool (*word_at)(const void *ctx, uint64_t at, uint32_t *w), const void *ctx)
{
    if (!acquire_release(was))
        return true;
    bool stored = false;
    uint64_t pc = win_lo;
    for (int step = 0; step < 2 * A64X_STUB_MAX && pc >= win_lo && pc < win_hi; step++) {
        uint32_t w;
        if (!word_at(ctx, pc, &w))
            return false;
        if (stored && full_barrier(w))
            return true;
        stored |= store_release_exclusive(w);
        if ((w & 0xFC000000u) == 0x14000000u) {
            uint64_t t = pc + (uint64_t)((int64_t)(int32_t)(w << 6) >> 4);
            if (t == win_hi)
                return false;
            pc = t;
        } else {
            pc += 4;
        }
    }
    return false;
}

bool a64x_stub_ordered(uint32_t was, uint64_t site, uint32_t now,
                       bool (*word_at)(const void *ctx, uint64_t at, uint32_t *w), const void *ctx)
{
    if (!acquire_release(was))
        return true;
    bool bl = (now & 0xFC000000u) == 0x94000000u, stored = false;
    if (!bl && (now & 0xFC000000u) != 0x14000000u)
        return false;
    uint64_t pc = site + (uint64_t)((int64_t)(int32_t)(now << 6) >> 4);
    for (int step = 0; step < 4 * A64X_STUB_MAX; step++) {
        uint32_t w;
        if (!word_at(ctx, pc, &w))
            return false;
        bool b = (w & 0xFC000000u) == 0x14000000u;
        uint64_t t = pc + (uint64_t)((int64_t)(int32_t)(w << 6) >> 4);
        if (bl ? w == 0xD65F03C0u : b && t == site + 4)
            return false;
        if (stored && full_barrier(w))
            return true;
        stored |= store_release_exclusive(w);
        pc = b ? t : pc + 4;
    }
    return false;
}
