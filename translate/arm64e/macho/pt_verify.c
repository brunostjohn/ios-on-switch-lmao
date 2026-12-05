// SPDX-License-Identifier: GPL-2.0-or-later
#include "pretranslate.h"
#include "pt_edits.h"
#include "stub_split.h"

#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define PAGE A64X_XLATE_PAGE
#define RET  0xD65F03C0u

static uint32_t rd32(const uint8_t *p)
{
    uint32_t v;
    memcpy(&v, p, 4);
    return v;
}

static int fail(char *err, size_t errlen, const char *fmt, ...) __attribute__((format(printf, 3, 4)));

static int fail(char *err, size_t errlen, const char *fmt, ...)
{
    if (err && errlen) {
        va_list ap;
        va_start(ap, fmt);
        vsnprintf(err, errlen, fmt, ap);
        va_end(ap);
    }
    return -1;
}

struct vctx {
    const struct a64x_macho *m;
    const uint8_t *data, *out, *entries;
    uint8_t *freed;     /* 1 bit per word of the executable segment */
    uint8_t *dead_head; /* 1 bit per word: first word of a dead PAC check */
    uint8_t *inlined;   /* 1 bit per word: validated inline LL/SC window */
    uint64_t lo, hi;
    uint64_t mac_lo, mac_hi; /* the FIPS integrity MAC, checked against the translated text */
    const struct a64x_pt_edit *edits;
    size_t nedits;
};

int a64x_pt_fips(const struct a64x_macho *m, const uint8_t *bytes, struct a64x_fips *fips)
{
    return a64x_fips_find(bytes, m->size, fips) && fips->text_fileoff <= m->size &&
           fips->text_size <= m->size - fips->text_fileoff && fips->mac_fileoff <= m->size - A64X_FIPS_MAC_SIZE;
}

static bool code_at(void *ctx, uint64_t off)
{
    const struct vctx *c = ctx;
    return a64x_image_is_code(c->m, c->data, off);
}

static bool freed_at(const struct vctx *c, uint64_t off)
{
    if (off < c->lo || off >= c->hi)
        return false;
    uint64_t k = (off - c->lo) / 4;
    return c->freed[k >> 3] & (1u << (k & 7));
}

static void set_freed(struct vctx *c, uint64_t off)
{
    uint64_t k = (off - c->lo) / 4;
    c->freed[k >> 3] |= (uint8_t)(1u << (k & 7));
}

static void clr_freed(struct vctx *c, uint64_t off)
{
    uint64_t k = (off - c->lo) / 4;
    c->freed[k >> 3] &= (uint8_t)~(1u << (k & 7));
}

static bool bit_at(const struct vctx *c, const uint8_t *bits, uint64_t off)
{
    if (off < c->lo || off >= c->hi)
        return false;
    uint64_t k = (off - c->lo) / 4;
    return (bits[k >> 3] & (1u << (k & 7))) != 0;
}

static void bit_mark(const struct vctx *c, uint8_t *bits, uint64_t off)
{
    uint64_t k = (off - c->lo) / 4;
    bits[k >> 3] |= (uint8_t)(1u << (k & 7));
}

static bool out_word(const void *ctx, uint64_t off, uint32_t *w)
{
    const struct vctx *c = ctx;
    if (off < c->lo || off + 4 > c->hi)
        return false;
    *w = rd32(c->out + off);
    return true;
}

struct hole_ctx {
    struct vctx *c;
    uint64_t page;
};

static void mark_hole(void *ctx, uint32_t index, uint32_t nwords)
{
    struct hole_ctx *h = ctx;
    for (uint32_t i = 0; i < nwords; i++)
        set_freed(h->c, h->page + 4ull * (index + i));
}

static int branch(uint32_t w, uint64_t pc, uint64_t *t)
{
    if ((w & 0x7C000000u) == 0x14000000u) {
        *t = pc + (uint64_t)((int64_t)((int32_t)(w << 6) >> 6) * 4);
        return (w & 0x80000000u) ? 3 : 1;
    }
    if ((w & 0xFF000010u) == 0x54000000u || (w & 0x7E000000u) == 0x34000000u) {
        *t = pc + (uint64_t)((int64_t)((int32_t)(w << 8) >> 13) * 4);
        return (w & 0xFF00000Fu) == 0x5400000Eu ? 1 : 2;
    }
    if ((w & 0x7E000000u) == 0x36000000u) {
        *t = pc + (uint64_t)((int64_t)((int32_t)(w << 13) >> 18) * 4);
        return 2;
    }
    return 0;
}

/* every path from the site's branch stays in freed words until site + 4 (B form) or RET (BL form) */
static bool follow(const struct vctx *c, uint64_t site, uint32_t w)
{
    uint64_t start, work[64], seen[512];
    int kind = branch(w, site, &start), nw = 0, ns = 0;
    if (kind != 1 && kind != 3)
        return false;
    bool bl = kind == 3;
    work[nw++] = start;
    while (nw) {
        uint64_t pc = work[--nw];
        for (;;) {
            bool dup = false;
            for (int i = 0; i < ns && !dup; i++)
                dup = seen[i] == pc;
            if (dup)
                break;
            if (ns == 512 || !freed_at(c, pc))
                return false;
            seen[ns++] = pc;
            uint32_t x = rd32(c->out + pc);
            if (a64x_class_is_baseline(a64x_classify(x)))
                return false;
            if (bl && x == RET)
                break;
            if ((x & 0xFE000000u) == 0xD6000000u)
                return false;
            uint64_t t;
            int k = branch(x, pc, &t);
            if (k == 3)
                return false;
            if (k == 0) {
                pc += 4;
                continue;
            }
            if (!bl && t == site + 4) {
                if (k == 1)
                    break;
                pc += 4;
                continue;
            }
            if (k == 2) {
                if (nw == 64)
                    return false;
                work[nw++] = pc + 4;
            }
            pc = t;
        }
    }
    return true;
}

static bool stub_word(const void *ctx, uint64_t off, uint32_t *w)
{
    const struct vctx *c = ctx;
    if (!freed_at(c, off))
        return false;
    *w = rd32(c->out + off);
    return true;
}

static bool stub_site(enum a64x_class c, uint32_t w)
{
    uint32_t one;
    return c == A64X_LSE_CAS || c == A64X_LSE_CASP || c == A64X_LSE_LDOP || c == A64X_LSE_SWP || c == A64X_JSCVT ||
           c == A64X_FCMA || c == A64X_RDM || c == A64X_SB ||
           ((c == A64X_PAC_LDRA || c == A64X_FP16) && !a64x_rewrite1(w, &one));
}

static int check_inline_windows(struct vctx *c, struct a64x_pt_check *v, char *err, size_t errlen)
{
    for (uint64_t off = c->lo; off + 4 <= c->hi;) {
        uint32_t was = rd32(c->m->base + off), now = rd32(c->out + off), one, edited;
        if (!code_at(c, off) || freed_at(c, off) || was == now || off == 28 || (off >= c->mac_lo && off < c->mac_hi) ||
            a64x_pt_edited_word(c->edits, c->nedits, off, &edited) || !a64x_inline_is_start(now)) {
            off += 4;
            continue;
        }
        enum a64x_class cw = a64x_classify(was);
        bool head = bit_at(c, c->dead_head, off);
        if (!a64x_class_is_lse(cw) && !head && !a64x_is_pac_nop(was)) {
            off += 4;
            continue;
        }
        if (head && now == (0x14000000u | ((was == 0xD50323FFu || was == 0xD50323BFu) ? 4u : 6u))) {
            off += 4;
            continue;
        }
        if (a64x_rewrite1(was, &one) && one == now) {
            off += 4;
            continue;
        }

        uint64_t p = off, lse_off = 0;
        uint32_t lse_word = 0;
        bool seen_lse = false, seen_ldxr = false;
        while (p + 4 <= c->hi && (p - off) < 4ull * A64X_STUB_MAX) {
            if (p > off && a64x_pt_entered(c->m, c->entries, p))
                break;
            if (!code_at(c, p) || p == 28 || (p >= c->mac_lo && p < c->mac_hi) ||
                a64x_pt_edited_word(c->edits, c->nedits, p, &edited))
                break;
            uint32_t ow = rd32(c->m->base + p), nw = rd32(c->out + p);
            if (p > off && seen_ldxr && a64x_inline_is_start(nw))
                break;
            if (bit_at(c, c->dead_head, p)) {
                uint32_t clen = (ow == 0xD50323FFu || ow == 0xD50323BFu) ? 4u : 6u;
                if (p + 4ull * clen > c->hi || nw == (0x14000000u | clen))
                    break;
                bool ok = true, saw = seen_ldxr;
                for (uint32_t j = 0; j < clen && ok; j++) {
                    uint64_t a = p + 4ull * j;
                    uint32_t cwj = rd32(c->out + a);
                    if (!code_at(c, a) || a64x_pt_edited_word(c->edits, c->nedits, a, &edited))
                        ok = false;
                    if (j > 0 && a64x_pt_entered(c->m, c->entries, a))
                        ok = false;
                    if (a > off && saw && a64x_inline_is_start(cwj))
                        ok = false;
                    saw |= a64x_inline_is_ldxr(cwj);
                }
                if (!ok)
                    break;
                seen_ldxr = saw;
                p += 4ull * clen;
                continue;
            }
            if (freed_at(c, p))
                break;
            enum a64x_class oc = a64x_classify(ow);
            if (a64x_class_is_lse(oc)) {
                if (seen_lse)
                    break;
                seen_lse = true;
                lse_off = p;
                lse_word = ow;
                seen_ldxr |= a64x_inline_is_ldxr(nw);
                p += 4;
                continue;
            }
            if (a64x_is_pac_nop(ow)) {
                if (p > off && (ow == nw || (a64x_rewrite1(ow, &one) && one == nw)))
                    break;
                seen_ldxr |= a64x_inline_is_ldxr(nw);
                p += 4;
                continue;
            }
            break;
        }
        if (!seen_lse || !a64x_inline_follow(off, p, out_word, c)) {
            off += 4;
            continue;
        }
        if (!a64x_inline_ordered(lse_word, off, p, out_word, c))
            return fail(err, errlen,
                        "site at 0x%llx: the inline sequence of %08x has no DMB ISH after its store-exclusive",
                        (unsigned long long)lse_off, lse_word);
        for (uint64_t a = off; a < p; a += 4) {
            bit_mark(c, c->inlined, a);
            clr_freed(c, a);
        }
        v->sites++;
        v->inline_sites++;
        off = p;
    }
    return 0;
}

static int check_words(struct vctx *c, bool no_pac, struct a64x_pt_check *v, char *err, size_t errlen)
{
    if (!no_pac && check_inline_windows(c, v, err, errlen))
        return -1;
    for (uint64_t off = c->lo; off + 4 <= c->hi; off += 4) {
        uint32_t was = rd32(c->m->base + off), now = rd32(c->out + off), one, edited;
        bool code = code_at(c, off), freed = freed_at(c, off);
        enum a64x_class cn = a64x_classify(now), cw = a64x_classify(was);
        bool counts = !(no_pac && a64x_class_is_pac(cn));
        if (code) {
            v->code_words++;
            if (a64x_class_is_baseline(cn) && counts)
                v->left_baseline++;
        }
        if (bit_at(c, c->inlined, off))
            continue;
        if (was == now || off == 28 || (off >= c->mac_lo && off < c->mac_hi))
            continue;
        if (!code && !freed)
            return fail(err, errlen, "data word at 0x%llx changed", (unsigned long long)off);
        if (code && !freed && a64x_pt_edited_word(c->edits, c->nedits, off, &edited) && now == edited &&
            cn == A64X_OK && !a64x_unallocated(now) && (now >> 16)) {
            v->rewritten++;
            continue;
        }
        if (freed && a64x_class_is_baseline(cn))
            return fail(err, errlen, "stub word at 0x%llx is %s", (unsigned long long)off, a64x_class_name(cn));
        if ((now == 0x14000004u || now == 0x14000006u) && !freed && freed_at(c, off + 4)) {
            v->dead_checks++;
        } else if (code && a64x_rewrite1(was, &one) && one == now) {
            v->rewritten++;
        } else if (freed) {
            v->stub_words++;
            v->entered_stub_words += a64x_pt_entered(c->m, c->entries, off);
        } else if (stub_site(cw, was) && !a64x_bl_site_ok(was, now)) {
            return fail(err, errlen, "site at 0x%llx: its BL overwrites the x30 that %08x uses",
                        (unsigned long long)off, was);
        } else if (stub_site(cw, was) && follow(c, off, now)) {
            if (!a64x_stub_ordered(was, off, now, stub_word, c))
                return fail(err, errlen, "site at 0x%llx: the stub of %08x has no DMB ISH after its store-exclusive",
                            (unsigned long long)off, was);
            v->sites++;
        } else {
            return fail(err, errlen, "word at 0x%llx: %08x became %08x", (unsigned long long)off, was, now);
        }
    }
    return 0;
}

long a64x_pt_verify_edits(const struct a64x_macho *m, const uint8_t *out, const struct a64x_pt_edit *edits,
                          size_t nedits, struct a64x_pt_check *v, char *err, size_t errlen)
{
    memset(v, 0, sizeof(*v));
    uint64_t sig_off, sig_size, tlo, thi;
    if (a64x_cs_find(out, m->size, &sig_off, &sig_size))
        return fail(err, errlen, "no code signature");
    if (rd32(out + 28) != A64X_PRETRANSLATED)
        return fail(err, errlen, "not marked");
    uint64_t mac_lo = 0, mac_hi = 0;
    struct a64x_fips fips;
    if (a64x_pt_fips(m, m->base, &fips)) {
        if (!a64x_fips_kept(m->base + fips.text_fileoff, out + fips.text_fileoff, fips.text_size,
                            m->base + fips.mac_fileoff, out + fips.mac_fileoff))
            return fail(err, errlen, "FIPS integrity MAC not as the translation leaves it");
        mac_lo = fips.mac_fileoff;
        mac_hi = mac_lo + A64X_FIPS_MAC_SIZE;
    }
    for (uint64_t at = 0; at < m->size; at++) {
        bool exec = at >= m->exec_fileoff && at < m->exec_fileoff + m->exec_filesize;
        if (exec || (at >= 28 && at < 32) || (at >= sig_off && at < sig_off + sig_size) ||
            (at >= mac_lo && at < mac_hi))
            continue;
        if (out[at] != m->base[at])
            return fail(err, errlen, "byte 0x%llx outside the code changed", (unsigned long long)at);
    }
    enum a64x_kind kind = a64x_kind_of(m->cputype, m->cpusubtype, 0);
    uint32_t flags = kind == A64X_KIND_ARM64 ? A64X_MAP_NO_PAC : 0;
    struct a64x_image_xlate islands;
    if (a64x_pt_code_map(m, flags, &islands))
        return fail(err, errlen, "out of memory");
    size_t bsz = (size_t)(m->exec_filesize / 32 + 1);
    struct vctx c = {m,
                     islands.data,
                     out,
                     a64x_pt_entries(m, islands.data),
                     calloc(bsz, 1),
                     calloc(bsz, 1),
                     calloc(bsz, 1),
                     m->exec_fileoff,
                     m->exec_fileoff + m->exec_filesize,
                     mac_lo,
                     mac_hi,
                     edits,
                     nedits};
    int rc =
        c.freed && c.dead_head && c.inlined && c.entries ? 0 : fail(err, errlen, "out of memory or unreadable fixups");
    struct a64x_code_map cm = {&c, code_at, flags, NULL};
    for (uint64_t off = c.lo; off < c.hi && !rc && !(flags & A64X_MAP_NO_PAC); off += PAGE) {
        uint32_t in[PAGE / 4] = {0}, scratch[PAGE / 4];
        uint64_t keep = c.hi - off < PAGE ? c.hi - off : PAGE;
        memcpy(in, m->base + off, keep);
        memcpy(scratch, in, sizeof(in));
        struct hole_ctx h = {&c, off};
        a64x_dead_checks(in, scratch, PAGE / 4, off, &cm, mark_hole, &h);
        for (uint32_t q = 0; q < keep / 4; q++) {
            if (scratch[q] != in[q] && (scratch[q] == 0x14000004u || scratch[q] == 0x14000006u))
                bit_mark(&c, c.dead_head, off + 4ull * q);
        }
    }
    a64x_pt_tail(m, &tlo, &thi);
    for (uint64_t off = tlo; off < thi && !rc; off += 4)
        set_freed(&c, off);
    if (!rc && nedits)
        rc = a64x_pt_check_edits(m, islands.data, c.freed, tlo, thi, out, edits, nedits, err, errlen);
    if (!rc)
        rc = check_words(&c, flags & A64X_MAP_NO_PAC, v, err, errlen);
    if (!rc && v->entered_stub_words)
        rc = fail(err, errlen, "%llu stub words where something branches", (unsigned long long)v->entered_stub_words);
    if (!rc && v->left_baseline)
        rc = fail(err, errlen, "%llu A12-baseline words left", (unsigned long long)v->left_baseline);
    if (!rc)
        rc = a64x_cs_check(out, m->size, sig_off, sig_size, v->cdhash, err, errlen);
    free(c.freed);
    free(c.dead_head);
    free(c.inlined);
    free((void *)c.entries);
    free(islands.data);
    return rc ? -1 : (long)v->sites;
}

long a64x_pt_verify(const struct a64x_macho *m, const uint8_t *out, struct a64x_pt_check *v, char *err, size_t errlen)
{
    return a64x_pt_verify_edits(m, out, NULL, 0, v, err, errlen);
}
