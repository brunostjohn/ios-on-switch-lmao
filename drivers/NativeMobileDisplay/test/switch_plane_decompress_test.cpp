// SPDX-License-Identifier: BSD-2-Clause-Patent
#include <gtest/gtest.h>
#include <array>
#include <cstddef>
#include <cstdlib>
#include <cstring>
#include <functional>
#include <vector>
#include "../NativePlanes.h"
#include "../../TegraDisplayFlip/TegraScanoutCopy.h"
#include "../../TegraGM20B/TegraGM20BCopy.h"
#include "../../TegraVIC/SwitchNativeScanout.h"
#include "../SwitchScanoutBuffer.h"
#include "display_dc_test_model.h"

#define IONewZero(type, count)         static_cast<type *>(std::calloc(count, sizeof(type)))
#define IODelete(pointer, type, count) std::free(pointer)

struct switch_gpu_backing {
    uint64_t id, content, bytes;
    unsigned refs;
};

struct switch_gpu_cpu_lease {};

struct OriginalLegacySwapRequest {
    uint32_t swap = 0;
};

class OSObject {};

using display_test::IOReturn;
using display_test::panic;
constexpr int kIOReturnSuccess = 0, kIOReturnNotReady = -10, kIOReturnAborted = -14;

namespace {
unsigned allocations, copies, leases, backingCount, observations, activeHolds;
bool offGate, hasDstLayout, sourceCompressed;
int pitchError, copyError, exportError, tokenFailure, heldResult;
uint32_t lastDstPitch;
tgm_layout sourceLayout, lastSrcLayout, lastDstLayout;
std::vector<tegra_gm20b_ce_done> pendingDones;
switch_gpu_cpu_lease lease;
uint64_t pages[4096];
switch_gpu_backing *sourceBacking;
uint64_t sourcePitchOffset;
uint32_t sourcePromiseCount;
switch_gpu_backing_token sourcePromises[SWITCH_GPU_BACKING_PROMISES];

uint64_t mach_absolute_time()
{
    return 100;
}

void native_legacy_transfer_observed(int, const OriginalLegacySwapRequest *, uint64_t)
{
    ++observations;
}

void IOLog(const char *, ...)
{}
}  // namespace

switch_gpu_backing *switch_display_scanout_buffer(size_t bytes)
{
    EXPECT_TRUE(offGate);
    ++allocations;
    ++backingCount;
    return new switch_gpu_backing{allocations + 10, 0, bytes, 1};
}

extern "C" void switch_gpu_backing_retain(switch_gpu_backing *backing)
{
    ++backing->refs;
}

extern "C" void switch_gpu_backing_release(switch_gpu_backing *backing)
{
    if (!--backing->refs) {
        --backingCount;
        delete backing;
    }
}

extern "C" void switch_gpu_backing_describe(switch_gpu_backing *backing, switch_gpu_backing_info *info)
{
    *info = {};
    info->allocation_id = backing->id;
    info->allocation_generation = 1;
    info->content_generation = backing->content;
    info->pages = pages;
    info->page_count = uint32_t((backing->bytes + 4095) >> 12);
}

extern "C" int switch_gpu_backing_tokens_failure(const switch_gpu_backing_token *, uint32_t)
{
    return tokenFailure;
}

extern "C" int switch_gpu_backing_export_read(switch_gpu_backing *backing, switch_gpu_backing_token *producer,
                                              switch_gpu_snapshot_lease *out)
{
    if (exportError)
        return exportError;
    *out = {&lease, backing, 0};
    *producer = {backing->content + (uint64_t(3) << 32), 1, SWITCH_GPU_ENGINE_GM20B, 7};
    ++leases;
    return 0;
}

int switch_native_scanout_pitch(OSObject *, SwitchNativeScanout *scanout)
{
    *scanout = {};
    if (pitchError)
        return pitchError;
    scanout->view.native = sourceBacking;
    switch_gpu_backing_retain(sourceBacking);
    scanout->view.producer = {sourceBacking->content, 1, SWITCH_GPU_ENGINE_GM20B, 5};
    scanout->lease = {&lease, sourceBacking, 0};
    ++leases;
    switch_gpu_backing_describe(sourceBacking, &scanout->allocation);
    scanout->allocation.content_generation += sourcePromiseCount;
    scanout->promiseCount = sourcePromiseCount;
    for (uint32_t i = 0; i < sourcePromiseCount; ++i)
        scanout->promises[i] = sourcePromises[i];
    scanout->pitchOffset = sourcePitchOffset;
    return 0;
}

void switch_native_scanout_release(SwitchNativeScanout *scanout)
{
    if (scanout->lease)
        --leases;
    if (scanout->view.native)
        switch_gpu_backing_release(scanout->view.native);
    *scanout = {};
}

extern "C" void *tegra_gm20b_surface_hold(uint64_t, int *tiled)
{
    *tiled = heldResult > 0 ? 1 : 0;
    if (heldResult < 0)
        return nullptr;
    ++activeHolds;
    return reinterpret_cast<void *>(uintptr_t(0x1000 + activeHolds));
}

extern "C" void tegra_gm20b_surface_unhold(void *hold)
{
    ASSERT_NE(hold, nullptr);
    ASSERT_GT(activeHolds, 0u);
    --activeHolds;
}

extern "C" int tegra_gm20b_surface_held_info(const void *, tgm_layout *layout, int *compressed)
{
    if (layout)
        *layout = sourceLayout;
    if (compressed)
        *compressed = sourceCompressed ? 1 : 0;
    return heldResult;
}

extern "C" int tegra_gm20b_ce_copy_backing(switch_gpu_backing *source, switch_gpu_backing *destination,
                                           const tgm_layout *srcLayout, const tgm_layout *dstLayout, uint32_t dstPitch,
                                           const tegra_gm20b_ce_done *done, const switch_gpu_copy_ownership *)
{
    EXPECT_TRUE(offGate);
    EXPECT_EQ(source, sourceBacking);
    EXPECT_NE(destination, nullptr);
    ++copies;
    lastSrcLayout = *srcLayout;
    hasDstLayout = dstLayout != nullptr;
    if (dstLayout)
        lastDstLayout = *dstLayout;
    lastDstPitch = dstPitch;
    if (copyError)
        return copyError;
    ++destination->content;
    if (done && done->fn)
        pendingDones.push_back(*done);
    return 0;
}

namespace {
struct NativeLegacyDisplay : display_test::CopyThreadDisplayBase<OSObject, OriginalLegacySwapRequest> {
    static constexpr unsigned kPlaneSlots = 8;
    static constexpr unsigned kPlaneOverlayDependencies = 3 + SWITCH_GPU_BACKING_PROMISES;
    static constexpr uint64_t kPlaneSlotSpan = 20ULL << 20;

    SwitchNativeScanout snapshots[kPlaneSlots];

    struct Slot {
        SwitchNativeScanout *native = nullptr;
    } planeSlots[kPlaneSlots];

    bool busy[kPlaneSlots] = {};
    bool copySuspending = false;
    bool planeConversionQueued = false;
    unsigned mappings = 0;

    NativeLegacyDisplay()
    {
        loop.beforeAction = [] {
            offGate = false;
        };
        for (unsigned i = 0; i < kPlaneSlots; ++i)
            planeSlots[i].native = &snapshots[i];
    }

    bool planeSlotBusy(int slot) const
    {
        return busy[slot];
    }

    void planeReleaseLease(unsigned slot)
    {
        switch_native_scanout_release(&snapshots[slot]);
    }

    bool convertedBusy(switch_gpu_backing *backing) const
    {
        for (unsigned slot = 0; slot < kPlaneSlots; ++slot)
            if (planeSlots[slot].native && planeSlots[slot].native->view.native == backing && planeSlotBusy(int(slot)))
                return true;
        return false;
    }

    void convertedReleaseIdle(switch_gpu_backing *backing)
    {
        for (unsigned slot = 0; slot < kPlaneSlots; ++slot)
            if (planeSlots[slot].native && planeSlots[slot].native->view.native == backing && !planeSlotBusy(int(slot)))
                planeReleaseLease(slot);
    }

    int planeMapSnapshot(SwitchNativeScanout &snapshot, const native_planes::Image &image, int avoid = -1)
    {
        if (!snapshot.allocation.pages || image.readHigh <= image.readLow ||
            image.readHigh - image.readLow > kPlaneSlotSpan ||
            image.readHigh > (uint64_t(snapshot.allocation.page_count) << 12)) {
            switch_native_scanout_release(&snapshot);
            return -95;
        }
        for (unsigned slot = 0; slot < kPlaneSlots; ++slot) {
            if (int(slot) != avoid && snapshots[slot].lease && snapshots[slot].view.native == snapshot.view.native &&
                snapshots[slot].allocation.content_generation == snapshot.allocation.content_generation) {
                switch_native_scanout_release(&snapshot);
                return int(slot);
            }
        }
        for (unsigned slot = 0; slot < kPlaneSlots; ++slot) {
            if (int(slot) == avoid || busy[slot])
                continue;
            planeReleaseLease(slot);
            snapshots[slot] = snapshot;
            snapshot = {};
            ++mappings;
            return int(slot);
        }
        switch_native_scanout_release(&snapshot);
        return -11;
    }

#include "../SwitchUnshownSource.h"
#include "../SwitchPlaneDecompressDisplay.h"

    ~NativeLegacyDisplay()
    {
        stopPlaneDecompress();
        for (unsigned i = 0; i < kPlaneSlots; ++i)
            planeReleaseLease(i);
        decompressedStop();
    }
};

class PlaneDecompress : public testing::Test {
protected:
    NativeLegacyDisplay *display;
    OriginalLegacySwapRequest request;
    OSObject surface;
    native_planes::Layer layer;
    native_planes::Image image;

    void SetUp() override
    {
        allocations = copies = leases = backingCount = observations = activeHolds = 0;
        offGate = hasDstLayout = false;
        sourceCompressed = true;
        pitchError = copyError = exportError = tokenFailure = 0;
        heldResult = 1;
        lastDstPitch = 0;
        sourceLayout = lastSrcLayout = lastDstLayout = {};
        pendingDones.clear();
        sourcePitchOffset = 0;
        sourcePromiseCount = 0;
        memset(sourcePromises, 0, sizeof(sourcePromises));
        pages[0] = 0x80000000ULL;

        ASSERT_TRUE(tgm_layout_tiled(720, 1280, 4, &sourceLayout));
        sourceBacking = new switch_gpu_backing{1, 3, sourceLayout.bytes, 1};
        ++backingCount;

        display = new NativeLegacyDisplay;
        display->request = &request;

        layer = {};
        layer.kind = native_planes::kKindBgra;
        layer.surface.format = native_planes::fourcc('B', 'G', 'R', 'A');
        layer.surface.width = 720;
        layer.surface.height = 1280;
        layer.surface.stride[0] = 720 * 4;
        layer.surface.planeHeight[0] = 1280;
        layer.surface.allocation = layer.surface.descriptorBytes = sourceLayout.bytes;
        layer.src = {0, 0, 720, 1280};
        layer.dst = {0, 0, 720, 1280};
    }

    void TearDown() override
    {
        retireCe();
        delete display;
        switch_gpu_backing_release(sourceBacking);
        sourceBacking = nullptr;
        EXPECT_EQ(activeHolds, 0u);
        EXPECT_EQ(leases, 0u);
        EXPECT_EQ(backingCount, 0u);
    }

    void retireCe()
    {
        auto callbacks = std::move(pendingDones);
        pendingDones.clear();
        for (const auto &cb : callbacks)
            cb.fn(cb.arg, 0);
    }

    int offer()
    {
        return display->planeDecompressSlot(&surface, layer, 720, 1280, image, &request);
    }

    void work()
    {
        offGate = true;
        display->planeDecompressWork();
        EXPECT_FALSE(offGate);
    }

    int decompress()
    {
        const int first = offer();
        if (first != -115)
            return first;
        work();
        return display->planeDecompress->status ? display->planeDecompress->status : offer();
    }
};

TEST_F(PlaneDecompress, DecompressesPortraitCompressedOverlayToPitchAndReusesCache)
{
    const int slot = decompress();
    ASSERT_GE(slot, 0);
    EXPECT_EQ(copies, 1u);
    EXPECT_EQ(allocations, 1u);
    EXPECT_FALSE(hasDstLayout);
    EXPECT_EQ(lastDstPitch, 720u * 4u);
    EXPECT_EQ(image.surfaceKind, 0u);
    EXPECT_FALSE(image.convert);
    EXPECT_EQ(activeHolds, 1u) << "sourceHold stays pinned until CE GPU retirement";
    retireCe();
    EXPECT_EQ(activeHolds, 0u);

    display->busy[slot] = true;
    EXPECT_EQ(offer(), slot);
    EXPECT_EQ(copies, 1u);
    EXPECT_EQ(allocations, 1u);
    EXPECT_EQ(display->mappings, 1u);
    EXPECT_GT(display->snapshots[slot].view.producer.value, UINT32_MAX);
}

TEST_F(PlaneDecompress, DecompressesLandscapeTurnedOneToOneToUncompressedBlockLinear)
{
    ASSERT_TRUE(tgm_layout_tiled(1280, 720, 4, &sourceLayout));
    ASSERT_EQ(sourceLayout.y_log2, 4u);
    sourceBacking->bytes = sourceLayout.bytes;
    layer.surface.width = 1280;
    layer.surface.height = 720;
    layer.surface.stride[0] = 1280 * 4;
    layer.surface.planeHeight[0] = 720;
    layer.surface.allocation = layer.surface.descriptorBytes = sourceLayout.bytes;
    layer.src = {0, 0, 1280, 720};
    layer.dst = {0, 0, 720, 1280};
    layer.transform = 4;

    const int slot = decompress();
    ASSERT_GE(slot, 0);
    EXPECT_TRUE(hasDstLayout);
    EXPECT_EQ(lastDstLayout.y_log2, 4u);
    EXPECT_EQ(lastDstPitch, 0u);
    EXPECT_FALSE(image.convert);
    EXPECT_NE(image.surfaceKind, 0u);
    EXPECT_NE(image.options & native_planes::kScanColumn, 0u);
}

TEST_F(PlaneDecompress, DecompressesScaledTurnedOverlayToPitchForVicConversion)
{
    ASSERT_TRUE(tgm_layout_tiled(1280, 720, 4, &sourceLayout));
    sourceBacking->bytes = sourceLayout.bytes;
    layer.surface.width = 1280;
    layer.surface.height = 720;
    layer.surface.stride[0] = 1280 * 4;
    layer.surface.planeHeight[0] = 720;
    layer.surface.allocation = layer.surface.descriptorBytes = sourceLayout.bytes;
    layer.src = {0, 0, 1280, 720};
    layer.dst = {0, 0, 360, 640};
    layer.transform = 4;

    const int slot = decompress();
    ASSERT_GE(slot, 0);
    EXPECT_FALSE(hasDstLayout);
    EXPECT_EQ(lastDstPitch, 1280u * 4u);
    EXPECT_TRUE(image.convert);
    EXPECT_EQ(image.surfaceKind, 0u);
    EXPECT_LE(image.readHigh, uint64_t(display->snapshots[slot].allocation.page_count) << 12);
}

TEST_F(PlaneDecompress, DifferentWriterPromiseInvalidatesDecompressCache)
{
    sourcePromiseCount = 1;
    sourcePromises[0] = {10, 1, SWITCH_GPU_ENGINE_PROMISE, 4};
    const int first = decompress();
    ASSERT_GE(first, 0);
    EXPECT_EQ(copies, 1u);
    EXPECT_EQ(offer(), first);

    sourcePromises[0].value = 11;
    const int second = decompress();
    ASSERT_GE(second, 0);
    EXPECT_EQ(copies, 2u);
}

TEST_F(PlaneDecompress, FailedSubmissionReleasesHoldAndRetiresDeadProducerUnshown)
{
    copyError = -5;
    tokenFailure = TEGRA_SCANOUT_SOURCE_GONE;
    EXPECT_EQ(offer(), -115);
    EXPECT_EQ(activeHolds, 1u);
    work();
    EXPECT_EQ(activeHolds, 0u);
    EXPECT_FALSE(display->planeDecompressQueued);
    EXPECT_FALSE(display->transferred);
    EXPECT_EQ(display->unshown, 1u);
    EXPECT_EQ(display->taken, 1u);
    EXPECT_EQ(observations, 0u);
}

TEST_F(PlaneDecompress, SuspendAbortsWithoutSubmittingAndStopReleasesQueuedHold)
{
    EXPECT_EQ(offer(), -115);
    display->copySuspending = true;
    work();
    EXPECT_EQ(copies, 0u);
    EXPECT_EQ(activeHolds, 0u);
    EXPECT_EQ(observations, 1u);

    display->copySuspending = false;
    EXPECT_EQ(offer(), -115);
    EXPECT_EQ(activeHolds, 1u);
    display->stopPlaneDecompress();
    EXPECT_EQ(activeHolds, 0u);
    EXPECT_FALSE(display->planeDecompressQueued);
}

TEST_F(PlaneDecompress, RejectsUncompressedYuvAndOffsetSurfaces)
{
    sourceCompressed = false;
    EXPECT_EQ(offer(), -95);
    sourceCompressed = true;

    sourcePitchOffset = 4096;
    EXPECT_EQ(offer(), -95);
    sourcePitchOffset = 0;

    layer.kind = native_planes::kKindNv12Video;
    EXPECT_EQ(offer(), -95);
    EXPECT_EQ(copies, 0u);
    EXPECT_EQ(activeHolds, 0u);
}
}  // namespace
