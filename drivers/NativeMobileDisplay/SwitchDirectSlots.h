// SPDX-License-Identifier: BSD-2-Clause-Patent
// The slot entry holding memory (mapped now, into the least recently used slot neither scanned nor asked for, if not yet);
// kNoBuffer when every slot is in use or the pages cannot be had. A surface a slot already holds is snapshotted through
// the backing the slot holds scanned, not looked up in the IOSurface cache again (its lock, every swap).
int directSlotFor(OSObject *surface, IOMemoryDescriptor *memory, uint64_t stride, uint64_t allocation, bool tiled,
                  int *snapshotError = nullptr, bool allowMap = true, bool *mapNeeded = nullptr
#if (defined(DEVELOPMENT) && DEVELOPMENT) || (defined(DEBUG) && DEBUG)
                  ,
                  switch_gpu_scanout_look *lookOut = nullptr
#endif
)
{
    if (snapshotError)
        *snapshotError = 0;
    if (mapNeeded)
        *mapNeeded = false;
    SwitchNativeScanout snapshot = {};
    switch_gpu_backing *held = nullptr;
    int heldSlot = -1;
    for (unsigned k = 0; k < kSlots; ++k) {
        if (slots[k].memory == memory && slots[k].surface == surface) {
            held = scanoutHeld[k];
            heldSlot = static_cast<int>(k);
            break;
        }
    }
    int snap = 0;
    if ((!held || switch_native_scanout_pitch_held(surface, held, &snapshot)) &&
        (snap = switch_native_scanout_pitch(surface, &snapshot)) != 0) {
        if (snapshotError)
            *snapshotError = snap;
        return kNoBuffer;
    }
#if (defined(DEVELOPMENT) && DEVELOPMENT) || (defined(DEBUG) && DEBUG)
    switch_gpu_cpu_lease_look(snapshot.lease.lease, lookOut ? lookOut : &directLook);
#endif
    const uint64_t offset = snapshot.pitchOffset;
    const uint32_t pages = static_cast<uint32_t>((allocation + 4095) / 4096);
    if ((offset & 4095) || offset / 4096 > snapshot.allocation.page_count ||
        pages > snapshot.allocation.page_count - offset / 4096) {
        switch_native_scanout_release(&snapshot);
        return kNoBuffer;
    }
    const auto reuseSlot = [&](unsigned k) -> int {
        auto &slot = slots[k];
        bool tookSnapshot = false;
        if (slot.read && slot.read->lease) {
            if (slot.read->allocation.content_generation != snapshot.allocation.content_generation ||
                (snapshot.promiseCount && !switch_native_scanout_same_promises(*slot.read, snapshot))) {
                if (!directSlotPinned(k)) {
                    switch_native_scanout_release(slot.read);
                    *slot.read = snapshot;
                    tookSnapshot = true;
                } else {
                    switch_native_scanout_release(&snapshot);
                    return kNoBuffer;
                }
            } else {
                switch_native_scanout_release(&snapshot);
            }
        } else {
            *slot.read = snapshot;
            tookSnapshot = true;
        }
        const int entry = kSlot0 + static_cast<int>(k);
        const bool heldTiled = holdLayout(slot, tiled);
        const addr64_t firstPa = slot.firstPa ? slot.firstPa : preparedFirstPa(memory);
        slot.firstPa = firstPa;
        if (surfaceHeldCompressed(slot.layout, firstPa)) {
            if (!directSlotPinned(k))
                dropSlot(k);
            else if (tookSnapshot && slot.read)
                switch_native_scanout_release(slot.read);
            return kNoBuffer;
        }
        slot.used = ++slotUses;
        slot.tiled = heldTiled;
        return entry;
    };
    if (heldSlot >= 0) {
        const auto &slot = slots[heldSlot];
        if (slot.memory == memory && slot.stride == stride && slot.pages == pages && slot.sourceOffset == offset &&
            slot.allocationId == snapshot.allocation.allocation_id &&
            slot.allocationGeneration == snapshot.allocation.allocation_generation)
            return reuseSlot(static_cast<unsigned>(heldSlot));
    }
    int victim = -1;
    for (unsigned k = 0; k < kSlots; ++k) {
        auto &slot = slots[k];
        if (slot.memory == memory && slot.stride == stride && slot.pages == pages && slot.sourceOffset == offset &&
            slot.allocationId == snapshot.allocation.allocation_id &&
            slot.allocationGeneration == snapshot.allocation.allocation_generation)
            return reuseSlot(k);
        if (!directSlotPinned(k) && (victim < 0 || slots[k].used < slots[victim].used))
            victim = static_cast<int>(k);
    }
    if (!allowMap) {
        if (mapNeeded)
            *mapNeeded = true;
        switch_native_scanout_release(&snapshot);
        return kNoBuffer;
    }
    if (victim < 0) {
        switch_native_scanout_release(&snapshot);
        return kNoBuffer;
    }
    auto &slot = slots[victim];
    if (!slot.read)
        slot.read = IONewZero(SwitchNativeScanout, 1);
    if (!slot.read) {
        switch_native_scanout_release(&snapshot);
        return kNoBuffer;
    }
    const bool hadPages = slot.pages != 0;
    EvictedDirectSlot evicted = detachSlot(static_cast<unsigned>(victim));
    const uint64_t iova = kProbeSlot + static_cast<uint64_t>(victim) * kSlotSpan;
    if (memory->prepare(kIODirectionOut) != kIOReturnSuccess) {
        if (hadPages) {
            lockDomain();
            cleanDomain();
            unlockDomain();
        }
        releaseEvictedDirectSlot(evicted);
        switch_native_scanout_release(&snapshot);
        return kNoBuffer;
    }
    lockDomain();
    const bool ok = probeDomain.map(iova, snapshot.allocation.pages + offset / 4096, pages, false);
    if (!ok) {
        probeDomain.unmap(iova, pages);
        cleanDomain();
        unlockDomain();
        releaseEvictedDirectSlot(evicted);
        memory->complete(kIODirectionOut);
        switch_native_scanout_release(&snapshot);
        return kNoBuffer;
    }
    unlockDomain();
    const addr64_t firstPa = preparedFirstPa(memory);
    memory->retain();
    surface->retain();
    auto *storage = slot.read;
    slot = {nullptr,
            surface,
            nullptr,
            stride,
            ++slotUses,
            pages,
            tiled,
            storage,
            snapshot.allocation.allocation_id,
            snapshot.allocation.allocation_generation,
            offset,
            firstPa};
    __atomic_store_n(&slot.memory, memory, __ATOMIC_RELEASE);
    *slot.read = snapshot;
    holdScanoutBacking(static_cast<unsigned>(victim));
    slot.tiled = holdLayout(slot, tiled);
    lockDomain();
    if (hadPages)
        cleanDomain();
    else
        cleanDomainFresh();
    unlockDomain();
    releaseEvictedDirectSlot(evicted);
    if (surfaceHeldCompressed(slot.layout, firstPa)) {
        dropSlot(static_cast<unsigned>(victim));
        return kNoBuffer;
    }
    return kSlot0 + victim;
}

// The slot's layout held for as long as the slot lives, once its surface's GPU client has decided it; the layout the
// kick read until then.
static bool holdLayout(DirectSlot &slot, bool tiled)
{
    if (!slot.layout) {
        const addr64_t pa = slot.firstPa ? slot.firstPa : preparedFirstPa(slot.memory);
        int held = 0;
        slot.layout = pa ? tegra_gm20b_surface_hold(pa & ~0xfffULL, &held) : nullptr;
        if (slot.layout)
            return held != 0;
    }
    return slot.layout ? slot.tiled : tiled;
}

static addr64_t preparedFirstPa(IOMemoryDescriptor *memory)
{
    IOByteCount length = 0;
    return memory->getPhysicalSegment(0, &length, kIOMemoryMapperNone);
}

addr64_t cachedFirstPa(const IOMemoryDescriptor *memory) const
{
    for (unsigned k = 0; k < kSlots; ++k) {
        if (slots[k].memory == memory && slots[k].firstPa)
            return slots[k].firstPa;
    }
    return 0;
}

addr64_t directFirstPa(IOMemoryDescriptor *memory) const
{
    if (const addr64_t pa = cachedFirstPa(memory))
        return pa;
    return surfaceFirstPa(memory);
}

// The GPU driver's word on the surface's pixels (by its first page): the block height of its block-linear layout, -1
// when they are rows.
static addr64_t surfaceFirstPa(IOMemoryDescriptor *memory)
{
    if (!memory || memory->prepare(kIODirectionOut) != kIOReturnSuccess)
        return 0;
    const addr64_t pa = preparedFirstPa(memory);
    memory->complete(kIODirectionOut);
    return pa;
}

static int surfaceBlockLog2Pa(addr64_t pa)
{
    tgm_layout layout = {};
    return (pa != 0u) && tegra_gm20b_surface_layout(pa & ~0xfffULL, &layout) == 1 ? layout.y_log2 : -1;
}

static bool surfaceCompressedPa(addr64_t pa)
{
    return (pa != 0u) && tegra_gm20b_surface_compressed(pa & ~0xfffULL) != 0;
}

static bool surfaceHeldCompressed(const void *hold, addr64_t pa)
{
    if (hold) {
        int compressed = 0;
        if (tegra_gm20b_surface_held_info(hold, nullptr, &compressed) >= 0)
            return compressed != 0;
    }
    return surfaceCompressedPa(pa);
}

static void surfaceInfoPa(addr64_t pa, const void *hold, int &blockLog2, bool &compressed)
{
    tgm_layout layout = {};
    int comp = 0;
    if (hold) {
        const int tiled = tegra_gm20b_surface_held_info(hold, &layout, &comp);
        if (tiled >= 0) {
            blockLog2 = tiled == 1 ? layout.y_log2 : -1;
            compressed = comp != 0;
            return;
        }
    }
    if (pa != 0u) {
        const int tiled = tegra_gm20b_surface_query(pa & ~0xfffULL, &layout, &comp);
        if (tiled >= 0) {
            blockLog2 = tiled == 1 ? layout.y_log2 : -1;
            compressed = comp != 0;
            return;
        }
    }
    blockLog2 = surfaceBlockLog2Pa(pa);
    compressed = blockLog2 >= 0 && surfaceCompressedPa(pa);
}

static int surfaceBlockLog2(IOMemoryDescriptor *memory)
{
    return surfaceBlockLog2Pa(surfaceFirstPa(memory));
}

static bool surfaceCompressed(IOMemoryDescriptor *memory)
{
    return surfaceCompressedPa(surfaceFirstPa(memory));
}

struct EvictedDirectSlot {
    IOMemoryDescriptor *memory = nullptr;
    OSObject *surface = nullptr;
    void *layout = nullptr;
    SwitchNativeScanout read = {};
};

static void releaseEvictedDirectSlot(EvictedDirectSlot &evicted)
{
    if (evicted.layout)
        tegra_gm20b_surface_unhold(evicted.layout);
    if (evicted.memory) {
        evicted.memory->complete(kIODirectionOut);
        evicted.memory->release();
    }
    OSSafeReleaseNULL(evicted.surface);
    switch_native_scanout_release(&evicted.read);
    evicted = {};
}

EvictedDirectSlot detachSlot(unsigned k)
{
    releaseScanoutBacking(k);
    DirectSlot &slot = slots[k];
    if (slot.pages) {
        lockDomain();
        probeDomain.unmap(kProbeSlot + static_cast<uint64_t>(k) * kSlotSpan, slot.pages);
        unlockDomain();
    }
    EvictedDirectSlot evicted = {slot.memory, slot.surface, slot.layout, {}};
    __atomic_store_n(&slot.memory, nullptr, __ATOMIC_RELEASE);
    auto *storage = slot.read;
    if (storage) {
        evicted.read = *storage;
        *storage = {};
    }
    slot = {};
    slot.read = storage;
    return evicted;
}

void dropSlotInternal(unsigned k, bool publish)
{
    const bool hadPages = slots[k].pages != 0;
    EvictedDirectSlot evicted = detachSlot(k);
    if (publish && hadPages) {
        lockDomain();
        cleanDomainGranules();
        unlockDomain();
    }
    releaseEvictedDirectSlot(evicted);
}

// A slot's mapping and its surface given back (it is neither scanned nor asked for).
void dropSlot(unsigned k)
{
    dropSlotInternal(k, true);
}

void releaseIdleDirectReadsWorker()
{
    for (unsigned k = 0; k < kSlots; ++k) {
        if (slots[k].read && !directSlotPinned(k))
            switch_native_scanout_release(slots[k].read);
    }
}

void releaseIdleDirectReads()
{
    scheduleIdleDirectReadRelease();
}
