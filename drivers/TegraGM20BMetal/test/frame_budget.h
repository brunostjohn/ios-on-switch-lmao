// SPDX-License-Identifier: MIT
// What frame_budget_test.cpp counts with: instructions retired by the calling thread and by a named thread of the
// process, the kernel model's own instructions taken off the thread that called it, and the kernel calls of a frame by
// method and by who made them.
#pragma once
#include <dispatch/dispatch.h>
#include "facade_harness.h"

#include <libproc.h>
#include <mach/mach.h>
#include <pthread.h>
#include <sys/sysctl.h>

#include <algorithm>
#include <array>
#include <atomic>
#include <cstdint>
#include <cstring>
#include <vector>

extern "C" int thread_selfcounts(int type, void *buf, size_t nbytes);

namespace frame_budget {

// The device's clock at one instruction a cycle: what turns a count into the microseconds the budget is written in. A
// Cortex-A57 retires fewer than one a cycle on cold data, so a count under its ceiling is necessary and not sufficient.
constexpr double kInstructionsPerUs = 1785.0;

// The build of the plugin a budget test is over (test/BUILD.bazel BUDGET_BUILDS): every diagnostic with the opt-in stats and
// profile, the console's default debug build, or release's. Each has ceilings of its own, about 15% over the most its
// cheapest of 24 rounds has read on either iOS version: a busy host's counts move by up to 9%, and one set sized for
// the costliest build would let a release build's step double unseen.
enum Build {
    EveryDiagnostic,
    Console,
    Release,
    kBuilds
};

constexpr const char *kBuildNames[kBuilds] = {"every diagnostic", "the console's", "release's"};

#if defined(SWITCH_DEBUG) && !SWITCH_DEBUG
constexpr Build kBuild = Release;
#elif defined(SWITCH_STATS_GPU) && !SWITCH_STATS_GPU
constexpr Build kBuild = Console;
#else
constexpr Build kBuild = EveryDiagnostic;
#endif

inline uint64_t instructions()
{
    uint64_t words[2] = {};
    return thread_selfcounts(1, words, sizeof words) ? 0 : words[0];
}

// Whether this host counts a thread's instructions: a loop that reads and writes memory a known number of times counts
// at least that many. Where the counter answers nothing every span reads 0 and every ceiling would hold.
inline bool countsInstructions()
{
    constexpr uint64_t kTurns = 100000;
    volatile uint64_t sum = 0;
    const uint64_t before = instructions();
    for (uint64_t i = 0; i < kTurns; i++)
        sum = sum + i;
    return instructions() - before >= kTurns;
}

// What two reads of the counter cost between them, taken off every span measured with a pair
inline uint64_t readCost()
{
    static const uint64_t cost = [] {
        uint64_t fewest = UINT64_MAX;
        for (int i = 0; i < 64; i++) {
            const uint64_t a = instructions(), b = instructions();
            fewest = std::min(fewest, b - a);
        }
        return fewest;
    }();
    return cost;
}

// The system-wide id of the process's thread named `name`, 0 where it has none
inline uint64_t threadNamed(const char *name)
{
    thread_act_array_t list = nullptr;
    mach_msg_type_number_t count = 0;
    if (task_threads(mach_task_self(), &list, &count) != KERN_SUCCESS || !list)
        return 0;
    uint64_t found = 0;
    for (mach_msg_type_number_t i = 0; i < count; ++i) {
        thread_extended_info_data_t info{};
        mach_msg_type_number_t size = THREAD_EXTENDED_INFO_COUNT;
        if (!found &&
            thread_info(list[i], THREAD_EXTENDED_INFO, reinterpret_cast<thread_info_t>(&info), &size) == KERN_SUCCESS &&
            strcmp(info.pth_name, name) == 0) {
            thread_identifier_info_data_t ident{};
            mach_msg_type_number_t identSize = THREAD_IDENTIFIER_INFO_COUNT;
            if (thread_info(list[i], THREAD_IDENTIFIER_INFO, reinterpret_cast<thread_info_t>(&ident), &identSize) ==
                KERN_SUCCESS)
                found = ident.thread_id;
        }
        mach_port_deallocate(mach_task_self(), list[i]);
    }
    vm_deallocate(mach_task_self(), reinterpret_cast<vm_address_t>(list), vm_size_t(count) * sizeof(thread_t));
    return found;
}

// Instructions retired by thread `tid` of this process on every kind of core (proc_info's PROC_PIDTHREADCOUNTS, whose
// record is one entry a performance level), UINT64_MAX where the host answers none
inline uint64_t threadInstructions(uint64_t tid)
{
    constexpr int kThreadCounts = 34;

    struct Level {
        uint64_t instructions, cycles, userTime, systemTime, energy;
    };

    static const int levels = [] {
        int n = 1;
        size_t size = sizeof n;
        return sysctlbyname("hw.nperflevels", &n, &size, nullptr, 0) == 0 && n > 0 ? n : 1;
    }();
    std::vector<uint64_t> record((8 + size_t(levels) * sizeof(Level)) / 8);
    if (proc_pidinfo(getpid(), kThreadCounts, tid, record.data(), int(record.size() * 8)) <= 0)
        return UINT64_MAX;
    uint64_t total = 0;
    for (int i = 0; i < levels; i++) {
        Level level;
        memcpy(&level, record.data() + 1 + size_t(i) * (sizeof(Level) / 8), sizeof level);
        total += level.instructions;
    }
    return total;
}

constexpr size_t kMethods = 48;

// Who made a kernel call: the recording thread (`recorder`), the submit worker, the memory release's queue (which the
// host's own memory pressure runs, not the frame), or any other thread
enum Caller : uint8_t {
    CallerRecorder,
    CallerWorker,
    CallerRelease,
    CallerOther,
    kCallers
};

// Kernel calls since reset() by caller and method, and the instructions the model spent answering each thread's
// (kernel_model::arriving and returning): the model stands for the kernel, so its own work is taken off the thread that
// called it
struct KernelCalls {
    std::atomic<pthread_t> recorder{nullptr};
    std::array<std::array<std::atomic<uint64_t>, kMethods>, kCallers> calls{};
    // The kernel model's own instructions, on the recording thread and on the submit worker: each thread's span has its
    // own taken off, never another thread's
    std::atomic<uint64_t> modelMine{0}, modelWorker{0};

    void reset()
    {
        for (auto &caller : calls)
            for (auto &n : caller)
                n = 0;
        modelMine = modelWorker = 0;
    }
};

inline KernelCalls &kernelCalls()
{
    static KernelCalls calls;
    return calls;
}

inline thread_local uint64_t gArrivedAt = 0;
inline thread_local Caller gArrivedFrom = CallerOther;

// Per call, not per thread: a dispatch pool's thread runs the release's queue at one time and another queue at another.
// After the arrival's stamp, so the model's answer takes its cost.
inline Caller caller(const KernelCalls &c)
{
    if (pthread_equal(pthread_self(), c.recorder.load(std::memory_order_relaxed)))
        return CallerRecorder;
    const char *queue = dispatch_queue_get_label(DISPATCH_CURRENT_QUEUE_LABEL);
    if (queue && !strcmp(queue, "com.brunostjohn.switch.gpu-memory"))
        return CallerRelease;
    char name[64] = "";
    pthread_getname_np(pthread_self(), name, sizeof name);
    return strcmp(name, "com.brunostjohn.switch.gm20b.submit") ? CallerOther : CallerWorker;
}

inline int arrived(uint32_t method, const void *)
{
    gArrivedAt = instructions();
    KernelCalls &c = kernelCalls();
    gArrivedFrom = caller(c);
    c.calls[gArrivedFrom][std::min<size_t>(method, kMethods - 1)].fetch_add(1, std::memory_order_relaxed);
    return KERN_SUCCESS;
}

inline void returned(uint32_t)
{
    KernelCalls &c = kernelCalls();
    const uint64_t spent = instructions() - gArrivedAt;
    if (gArrivedFrom == CallerRecorder)
        c.modelMine.fetch_add(spent, std::memory_order_relaxed);
    else if (gArrivedFrom == CallerWorker)
        c.modelWorker.fetch_add(spent, std::memory_order_relaxed);
}

inline void watchKernel()
{
    kernelCalls().recorder.store(pthread_self(), std::memory_order_relaxed);
    kernel_model::arriving.store(arrived, std::memory_order_release);
    kernel_model::returning.store(returned, std::memory_order_release);
}

}  // namespace frame_budget
