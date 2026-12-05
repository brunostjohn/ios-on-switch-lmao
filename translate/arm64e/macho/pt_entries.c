// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * The words of a slice's executable segment that something enters other than by falling into them. Offline stub
 * placement must stay off them: a dead PAC check is a hole only while nothing branches into its freed words.
 */
#include "pretranslate.h"

#include <stdlib.h>
#include <string.h>

struct entries {
    const struct a64x_macho *m;
    const uint8_t *data;
    uint8_t *bits;
};

/* Only code words: a pointer to the end of __text (section$end) names the first word of the stub tail, never code. */
static void mark(struct entries *e, uint64_t va)
{
    const struct a64x_macho *m = e->m;
    if (va < m->exec_vmaddr || va - m->exec_vmaddr >= m->exec_filesize || (va & 3))
        return;
    uint64_t k = (va - m->exec_vmaddr) / 4;
    if (a64x_image_is_code(m, e->data, m->exec_fileoff + 4 * k))
        e->bits[k >> 3] |= (uint8_t)(1u << (k & 7));
}

static uint32_t rd32(const uint8_t *p)
{
    uint32_t v;
    memcpy(&v, p, 4);
    return v;
}

static uint64_t rd64(const uint8_t *p)
{
    uint64_t v;
    memcpy(&v, p, 8);
    return v;
}

static const uint8_t *at_vm(const struct a64x_macho *m, uint64_t va, uint64_t len)
{
    for (uint32_t s = 0; s < m->nsegs; s++) {
        uint64_t rel = va - m->seg_vmaddr[s];
        if (va >= m->seg_vmaddr[s] && rel + len <= m->seg_filesize[s] && m->seg_fileoff[s] + rel + len <= m->size)
            return m->base + m->seg_fileoff[s] + rel;
    }
    return NULL;
}

static const uint8_t *at_vm_end(const struct a64x_macho *m, uint64_t va, const uint8_t **end)
{
    for (uint32_t s = 0; s < m->nsegs; s++) {
        if (va < m->seg_vmaddr[s])
            continue;
        uint64_t rel = va - m->seg_vmaddr[s];
        uint64_t seg_end = m->seg_fileoff[s] + m->seg_filesize[s];
        if (seg_end > m->size)
            seg_end = m->size;
        if (rel < m->seg_filesize[s] && m->seg_fileoff[s] + rel < seg_end) {
            *end = m->base + seg_end;
            return m->base + m->seg_fileoff[s] + rel;
        }
    }
    return NULL;
}

static uint64_t read_dwarf_enc(const uint8_t **pp, const uint8_t *end, uint8_t enc, bool *ok)
{
    const uint8_t *p = *pp;
    uint64_t v = 0;
    int sh = 0;
    switch (enc & 0x0F) {
    case 0x01:
    case 0x09:
        for (;;) {
            if (p >= end || sh >= 64) {
                *ok = false;
                return 0;
            }
            uint8_t b = *p++;
            if (sh == 63 && (b & 0x7E)) {
                *ok = false;
                return 0;
            }
            v |= (uint64_t)(b & 0x7Fu) << sh;
            sh += 7;
            if (!(b & 0x80u)) {
                if ((enc & 0x0F) == 0x09 && sh < 64 && (b & 0x40u))
                    v |= ~0ull << sh;
                break;
            }
        }
        break;
    case 0x02:
    case 0x0A:
        if (end - p < 2) {
            *ok = false;
            return 0;
        }
        v = (uint64_t)p[0] | ((uint64_t)p[1] << 8);
        if (enc & 8)
            v = (uint64_t)(int64_t)(int16_t)v;
        p += 2;
        break;
    case 0x03:
    case 0x0B:
        if (end - p < 4) {
            *ok = false;
            return 0;
        }
        v = rd32(p);
        if (enc & 8)
            v = (uint64_t)(int64_t)(int32_t)v;
        p += 4;
        break;
    case 0x04:
    case 0x0C:
        if (end - p < 8) {
            *ok = false;
            return 0;
        }
        v = rd64(p);
        p += 8;
        break;
    default:
        *ok = false;
        return 0;
    }
    *pp = p;
    return v;
}

static void mark_landing_pads(struct entries *e)
{
    const struct a64x_macho *m = e->m;
    const uint8_t *p = m->base + 32;
    uint64_t ui_off = 0, ui_size = 0;
    for (uint32_t i = 0; i < m->ncmds; i++, p += rd32(p + 4)) {
        if (rd32(p) != A64X_LC_SEGMENT_64 || strncmp((const char *)(p + 8), "__TEXT", 16) != 0)
            continue;
        uint32_t nsects = rd32(p + 64);
        for (uint32_t s = 0; s < nsects; s++) {
            const uint8_t *sc = p + 72 + 80 * s;
            if (strncmp((const char *)sc, "__unwind_info", 16) == 0) {
                ui_off = rd32(sc + 48);
                ui_size = rd64(sc + 40);
                break;
            }
        }
        break;
    }
    if (!ui_size || ui_off > m->size || ui_size > m->size - ui_off || ui_size < 28)
        return;
    const uint8_t *u = m->base + ui_off;
    if (rd32(u) != 1)
        return;
    uint32_t idx = rd32(u + 20), nidx = rd32(u + 24);
    if (!nidx || idx > ui_size || 12ull * nidx > ui_size - idx)
        return;
    uint32_t l0 = rd32(u + idx + 8), l1 = rd32(u + idx + 12 * (nidx - 1) + 8);
    if (l1 < l0 || l1 > ui_size)
        return;
    for (uint32_t o = l0; o + 8 <= l1; o += 8) {
        uint64_t fstart = m->text_vmaddr + rd32(u + o), lsda = m->text_vmaddr + rd32(u + o + 4);
        const uint8_t *end = NULL;
        const uint8_t *lsda_base = at_vm_end(m, lsda, &end);
        if (!lsda_base || end - lsda_base < 4)
            continue;
        const uint8_t *lp_p = lsda_base;
        bool ok = true;
        uint8_t lpenc = *lp_p++;
        uint64_t lpstart = fstart;
        if (lpenc != 0xFF) {
            uint64_t field_va = lsda + (uint64_t)(lp_p - lsda_base);
            uint64_t val = read_dwarf_enc(&lp_p, end, lpenc, &ok);
            lpstart = (lpenc & 0x70) == 0x10 ? field_va + val : val;
        }
        if (!ok || lp_p >= end)
            continue;
        uint8_t ttenc = *lp_p++;
        if (ttenc != 0xFF)
            (void)read_dwarf_enc(&lp_p, end, 0x01, &ok);
        if (!ok || lp_p >= end)
            continue;
        uint8_t csenc = *lp_p++;
        uint64_t cslen = read_dwarf_enc(&lp_p, end, 0x01, &ok);
        if (!ok || cslen > (uint64_t)(end - lp_p))
            continue;
        const uint8_t *cs_end = lp_p + cslen;
        while (ok && lp_p < cs_end) {
            (void)read_dwarf_enc(&lp_p, cs_end, csenc, &ok);
            (void)read_dwarf_enc(&lp_p, cs_end, csenc, &ok);
            uint64_t lp = read_dwarf_enc(&lp_p, cs_end, csenc, &ok);
            (void)read_dwarf_enc(&lp_p, cs_end, 0x01, &ok);
            if (ok && lp)
                mark(e, lpstart + lp);
        }
    }
}

static void mark_function_starts(struct entries *e)
{
    const struct a64x_macho *m = e->m;
    uint64_t addr = m->text_vmaddr;
    for (uint32_t q = 0; q < m->fs_size;) {
        uint64_t v = 0;
        for (int sh = 0; q < m->fs_size && sh < 64; sh += 7) {
            uint8_t b = m->base[m->fs_off + q++];
            v |= (uint64_t)(b & 0x7F) << sh;
            if (!(b & 0x80))
                break;
        }
        if (!v)
            break;
        addr += v;
        mark(e, addr);
    }
}

static void mark_jump_table(struct entries *e, const uint32_t w[9], uint64_t br_va)
{
    uint64_t table, base, count;
    if (!a64x_jump_table(w, br_va, &table, &base, &count) || !count)
        return;
    const uint8_t *t = at_vm(e->m, table, 4 * count);
    for (uint64_t i = 0; t && i < count; i++) {
        int32_t d;
        memcpy(&d, t + 4 * i, 4);
        mark(e, base + (uint64_t)(int64_t)d);
    }
}

/* A rebase holds a vmaddr or a runtime offset depending on its format and kind: both are taken. */
static const char *mark_rebase(void *ctx, uint64_t loc, uint32_t format, uint64_t raw, const struct a64x_fixup *f)
{
    (void)loc;
    (void)format;
    (void)raw;
    struct entries *e = ctx;
    if (!f->bind) {
        mark(e, f->target);
        mark(e, e->m->text_vmaddr + f->target);
    }
    return NULL;
}

uint8_t *a64x_pt_entries(const struct a64x_macho *m, const uint8_t *data)
{
    const uint32_t n = (uint32_t)(m->exec_filesize / 4);
    struct entries e = {m, data, calloc(m->exec_filesize / 32 + 1, 1)};
    uint32_t *w = malloc(4ull * n + 4);
    if (!e.bits || !w) {
        free(e.bits);
        free(w);
        return NULL;
    }
    memcpy(w, m->base + m->exec_fileoff, 4ull * n);
    mark_function_starts(&e);
    mark_landing_pads(&e);
    for (uint32_t k = 0; k < n; k++) {
        if (!a64x_image_is_code(m, data, m->exec_fileoff + 4ull * k))
            continue;
        const uint64_t va = m->exec_vmaddr + 4ull * k;
        uint64_t to[1];
        if (w[k] == 0xD61F0200u && k >= 8)
            mark_jump_table(&e, &w[k - 8], va);
        if (a64x_code_refs(w, n, k, m->exec_vmaddr, to))
            mark(&e, to[0]);
    }
    free(w);
    if (a64x_fixups_each(m, mark_rebase, &e, NULL, 0)) {
        free(e.bits);
        return NULL;
    }
    return e.bits;
}

bool a64x_pt_entered(const struct a64x_macho *m, const uint8_t *entries, uint64_t off)
{
    if (off < m->exec_fileoff || off - m->exec_fileoff >= m->exec_filesize)
        return false;
    uint64_t k = (off - m->exec_fileoff) / 4;
    return entries[k >> 3] & (1u << (k & 7));
}
