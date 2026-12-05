// SPDX-License-Identifier: GPL-2.0-or-later
#include "pretranslate.h"
#include "pt_edits.h"

#include "stub_split.h"

#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define PAGE  A64X_XLATE_PAGE
#define WORDS (PAGE / 4)
#define RET   0xD65F03C0u
/* x0-x17, x19-x28, x30: never x18 (platform) or x29 (frame); a site's own operands are excluded by the analysis */
#define LIVE_CANDIDATES ((1u << 16) | (1u << 17) | (1u << 30) | (0x7Fu << 9) | 0x1FFu | (0x3FFu << 19))
#define LIVE_BUDGET     2000
#define FN_MAX_WORDS    65536u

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

static void wr32(uint8_t *p, uint32_t v)
{
    memcpy(p, &v, 4);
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

void a64x_pt_tail(const struct a64x_macho *m, uint64_t *lo, uint64_t *hi)
{
    const uint8_t *p = m->base + 32;
    *lo = *hi = 0;
    for (uint32_t i = 0; i < m->ncmds; i++, p += rd32(p + 4)) {
        if (rd32(p) != A64X_LC_SEGMENT_64 || !(rd32(p + 60) & A64X_VM_PROT_EXECUTE))
            continue;
        uint64_t fileoff = rd64(p + 40), filesize = rd64(p + 48), vmsize = rd64(p + 32);
        uint64_t end = fileoff + (filesize < vmsize ? filesize : vmsize),
                 last = fileoff ? fileoff : 32 + rd32(m->base + 20);
        for (uint32_t s = 0; s < rd32(p + 64); s++) {
            const uint8_t *sc = p + 72 + 80 * s;
            uint32_t off = rd32(sc + 48), type = rd32(sc + 64) & 0xFF;
            if (off && type != 0x1 && type != 0xC && type != 0x12 && off + rd64(sc + 40) > last)
                last = off + rd64(sc + 40);
        }
        for (uint64_t b = end; b > last; b--) {
            if (b <= m->size && m->base[b - 1]) {
                last = b;
                break;
            }
        }
        last = (last + 3) & ~3ull;
        if (last < end) {
            *lo = last;
            *hi = end;
        }
        return;
    }
}

static bool ends_flow(uint32_t w)
{
    uint32_t one;
    if (a64x_rewrite1(w, &one))
        w = one;
    return (w & 0x7C000000u) == 0x14000000u || (w & 0xFFFFFC1Fu) == 0xD61F0000u || (w & 0xFFFFFC1Fu) == 0xD63F0000u ||
           w == RET || (w & 0xFFE0001Fu) == 0xD4200000u;
}

static void mark_data(struct a64x_image_xlate *x, uint64_t from, uint64_t to)
{
    for (uint64_t k = from; k < to; k++) {
        if (x->data[k >> 3] & (1u << (k & 7)))
            continue;
        x->data[k >> 3] |= (uint8_t)(1u << (k & 7));
        x->island_words++;
    }
}

int a64x_pt_code_map(const struct a64x_macho *m, uint32_t map_flags, struct a64x_image_xlate *x)
{
    if (a64x_image_islands(m, map_flags, x))
        return -1;
    for (uint32_t r = 0; r < m->nranges; r++) {
        uint64_t lo = m->ranges[r].lo, hi = m->ranges[r].hi;
        if (lo < m->exec_fileoff || hi > m->exec_fileoff + m->exec_filesize)
            continue;
        uint64_t k0 = (lo - m->exec_fileoff) / 4, k1 = (hi - m->exec_fileoff) / 4, piece = k0;
        for (uint64_t k = k0; k < k1; k++) {
            uint32_t w = rd32(m->base + m->exec_fileoff + 4 * k);
            bool data = x->data[k >> 3] & (1u << (k & 7));
            if (data || !(w >> 16)) {
                mark_data(x, piece, k);
                piece = k + 1;
            } else if (ends_flow(w)) {
                piece = k + 1;
            }
        }
        mark_data(x, piece, k1);
    }
    return 0;
}

struct hole {
    uint64_t off;
};

struct shared {
    uint32_t word;
    uint8_t variant;
    bool spills;
    uint64_t off;
};

struct pt_site {
    uint64_t off;
    uint32_t w, dead, vdead;
    uint8_t cls;
    bool can_share;
    bool placed;
};

struct pt {
    const struct a64x_macho *m;
    uint8_t *out;
    const uint8_t *data, *entries;
    uint8_t *chk_head, *chk_body, *chk_free, *inlined;
    const struct a64x_pt_edit *edits;
    size_t nedits;
    uint64_t *fstarts;
    size_t nfs;
    struct hole *h3, *h5;
    size_t n3, n5, cap3, cap5;
    uint64_t tail, tail_end;
    struct shared *sh;
    size_t nsh, capsh;
    struct a64x_pt_result *r;
    void *walk_buf;
    struct a64x_walk walk; /* FN_MAX_WORDS words: a whole function, or the window after a site */
    uint64_t consumed_checks;
    bool oom;
};

struct hole_ctx {
    struct pt *p;
    uint64_t page;
};

static bool bit_get(const struct a64x_macho *m, const uint8_t *bits, uint64_t off)
{
    if (!bits || off < m->exec_fileoff || off - m->exec_fileoff >= m->exec_filesize)
        return false;
    uint64_t k = (off - m->exec_fileoff) / 4;
    return (bits[k >> 3] & (1u << (k & 7))) != 0;
}

static void bit_set(const struct a64x_macho *m, uint8_t *bits, uint64_t off)
{
    uint64_t k = (off - m->exec_fileoff) / 4;
    bits[k >> 3] |= (uint8_t)(1u << (k & 7));
}

static void bit_clr(const struct a64x_macho *m, uint8_t *bits, uint64_t off)
{
    uint64_t k = (off - m->exec_fileoff) / 4;
    bits[k >> 3] &= (uint8_t)~(1u << (k & 7));
}

static uint32_t dead_check_len(uint32_t head_word)
{
    return (head_word == 0xD50323FFu || head_word == 0xD50323BFu) ? 4u : 6u;
}

static void mark_free_check(void *ctx, uint32_t index, uint32_t nwords)
{
    (void)nwords;
    struct hole_ctx *hc = ctx;
    if (index > 0)
        bit_set(hc->p->m, hc->p->chk_free, hc->page + 4ull * (index - 1));
}

static void push_hole(struct pt *p, uint64_t off, uint32_t nwords)
{
    struct hole **h = nwords >= 5 ? &p->h5 : &p->h3;
    size_t *n = nwords >= 5 ? &p->n5 : &p->n3, *cap = nwords >= 5 ? &p->cap5 : &p->cap3;
    if (*n == *cap) {
        size_t nc = *cap ? *cap * 2 : 256;
        struct hole *nh = realloc(*h, nc * sizeof(**h));
        if (!nh) {
            p->oom = true;
            return;
        }
        *h = nh;
        *cap = nc;
    }
    (*h)[(*n)++] = (struct hole){off};
    p->r->hole_words += nwords;
}

static bool is_code(void *ctx, uint64_t off)
{
    struct pt *p = ctx;
    return a64x_image_is_code(p->m, p->data, off);
}

static bool is_entered(void *ctx, uint64_t off)
{
    struct pt *p = ctx;
    return a64x_pt_entered(p->m, p->entries, off);
}

static int cmp_u64(const void *a, const void *b)
{
    uint64_t x = *(const uint64_t *)a, y = *(const uint64_t *)b;
    return x < y ? -1 : x > y;
}

static void load_function_starts(struct pt *p)
{
    const struct a64x_macho *m = p->m;
    if (!m->fs_size)
        return;
    p->fstarts = malloc((size_t)m->fs_size * sizeof(uint64_t));
    if (!p->fstarts)
        return;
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
        if (addr >= m->exec_vmaddr && addr < m->exec_vmaddr + m->exec_filesize)
            p->fstarts[p->nfs++] = addr - m->exec_vmaddr + m->exec_fileoff;
    }
    qsort(p->fstarts, p->nfs, sizeof(uint64_t), cmp_u64);
}

/* registers dead at the site (x30 included), over its whole function when its bounds are known */
static void liveness(const struct pt *p, uint64_t site, bool vtemps, uint32_t *dead, uint32_t *vdead)
{
    const struct a64x_macho *m = p->m;
    uint64_t exec_end = m->exec_fileoff + m->exec_filesize;
    size_t lo = 0, hi = p->nfs;
    while (lo < hi) {
        size_t mid = (lo + hi) / 2;
        if (p->fstarts[mid] <= site)
            lo = mid + 1;
        else
            hi = mid;
    }
    *vdead = 0;
    if (lo > 0) {
        uint64_t start = p->fstarts[lo - 1], end = lo < p->nfs ? p->fstarts[lo] : exec_end;
        if ((end - start) / 4 <= FN_MAX_WORDS) {
            const uint32_t *fn = (const uint32_t *)(const void *)(m->base + start);
            int n = (int)((end - start) / 4), at = (int)((site - start) / 4);
            *dead = a64x_dead_regs_flow_fn(fn, n, at, LIVE_CANDIDATES, LIVE_BUDGET, &p->walk);
            if (vtemps)
                *vdead = a64x_dead_vregs_flow(fn, n, at, 0xFFFFFFFFu, LIVE_BUDGET, true, &p->walk);
            return;
        }
    }
    uint64_t avail = (exec_end - site) / 4;
    int n = (int)(avail < 16384 ? avail : 16384);
    const uint32_t *w = (const uint32_t *)(const void *)(m->base + site);
    *dead = a64x_dead_regs_flow(w, n, 0, LIVE_CANDIDATES, LIVE_BUDGET, &p->walk);
    if (vtemps)
        *vdead = a64x_dead_vregs_flow(w, n, 0, 0xFFFFFFFFu, LIVE_BUDGET, false, &p->walk);
}

/* the V registers a stub of w uses as temporaries */
static uint32_t vtemps_of(uint32_t w)
{
    uint32_t st[A64X_STUB_MAX], m = 0, r, wr;
    int n = a64x_stub_v(w, 0x100000, 0x200000, (1u << 16) | (1u << 17), 0xFFFF0000u, true, st, A64X_STUB_MAX);
    for (int k = 0; k < n && k < A64X_STUB_MAX; k++) {
        a64x_vregs_public(st[k], &r, &wr);
        m |= r | wr;
    }
    uint32_t ops = (1u << (w & 31)) | (1u << ((w >> 5) & 31)) | (1u << ((w >> 16) & 31)) | (1u << ((w >> 16) & 15)) |
                   (1u << ((w >> 10) & 31));
    return m & 0xFFFF0000u & ~ops;
}

static uint64_t take(struct pt *p, uint32_t n)
{
    if (p->tail + 4ull * n <= p->tail_end) {
        uint64_t at = p->tail;
        p->tail += 4ull * n;
        return at;
    }
    if (n <= 3 && p->n3)
        return p->h3[--p->n3].off;
    if (n <= 5 && p->n5)
        return p->h5[--p->n5].off;
    return 0;
}

/*
 * Holes for an n-word stub that no single place holds, from the top of one stack: neighbours in the file, so the
 * stub's conditional branches still reach across them. Each hole but the last gives its last word to `B next`.
 * Returns how many holes, or 0.
 */
static int pieces(const struct pt *p, uint32_t n, bool big, uint64_t *addr, uint64_t *links, int *nlinks)
{
    const struct hole *h = big ? p->h5 : p->h3;
    const size_t avail = big ? p->n5 : p->n3;
    const uint32_t size = big ? 5 : 3;
    uint32_t k = 0;
    int used = 0;
    *nlinks = 0;
    while (k < n && (size_t)used < avail) {
        uint64_t off = h[avail - 1 - (size_t)used++].off;
        uint32_t room = n - k <= size ? n - k : size - 1;
        for (uint32_t j = 0; j < room; j++)
            addr[k + j] = off + 4ull * j;
        k += room;
        if (k < n)
            links[(*nlinks)++] = off + 4ull * room;
    }
    return k == n ? used : 0;
}

static bool pieces_mixed(const struct pt *p, uint32_t n, uint64_t *addr, uint64_t *links, int *nlinks, size_t *used5,
                         size_t *used3)
{
    size_t u5 = 0, u3 = 0;
    uint32_t k = 0;
    *nlinks = 0;
    while (k < n) {
        uint64_t off = 0;
        uint32_t size = 0;
        if (u5 < p->n5 && (u3 == p->n3 || p->h5[p->n5 - 1 - u5].off >= p->h3[p->n3 - 1 - u3].off)) {
            off = p->h5[p->n5 - 1 - u5++].off;
            size = 5;
        } else if (u3 < p->n3) {
            off = p->h3[p->n3 - 1 - u3++].off;
            size = 3;
        } else {
            return false;
        }
        uint32_t room = n - k <= size ? n - k : size - 1;
        for (uint32_t j = 0; j < room; j++)
            addr[k + j] = off + 4ull * j;
        k += room;
        if (k < n)
            links[(*nlinks)++] = off + 4ull * room;
    }
    *used5 = u5;
    *used3 = u3;
    return true;
}

/* st[0..n), laid out for `laid`, split over holes; returns where it starts and the words it took, or 0 */
static uint64_t place_split(struct pt *p, const uint32_t *st, int n, uint64_t laid, uint64_t *words)
{
    uint64_t addr[A64X_STUB_MAX], links[A64X_STUB_MAX];
    struct a64x_placed placed[2 * A64X_STUB_MAX];
    for (int big = 1; big >= 0; big--) {
        int nlinks, used = pieces(p, (uint32_t)n, big, addr, links, &nlinks);
        int np = used ? a64x_stub_split(st, n, laid, addr, links, nlinks, placed) : -1;
        if (np < 0)
            continue;
        for (int i = 0; i < np; i++)
            wr32(p->out + placed[i].at, placed[i].word);
        *(big ? &p->n5 : &p->n3) -= (size_t)used;
        *words = (uint64_t)np;
        return addr[0];
    }
    if (p->n5 && p->n3) {
        int nlinks;
        size_t u5 = 0, u3 = 0;
        if (pieces_mixed(p, (uint32_t)n, addr, links, &nlinks, &u5, &u3)) {
            int np = a64x_stub_split(st, n, laid, addr, links, nlinks, placed);
            if (np >= 0) {
                for (int i = 0; i < np; i++)
                    wr32(p->out + placed[i].at, placed[i].word);
                p->n5 -= u5;
                p->n3 -= u3;
                *words = (uint64_t)np;
                return addr[0];
            }
        }
    }
    return 0;
}

static uint32_t sh_hash(uint32_t w, uint8_t variant)
{
    return (w * 2654435761u) ^ ((uint32_t)variant * 40503u);
}

static const struct shared *sh_find(const struct pt *p, uint32_t w, uint8_t variant)
{
    if (!p->capsh)
        return NULL;
    size_t mask = p->capsh - 1;
    for (size_t idx = sh_hash(w, variant) & mask;; idx = (idx + 1) & mask) {
        if (!p->sh[idx].off)
            return NULL;
        if (p->sh[idx].word == w && p->sh[idx].variant == variant)
            return &p->sh[idx];
    }
}

static bool sh_put(struct pt *p, uint32_t w, uint8_t variant, bool spills, uint64_t off)
{
    if ((p->nsh + 1) * 2 > p->capsh) {
        size_t nc = p->capsh ? p->capsh * 2 : 128;
        struct shared *ns = calloc(nc, sizeof(*ns));
        if (!ns)
            return false;
        size_t mask = nc - 1;
        for (size_t i = 0; i < p->capsh; i++) {
            if (!p->sh[i].off)
                continue;
            size_t idx = sh_hash(p->sh[i].word, p->sh[i].variant) & mask;
            while (ns[idx].off)
                idx = (idx + 1) & mask;
            ns[idx] = p->sh[i];
        }
        free(p->sh);
        p->sh = ns;
        p->capsh = nc;
    }
    size_t mask = p->capsh - 1;
    size_t idx = sh_hash(w, variant) & mask;
    while (p->sh[idx].off)
        idx = (idx + 1) & mask;
    p->sh[idx] = (struct shared){w, variant, spills, off};
    p->nsh++;
    return true;
}

/* a stub for w at a place of its own; shared: returns with RET instead of `b site + 4`. Returns its offset or 0. */
static uint64_t emit(struct pt *p, uint32_t w, uint64_t site, uint32_t dead, uint32_t vdead, bool shared, bool *spills)
{
    uint32_t st[A64X_STUB_MAX];
    int n = a64x_stub_v(w, site, site + 8, dead, vdead, shared, st, A64X_STUB_MAX);
    if (n <= 0 || n > A64X_STUB_MAX)
        return 0;
    uint64_t at = take(p, (uint32_t)n), words = (uint64_t)n;
    if (at && !shared && a64x_stub_v(w, site, at, dead, vdead, false, st, A64X_STUB_MAX) != n)
        return 0;
    if (at) {
        for (int k = 0; k < n; k++)
            wr32(p->out + at + 4ull * k, st[k]);
    } else if (!(at = place_split(p, st, n, site + 8, &words))) {
        return 0;
    }
    p->r->stub_words += words;
    if (spills)
        *spills = a64x_stub_spills(st, n);
    return at;
}

static uint32_t enc_bl(uint64_t from, uint64_t to)
{
    int64_t d = (int64_t)(to - from);
    if (d < -(1ll << 27) || d >= (1ll << 27))
        return 0;
    return 0x94000000u | (uint32_t)((d >> 2) & 0x3FFFFFF);
}

static bool needs_stub(enum a64x_class c, uint32_t w)
{
    uint32_t one;
    return c == A64X_LSE_CAS || c == A64X_LSE_CASP || c == A64X_LSE_LDOP || c == A64X_LSE_SWP || c == A64X_JSCVT ||
           c == A64X_FCMA || c == A64X_RDM || c == A64X_SB ||
           ((c == A64X_PAC_LDRA || c == A64X_FP16) && !a64x_rewrite1(w, &one));
}

struct inline_unit {
    uint64_t lo;
    uint32_t len;
    bool is_check;
};

static bool in_edit_range(const struct pt *p, uint64_t off)
{
    for (size_t i = 0; i < p->nedits; i++) {
        uint64_t lo = p->edits[i].fileoff, hi = lo + p->edits[i].stock_len;
        if (off < hi && off + 4 > lo)
            return true;
    }
    return false;
}

static bool inline_range_ok(const struct pt *p, uint64_t lo, uint32_t len)
{
    for (uint32_t j = 0; j < len; j++) {
        uint64_t a = lo + 4ull * j;
        if (!is_code((void *)p, a) || bit_get(p->m, p->inlined, a) || in_edit_range(p, a))
            return false;
    }
    return true;
}

static bool place_inline_site(struct pt *p, struct pt_site *s, bool allow_checks)
{
    enum a64x_class c = (enum a64x_class)s->cls;
    if (!a64x_class_is_lse(c) || bit_get(p->m, p->inlined, s->off) || in_edit_range(p, s->off))
        return false;
    uint32_t buf[A64X_STUB_MAX];
    int n = a64x_inline_lse(s->w, s->dead & ~(1u << 30), buf, A64X_STUB_MAX);
    if (n <= 0 || n > A64X_STUB_MAX)
        return false;

    const struct a64x_macho *m = p->m;
    const uint64_t exec_lo = m->exec_fileoff, exec_hi = m->exec_fileoff + m->exec_filesize;
    struct inline_unit left[A64X_STUB_MAX], right[A64X_STUB_MAX];
    int nl = 0, nr = 0;
    uint32_t lw = 0, rw = 0;

    uint64_t cur = s->off + 4;
    while (rw < (uint32_t)(n - 1) && nr < A64X_STUB_MAX && cur + 4 <= exec_hi) {
        if (is_entered(p, cur) || !is_code(p, cur) || bit_get(m, p->inlined, cur) || in_edit_range(p, cur))
            break;
        if (bit_get(m, p->chk_head, cur)) {
            if (!allow_checks || !bit_get(m, p->chk_free, cur))
                break;
            uint32_t clen = dead_check_len(rd32(m->base + cur));
            if (cur + 4ull * clen > exec_hi || !inline_range_ok(p, cur, clen))
                break;
            bool ok = true;
            for (uint32_t j = 1; j < clen && ok; j++)
                ok = !is_entered(p, cur + 4ull * j);
            if (!ok)
                break;
            right[nr++] = (struct inline_unit){cur, clen, true};
            rw += clen;
            cur += 4ull * clen;
            continue;
        }
        if (bit_get(m, p->chk_body, cur))
            break;
        if (!a64x_is_pac_nop(rd32(m->base + cur)))
            break;
        right[nr++] = (struct inline_unit){cur, 1, false};
        rw += 1;
        cur += 4;
    }

    if (!is_entered(p, s->off)) {
        cur = s->off;
        while (lw < (uint32_t)(n - 1) && nl < A64X_STUB_MAX && cur >= exec_lo + 4) {
            uint64_t prev = cur - 4;
            if (!is_code(p, prev) || bit_get(m, p->inlined, prev) || in_edit_range(p, prev))
                break;
            if (bit_get(m, p->chk_body, prev)) {
                if (!allow_checks)
                    break;
                uint64_t head = 0;
                uint32_t clen = 0;
                if (prev >= exec_lo + 12 && bit_get(m, p->chk_head, prev - 12) &&
                    dead_check_len(rd32(m->base + prev - 12)) == 4) {
                    head = prev - 12;
                    clen = 4;
                } else if (prev >= exec_lo + 20 && bit_get(m, p->chk_head, prev - 20) &&
                           dead_check_len(rd32(m->base + prev - 20)) == 6) {
                    head = prev - 20;
                    clen = 6;
                } else {
                    break;
                }
                if (!bit_get(m, p->chk_free, head) || !inline_range_ok(p, head, clen))
                    break;
                bool ok = true;
                for (uint32_t j = 1; j < clen && ok; j++)
                    ok = !is_entered(p, head + 4ull * j);
                if (!ok)
                    break;
                left[nl++] = (struct inline_unit){head, clen, true};
                lw += clen;
                cur = head;
                if (is_entered(p, head))
                    break;
                continue;
            }
            if (!a64x_is_pac_nop(rd32(m->base + prev)))
                break;
            left[nl++] = (struct inline_unit){prev, 1, false};
            lw += 1;
            cur = prev;
            if (is_entered(p, prev))
                break;
        }
    }

    if (lw + 1u + rw < (uint32_t)n)
        return false;

    int best_li = -1, best_ri = -1;
    uint32_t best_chks = UINT32_MAX, best_w = UINT32_MAX;
    uint32_t lsum = 0, lchk = 0;
    for (int li = 0; li <= nl; li++) {
        if (li > 0) {
            lsum += left[li - 1].len;
            lchk += left[li - 1].is_check ? 1u : 0u;
        }
        uint32_t rsum = 0, rchk = 0;
        for (int ri = 0; ri <= nr; ri++) {
            if (ri > 0) {
                rsum += right[ri - 1].len;
                rchk += right[ri - 1].is_check ? 1u : 0u;
            }
            uint32_t tot = lsum + 1u + rsum;
            if (tot < (uint32_t)n || tot > A64X_STUB_MAX)
                continue;
            uint32_t chks = lchk + rchk;
            if (chks < best_chks || (chks == best_chks && tot < best_w) ||
                (chks == best_chks && tot == best_w && li < best_li)) {
                best_chks = chks;
                best_w = tot;
                best_li = li;
                best_ri = ri;
            }
        }
    }
    if (best_li < 0)
        return false;

    for (int i = 0; i < best_li; i++) {
        if (left[i].is_check) {
            bit_clr(m, p->chk_free, left[i].lo);
            p->consumed_checks++;
        }
    }
    for (int i = 0; i < best_ri; i++) {
        if (right[i].is_check) {
            bit_clr(m, p->chk_free, right[i].lo);
            p->consumed_checks++;
        }
    }
    uint64_t win_lo = best_li ? left[best_li - 1].lo : s->off;
    for (uint32_t k = 0; k < best_w; k++) {
        uint64_t at = win_lo + 4ull * k;
        wr32(p->out + at, k < (uint32_t)n ? buf[k] : 0xD503201Fu);
        bit_set(m, p->inlined, at);
    }
    p->r->inline_sites++;
    p->r->stats.stubs[c]++;
    p->r->stats.left[c]--;
    p->r->sites++;
    s->placed = true;
    return true;
}

static bool place_shared_site(struct pt *p, struct pt_site *s)
{
    enum a64x_class c = (enum a64x_class)s->cls;
    uint32_t need = a64x_class_uses_vtemps(c) ? vtemps_of(s->w) : 0;
    bool two = (s->dead & ((1u << 16) | (1u << 17))) == ((1u << 16) | (1u << 17));
    bool vfree = need && (s->vdead & need) == need;
    uint8_t variant = (uint8_t)((two ? 1 : 0) | (vfree ? 2 : 0));
    const struct shared *hit = sh_find(p, s->w, variant);
    uint64_t at = hit ? hit->off : 0;
    bool spills = hit ? hit->spills : false;
    if (!at) {
        at = emit(p, s->w, s->off, two ? (1u << 16) | (1u << 17) : 0, vfree ? 0xFFFF0000u : 0, true, &spills);
        if (!at)
            return false;
        if (!sh_put(p, s->w, variant, spills, at)) {
            p->oom = true;
            return false;
        }
        p->r->shared_copies++;
    }
    uint32_t branch = enc_bl(s->off, at);
    if (!branch)
        return false;
    wr32(p->out + s->off, branch);
    p->r->shared_sites++;
    if (spills)
        p->r->spill_sites++;
    p->r->stats.stubs[c]++;
    p->r->stats.left[c]--;
    p->r->sites++;
    s->placed = true;
    return true;
}

static bool place_unique_site(struct pt *p, struct pt_site *s)
{
    enum a64x_class c = (enum a64x_class)s->cls;
    bool spills = false;
    uint64_t at = emit(p, s->w, s->off, s->dead & ~(1u << 30), s->vdead, false, &spills);
    uint32_t branch = at ? a64x_branch(s->off, at) : 0;
    if (!branch)
        return false;
    wr32(p->out + s->off, branch);
    if (spills)
        p->r->spill_sites++;
    p->r->stats.stubs[c]++;
    p->r->stats.left[c]--;
    p->r->sites++;
    s->placed = true;
    return true;
}

static void free_pt(struct pt *p)
{
    free(p->fstarts);
    free(p->h3);
    free(p->h5);
    free(p->sh);
    free(p->walk_buf);
    free(p->chk_head);
    free(p->chk_body);
    free(p->chk_free);
    free(p->inlined);
    free((void *)p->data);
    free((void *)p->entries);
}

/* pass 1: one-word rewrites and dead checks; pass 2: inline LL/SC, then shared BL stubs, then per-site stubs */
static int translate(struct pt *p, uint32_t map_flags, bool allow_inline_checks, char *why, size_t whylen)
{
    const struct a64x_macho *m = p->m;
    size_t bsz = (size_t)(m->exec_filesize / 32 + 1);
    p->chk_head = calloc(bsz, 1);
    p->chk_body = calloc(bsz, 1);
    p->chk_free = calloc(bsz, 1);
    p->inlined = calloc(bsz, 1);
    if (!p->chk_head || !p->chk_body || !p->chk_free || !p->inlined)
        return fail(why, whylen, "out of memory");
    struct a64x_code_map cm = {p, is_code, map_flags, is_entered};
    for (uint64_t off = m->exec_fileoff; off < m->exec_fileoff + m->exec_filesize; off += PAGE) {
        uint32_t in[WORDS] = {0}, now[WORDS];
        uint64_t keep =
            m->exec_fileoff + m->exec_filesize - off < PAGE ? m->exec_fileoff + m->exec_filesize - off : PAGE;
        memcpy(in, m->base + off, keep);
        (void)a64x_translate_page(in, now, WORDS, off, &cm, NULL, 0, &p->r->stats);
        struct hole_ctx hc = {p, off};
        if (!(map_flags & A64X_MAP_NO_PAC)) {
            uint32_t pre[WORDS];
            memcpy(pre, now, sizeof(pre));
            (void)a64x_dead_checks(in, now, WORDS, off, &cm, mark_free_check, &hc);
            for (uint32_t x = 0; x < keep / 4; x++) {
                if (now[x] != pre[x] && (now[x] == 0x14000004u || now[x] == 0x14000006u)) {
                    uint32_t clen = now[x] & 0xFu;
                    bit_set(m, p->chk_head, off + 4ull * x);
                    for (uint32_t j = 0; j < clen; j++)
                        bit_set(m, p->chk_body, off + 4ull * (x + j));
                }
            }
        }
        memcpy(p->out + off, now, keep);
    }
    if (p->oom)
        return fail(why, whylen, "out of memory");
    struct pt_site *sites = NULL;
    size_t nsites = 0, capsites = 0;
    for (uint64_t off = m->exec_fileoff; off + 4 <= m->exec_fileoff + m->exec_filesize; off += 4) {
        uint32_t w = rd32(m->base + off);
        enum a64x_class c = a64x_classify(w);
        if (c == A64X_OK || !needs_stub(c, w) || !is_code(p, off))
            continue;
        if ((map_flags & A64X_MAP_NO_PAC) && a64x_class_is_pac(c))
            continue;
        if (nsites == capsites) {
            size_t nc = capsites ? capsites * 2 : 128;
            struct pt_site *ns = realloc(sites, nc * sizeof(*ns));
            if (!ns) {
                free(sites);
                return fail(why, whylen, "out of memory");
            }
            sites = ns;
            capsites = nc;
        }
        uint32_t dead, vdead;
        liveness(p, off, a64x_class_uses_vtemps(c), &dead, &vdead);
        bool can_share = ((dead >> 30) & 1) && c != A64X_PAC_LDRA && !(a64x_stub_gprs(w) & (1u << 30));
        sites[nsites++] = (struct pt_site){off, w, dead, vdead, (uint8_t)c, can_share, false};
    }
    if (!(map_flags & A64X_MAP_NO_PAC)) {
        for (size_t i = 0; i < nsites; i++)
            (void)place_inline_site(p, &sites[i], false);
        if (allow_inline_checks) {
            for (size_t i = 0; i < nsites; i++) {
                if (!sites[i].placed)
                    (void)place_inline_site(p, &sites[i], true);
            }
        }
        for (uint64_t off = m->exec_fileoff; off + 4 <= m->exec_fileoff + m->exec_filesize; off += 4) {
            if (!bit_get(m, p->chk_head, off) || bit_get(m, p->inlined, off))
                continue;
            p->r->dead_checks++;
            if (bit_get(m, p->chk_free, off)) {
                uint32_t clen = dead_check_len(rd32(m->base + off));
                push_hole(p, off + 4, clen - 1);
            }
        }
        if (p->oom) {
            free(sites);
            return fail(why, whylen, "out of memory");
        }
    }
    for (size_t i = 0; i < nsites; i++) {
        if (!sites[i].placed && sites[i].can_share)
            (void)place_shared_site(p, &sites[i]);
        if (p->oom) {
            free(sites);
            return fail(why, whylen, "out of memory");
        }
    }
    for (size_t i = 0; i < nsites; i++) {
        if (sites[i].placed)
            continue;
        if (!place_unique_site(p, &sites[i])) {
            uint32_t w = sites[i].w;
            uint64_t off = sites[i].off;
            free(sites);
            return fail(why, whylen, "no room for the stub of %08x at 0x%llx (%llu tail words, holes used)", w,
                        (unsigned long long)off, (unsigned long long)p->r->tail_words);
        }
    }
    free(sites);
    return 0;
}

static int fallback(struct a64x_pt_result *r, const char *fmt, ...) __attribute__((format(printf, 2, 3)));

static int fallback(struct a64x_pt_result *r, const char *fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(r->why, sizeof(r->why), fmt, ap);
    va_end(ap);
    r->status = A64X_PT_FALLBACK;
    return 0;
}

int a64x_pretranslate_edits(const struct a64x_macho *m, uint8_t *out, const struct a64x_pt_edit *edits, size_t nedits,
                            struct a64x_pt_result *r, char *err, size_t errlen)
{
    memset(r, 0, sizeof(*r));
    memcpy(out, m->base, m->size);
    uint64_t sig_off, sig_size;
    bool signed_ok = !a64x_cs_find(m->base, m->size, &sig_off, &sig_size) &&
                     !a64x_cs_check(m->base, m->size, sig_off, sig_size, r->cdhash_in, NULL, 0);
    enum a64x_kind kind = a64x_kind_of(m->cputype, m->cpusubtype, m->marked);
    if (kind == A64X_KIND_NATIVE || kind == A64X_KIND_MARKED) {
        if (nedits)
            return fail(err, errlen, "edits requested for an already native or marked slice");
        r->status = A64X_PT_UNCHANGED;
        return 0;
    }
    if (!signed_ok) {
        if (nedits)
            return fail(err, errlen, "no valid ad hoc SHA-256 signature");
        return fallback(r, "no valid ad hoc SHA-256 signature");
    }
    if (m->nexec != 1) {
        if (nedits)
            return fail(err, errlen, "%u executable segments", m->nexec);
        return fallback(r, "%u executable segments", m->nexec);
    }
    uint32_t map_flags = kind == A64X_KIND_ARM64 ? A64X_MAP_NO_PAC : 0;
    struct a64x_image_xlate islands;
    if (a64x_pt_code_map(m, map_flags, &islands))
        return fail(err, errlen, "out of memory");
    struct pt p = {.m = m, .out = out, .data = islands.data, .edits = edits, .nedits = nedits, .r = r};
    r->island_words = islands.island_words;
    a64x_pt_tail(m, &p.tail, &p.tail_end);
    uint64_t tlo = p.tail, thi = p.tail_end;
    r->tail_words = (p.tail_end - p.tail) / 4;
    load_function_starts(&p);
    p.walk_buf = malloc(A64X_WALK_BYTES(FN_MAX_WORDS));
    p.walk = a64x_walk_in(p.walk_buf, FN_MAX_WORDS);
    p.entries = a64x_pt_entries(m, p.data);
    int rc = !p.walk_buf ? fail(r->why, sizeof(r->why), "out of memory")
             : p.entries ? translate(&p, map_flags, true, r->why, sizeof(r->why))
                         : fail(r->why, sizeof(r->why), "no entry map (out of memory or unreadable fixups)");
    if (rc && p.consumed_checks && !p.oom) {
        /* Retry preserving dead-check holes for shared out-of-line stubs when a zero-tail slice runs tight. */
        uint8_t cdhash_in[A64X_CDHASH_SIZE];
        memcpy(cdhash_in, r->cdhash_in, sizeof(cdhash_in));
        memset(r, 0, sizeof(*r));
        memcpy(r->cdhash_in, cdhash_in, sizeof(cdhash_in));
        r->island_words = islands.island_words;
        r->tail_words = (thi - tlo) / 4;
        memcpy(out, m->base, m->size);
        free(p.h3);
        free(p.h5);
        free(p.sh);
        free(p.chk_head);
        free(p.chk_body);
        free(p.chk_free);
        free(p.inlined);
        p.h3 = p.h5 = NULL;
        p.n3 = p.n5 = p.cap3 = p.cap5 = 0;
        p.sh = NULL;
        p.nsh = p.capsh = 0;
        p.chk_head = p.chk_body = p.chk_free = p.inlined = NULL;
        p.tail = tlo;
        p.tail_end = thi;
        p.consumed_checks = 0;
        rc = translate(&p, map_flags, false, r->why, sizeof(r->why));
    }
    if (rc) {
        free_pt(&p);
        memcpy(out, m->base, m->size);
        if (nedits)
            return fail(err, errlen, "%s", r->why);
        r->status = A64X_PT_FALLBACK;
        return 0;
    }
    if (nedits && a64x_pt_apply_edits(m, p.data, tlo, thi, out, edits, nedits, err, errlen)) {
        free_pt(&p);
        memcpy(out, m->base, m->size);
        return -1;
    }
    free_pt(&p);
    for (uint64_t off = m->exec_fileoff; off + 4 <= m->exec_fileoff + m->exec_filesize; off += 4)
        r->changed += rd32(out + off) != rd32(m->base + off);
    struct a64x_fips fips;
    if (a64x_pt_fips(m, m->base, &fips))
        r->fips_mac = a64x_fips_rewrite(m->base + fips.text_fileoff, out + fips.text_fileoff, fips.text_size,
                                        out + fips.mac_fileoff);
    wr32(out + 28, A64X_PRETRANSLATED);
    if (a64x_cs_rehash(out, m->size, sig_off, sig_size, r->cdhash_out, r->why, sizeof(r->why))) {
        memcpy(out, m->base, m->size);
        if (nedits)
            return fail(err, errlen, "%s", r->why);
        r->status = A64X_PT_FALLBACK;
        return 0;
    }
    r->status = A64X_PT_TRANSLATED;
    r->why[0] = 0;
    return 0;
}

int a64x_pretranslate(const struct a64x_macho *m, uint8_t *out, struct a64x_pt_result *r, char *err, size_t errlen)
{
    return a64x_pretranslate_edits(m, out, NULL, 0, r, err, errlen);
}
