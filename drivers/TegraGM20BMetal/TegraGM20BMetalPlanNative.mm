// SPDX-License-Identifier: MIT
#import "TegraGM20BMetalPlanAdapters.h"
#import "TegraGM20BMetalSplitPlan.h"
#include "compute.h"

namespace {

// The plan's bindings onto the encoders. The range's resources were named to the job before its encode
// (encodeRawAttempt) and every one a draw reads is named again where its binding table is built, so a binding names
// none; the command buffer holds every object, so none is retained here.
struct NativePlanSink {
    __unsafe_unretained SwitchMetalCommandBuffer *cb;
    gm20b::CommandBuffer &commands;
    gm20b::RenderEncoder *render;
    gm20b::ComputeEncoder *compute;
    const gm20b::Buffer *bytesChunks;
    const uint8_t *shadowData;
    const uint64_t *viewArrays;
    uint32_t *namedBytesChunk;

    void renderBufferBatch(uint32_t stage, const gm20b::BufferSnapshots &table, uint32_t from, uint32_t to,
                           gm20b::StateCursor &cursor, bool own)
    {
        const auto *entries = table.entriesData(own);
        const auto &toEntry = entries[to];
        const bool hasOld = from != gm20b::kNoSnapshot;
        const uint32_t edited =
            hasOld ? (to == from + 1 ? toEntry.changed : gm20b::BufferSnapshots::kAllSlots) : toEntry.bound;
        if (!hasOld && !edited)
            return;
        const auto *chunks = table.chunksData(own);
        const auto &toHeader = toEntry.header;
        const auto &fromHeader = entries[hasOld ? from : to].header;
        uint32_t slots =
            hasOld ? gm20b::slotsToCompare(edited, from, 31, cursor) : (edited & gm20b::firstSlots<uint32_t>(31));
        if (!slots)
            return;
        SWITCH_METAL_ENCODE_SPAN(Apply);
        const uint32_t stageIdx = stage - 1;
        const bool hasTouchedStrides = stage == 1 && render->hasTouchedStrides();
        uint32_t movedBits = 0;
        uint32_t cachedChunkIdx = UINT32_MAX;
        const gm20b::Buffer *cachedChunk = nullptr;
        uint32_t appliedCount = 0;
        for (; slots; slots &= slots - 1) {
            const uint32_t slot = uint32_t(__builtin_ctz(slots));
            const auto &cur = chunks[toHeader[slot >> 2]][slot & 3];
            if (cur.source == gm20b::BufferBinding::Source::Unset ||
                (hasOld && cur == chunks[fromHeader[slot >> 2]][slot & 3]))
                continue;
            const bool plainStride = stage != 1 || (!hasTouchedStrides && cur.stride == gm20b::kStaticStride);
            if (__builtin_expect(cur.source == gm20b::BufferBinding::Source::Bytes && plainStride, 1)) {
                ++appliedCount;
                SWITCH_METAL_ENCODE_SPAN(Uniforms);
                if (__builtin_expect(cur.chunk != cachedChunkIdx, 0)) {
                    cachedChunkIdx = cur.chunk;
                    cachedChunk = &bytesChunks[cachedChunkIdx];
                    if (__builtin_expect(!namedBytesChunk || *namedBytesChunk != cachedChunkIdx, 0)) {
                        commands.use(*cachedChunk, false);
                        if (namedBytesChunk)
                            *namedBytesChunk = cachedChunkIdx;
                    }
                }
                if (__builtin_expect(!cachedChunk->wc, 0))
                    commands.clean(cachedChunk->cpu + cur.offset, std::max<uint32_t>((cur.length + 255) & ~255u, 256));
                const uint8_t *cpu = cur.shadow
                                         ? shadowData + cur.shadow - 1
                                         : (stage == 1 && cachedChunk->wc ? nullptr : cachedChunk->cpu + cur.offset);
                if (render->setNamedBytesBatched(stageIdx, slot, cachedChunk->va + cur.offset, cur.length, cpu,
                                                 cachedChunk->va))
                    movedBits |= 1u << slot;
            } else if (__builtin_expect(cur.source == gm20b::BufferBinding::Source::Offset && plainStride, 1)) {
                ++appliedCount;
                if (render->setBufferOffsetBatched(stageIdx, slot, cur.offset))
                    movedBits |= 1u << slot;
            } else if (__builtin_expect(cur.source == gm20b::BufferBinding::Source::Buffer && plainStride, 1)) {
                ++appliedCount;
                __unsafe_unretained SwitchMetalBuffer *object = (__bridge SwitchMetalBuffer *)cur.object;
                if (render->setBufferBatched(stageIdx, slot, object ? &object->_raw : nullptr, cur.offset))
                    movedBits |= 1u << slot;
            } else {
                buffer(stage, slot, cur);
            }
        }
        if (movedBits)
            render->finishBuffersMoved(stageIdx, movedBits);
        if (appliedCount)
            SWITCH_METAL_ENCODE_COUNT(Applied, appliedCount);
    }

    void buffer(uint32_t stage, uint32_t slot, const gm20b::BufferBinding &binding)
    {
        SWITCH_METAL_ENCODE_SPAN(Apply);
        SWITCH_METAL_ENCODE_COUNT(Applied);
        if (__builtin_expect(binding.source == gm20b::BufferBinding::Source::Bytes && stage != 3, 1)) {
            if (stage == 1 &&
                __builtin_expect(binding.stride != gm20b::kStaticStride || render->hasTouchedStrides(), 0))
                render->setVertexStride(slot, binding.stride);
            SWITCH_METAL_ENCODE_SPAN(Uniforms);
            const gm20b::Buffer &chunk = bytesChunks[binding.chunk];
            if (__builtin_expect(!chunk.wc, 0))
                commands.clean(chunk.cpu + binding.offset, std::max<uint32_t>((binding.length + 255) & ~255u, 256));
            const uint8_t *cpu = binding.shadow ? shadowData + binding.shadow - 1
                                                : (stage == 1 && chunk.wc ? nullptr : chunk.cpu + binding.offset);
            if (__builtin_expect(!namedBytesChunk || *namedBytesChunk != binding.chunk, 0)) {
                commands.use(chunk, false);
                if (namedBytesChunk)
                    *namedBytesChunk = binding.chunk;
            }
            render->setNamedBytesFast(int(stage), slot, chunk.va + binding.offset, binding.length, cpu, chunk.va);
            return;
        }
        if (stage == 3) {
            if (__builtin_expect(binding.stride != gm20b::kStaticStride || compute->hasTouchedStrides(), 0))
                compute->setBufferStride(slot, binding.stride);
        } else if (stage == 1)
            render->setVertexStride(slot, binding.stride);
        if (binding.source == gm20b::BufferBinding::Source::Offset) {
            if (stage == 3)
                compute->setBufferOffset(slot, binding.offset);
            else
                render->setBufferOffset(stage, slot, binding.offset);
            return;
        }
        if (binding.source == gm20b::BufferBinding::Source::ClockAnchors) {
            compute->setKernelBytes(slot, binding.offset, binding.length);
            return;
        }
        if (binding.source == gm20b::BufferBinding::Source::Bytes) {
            SWITCH_METAL_ENCODE_SPAN(Uniforms);
            const gm20b::Buffer &chunk = bytesChunks[binding.chunk];
            if (__builtin_expect(!chunk.wc, 0))
                commands.clean(chunk.cpu + binding.offset, std::max<uint32_t>((binding.length + 255) & ~255u, 256));
            if (__builtin_expect(!namedBytesChunk || *namedBytesChunk != binding.chunk, 0)) {
                commands.use(chunk, false);
                if (namedBytesChunk)
                    *namedBytesChunk = binding.chunk;
            }
            compute->setNamedBytesAt(slot, chunk.va + binding.offset, binding.length, chunk.va);
            return;
        }
        __unsafe_unretained SwitchMetalBuffer *object = (__bridge SwitchMetalBuffer *)binding.object;
        if (stage == 3)
            compute->setBuffer(slot, object ? &object->_raw : nullptr, binding.offset);
        else
            render->setBuffer(stage, slot, object ? &object->_raw : nullptr, binding.offset);
    }

    void texture(uint32_t stage, uint32_t slot, void *value)
    {
        SWITCH_METAL_ENCODE_SPAN(Apply);
        SWITCH_METAL_ENCODE_COUNT(Applied);
        __unsafe_unretained SwitchMetalTexture *object = (__bridge SwitchMetalTexture *)value;
        if (stage == 3)
            compute->setTexture(slot, object ? &object->_raw : nullptr);
        else
            render->setTexture(int(stage), slot, object ? &object->_raw : nullptr);
    }

    void sampler(uint32_t stage, uint32_t slot, void *value)
    {
        SWITCH_METAL_ENCODE_SPAN(Apply);
        SWITCH_METAL_ENCODE_COUNT(Applied);
        __unsafe_unretained SwitchMetalSampler *object = (__bridge SwitchMetalSampler *)value;
        if (stage == 3)
            compute->setSampler(slot, object ? &object->_raw : nullptr);
        else
            render->setSampler(int(stage), slot, object ? &object->_raw : nullptr);
    }

    void inlineScissor(uint32_t x, uint32_t y, uint32_t w, uint32_t h, bool set)
    {
        SWITCH_METAL_ENCODE_SPAN(Apply);
        SWITCH_METAL_ENCODE_COUNT(Applied);
        if (set)
            render->setScissor(x, y, w, h);
        else
            render->setScissor(0, 0, render->areaWidth(), render->areaHeight());
    }

    void kernel(const gm20b::KernelState &, const gm20b::KernelState *)
    {}

    void raster(const gm20b::RasterState &next, const gm20b::RasterState *previous)
    {
        SWITCH_METAL_ENCODE_SPAN(Apply);
        SWITCH_METAL_ENCODE_COUNT(Applied);
        using R = gm20b::RasterState;
        if (!previous && __builtin_expect((next.set & ~(R::Pipeline | R::Scissor)) == 0, 1)) {
            if (next.set & R::Pipeline) {
                __unsafe_unretained SwitchMetalPipeline *pipeline = (__bridge SwitchMetalPipeline *)next.pipeline;
                render->setPipeline(nativeOf(next));
                render->setAlphaControl(pipeline ? pipeline->_alphaControl : 0);
            }
            if (next.set & R::Scissor) {
                if (__builtin_expect(next.scissors <= 1, 1)) {
                    render->setScissor(next.scissor[0], next.scissor[1], next.scissor[2], next.scissor[3]);
                } else {
                    uint32_t rects[gm20b::kMaxViewports][4];
                    const uint32_t count = std::min<uint32_t>(next.scissors, gm20b::kMaxViewports);
                    for (uint32_t j = 0; j < count; j++)
                        for (uint32_t i = 0; i < 4; i++)
                            rects[j][i] = uint32_t(viewArrays[next.scissorsAt + 4 * j + i]);
                    render->setScissors(rects, count);
                }
            }
            return;
        }
        using gm20b::rasterChanged;
        using gm20b::rasterCleared;
        if (rasterChanged(next, previous, R::Pipeline, &R::pipeline) ||
            rasterChanged(next, previous, R::Pipeline, &R::nativePipeline) ||
            rasterChanged(next, previous, R::Pipeline, &R::nativeVariant) ||
            rasterCleared(next, previous, R::Pipeline)) {
            __unsafe_unretained SwitchMetalPipeline *pipeline = (__bridge SwitchMetalPipeline *)next.pipeline;
            render->setPipeline((next.set & R::Pipeline) ? nativeOf(next) : nullptr);
            render->setAlphaControl((next.set & R::Pipeline) && pipeline ? pipeline->_alphaControl : 0);
        }
        if (rasterChanged(next, previous, R::Scissor, &R::scissor) ||
            rasterChanged(next, previous, R::Scissor, &R::scissors) ||
            rasterChanged(next, previous, R::Scissor, &R::scissorsAt)) {
            if (next.scissors > 1) {
                uint32_t rects[gm20b::kMaxViewports][4];
                const uint32_t count = std::min<uint32_t>(next.scissors, gm20b::kMaxViewports);
                for (uint32_t j = 0; j < count; j++)
                    for (uint32_t i = 0; i < 4; i++)
                        rects[j][i] = uint32_t(viewArrays[next.scissorsAt + 4 * j + i]);
                render->setScissors(rects, count);
            } else {
                render->setScissor(next.scissor[0], next.scissor[1], next.scissor[2], next.scissor[3]);
            }
        } else if (rasterCleared(next, previous, R::Scissor)) {
            render->setScissor(0, 0, render->areaWidth(), render->areaHeight());
        }
        const uint32_t active = next.set | (previous ? previous->set : 0u);
        if (!(active & ~(R::Pipeline | R::Scissor)))
            return;
        if (rasterChanged(next, previous, R::DepthStencil, &R::depthStencil) ||
            rasterCleared(next, previous, R::DepthStencil)) {
            __unsafe_unretained SwitchMetalDepthStencil *depth = (__bridge SwitchMetalDepthStencil *)next.depthStencil;
            render->setDepthStencil((next.set & R::DepthStencil) && depth ? &depth->_raw : nullptr);
        }
        if (rasterChanged(next, previous, R::Viewport, &R::viewport) ||
            rasterChanged(next, previous, R::Viewport, &R::viewports) ||
            rasterChanged(next, previous, R::Viewport, &R::viewportsAt)) {
            if (next.viewports > 1) {
                double viewports[gm20b::kMaxViewports][6];
                const uint32_t count = std::min<uint32_t>(next.viewports, gm20b::kMaxViewports);
                for (uint32_t j = 0; j < count; j++)
                    for (uint32_t i = 0; i < 6; i++)
                        viewports[j][i] = gm20b::stateDouble(viewArrays[next.viewportsAt + 6 * j + i]);
                render->setViewports(viewports, count);
            } else {
                render->setViewport(gm20b::stateDouble(next.viewport[0]), gm20b::stateDouble(next.viewport[1]),
                                    gm20b::stateDouble(next.viewport[2]), gm20b::stateDouble(next.viewport[3]),
                                    gm20b::stateDouble(next.viewport[4]), gm20b::stateDouble(next.viewport[5]));
            }
        } else if (rasterCleared(next, previous, R::Viewport)) {
            render->setViewport(0, 0, double(render->areaWidth()), double(render->areaHeight()), 0, 1);
        }
        if (rasterChanged(next, previous, R::Cull, &R::cull) || rasterCleared(next, previous, R::Cull))
            render->setCullMode(uint8_t(next.cull));
        if (rasterChanged(next, previous, R::Winding, &R::winding) || rasterCleared(next, previous, R::Winding))
            render->setWinding(uint8_t(next.winding));
        if (rasterChanged(next, previous, R::Fill, &R::fill) || rasterCleared(next, previous, R::Fill))
            render->setFillMode(uint8_t(next.fill));
        if (rasterChanged(next, previous, R::DepthClip, &R::depthClip) || rasterCleared(next, previous, R::DepthClip))
            render->setDepthClamp(next.depthClip == MTLDepthClipModeClamp);
        if (rasterChanged(next, previous, R::Blend, &R::blend) || rasterCleared(next, previous, R::Blend)) {
            const float values[4] = {gm20b::stateFloat(next.blend[0]), gm20b::stateFloat(next.blend[1]),
                                     gm20b::stateFloat(next.blend[2]), gm20b::stateFloat(next.blend[3])};
            render->setBlendColor(values);
        }
        if (rasterChanged(next, previous, R::Stencil, &R::stencil) || rasterCleared(next, previous, R::Stencil))
            render->setStencilReference(next.stencil[0], next.stencil[1]);
        if (rasterChanged(next, previous, R::DepthBias, &R::depthBias) || rasterCleared(next, previous, R::DepthBias))
            render->setDepthBias(gm20b::stateFloat(next.depthBias[0]), gm20b::stateFloat(next.depthBias[1]),
                                 gm20b::stateFloat(next.depthBias[2]));
        if (rasterChanged(next, previous, R::Amplification, &R::amplification) ||
            rasterCleared(next, previous, R::Amplification)) {
            uint32_t viewports[kAmplificationMappings], layers[kAmplificationMappings];
            for (uint32_t k = 0; k < kAmplificationMappings; k++) {
                viewports[k] = next.amplification[1 + 2 * k];
                layers[k] = next.amplification[2 + 2 * k];
            }
            render->setAmplification(next.amplification[0], viewports, layers);
        }
    }
};

}  // namespace

// (the command buffer is its caller's, so ARC need not retain it at each command)
__attribute__((objc_externally_retained)) void
encodePlannedDrawState(SwitchMetalCommandBuffer *cb, uint32_t stateIndex, gm20b::CommandBuffer &commands,
                       gm20b::RenderEncoder *render, gm20b::StateCursor &cursor, bool own, uint32_t *namedBytesChunk)
{
    if (cursor.render == stateIndex)
        return;
    NativePlanSink sink{cb,
                        commands,
                        render,
                        nullptr,
                        own ? cb->_bytes.chunks.ownData() : cb->_bytes.chunks.data(),
                        own ? cb->_shadow.ownData() : cb->_shadow.data(),
                        own ? cb->_plan.viewArrays.ownData() : cb->_plan.viewArrays.data(),
                        namedBytesChunk};
    gm20b::applyRenderState(cb->_plan, stateIndex, cursor, sink, own);
}

__attribute__((objc_externally_retained)) void
encodePlannedKernelState(SwitchMetalCommandBuffer *cb, uint32_t stateIndex, gm20b::CommandBuffer &commands,
                         gm20b::ComputeEncoder *compute, gm20b::StateCursor &cursor, bool own, uint32_t *namedBytesChunk)
{
    if (cursor.compute == stateIndex)
        return;
    NativePlanSink sink{cb,
                        commands,
                        nullptr,
                        compute,
                        own ? cb->_bytes.chunks.ownData() : cb->_bytes.chunks.data(),
                        own ? cb->_shadow.ownData() : cb->_shadow.data(),
                        own ? cb->_plan.viewArrays.ownData() : cb->_plan.viewArrays.data(),
                        namedBytesChunk};
    gm20b::applyKernelState(cb->_plan, stateIndex, cursor, sink, own);
}

__attribute__((objc_externally_retained)) void
encodePlannedState(SwitchMetalCommandBuffer *cb, size_t at, gm20b::CommandBuffer &commands,
                   gm20b::RenderEncoder *render, gm20b::ComputeEncoder *compute, gm20b::StateCursor &cursor, bool own,
                   uint32_t *namedBytesChunk)
{
    const auto &operation = own ? cb->_plan.ownOperation(at) : cb->_plan.operation(at);
    const Op op = operation.op;
    if (isPlanDraw(op)) {
        encodePlannedDrawState(cb, cb->_plan.drawAt(operation.payload, own).state, commands, render, cursor, own,
                               namedBytesChunk);
        return;
    }
    if (op == OpRender || op == OpCompute || op == OpEnd) {
        cursor.reset();
        return;
    }
    NativePlanSink sink{cb,
                        commands,
                        render,
                        compute,
                        own ? cb->_bytes.chunks.ownData() : cb->_bytes.chunks.data(),
                        own ? cb->_shadow.ownData() : cb->_shadow.data(),
                        own ? cb->_plan.viewArrays.ownData() : cb->_plan.viewArrays.data(),
                        namedBytesChunk};
    if (op == OpDispatch)
        gm20b::applyKernelState(cb->_plan, cb->_plan.dispatch(at).state, cursor, sink, own);
    else if (op == OpExecuteKernels && cb->_plan.control(at).compute != gm20b::kNoSnapshot)
        gm20b::applyKernelState(cb->_plan, cb->_plan.control(at).compute, cursor, sink, own);
}
