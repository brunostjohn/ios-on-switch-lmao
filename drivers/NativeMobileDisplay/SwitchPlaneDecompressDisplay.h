// SPDX-License-Identifier: BSD-2-Clause-Patent
// Decompresses GPU-compressed (0xdb) detached RGB overlays via GM20B's copy engine into display-owned scanout
// buffers so windows B and C (and VIC conversion/composition) can read them without rejecting or dropping the layer.
// Included in NativeLegacyDisplay's class body; everything except planeDecompressWork runs under the work-loop gate.

struct DecompressedPlane {
    switch_gpu_backing *backing = nullptr;
    uint64_t bytes = 0, allocation = 0, allocationGeneration = 0, content = 0;
    switch_gpu_backing_token promises[SWITCH_GPU_BACKING_PROMISES] = {};
    uint32_t promiseCount = 0;
    tgm_layout srcLayout = {};
    uint32_t pitch = 0;
    bool tiled = false, valid = false;
};

static constexpr unsigned kDecompressedPlanes = 4;
DecompressedPlane *decompressedPlanes = nullptr;

struct PlaneDecompressJob {
    const OriginalLegacySwapRequest *request;
    DecompressedPlane value;
    SwitchNativeScanout source;
    void *sourceHold;
    int target, status;
    uint64_t bytes;
};

PlaneDecompressJob *planeDecompress = nullptr;
bool planeDecompressQueued = false;

static void planeDecompressReleaseHold(void *hold, int)
{
    if (hold)
        tegra_gm20b_surface_unhold(hold);
}

static bool planeDecompressSamePromises(const DecompressedPlane &buffer, const SwitchNativeScanout &scanout)
{
    if (buffer.promiseCount != scanout.promiseCount)
        return false;
    for (uint32_t i = 0; i < buffer.promiseCount; ++i)
        if (buffer.promises[i].engine != scanout.promises[i].engine ||
            buffer.promises[i].queue != scanout.promises[i].queue ||
            buffer.promises[i].reset_generation != scanout.promises[i].reset_generation ||
            buffer.promises[i].value != scanout.promises[i].value)
            return false;
    return true;
}

static bool planeDecompressMatches(const DecompressedPlane &buffer, const SwitchNativeScanout &scanout,
                                   const tgm_layout &block, bool tiled, uint32_t pitch)
{
    const auto &allocation = scanout.allocation;
    return buffer.allocation == allocation.allocation_id &&
           buffer.allocationGeneration == allocation.allocation_generation &&
           buffer.content == allocation.content_generation && planeDecompressSamePromises(buffer, scanout) &&
           buffer.srcLayout.width == block.width && buffer.srcLayout.height == block.height &&
           buffer.srcLayout.bpp == block.bpp && buffer.srcLayout.row_bytes == block.row_bytes &&
           buffer.srcLayout.rows == block.rows && buffer.srcLayout.y_log2 == block.y_log2 &&
           buffer.srcLayout.bytes == block.bytes && buffer.tiled == tiled && (tiled || buffer.pitch == pitch);
}

void planeDecompressFinished()
{
    auto &work = *planeDecompress;
    switch_gpu_backing_token tokens[kPlaneOverlayDependencies];
    const uint32_t tokenCount =
        work.status ? switch_native_scanout_dependencies(work.source, tokens, kPlaneOverlayDependencies) : 0;
    const int status = work.status ? producerFailure(work.status, tokens, tokenCount) : 0;
    if (work.sourceHold) {
        tegra_gm20b_surface_unhold(work.sourceHold);
        work.sourceHold = nullptr;
    }
    switch_native_scanout_release(&work.source);
    auto &target = decompressedPlanes[work.target];
    if (target.backing)
        switch_gpu_backing_release(target.backing);
    target = work.value;
    work.value.backing = nullptr;
    target.valid = !work.status;
    planeDecompressQueued = false;
    transferred = false;
    if (copyStopping)
        return;
    if (!work.status) {
        kickSwapQueue();
    } else if ((latchRetire ? firstUntaken() : pendingSwapRequest()) == work.request) {
        if (sourceUnshown(status, work.request, "overlay decompression")) {
            noteTaken(work.request, mach_absolute_time());
            planeNextSet = false;
            retireSwapUnshown(work.request, kNoBuffer);
        } else {
            native_legacy_transfer_observed(kIOReturnNotReady, work.request, 0);
        }
    }
}

void planeDecompressWork()
{
    auto &work = *planeDecompress;
    work.status = kIOReturnAborted;
    if (!__atomic_load_n(&copyStopping, __ATOMIC_ACQUIRE) && !__atomic_load_n(&copySuspending, __ATOMIC_ACQUIRE)) {
        if (!work.value.backing || work.value.bytes < work.bytes) {
            if (work.value.backing)
                switch_gpu_backing_release(work.value.backing);
            work.value.backing = switch_display_scanout_buffer(size_t(work.bytes));
            work.value.bytes = work.value.backing ? work.bytes : 0;
        }
        if (work.value.backing) {
            const tegra_gm20b_ce_done done = {TEGRA_GM20B_CE_NO_SYNCPT, planeDecompressReleaseHold, work.sourceHold};
            work.status =
                tegra_gm20b_ce_copy_backing(work.source.view.native, work.value.backing, &work.value.srcLayout,
                                            work.value.tiled ? &work.value.srcLayout : nullptr, work.value.pitch,
                                            work.sourceHold ? &done : nullptr, nullptr);
            // Accepted copy now owns sourceHold until GPU retirement runs planeDecompressReleaseHold.
            if (!work.status)
                work.sourceHold = nullptr;
        } else {
            work.status = -12;
        }
    }
    getWorkLoop()->runAction(
        [](OSObject *owner, void *, void *, void *, void *) -> IOReturn {
            static_cast<NativeLegacyDisplay *>(owner)->planeDecompressFinished();
            return kIOReturnSuccess;
        },
        this);
}

void stopPlaneDecompress()
{
    if (!planeDecompress)
        return;
    if (planeDecompress->sourceHold) {
        tegra_gm20b_surface_unhold(planeDecompress->sourceHold);
        planeDecompress->sourceHold = nullptr;
    }
    switch_native_scanout_release(&planeDecompress->source);
    if (planeDecompress->value.backing)
        switch_gpu_backing_release(planeDecompress->value.backing);
    planeDecompressQueued = false;
    IODelete(planeDecompress, PlaneDecompressJob, 1);
    planeDecompress = nullptr;
}

void decompressedStop()
{
    if (!decompressedPlanes)
        return;
    for (unsigned i = 0; i < kDecompressedPlanes; ++i) {
        auto &buffer = decompressedPlanes[i];
        if (buffer.backing)
            switch_gpu_backing_release(buffer.backing);
        buffer = {};
    }
    IODelete(decompressedPlanes, DecompressedPlane, kDecompressedPlanes);
    decompressedPlanes = nullptr;
}

int planeDecompressSlot(OSObject *surface, const native_planes::Layer &layer, uint32_t width, uint32_t height,
                        native_planes::Image &image, const OriginalLegacySwapRequest *request = nullptr)
{
    if (layer.kind != native_planes::kKindBgra && layer.kind != native_planes::kKindRgba)
        return -95;
    SwitchNativeScanout scanout = {};
    const int error = switch_native_scanout_pitch(surface, &scanout);
    if (error) {
        switch_native_scanout_release(&scanout);
        return error;
    }
    if (scanout.pitchOffset || !scanout.view.native || !scanout.lease || !scanout.allocation.pages ||
        !scanout.allocation.page_count) {
        switch_native_scanout_release(&scanout);
        return -95;
    }
    const uint64_t firstPa = scanout.allocation.pages[0] & ~0xfffULL;
    int held = 0;
    void *hold = firstPa ? tegra_gm20b_surface_hold(firstPa, &held) : nullptr;
    tgm_layout block = {};
    int compressed = 0;
    const int info = hold ? tegra_gm20b_surface_held_info(hold, &block, &compressed) : -1;
    const auto fail = [&](int code) {
        if (hold)
            tegra_gm20b_surface_unhold(hold);
        switch_native_scanout_release(&scanout);
        return code;
    };
    if (!hold || info <= 0 || !compressed || block.bpp != 4 || block.width < layer.surface.width ||
        block.height < layer.surface.height || block.y_log2 > 5 || (block.row_bytes & 63) || !block.bytes ||
        block.row_bytes < uint64_t(block.width) * 4)
        return fail(-95);
    native_planes::Image tiledImage;
    if (!native_planes::imageOf(layer, width, height, tiledImage, &block))
        return fail(-95);
    if (!tiledImage.visible) {
        image = tiledImage;
        return fail(-2);
    }
    // Preserve uncompressed block-linear only for 1:1 transposed SCAN_COLUMN overlays; pitch feeds DC A directly
    // for untransposed layers and feeds VIC directly for turned conversions or multi-overlay composition.
    const bool keepTiled = !tiledImage.convert && native_planes::turnOf(layer.transform).transpose;
    const uint32_t pitch = keepTiled ? 0u : layer.surface.stride[0];
    if (!keepTiled && pitch < uint64_t(block.width) * 4)
        return fail(-95);
    const uint64_t bytes = keepTiled ? block.bytes : uint64_t(pitch) * block.height;
    if (!bytes || bytes > kPlaneSlotSpan)
        return fail(-95);
    native_planes::Layer targetLayer = layer;
    targetLayer.surface.allocation = targetLayer.surface.descriptorBytes = bytes;
    if (!native_planes::imageOf(targetLayer, width, height, image, keepTiled ? &block : nullptr))
        return fail(-95);
    if (!decompressedPlanes)
        decompressedPlanes = IONewZero(DecompressedPlane, kDecompressedPlanes);
    if (!decompressedPlanes)
        return fail(-12);
    DecompressedPlane *selected = nullptr;
    for (unsigned i = 0; i < kDecompressedPlanes; ++i) {
        auto &buffer = decompressedPlanes[i];
        if (buffer.valid && planeDecompressMatches(buffer, scanout, block, keepTiled, pitch)) {
            tegra_gm20b_surface_unhold(hold);
            switch_native_scanout_release(&scanout);
            SwitchNativeScanout result = {};
            const int exportError =
                switch_gpu_backing_export_read(buffer.backing, &result.view.producer, &result.lease);
            if (exportError) {
                buffer.valid = false;
                return exportError;
            }
            result.view.native = buffer.backing;
            switch_gpu_backing_retain(result.view.native);
            switch_gpu_backing_describe(result.view.native, &result.allocation);
            return planeMapSnapshot(result, image);
        }
        if (!selected && (!buffer.backing || !convertedBusy(buffer.backing)))
            selected = &buffer;
    }
    if (planeDecompressQueued)
        return fail(planeDecompressMatches(planeDecompress->value, scanout, block, keepTiled, pitch) ? -115 : -11);
    if (!copySource || copyStopping || __atomic_load_n(&copySuspending, __ATOMIC_ACQUIRE))
        return fail(-19);
    if (transferred || planeConversionQueued || !selected)
        return fail(-11);
    if (!planeDecompress)
        planeDecompress = IONewZero(PlaneDecompressJob, 1);
    if (!planeDecompress)
        return fail(-12);
    if (selected->backing)
        convertedReleaseIdle(selected->backing);
    selected->valid = false;
    auto &work = *planeDecompress;
    work = {};
    work.request = request;
    work.target = int(selected - decompressedPlanes);
    work.bytes = bytes;
    work.source = scanout;
    scanout = {};
    work.sourceHold = hold;
    hold = nullptr;
    work.value = *selected;
    if (work.value.backing)
        switch_gpu_backing_retain(work.value.backing);
    auto *value = &work.value;
    value->allocation = work.source.allocation.allocation_id;
    value->allocationGeneration = work.source.allocation.allocation_generation;
    value->content = work.source.allocation.content_generation;
    value->promiseCount = work.source.promiseCount;
    for (uint32_t i = 0; i < value->promiseCount && i < SWITCH_GPU_BACKING_PROMISES; ++i)
        value->promises[i] = work.source.promises[i];
    value->srcLayout = block;
    value->pitch = pitch;
    value->tiled = keepTiled;
    planeDecompressQueued = transferred = true;
    copySource->interruptOccurred(nullptr, nullptr, 0);
    return -115;
}
