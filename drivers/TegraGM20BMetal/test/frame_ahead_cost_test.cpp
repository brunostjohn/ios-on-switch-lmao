// SPDX-License-Identifier: MIT
// What the submit worker pays, in instructions, to encode a glass frame ahead of its commit against encoding it whole
// at the commit, on the render server's device over the kernel model: the frame budget's glass frame
// (frame_budget_test.cpp), its element passes drawing into a heap's textures or into kept ones, with a number of
// Private textures the process made and no frame names. Such a texture waits in the fresh queue
// (fresh_queue.h) for the submission that first names it, and an encoder that does not name it owes it nothing.
#include "frame_budget.h"
#include "scale_frames.h"
#include "../TegraGM20BMetal.h"
#include "../TegraGM20BMetalFresh.h"

#import <IOSurface/IOSurface.h>

#include <gtest/gtest.h>

#include "bazel/testing/fresh_process.h"

#include <unistd.h>
#include <algorithm>
#include <cstdio>
#include <fstream>
#include <optional>
#include <string>
#include <vector>

@protocol AheadCostCoreAnimationSPI
- (void)setFragmentTexture:(id<MTLTexture>)texture
            atTextureIndex:(NSUInteger)textureIndex
              samplerState:(id<MTLSamplerState>)sampler
            atSamplerIndex:(NSUInteger)samplerIndex;
@end

namespace {

using namespace frame_budget;

constexpr uint32_t kWidth = 640, kHeight = 360;
constexpr int kElements = 16, kLevels = 4;

struct Opened {
    id<MTLDevice> device;
    id<MTLRenderPipelineState> state;
    id<MTLSamplerState> sampler;
    id<MTLCommandQueue> queue;
};

const Opened &opened()
{
    static const Opened made = [] {
        const gm20b::PackEntry sampled = {0, gm20b::EntryTexture, 2, 0, gm20b::SamplerSlot, 0, 0};
        gm20b::PackEntry transform = {};
        transform.offset = 16;
        transform.kind = gm20b::EntryUbo;
        transform.stage = 1;
        transform.slot = 2;
        gm20b::PackEntry colour = {};
        colour.offset = 32;
        colour.kind = gm20b::EntryUbo;
        colour.stage = 2;
        colour.slot = 0;
        const std::string pack = harness::writePack(harness::packKey(MTLPixelFormatBGRA8Unorm), {}, {}, true, "", {},
                                                    {sampled, transform, colour});
        const std::string metallib = harness::writeMetallib();
        // as the Switch's kernel answers: a private texture of a heap is compressed memory from the device's pool
        kernel_model::model.infoFlags |= TegraGM20BInfoCompression;
        metal_prepare(pack.c_str(), 0);
        id<MTLDevice> device = harness::open(pack);
        if (!device)
            return Opened{};
        NSError *error = nil;
        id<MTLLibrary> library = [device newLibraryWithURL:[NSURL fileURLWithPath:@(metallib.c_str())] error:&error];
        MTLRenderPipelineDescriptor *d = harness::descriptor(library, MTLPixelFormatBGRA8Unorm);
        return Opened{device, [device newRenderPipelineStateWithDescriptor:d error:&error],
                      [device newSamplerStateWithDescriptor:[MTLSamplerDescriptor new]], [device newCommandQueue]};
    }();
    return made;
}

MTLTextureDescriptor *descriptor(uint32_t width, uint32_t height)
{
    MTLTextureDescriptor *d = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatBGRA8Unorm
                                                                                 width:width
                                                                                height:height
                                                                             mipmapped:NO];
    d.storageMode = MTLStorageModePrivate;
    d.usage = MTLTextureUsageRenderTarget | MTLTextureUsageShaderRead;
    return d;
}

uint32_t levelSide(uint32_t side, int level)
{
    return std::max<uint32_t>(side >> std::min(level, kLevels - 1), 16);
}

struct Scene {
    std::vector<id<MTLTexture>> framebuffers, kept;
    std::vector<MTLTextureDescriptor *> levels;
    id<MTLTexture> dest;
    id<MTLHeap> heap;
    id<MTLBuffer> vertices, indices;
};

Scene &scene()
{
    static Scene made = [] {
        id<MTLDevice> device = opened().device;
        Scene s;
        for (int i = 0; i < 3; i++) {
            IOSurfaceRef surface = IOSurfaceCreate((__bridge CFDictionaryRef) @{
                (id)kIOSurfaceWidth : @(kWidth),
                (id)kIOSurfaceHeight : @(kHeight),
                (id)kIOSurfaceBytesPerElement : @4,
                (id)kIOSurfaceBytesPerRow : @(kWidth * 4),
                (id)kIOSurfaceAllocSize : @(kWidth * 4 * kHeight),
                (id)kIOSurfacePixelFormat : @(uint32_t('BGRA'))
            });
            MTLTextureDescriptor *d = descriptor(kWidth, kHeight);
            d.storageMode = MTLStorageModeShared;
            s.framebuffers.push_back([device newTextureWithDescriptor:d iosurface:surface plane:0]);
            CFRelease(surface);
        }
        s.dest = [device newTextureWithDescriptor:descriptor(kWidth, kHeight)];
        for (int level = 0; level <= kLevels; level++) {
            s.levels.push_back(descriptor(levelSide(kWidth, level), levelSide(kHeight, level)));
            s.kept.push_back([device newTextureWithDescriptor:s.levels.back()]);
        }
        MTLHeapDescriptor *hd = [MTLHeapDescriptor new];
        hd.size = 64u << 20;
        hd.storageMode = MTLStorageModePrivate;
        hd.type = MTLHeapTypeAutomatic;
        s.heap = [device newHeapWithDescriptor:hd];
        const uint16_t quad[6] = {0, 1, 2, 2, 1, 3};
        s.indices = [device newBufferWithBytes:quad length:sizeof quad options:MTLResourceStorageModeShared];
        s.vertices = [device newBufferWithLength:64 * 256 options:MTLResourceStorageModeShared];
        return s;
    }();
    return made;
}

// One pass as Core Animation records it (frame_budget_test.cpp's): `draws` indexed quads, each with a transform and a
// colour by setBytes, `source` with its sampler and a scissor of its own
void pass(id<MTLCommandBuffer> cb, id<MTLTexture> target, bool clear, id<MTLTexture> source, int draws, uint32_t frame)
{
    const Opened &o = opened();
    Scene &s = scene();
    MTLRenderPassDescriptor *d = [MTLRenderPassDescriptor renderPassDescriptor];
    d.colorAttachments[0].texture = target;
    d.colorAttachments[0].loadAction = clear ? MTLLoadActionClear : MTLLoadActionLoad;
    d.colorAttachments[0].storeAction = MTLStoreActionStore;
    id<MTLRenderCommandEncoder> e = [cb renderCommandEncoderWithDescriptor:d];
    [e setRenderPipelineState:o.state];
    for (int i = 0; i < draws; i++) {
        const float transform[16] = {1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, float((frame + uint32_t(i)) % 7) * 0.01f,
                                     0, 0, 1};
        const float colour[4] = {float(i % 5) / 5, 0.25f, 0.5f, 1};
        const NSUInteger offset = NSUInteger(i % 64) * 64;
        if (!i)
            [e setVertexBuffer:s.vertices offset:offset atIndex:0];
        else
            [e setVertexBufferOffset:offset atIndex:0];
        [e setVertexBytes:transform length:sizeof transform atIndex:2];
        [e setFragmentBytes:colour length:sizeof colour atIndex:0];
        if (source)
            [(id<AheadCostCoreAnimationSPI>)e setFragmentTexture:source
                                                  atTextureIndex:0
                                                    samplerState:o.sampler
                                                  atSamplerIndex:0];
        [e setScissorRect:MTLScissorRect{NSUInteger(i * 17 % 8), NSUInteger(i * 11 % 8), 8, 8}];
        [e drawIndexedPrimitives:MTLPrimitiveTypeTriangle
                      indexCount:6
                       indexType:MTLIndexTypeUInt16
                     indexBuffer:s.indices
               indexBufferOffset:0];
    }
    [e endEncoding];
}

// What a glass element's passes draw into and sample: a heap's textures made for it and handed back after it, textures
// kept across frames, or the heap's as targets and the kept ones as sources
enum class Intermediates : uint8_t {
    Fresh,
    Kept,
    KeptSources,
};

// Control Center's shape: 117 passes, 129 draws, and with a heap 80 textures made and handed back
void glassFrame(id<MTLCommandBuffer> cb, uint32_t frame, Intermediates intermediates)
{
    Scene &s = scene();
    const bool heap = intermediates != Intermediates::Kept;
    pass(cb, s.dest, true, nil, 4, frame);
    pass(cb, s.dest, false, nil, 4, frame);
    for (int element = 0; element < kElements; element++) {
        std::vector<id<MTLTexture>> levels = s.kept;
        for (int level = 0; heap && level <= kLevels; level++)
            levels[size_t(level)] = [s.heap newTextureWithDescriptor:s.levels[size_t(level)]];
        const std::vector<id<MTLTexture>> &from = intermediates == Intermediates::KeptSources ? s.kept : levels;
        pass(cb, levels[0], true, s.dest, 1, frame);
        for (int level = 1; level < kLevels; level++)
            pass(cb, levels[size_t(level)], true, from[size_t(level - 1)], 1, frame);
        pass(cb, levels[kLevels], true, from[kLevels - 1], 1, frame);
        pass(cb, levels[kLevels - 1], true, from[kLevels], 1, frame);
        pass(cb, s.dest, false, from[kLevels - 1], 1, frame);
        for (int level = 0; heap && level <= kLevels; level++) {
            [levels[size_t(level)] makeAliasable];
            levels[size_t(level)] = nil;
        }
    }
    pass(cb, s.dest, false, nil, 4, frame);
    pass(cb, s.dest, false, nil, 4, frame);
    pass(cb, s.framebuffers[frame % s.framebuffers.size()], true, s.dest, 1, frame);
}

// `ahead` off: the worker is held from before the frame's first encoder until after its commit, so it meets the frame
// committed and encodes all of it at its turn (cut into the render server's six jobs). `waiting`: Private textures the
// process holds that no frame names.
struct Arm {
    const char *name;
    Intermediates intermediates;
    bool ahead;
    int waiting;
};

// Before a frame's commit the worker has encoded ahead all it will, so every frame of an arm is the same work and the
// cheapest of them is no frame the worker fell behind in (what it does not reach ahead it encodes whole, which hides an
// encoder's cost): by the debug builds' switchMetalWaitAhead, and where the build has none by a pause many times what
// the worker needs
void settleAhead(id<MTLCommandBuffer> cb)
{
    static const SEL waitAhead = sel_registerName("switchMetalWaitAhead");
    if ([(id)cb respondsToSelector:waitAhead])
        (void)scale_frames::waitAhead(cb);
    else
        usleep(3000);
}

// The submit worker's kernel calls (kernel_model::arriving and returning): its jobs, and the instructions the model
// spent answering it, which stand for the kernel's and come off its count. Another thread's calls are that thread's:
// the model's work for the compressed memory thread in a frame is no part of what the worker spent.
std::atomic<uint64_t> gWorkerModel{0}, gWorkerJobs{0};
thread_local uint64_t tArrivedAt = 0;

bool onWorker()
{
    static thread_local const bool worker = [] {
        char name[64] = "";
        pthread_getname_np(pthread_self(), name, sizeof name);
        return !strcmp(name, "com.brunostjohn.switch.gm20b.submit");
    }();
    return worker;
}

int workerArrived(uint32_t method, const void *)
{
    if (onWorker()) {
        gWorkerJobs.fetch_add(method == TegraGM20BMethodSubmitJob, std::memory_order_relaxed);
        tArrivedAt = instructions();
    }
    return KERN_SUCCESS;
}

void workerReturned(uint32_t)
{
    if (onWorker())
        gWorkerModel.fetch_add(instructions() - tArrivedAt, std::memory_order_relaxed);
}

struct Cost {
    uint64_t worker = UINT64_MAX;
    uint64_t jobs = UINT64_MAX;  // the worker's in the frame that made fewest
};

Cost frame(const Arm &arm, uint32_t number, uint64_t workerTid)
{
    const Opened &o = opened();
    Cost c;
    @autoreleasepool {
        std::optional<scale_frames::WorkerHold> hold;
        if (!arm.ahead)
            hold.emplace();
        const uint64_t model0 = gWorkerModel, jobs0 = gWorkerJobs;
        const uint64_t worker0 = threadInstructions(workerTid);
        id<MTLCommandBuffer> cb = [o.queue commandBuffer];
        [cb enqueue];
        [cb addCompletedHandler:^(id<MTLCommandBuffer>){
        }];
        glassFrame(cb, number, arm.intermediates);
        if (arm.ahead)
            settleAhead(cb);
        [cb commit];
        hold.reset();
        [cb waitUntilScheduled];
        [cb waitUntilCompleted];
        EXPECT_EQ(cb.status, MTLCommandBufferStatusCompleted) << cb.error.description.UTF8String;
        const uint64_t worker1 = threadInstructions(workerTid);
        if (worker0 != UINT64_MAX && worker1 != UINT64_MAX)
            c.worker = worker1 - worker0 - std::min(worker1 - worker0, gWorkerModel - model0);
        c.jobs = gWorkerJobs - jobs0;
    }
    return c;
}

constexpr int kWarm = 8, kRounds = 24, kProcesses = 5;

constexpr int kWaiting = 16;

enum ArmIndex : size_t {
    FreshAhead,
    FreshWhole,
    KeptAhead,
    KeptSourcesAhead,
    KeptWhole,
    FreshAheadWaiting,
    FreshWholeWaiting,
    KeptAheadWaiting,
    kArmCount
};

constexpr Arm kArms[kArmCount] = {
    {"fresh into fresh, ahead", Intermediates::Fresh, true, 0},
    {"fresh into fresh, whole", Intermediates::Fresh, false, 0},
    {"kept into kept, ahead", Intermediates::Kept, true, 0},
    {"kept sources into fresh, ahead", Intermediates::KeptSources, true, 0},
    {"kept into kept, whole", Intermediates::Kept, false, 0},
    {"fresh into fresh, ahead, 16 waiting", Intermediates::Fresh, true, kWaiting},
    {"fresh into fresh, whole, 16 waiting", Intermediates::Fresh, false, kWaiting},
    {"kept into kept, ahead, 16 waiting", Intermediates::Kept, true, kWaiting},
};

struct Costs {
    Cost arm[kArmCount];
};

void measure(Costs &costs)
{
    ASSERT_TRUE(countsInstructions()) << "this host counts no instructions";
    const Opened &o = opened();
    ASSERT_TRUE(o.device != nil && o.state != nil);
    kernel_model::arriving.store(workerArrived, std::memory_order_release);
    kernel_model::returning.store(workerReturned, std::memory_order_release);
    // every texture the frames name drawn once: none of them waits in the fresh queue for its first submission
    (void)frame({"", Intermediates::Kept, true, 0}, 0, 0);
    (void)frame({"", Intermediates::Fresh, true, 0}, 0, 0);
    const uint64_t worker = threadNamed("com.brunostjohn.switch.gm20b.submit");
    ASSERT_NE(worker, 0u);
    ASSERT_TRUE(threadInstructions(worker) != UINT64_MAX) << "this host counts no other thread's instructions";
    for (size_t a = 0; a < kArmCount; a++) {
        const Arm &arm = kArms[a];
        @autoreleasepool {
            EXPECT_FALSE(gm20bHasFreshPending()) << arm.name << ": a texture waits before the arm made any";
            std::vector<id<MTLTexture>> waiting;
            for (int i = 0; i < arm.waiting; i++)
                waiting.push_back([o.device newTextureWithDescriptor:descriptor(64, 64)]);
            EXPECT_EQ(gm20bHasFreshPending(), arm.waiting != 0) << arm.name;
            for (int round = 0; round < kWarm + kRounds; round++) {
                const Cost c = frame(arm, uint32_t(round), worker);
                if (round < kWarm)
                    continue;
                costs.arm[a].worker = std::min(costs.arm[a].worker, c.worker);
                costs.arm[a].jobs = std::min(costs.arm[a].jobs, c.jobs);
            }
            EXPECT_EQ(gm20bHasFreshPending(), arm.waiting != 0) << arm.name << ": after its frames";
        }
    }
    kernel_model::clearHooks();
}

std::string samplesPath(pid_t parent)
{
    const char *dir = getenv("TEST_TMPDIR");
    return std::string(dir ? dir : "/tmp") + "/frame_ahead_cost_" + std::to_string(parent);
}

// The cheapest of kProcesses fresh processes, arm by arm: a busy host only ever adds (frame_budget_test.cpp)
Costs cheapest()
{
    for (int i = 0; i < kProcesses; i++)
        switch_ios::test::ExpectPassesInFreshProcess([] {
            Costs sample{};
            for (Cost &c : sample.arm)
                c = Cost{};
            measure(sample);
            if (::testing::Test::HasFatalFailure())
                return;
            FILE *out = fopen(samplesPath(getppid()).c_str(), "ab");
            ASSERT_TRUE(out != nullptr);
            fwrite(&sample, sizeof sample, 1, out);
            fclose(out);
        });
    Costs best{};
    int processes = 0;
    if (FILE *in = fopen(samplesPath(getpid()).c_str(), "rb")) {
        Costs sample{};
        while (fread(&sample, sizeof sample, 1, in) == 1) {
            for (size_t a = 0; a < kArmCount; a++) {
                best.arm[a].worker = processes ? std::min(best.arm[a].worker, sample.arm[a].worker)
                                               : sample.arm[a].worker;
                best.arm[a].jobs = processes ? std::min(best.arm[a].jobs, sample.arm[a].jobs) : sample.arm[a].jobs;
            }
            processes++;
        }
        fclose(in);
    }
    EXPECT_EQ(processes, kProcesses);
    return best;
}

// One measurement for the file's tests
const Costs &measured()
{
    static const Costs costs = cheapest();
    return costs;
}

// The most a frame may cost over the frame it is compared with. A busy host moves the cheapest of an arm's rounds by a
// percent or two, and with textures waiting an encoder's resources are looked at once more (170 to 300 instructions an
// encoder as measured, a debug build's trace of fresh uses among them: up to 2% of a frame). What the comparisons
// guard against cost a fifth of a frame encoded whole and its double encoded ahead.
constexpr double kMargin = 1.10;

// A texture that waits for its first use is found from the resources a submission names, so the worker neither locks nor
// walks the fresh queue for an encoder that names none: the textures a process holds undrawn cost its frames no more
// than that look, encoded ahead (an encoder at a time) or whole. Each one cost every encoder entered ahead about 2,000
// instructions.
TEST(GM20BFrameAheadCost, ATextureNoFrameNamesCostsAFrameNothing)
{
    const Costs &costs = measured();
    const char *at = getenv("TEST_UNDECLARED_OUTPUTS_DIR");
    std::ofstream report(std::string(at ? at : harness::dir().c_str()) + "/frame_ahead_cost.txt");
    char line[256];
    for (size_t a = 0; a < kArmCount; a++) {
        snprintf(line, sizeof line,
                 "ahead cost (%s): %-36s worker %8llu instructions (%4.0f us at 1785 a us), %llu jobs\n",
                 kBuildNames[kBuild], kArms[a].name, (unsigned long long)costs.arm[a].worker,
                 double(costs.arm[a].worker) / kInstructionsPerUs, (unsigned long long)costs.arm[a].jobs);
        report << line;
        fputs(line, stdout);
    }
    const auto worker = [&](ArmIndex a) {
        return double(costs.arm[a].worker);
    };
    EXPECT_LE(worker(FreshAheadWaiting), worker(FreshAhead) * kMargin) << "encoded ahead, into a heap's textures";
    EXPECT_LE(worker(KeptAheadWaiting), worker(KeptAhead) * kMargin) << "encoded ahead, into kept textures";
    EXPECT_LE(worker(FreshWholeWaiting), worker(FreshWhole) * kMargin) << "encoded whole at the commit";
}

// Encoding a frame ahead of its commit costs the worker no more than encoding it whole at the commit (which the render
// server's cut makes six jobs of, against two): what the ahead adds is an encoder's resources named as it is entered
// and its look ahead for what it cannot take. With textures waiting too, as a process has them.
TEST(GM20BFrameAheadCost, AFrameEncodedAheadCostsNoMoreThanEncodedWhole)
{
    const Costs &costs = measured();
    const auto worker = [&](ArmIndex a) {
        return double(costs.arm[a].worker);
    };
    EXPECT_LE(worker(FreshAhead), worker(FreshWhole) * kMargin);
    EXPECT_LE(worker(KeptAhead), worker(KeptWhole) * kMargin);
    EXPECT_LE(worker(FreshAheadWaiting), worker(FreshWholeWaiting) * kMargin) << kWaiting << " textures waiting";
    EXPECT_EQ(costs.arm[FreshAhead].jobs, 2u);
    EXPECT_EQ(costs.arm[FreshAheadWaiting].jobs, 2u);
}

// A heap with no arena (a size no arena takes) has the device make its textures, which queues a Private one for its
// first contents before it is the heap's. A heap's texture is owed none, so it leaves the queue as it becomes the
// heap's and does not wait there for as long as it lives. One the device makes for no heap waits, until it is freed.
TEST(GM20BFrameAheadCost, AHeapsTextureDoesNotWait)
{
    switch_ios::test::ExpectPassesInFreshProcess([] {
        const Opened &o = opened();
        ASSERT_TRUE(o.device != nil);
        ASSERT_FALSE(gm20bHasFreshPending());
        @autoreleasepool {
            id<MTLTexture> devices = [o.device newTextureWithDescriptor:descriptor(64, 64)];
            ASSERT_TRUE(devices != nil);
            EXPECT_TRUE(gm20bHasFreshPending());
        }
        EXPECT_FALSE(gm20bHasFreshPending()) << "a freed texture's entry stayed in the queue";
        MTLHeapDescriptor *hd = [MTLHeapDescriptor new];
        hd.size = NSUIntegerMax;
        hd.storageMode = MTLStorageModePrivate;
        hd.type = MTLHeapTypeAutomatic;
        id<MTLHeap> heap = [o.device newHeapWithDescriptor:hd];
        ASSERT_TRUE(heap != nil);
        ASSERT_EQ(((SwitchMetalHeap *)heap)->_arena, 0u) << "the heap got an arena: its textures are not the device's";
        id<MTLTexture> heaps = [heap newTextureWithDescriptor:descriptor(64, 64)];
        ASSERT_TRUE(heaps != nil);
        EXPECT_FALSE(gm20bHasFreshPending()) << "a heap's texture waits for first contents it is never given";
    });
}

// When encode-ahead opened a prefix and fell >11 encoders behind before commit, the remainder stays one committed job
// (prefix + 1 = 2 jobs) instead of being sliced by splitCommittedRange into up to 6 jobs.
TEST(GM20BFrameAheadCost, NoCommittedCutAfterAnAheadPrefix)
{
    switch_ios::test::ExpectPassesInFreshProcess([] {
        const Opened &o = opened();
        ASSERT_TRUE(o.device != nil && o.state != nil);
        Scene &s = scene();
        kernel_model::arriving.store(workerArrived, std::memory_order_release);
        kernel_model::returning.store(workerReturned, std::memory_order_release);
        const auto allCompressed = [&] {
            if (!__atomic_load_n(&((SwitchMetalTexture *)s.dest)->_raw.privateComp.kind, __ATOMIC_ACQUIRE))
                return false;
            for (id<MTLTexture> t : s.kept)
                if (!__atomic_load_n(&((SwitchMetalTexture *)t)->_raw.privateComp.kind, __ATOMIC_ACQUIRE))
                    return false;
            return true;
        };
        for (int warm = 0; warm < 50; ++warm) {
            (void)frame({"", Intermediates::Kept, true, 0}, 0, 0);
            if (allCompressed())
                break;
            usleep(2000);
        }
        const auto acceptedJobs = [] {
            std::lock_guard<std::mutex> l(kernel_model::callLock);
            return kernel_model::model.submitJobs;
        };
        const unsigned jobs0 = acceptedJobs();
        @autoreleasepool {
            id<MTLCommandBuffer> cb = [o.queue commandBuffer];
            [cb enqueue];
            pass(cb, s.dest, true, nil, 4, 1);
            pass(cb, s.dest, false, nil, 4, 1);
            for (int element = 0; element < 3; element++) {
                pass(cb, s.kept[0], true, s.dest, 1, 1);
                for (int level = 1; level < kLevels; level++)
                    pass(cb, s.kept[size_t(level)], true, s.kept[size_t(level - 1)], 1, 1);
                pass(cb, s.kept[kLevels], true, s.kept[kLevels - 1], 1, 1);
                pass(cb, s.kept[kLevels - 1], true, s.kept[kLevels], 1, 1);
                pass(cb, s.dest, false, s.kept[kLevels - 1], 1, 1);
            }
            settleAhead(cb);
            if (![(id)cb respondsToSelector:sel_registerName("switchMetalWaitAhead")])
                usleep(7000);
            {
                MTLRenderPassDescriptor *d = [MTLRenderPassDescriptor renderPassDescriptor];
                d.colorAttachments[0].texture = s.kept[0];
                d.colorAttachments[0].loadAction = MTLLoadActionClear;
                d.colorAttachments[0].storeAction = MTLStoreActionStore;
                id<MTLRenderCommandEncoder> e = [cb renderCommandEncoderWithDescriptor:d];
                gm20bPipelineStop((SwitchMetalCommandBuffer *)cb, VetoShadows);
                [e setRenderPipelineState:o.state];
                [e setVertexBuffer:s.vertices offset:0 atIndex:0];
                [e drawIndexedPrimitives:MTLPrimitiveTypeTriangle
                              indexCount:6
                               indexType:MTLIndexTypeUInt16
                             indexBuffer:s.indices
                       indexBufferOffset:0];
                [e endEncoding];
            }
            for (int level = 1; level < kLevels; level++)
                pass(cb, s.kept[size_t(level)], true, s.kept[size_t(level - 1)], 1, 1);
            pass(cb, s.kept[kLevels], true, s.kept[kLevels - 1], 1, 1);
            pass(cb, s.kept[kLevels - 1], true, s.kept[kLevels], 1, 1);
            pass(cb, s.dest, false, s.kept[kLevels - 1], 1, 1);
            for (int element = 4; element < kElements; element++) {
                pass(cb, s.kept[0], true, s.dest, 1, 1);
                for (int level = 1; level < kLevels; level++)
                    pass(cb, s.kept[size_t(level)], true, s.kept[size_t(level - 1)], 1, 1);
                pass(cb, s.kept[kLevels], true, s.kept[kLevels - 1], 1, 1);
                pass(cb, s.kept[kLevels - 1], true, s.kept[kLevels], 1, 1);
                pass(cb, s.dest, false, s.kept[kLevels - 1], 1, 1);
            }
            pass(cb, s.dest, false, nil, 4, 1);
            pass(cb, s.dest, false, nil, 4, 1);
            pass(cb, s.framebuffers[0], true, s.dest, 1, 1);
            [cb commit];
            [cb waitUntilCompleted];
            ASSERT_EQ(cb.status, MTLCommandBufferStatusCompleted) << cb.error.description.UTF8String;
        }
        const unsigned jobs = acceptedJobs() - jobs0;
        EXPECT_EQ(jobs, 2u) << "committed remainder after ahead prefix was cut into extra jobs";
        kernel_model::clearHooks();
    });
}

}  // namespace
