// SPDX-License-Identifier: MIT
#pragma once
#import "TegraGM20BMetalInternal.h"
#import "TegraGM20BMetalStandIns.h"
#include "pass_fusion.h"
#include "attachment_lifetime.h"
#include "xr_pools.h"

#include <set>

inline bool canFusePassHeaders(const SwitchMetalPass &first, const SwitchMetalPass &next, bool coalesceClears = false)
{
    if (first.colorMask != next.colorMask || first.depth != next.depth || first.width != next.width ||
        first.height != next.height || first.layers != next.layers || first.positions.count || next.positions.count ||
        (!first.depth && first.testsHiddenZeta) || (!next.depth && next.testsHiddenZeta))
        return false;
    bool target = false;
    for (uint8_t m = first.colorMask; m; m &= uint8_t(m - 1)) {
        const size_t i = size_t(__builtin_ctz(m));
        const auto &a = first.color[i], &b = next.color[i];
        if (a.texture != b.texture || a.level != b.level || a.slice != b.slice)
            return false;
        if (!a.texture)
            continue;
        target = true;
        if (a.resolve || b.resolve)
            return false;
        const bool carries = a.store == MTLStoreActionStore && b.load == MTLLoadActionLoad;
        if (!carries && !(coalesceClears && b.load == MTLLoadActionClear))
            return false;
    }
    if (first.depth) {
        for (size_t i = 0; i < 2; ++i) {
            const auto &a = first.zeta[i], &b = next.zeta[i];
            if (a.texture != b.texture || a.level != b.level || a.slice != b.slice)
                return false;
            if (!a.texture)
                continue;
            target = true;
            if (a.resolve || b.resolve)
                return false;
            const bool carries = a.store == MTLStoreActionStore && b.load == MTLLoadActionLoad;
            if (!carries && !(coalesceClears && b.load == MTLLoadActionClear))
                return false;
        }
    }
    return target;
}

inline bool isClearOnlyPassHeader(const SwitchMetalPlanBegin &header)
{
    return !header.rasterCount && !header.hasNonDraw && !header.unfinalDraws && !header.hasWaitFence;
}

inline size_t &gm20bAheadStepUntil()
{
    static thread_local size_t until = SIZE_MAX;
    return until;
}

// The pass's attachments and resources from what its recording kept (SwitchMetalPass, the plan's range facts): no message to
// its descriptor or its objects, and nothing retained. `fresh`/`standInFresh`: shadows and stand-ins already current before
// this pass, so only textures this pass itself would need to refresh or draw a stand-in for make it unsafe to fuse.
__attribute__((objc_externally_retained)) inline gm20b::FusionPass
fusionPass(SwitchMetalCommandBuffer *cb, size_t begin, bool own = false,
           const std::set<__unsafe_unretained SwitchMetalTexture *> *fresh = nullptr,
           const SwitchMetalStandInFresh *standInFresh = nullptr)
{
    SWITCH_METAL_ENCODE_SPAN(Fusion);
    const auto &header = own ? cb->_plan.ownBegin(begin) : cb->_plan.begin(begin);
    const SwitchMetalPass &pass = own ? cb->_passes.own(header.pass) : cb->_passes[header.pass];
    gm20b::FusionPass result;
    result.width = pass.width;
    result.height = pass.height;
    result.layers = pass.layers;
    // a fused pass's draws take the first pass's sample layout; each Metal pass's hidden depth starts at 1.0
    result.bodySafe =
        !pass.positions.count && (pass.depth || !pass.testsHiddenZeta) && !header.hasNonDraw && !header.unfinalDraws;
    result.clearOnly = isClearOnlyPassHeader(header);
    std::array<__unsafe_unretained SwitchMetalTexture *, 10> targets{};
    auto attachment = [&](size_t slot, __unsafe_unretained id object, NSUInteger level, NSUInteger slice,
                          MTLLoadAction load, MTLStoreAction store, bool resolve) {
        if (!object)
            return;
        __unsafe_unretained SwitchMetalTexture *texture = (SwitchMetalTexture *)object;
        const auto &t = texture->_raw;
        targets[slot] = texture;
        auto &a = result.attachments[slot];
        a.identity = uintptr_t((__bridge void *)texture);
        a.level = level;
        a.slice = slice;
        a.loads = load == MTLLoadActionLoad;
        a.clears = load == MTLLoadActionClear;
        a.stores = store == MTLStoreActionStore;
        a.resolves = resolve;
        a.native = gm20b::fusionTargetEligible(t, level | slice);
    };
    for (size_t i = 0; i < 8; ++i) {
        const auto &a = pass.color[i];
        attachment(i, a.texture, a.level, a.slice, a.load, a.store, a.resolve != nil);
    }
    for (size_t i = 0; i < 2; ++i) {
        const auto &z = pass.zeta[i];
        attachment(8 + i, z.texture, z.level, z.slice, z.load, z.store, z.resolve);
    }
    const size_t end = header.end;
    if (!result.bodySafe)
        return result;
    const auto overlapsTarget = [&](__unsafe_unretained SwitchMetalTexture *texture, uint64_t va, uint64_t cpu,
                                    uint64_t bytes, const gm20b::Import *import) {
        for (__unsafe_unretained SwitchMetalTexture *attachment : targets) {
            if (!attachment)
                continue;
            const auto &t = attachment->_raw;
            const uint64_t size = gm20b::fusionImageBytes(t);
            if (texture == attachment || (import && import == t.import) ||
                gm20b::fusionRangesOverlap(va, bytes, t.va, size) ||
                gm20b::fusionRangesOverlap(cpu, bytes, uintptr_t(t.cpu), size) ||
                (import && t.import &&
                 gm20b::fusionRangesOverlap(import->base, import->bytes, t.import->base, t.import->bytes)))
                return true;
        }
        return false;
    };
    const bool cached = cb->_plan.forEachRangeResource(begin, end, [&](const SwitchMetalRangeResource &use) {
        if (!result.bodySafe)
            return;
        const bool isTexture = use.facts.kind == SwitchMetalResourceKind::Texture,
                   isBuffer = use.facts.kind == SwitchMetalResourceKind::Buffer;
        __unsafe_unretained SwitchMetalTexture *texture = isTexture ? (__bridge SwitchMetalTexture *)use.object : nil;
        __unsafe_unretained SwitchMetalBuffer *buffer = isBuffer ? (__bridge SwitchMetalBuffer *)use.object : nil;
        const bool target = texture && std::find(targets.begin(), targets.end(), texture) != targets.end();
        if ((use.access & gm20b::ResourceUse::Write) && !target) {
            result.bodySafe = false;
            return;
        }
        if (target && !(use.access & (gm20b::ResourceUse::Sample | gm20b::ResourceUse::Explicit)))
            return;
        if (!texture && !buffer)
            return;
        const uint64_t va = texture ? texture->_raw.va : buffer->_raw.va;
        const uint64_t cpu = uintptr_t(texture ? texture->_raw.cpu : buffer->_raw.cpu);
        const uint64_t bytes = texture ? gm20b::fusionImageBytes(texture->_raw) : buffer->_raw.length;
        const gm20b::Import *import = texture ? texture->_raw.import : buffer->_raw.import;
        if (overlapsTarget(texture, va, cpu, bytes, import)) {
            result.bodySafe = false;
            return;
        }
        if (!texture)
            return;
        const gm20b::Texture &raw = texture->_raw;
        if (use.access & gm20b::ResourceUse::Sample) {
            const bool needsRefresh =
                raw.texelRows ||
                ((raw.sampled || gm20b::xrPlanesPooled(raw)) &&
                 (raw.surfaceView || texture->_kind == SwitchMetalTextureBuffer || !fresh || !fresh->count(texture)));
            if (needsRefresh) {
                result.bodySafe = false;
                return;
            }
            const bool usesStandIn = raw.standIn && (!raw.xrPlanes || (own && cb->_xrStandIns.count(texture)));
            if (usesStandIn) {
                __unsafe_unretained SwitchMetalTexture *holder = gm20bStandInHolder(texture);
                if (!standInFresh || !standInFresh->count(holder) ||
                    overlapsTarget(nil, raw.standIn->va, uintptr_t(raw.standIn->cpu),
                                   gm20b::fusionImageBytes(*raw.standIn), raw.standIn->import)) {
                    result.bodySafe = false;
                    return;
                }
            }
        }
        if (raw.sampled && overlapsTarget(nil, raw.sampled->va, uintptr_t(raw.sampled->cpu),
                                          gm20b::fusionImageBytes(*raw.sampled), raw.sampled->import)) {
            result.bodySafe = false;
            return;
        }
        // a converted or two-plane texture is read through its planes (or an image drawn from them between passes)
        if (raw.converted() || raw.xrPlanes) {
            for (const gm20b::Texture *plane : {raw.luma, raw.chroma}) {
                if (!plane || plane->memoryless)
                    continue;
                if (overlapsTarget(nil, plane->va, uintptr_t(plane->cpu), gm20b::fusionImageBytes(*plane),
                                   plane->import) ||
                    (plane->sampled &&
                     overlapsTarget(nil, plane->sampled->va, uintptr_t(plane->sampled->cpu),
                                    gm20b::fusionImageBytes(*plane->sampled), plane->sampled->import))) {
                    result.bodySafe = false;
                    return;
                }
            }
        }
    });
    if (!cached)
        result.bodySafe = false;
    return result;
}

__attribute__((objc_externally_retained)) inline bool fusionTestedLaidOut(SwitchMetalCommandBuffer *cb, size_t open,
                                                                          size_t next, bool own = false)
{
    const SwitchMetalPass &first =
        own ? cb->_passes.own(cb->_plan.ownBegin(open).pass) : cb->_passes[cb->_plan.begin(open).pass];
    const SwitchMetalPass &pass =
        own ? cb->_passes.own(cb->_plan.ownBegin(next).pass) : cb->_passes[cb->_plan.begin(next).pass];
    __unsafe_unretained SwitchMetalTexture *depth = (SwitchMetalTexture *)pass.zeta[0].texture;
    if (!depth)
        return true;
    if (depth->_raw.format == MTLPixelFormatDepth32Float ||
        (depth->_raw.format == MTLPixelFormatDepth32Float_Stencil8 && !(pass.zetaAspects & 2)))
        return !pass.testsStencil && !first.testsStencil;
    if (depth->_raw.format == MTLPixelFormatDepth16Unorm)
        return !pass.testsStencil && !first.testsStencil && (!pass.shaderTestsDepth || first.shaderTestsDepth);
    return true;
}
