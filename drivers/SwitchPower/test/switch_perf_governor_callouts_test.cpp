// SPDX-License-Identifier: BSD-2-Clause-Patent
// SwitchPerfGovernor.cpp itself on the host, over stand-ins for XNU: what the scheduler's context-switch callout, its
// deadline tick and the touch filter's hint cost (locks, read-modify-writes, fences, counted per call), that none of
// them may lock, and that a touch, a thermal limit and thermalmonitord's ceiling still reach the clock the owner applies
// at once, without waiting for a tick; and the interaction rung, run only under a finger and closed by every limit.
// Under TSAN (switch_perf_governor_callouts_tsan_test) every context runs on its
// own thread at once.
#include "drivers/SwitchPower/SwitchPerfGovernor.h"
#include "drivers/SwitchPower/SwitchPower.h"
#include "drivers/SwitchPower/SwitchWaitWindows.h"
#include "drivers/SwitchPower/test/switch_perf_governor_kernel_stubs.h"

#include "bazel/testing/fresh_process.h"

#include <gtest/gtest.h>

#include <atomic>
#include <cstdio>
#include <cstring>
#include <mutex>
#include <stdexcept>
#include <string>
#include <thread>
#include <vector>

namespace {
struct Counts {
    unsigned locks, rmws, fences;
};

thread_local Counts tCounts;
thread_local bool tCallout;
thread_local int tCpu;
std::atomic<uint64_t> gNow{1'000'000'000};
std::atomic<sched_perfcontrol_callbacks *> gCallbacks;
std::atomic<uint64_t> gDeadline;
std::atomic<unsigned> gSignals;
std::atomic<uint64_t> gEmcCpuTime;      // what the last tick handed the EMC
std::atomic<unsigned> gGpuHint;         // the last hint the GPU's idle clock took
std::atomic<uint32_t> gWaitWindows{0};  // what the owner last handed to XNU's SFI overlay
unsigned gTouchSent;
std::atomic<uint64_t> gTouchStamp{0};  // SwitchTouch's last contact change (switch_touch_last_contact_change)

constexpr uint64_t kMs = 1'000'000;  // the stand-in timebase counts nanoseconds
constexpr uint32_t kKhz[] = {918000, 1020000, 1122000, 1224000, 1326000, 1428000, 1581000, 1683000, 1785000};
constexpr uint32_t kMv[] = {620, 640, 660, 690, 720, 760, 820, 880, 950};
constexpr unsigned kCount = sizeof(kKhz) / sizeof(kKhz[0]);
constexpr unsigned kTop = kCount - 1;
constexpr uint32_t kRungKhz[] = {918000,  1020000, 1122000, 1224000, 1326000,
                                 1428000, 1581000, 1683000, 1785000, 1963500};
constexpr uint32_t kRungMv[] = {620, 640, 660, 690, 720, 760, 820, 880, 950, 1045};
constexpr unsigned kRungCount = sizeof(kRungKhz) / sizeof(kRungKhz[0]);
constexpr unsigned kRung = kRungCount - 1;

void mayNotBlock(const char *what)
{
    if (tCallout)
        throw std::runtime_error(std::string(what) + " in a callout or the touch filter");
}

template <class... Cpu> void signalOwner(void *, Cpu...)
{
    gSignals.fetch_add(1, std::memory_order_relaxed);
}

struct Callout {
    Callout()
    {
        tCallout = true;
    }

    ~Callout()
    {
        tCallout = false;
    }

    Callout(const Callout &) = delete;
    Callout &operator=(const Callout &) = delete;
};

// Runs `fn` as a callout; the lock, sleep or allocation it threw on, or "".
template <class Fn> std::string asCallout(Fn fn)
{
    const Callout callout;
    try {
        fn();
    } catch (const std::runtime_error &error) {
        return error.what();
    }
    return "";
}

void contextSwitch(uint32_t cpu, bool idle, uint64_t at)
{
    gCallbacks.load()->csw(idle ? IDLE : CONTEXT_SWITCH, cpu, at, 0, nullptr, nullptr, nullptr, nullptr);
}

void tick(uint64_t at)
{
    gCallbacks.load()->deadline_passed(at);
}

// The owner's work loop after a signal: the index switchperf decided, applied.
unsigned own()
{
    char line[960];
    const unsigned index = switchperf::take(line, sizeof(line));
    switchperf::applied(index);
    return index;
}

class SwitchPerfCallouts : public ::testing::Test {
protected:
    void SetUp() override
    {
        startWith(kKhz, kMv, kCount, false, kTop);
    }

    static void startWith(const uint32_t *khz, const uint32_t *mv, unsigned count, bool rung, unsigned top)
    {
        char why[256] = "";
        gNow += 1000 * kMs;
        gTouchStamp = 0;
        ASSERT_TRUE(switchperf::start(khz, mv, count, rung, top, &signalOwner, nullptr, why, sizeof(why))) << why;
        ASSERT_NE(gCallbacks.load(), nullptr);
        switch_perf_hint(SWITCH_PERF_HINT_BOOT_DONE);
        switch_perf_cltm_ceiling(0x10000);
        switch_perf_thermal_budget_khz(0);
        switch_perf_set_low_power_mode(false);
        switch_perf_set_low_latency_audio(false);
        switchperf::limits(0, 0, true);
        own();
    }

    void TearDown() override
    {
        switchperf::stop();
    }

    // `windows` windows of 8 ms on every CPU, busy `percent` of each, each ended by a tick; then the owner applies.
    static void load(unsigned percent, unsigned windows)
    {
        for (unsigned w = 0; w < windows; ++w) {
            const uint64_t start = gNow.load();
            for (uint32_t cpu = 0; cpu < 4; ++cpu) {
                contextSwitch(cpu, false, start);
                contextSwitch(cpu, true, start + 8 * kMs * percent / 100);
            }
            gNow = start + 8 * kMs;
            tick(gNow);
        }
        own();
    }
};
}  // namespace

extern "C" {
void switch_gov_test_rmw(void)
{
    ++tCounts.rmws;
}

void switch_gov_test_fence(void)
{
    ++tCounts.fences;
}

IOSimpleLock *IOSimpleLockAlloc(void)
{
    return reinterpret_cast<IOSimpleLock *>(new std::mutex);
}

// The kernel locks' stand-ins lock and unlock in separate calls, which thread-safety analysis cannot pair.
__attribute__((no_thread_safety_analysis)) IOInterruptState IOSimpleLockLockDisableInterrupt(IOSimpleLock *lock)
{
    ++tCounts.locks;
    mayNotBlock("IOSimpleLockLockDisableInterrupt");
    reinterpret_cast<std::mutex *>(lock)->lock();
    return 0;
}

__attribute__((no_thread_safety_analysis)) void IOSimpleLockUnlockEnableInterrupt(IOSimpleLock *lock, IOInterruptState)
{
    reinterpret_cast<std::mutex *>(lock)->unlock();
}

IOLock *IOLockAlloc(void)
{
    return reinterpret_cast<IOLock *>(new std::mutex);
}

__attribute__((no_thread_safety_analysis)) void IOLockLock(IOLock *lock)
{
    ++tCounts.locks;
    mayNotBlock("IOLockLock");
    reinterpret_cast<std::mutex *>(lock)->lock();
}

__attribute__((no_thread_safety_analysis)) void IOLockUnlock(IOLock *lock)
{
    reinterpret_cast<std::mutex *>(lock)->unlock();
}

void IOSleep(unsigned)
{
    mayNotBlock("IOSleep");
}

void *IOMalloc(size_t size)
{
    mayNotBlock("IOMalloc");
    return ::operator new(size);
}

void IOLog(const char *, ...)
{}

void os_log(void *, const char *, ...)
{}

uint64_t mach_absolute_time(void)
{
    return gNow.load(std::memory_order_relaxed);
}

void nanoseconds_to_absolutetime(uint64_t nanoseconds, uint64_t *result)
{
    *result = nanoseconds;
}

void absolutetime_to_nanoseconds(uint64_t abstime, uint64_t *result)
{
    *result = abstime;
}

int cpu_number(void)
{
    return tCpu;
}

boolean_t ml_set_interrupts_enabled(boolean_t)
{
    return FALSE;
}

void sched_perfcontrol_register_callbacks(struct sched_perfcontrol_callbacks *callbacks, unsigned long)
{
    gCallbacks.store(callbacks);
}

boolean_t sched_perfcontrol_update_callback_deadline(uint64_t deadline)
{
    return gDeadline.exchange(deadline) != 0;
}

unsigned int ml_get_cpu_count(void)
{
    return 4;
}

std::atomic<unsigned> gBootIoComplete{0};

void switch_boot_io_complete(void)
{
    gBootIoComplete.fetch_add(1, std::memory_order_relaxed);
}

void tegra_dfll_cpu_status(unsigned long *target_hz, unsigned long *measured_hz, unsigned int *vdd_mv)
{
    *target_hz = *measured_hz = 0;
    *vdd_mv = 0;
}

void tegra_gm20b_perf_hint(unsigned int hint)
{
    gGpuHint.store(hint, std::memory_order_relaxed);
}

void tegra_gm20b_idle_tick(void)
{}

std::atomic<unsigned> gEmcHint{0};

void switch_emc_hint(unsigned int hint)
{
    gEmcHint.store(hint, std::memory_order_relaxed);
}

void switch_emc_tick(uint64_t, uint64_t busy)
{
    gEmcCpuTime.store(busy, std::memory_order_relaxed);
}

void switch_emc_retick(void)
{}

void switch_emc_power_mode(bool, bool)
{}

int switch_battery_avg_ma(bool *)
{
    return INT32_MIN;
}

uint64_t switch_touch_last_contact_change(void)
{
    return gTouchStamp.load(std::memory_order_relaxed);
}

void switch_sfi_set_windows(uint32_t windows)
{
    mayNotBlock("switch_sfi_set_windows");
    gWaitWindows.store(windows, std::memory_order_relaxed);
}
}

TEST_F(SwitchPerfCallouts, AContextSwitchIsPlainStores)
{
    tCounts = {};
    const std::string blocked = asCallout([] {
        for (unsigned i = 0; i < 100; ++i)
            contextSwitch(1, i & 1, gNow + i * kMs);
    });
    EXPECT_EQ(blocked, "");
    EXPECT_EQ(tCounts.fences, 0u) << "fences over 100 context switches";
    EXPECT_EQ(tCounts.rmws, 0u) << "read-modify-writes over 100 context switches";
    EXPECT_EQ(tCounts.locks, 0u);
}

TEST_F(SwitchPerfCallouts, ATickTakesNoLockAndNoReadModifyWrite)
{
    load(50, 2);
    tCounts = {};
    std::string blocked;
    for (unsigned i = 0; i < 10 && blocked.empty(); ++i) {
        gNow += 8 * kMs;
        blocked = asCallout([] {
            tick(gNow);
        });
    }
    EXPECT_EQ(blocked, "");
    EXPECT_EQ(tCounts.locks, 0u) << "locks over 10 ticks";
    EXPECT_EQ(tCounts.rmws, 0u) << "read-modify-writes over 10 ticks";
    EXPECT_EQ(tCounts.fences, 20u) << "fences over 10 ticks: an acquire as each starts, a release before it re-arms";
}

TEST_F(SwitchPerfCallouts, TheTouchFilterTakesNoLockAndNoReadModifyWrite)
{
    tCounts = {};
    std::string blocked;
    for (unsigned i = 0; i < 60 && blocked.empty(); ++i) {
        gNow += 8 * kMs;
        blocked = asCallout([] {
            switch_perf_hint(SWITCH_PERF_HINT_TOUCH);
        });
    }
    EXPECT_EQ(blocked, "");
    EXPECT_EQ(tCounts.locks, 0u) << "locks over 60 touch interrupts";
    EXPECT_EQ(tCounts.rmws, 0u) << "read-modify-writes over 60 touch interrupts";
    EXPECT_EQ(tCounts.fences, 0u) << "fences over 60 touch interrupts";
}

// A touch while the clock idles low: the owner, woken by the filter, applies the top at once, with no tick between.
TEST_F(SwitchPerfCallouts, ATouchRaisesTheClockAtOnce)
{
    load(5, 40);
    ASSERT_LT(switchperf::take(nullptr, 0), kTop) << "an idle load lowered the clock";
    own();
    const unsigned signals = gSignals.load();
    gNow += kMs;
    switch_perf_hint(SWITCH_PERF_HINT_TOUCH);
    EXPECT_GT(gSignals.load(), signals) << "the filter woke the owner";
    EXPECT_EQ(own(), kTop);
    EXPECT_EQ(switch_perf_cpu_khz(), kKhz[kTop]);
    load(5, 10);
    EXPECT_EQ(switchperf::take(nullptr, 0), kTop) << "the touch's hold outlasts 80 ms of idle windows";
}

// A finger moving: one wake for its first interrupt, none for the rest while the clock is at the top.
TEST_F(SwitchPerfCallouts, AMovingFingerWakesTheOwnerOnce)
{
    load(5, 40);
    own();
    const unsigned signals = gSignals.load();
    for (unsigned i = 0; i < 60; ++i) {
        gNow += 8 * kMs;
        switch_perf_hint(SWITCH_PERF_HINT_TOUCH);
        own();
    }
    EXPECT_EQ(gSignals.load() - signals, 1u);
}

// RunningBoard brings a prewarmed app to the front: no exec, but its task's role turns foreground. The owner applies the
// top at once and the GPU's idle clock takes it as a launch; another role is no launch.
TEST_F(SwitchPerfCallouts, AForegroundRoleBoostsLikeALaunch)
{
    load(5, 40);
    ASSERT_LT(switchperf::take(nullptr, 0), kTop) << "an idle load lowered the clock";
    gGpuHint = 0;
    switch_perf_role(false);
    EXPECT_LT(own(), kTop);
    EXPECT_EQ(gGpuHint.load(), 0u);
    switch_perf_role(true);
    EXPECT_EQ(own(), kTop);
    EXPECT_EQ(gGpuHint.load(), unsigned{SWITCH_PERF_HINT_LAUNCH});
}

// The tick hands the EMC its window's CPU time, summed over the CPUs: the EMC holds its top rate while the CPUs work.
TEST_F(SwitchPerfCallouts, TheEmcTickTakesTheWindowsCpuTime)
{
    load(50, 2);
    EXPECT_EQ(gEmcCpuTime.load(), 4 * 4 * kMs) << "four CPUs, each busy 4 ms of an 8 ms window";
    load(0, 1);
    EXPECT_EQ(gEmcCpuTime.load(), 0u);
}

// The DFLL's thermal cap and thermalmonitord's ceiling apply at once, from their own threads, both ways.
TEST_F(SwitchPerfCallouts, ThermalLimitsApplyAtOnce)
{
    load(100, 2);
    ASSERT_EQ(own(), kTop);
    switchperf::limits(0, kMv[4], true);
    EXPECT_EQ(own(), 4u);
    switchperf::limits(0, 0, true);
    switch_perf_cltm_ceiling(0x8000);  // half the top clock: 892 MHz, under the lowest point
    EXPECT_EQ(own(), 0u);
    switch_perf_cltm_ceiling(0x10000);
    load(100, 1);
    EXPECT_EQ(own(), kTop);
}

// Every context at once on its own thread: four CPUs' context switches, the tick (one CPU at a time, as XNU's deadline
// cmpxchg runs it), the touch filter, the owner's work loop and thermalmonitord.
TEST_F(SwitchPerfCallouts, EveryContextAtOnce)
{
    std::atomic<bool> stop{false};
    std::atomic<uint64_t> maxAt{gNow.load()};
    std::vector<std::thread> threads;
    for (uint32_t cpu = 0; cpu < 4; ++cpu) {
        threads.emplace_back([&stop, &maxAt, cpu] {
            tCpu = static_cast<int>(cpu);
            uint64_t at = gNow.load();
            for (unsigned i = 0; !stop.load(std::memory_order_relaxed); ++i) {
                at += 100'000 + cpu * 1000;
                contextSwitch(cpu, i & 1, at);
            }
            uint64_t seen = maxAt.load(std::memory_order_relaxed);
            while (at > seen && !maxAt.compare_exchange_weak(seen, at, std::memory_order_relaxed)) {
            }
        });
    }
    threads.emplace_back([&stop] {
        tCpu = 1;
        while (!stop.load(std::memory_order_relaxed)) {
            const uint64_t at = gNow.fetch_add(kMs) + kMs;
            tick(at);
        }
    });
    threads.emplace_back([&stop] {
        tCpu = 0;
        while (!stop.load(std::memory_order_relaxed)) {
            switch_perf_hint(SWITCH_PERF_HINT_TOUCH);
            std::this_thread::yield();
        }
    });
    threads.emplace_back([&stop] {
        tCpu = 2;
        for (unsigned i = 0; !stop.load(std::memory_order_relaxed); ++i)
            switch_perf_cltm_ceiling(i & 1 ? 0x10000 : 0xc000);
    });
    std::atomic<unsigned> outOfRange{0};
    for (unsigned i = 0; i < 20000; ++i) {
        if (own() >= kCount)
            outOfRange.fetch_add(1);
    }
    stop.store(true);
    for (std::thread &thread : threads)
        thread.join();
    if (maxAt.load() > gNow.load())
        gNow.store(maxAt.load() + kMs);
    EXPECT_EQ(outOfRange.load(), 0u);
}

// The periodic line: the tick publishes it once per 10 s, the owner's take() makes it, with who woke the owner.
TEST_F(SwitchPerfCallouts, TheTenSecondLineCountsTheOwnersWakes)
{
    char line[960] = "";
    for (unsigned lines = 0; lines < 2;) {
        gNow += 8 * kMs;
        if (lines == 1 && line[0] == 0 && gTouchSent == 0) {
            switch_perf_hint(SWITCH_PERF_HINT_TOUCH);
            gTouchSent = 1;
        }
        line[0] = 0;
        tick(gNow);
        switchperf::applied(switchperf::take(line, sizeof(line)));
        if (line[0])
            ++lines;
    }
    const std::string text = line;
    EXPECT_EQ(text.rfind("SwitchPerf governor: 10", 0), 0u) << text;
    EXPECT_NE(text.find("boosts touch 1 frame 0 launch 0 (0 foreground)"), std::string::npos) << text;
    EXPECT_NE(text.find("; owner wakes: tick "), std::string::npos) << text;
    EXPECT_NE(text.find(", touch 1, frame 0, launch 0"), std::string::npos) << text;
    EXPECT_NE(text.find("; sfi "), std::string::npos) << text;
}

// One utility thread spinning on one CPU while the others idle: the clock goes to the top as before (the decision is
// the CPUs' busy time summed), and the line says that one CPU alone, and utility work alone, put it there.
TEST_F(SwitchPerfCallouts, TheLineTellsOneSpinningUtilityThreadFromSharedLoad)
{
    char line[960] = "";
    perfcontrol_thread_data utility = {0, PERFCONTROL_CLASS_UTILITY};
    for (unsigned lines = 0; lines < 2;) {
        const uint64_t start = gNow.load();
        gCallbacks.load()->csw(CONTEXT_SWITCH, 0, start, 0, nullptr, &utility, nullptr, nullptr);
        for (uint32_t cpu = 1; cpu < 4; ++cpu)
            contextSwitch(cpu, true, start);
        gNow = start + 8 * kMs;
        line[0] = 0;
        tick(gNow);
        switchperf::applied(switchperf::take(line, sizeof(line)));
        if (line[0])
            ++lines;
    }
    EXPECT_EQ(own(), kTop);
    const std::string text = line;
    unsigned windows = 0;
    unsigned oneCpu = 0;
    unsigned efficiency = 0;
    ASSERT_EQ(sscanf(text.c_str() + text.find(" over "), " over %u windows", &windows), 1) << text;
    EXPECT_NE(text.find("busy by CPU: busiest mean 100%, all summed 100% of 400%, utility and background 100%"),
              std::string::npos)
        << text;
    const size_t at = text.find("top-point windows from one CPU alone ");
    ASSERT_NE(at, std::string::npos) << text;
    ASSERT_EQ(sscanf(text.c_str() + at,
                     "top-point windows from one CPU alone %u, from utility and background work "
                     "alone %u",
                     &oneCpu, &efficiency),
              2)
        << text;
    EXPECT_EQ(oneCpu, windows);
    EXPECT_EQ(efficiency, windows);
}

// The same spin on a UI thread: one CPU alone, but not utility work.
TEST_F(SwitchPerfCallouts, AUiThreadsSpinIsNotCountedAsUtilityWork)
{
    char line[960] = "";
    perfcontrol_thread_data ui = {0, PERFCONTROL_CLASS_UI};
    for (unsigned lines = 0; lines < 2;) {
        const uint64_t start = gNow.load();
        gCallbacks.load()->csw(CONTEXT_SWITCH, 0, start, 0, nullptr, &ui, nullptr, nullptr);
        for (uint32_t cpu = 1; cpu < 4; ++cpu)
            contextSwitch(cpu, true, start);
        gNow = start + 8 * kMs;
        line[0] = 0;
        tick(gNow);
        switchperf::applied(switchperf::take(line, sizeof(line)));
        if (line[0])
            ++lines;
    }
    const std::string text = line;
    EXPECT_NE(text.find("utility and background 0%"), std::string::npos) << text;
    EXPECT_NE(text.find(", from utility and background work alone 0"), std::string::npos) << text;
}

// The boot's wait window: nothing is held before SpringBoard starts, everything from its exec to System Boot Complete.
TEST(SwitchPerfBootWindow, TheShellsExecOpensTheWaitWindowAndBootDoneClosesIt)
{
    switch_ios::test::ExpectPassesInFreshProcess([] {
        char why[256] = "";
        REQUIRE(switchperf::start(kKhz, kMv, kCount, false, kTop, &signalOwner, nullptr, why, sizeof(why)));
        switch_perf_cltm_ceiling(0x10000);
        switchperf::limits(0, 0, true);
        const auto busy = [](unsigned windows) {
            for (unsigned w = 0; w < windows; ++w) {
                for (uint32_t cpu = 0; cpu < 4; ++cpu)
                    contextSwitch(cpu, false, gNow);
                gNow += 8 * kMs;
                tick(gNow);
                own();
            }
        };
        busy(50);
        EXPECT_EQ(gWaitWindows.load(), 0u) << "the boot before SpringBoard";
        switch_perf_hint(SWITCH_PERF_HINT_SHELL);
        busy(2);
        EXPECT_EQ(gWaitWindows.load(), unsigned{SWITCH_WAIT_BOOT});
        busy(500);
        EXPECT_EQ(gWaitWindows.load(), unsigned{SWITCH_WAIT_BOOT});
        switch_perf_hint(SWITCH_PERF_HINT_BOOT_DONE);
        busy(70);
        EXPECT_EQ(gWaitWindows.load(), 0u) << "0.56 s after System Boot Complete";
        switchperf::stop();
    });
}

// No System Boot Complete: the first tick past the fallback wakes the owner, which closes the boot window, though the
// clock stays at the top. Release builds have no periodic line to wake it (switch_perf_governor_release_test).
TEST(SwitchPerfBootWindow, TheFallbackWakesTheOwnerWhenTheClockStays)
{
    switch_ios::test::ExpectPassesInFreshProcess([] {
        char why[256] = "";
        REQUIRE(switchperf::start(kKhz, kMv, kCount, false, kTop, &signalOwner, nullptr, why, sizeof(why)));
        switch_perf_cltm_ceiling(0x10000);
        switchperf::limits(0, 0, true);
        for (uint32_t cpu = 0; cpu < 4; ++cpu)
            contextSwitch(cpu, false, gNow);
        gNow += 8 * kMs;
        tick(gNow);
        REQUIRE(own() == kTop);
        REQUIRE(!switch_perf_boot_done());
        gEmcHint = 0;
        gBootIoComplete = 0;
        gNow = uint64_t{switchperf::kBootFallbackSeconds} * 1000 * kMs + 8 * kMs;
        const unsigned signals = gSignals.load();
        tick(gNow);
        EXPECT_GT(gSignals.load(), signals) << "the tick past the fallback woke the owner";
        EXPECT_EQ(own(), kTop);
        EXPECT_TRUE(switch_perf_boot_done());
        EXPECT_EQ(gEmcHint.load(), unsigned{SWITCH_PERF_HINT_BOOT_DONE});
        EXPECT_GT(gBootIoComplete.load(), 0u);
        switchperf::stop();
    });
}

TEST_F(SwitchPerfCallouts, GameModeThreadGroupCallbacksAreLockFree)
{
    thread_group_data tg = {42, nullptr, 0, 0x800u};
    tCounts = {};
    const std::string blocked = asCallout([&] {
        gCallbacks.load()->thread_group_flags_update(&tg);
    });
    EXPECT_EQ(blocked, "");
    EXPECT_EQ(tCounts.locks, 0u);
    EXPECT_TRUE(switch_perf_game_mode());

    tg.thread_group_flags = 0;
    EXPECT_EQ(asCallout([&] {
                  gCallbacks.load()->thread_group_flags_update(&tg);
              }),
              "");
    EXPECT_FALSE(switch_perf_game_mode());

    tg.thread_group_flags = 0x800u;
    gCallbacks.load()->thread_group_init(&tg);
    EXPECT_TRUE(switch_perf_game_mode());
    gCallbacks.load()->thread_group_deinit(&tg);
    EXPECT_FALSE(switch_perf_game_mode());
}

TEST_F(SwitchPerfCallouts, ConcurrentGameModeInsertAndRemoveNeverLosesActiveGroup)
{
    thread_group_data steady = {100, nullptr, 0, 0x800u};
    gCallbacks.load()->thread_group_init(&steady);
    ASSERT_TRUE(switch_perf_game_mode());

    std::atomic<bool> dropped{false};
    std::vector<std::thread> workers;
    for (uint64_t tid = 0; tid < 4; ++tid) {
        workers.emplace_back([tid, &dropped] {
            for (unsigned i = 0; i < 500; ++i) {
                thread_group_data tg = {200 + tid * 2 + (i & 1u), nullptr, 0, 0x800u};
                gCallbacks.load()->thread_group_flags_update(&tg);
                if (!switch_perf_game_mode())
                    dropped.store(true, std::memory_order_relaxed);
                tg.thread_group_flags = 0;
                gCallbacks.load()->thread_group_flags_update(&tg);
                if (!switch_perf_game_mode())
                    dropped.store(true, std::memory_order_relaxed);
            }
        });
    }
    for (std::thread &w : workers)
        w.join();
    EXPECT_FALSE(dropped.load());
    EXPECT_TRUE(switch_perf_game_mode());

    gCallbacks.load()->thread_group_deinit(&steady);
    EXPECT_FALSE(switch_perf_game_mode());
}

TEST_F(SwitchPerfCallouts, LowPowerModeAndThermalBudgetClampCpuCeiling)
{
    load(100, 2);
    ASSERT_EQ(own(), kTop);

    switch_perf_thermal_budget_khz(1428000u);
    EXPECT_EQ(kKhz[own()], 1428000u);

    switch_perf_set_low_power_mode(true);
    EXPECT_TRUE(switch_perf_low_power_mode());
    EXPECT_EQ(kKhz[own()], 1224000u);

    switch_perf_set_low_power_mode(false);
    EXPECT_FALSE(switch_perf_low_power_mode());
    load(100, 1);
    EXPECT_EQ(kKhz[own()], 1428000u);

    switch_perf_thermal_budget_khz(0);
    load(100, 1);
    EXPECT_EQ(own(), kTop);
}

TEST_F(SwitchPerfCallouts, LowLatencyAudioOverridesLowPowerHoldShortening)
{
    load(5, 45);
    own();
    switch_perf_set_low_power_mode(true);
    switch_perf_set_low_latency_audio(false);
    gNow += kMs;
    switch_perf_hint(SWITCH_PERF_HINT_TOUCH);
    EXPECT_EQ(kKhz[own()], 1224000u);
    // In LPM without low-latency audio, touch hold is 300 ms + 280 ms down-hold = 580 ms: expires by 608 ms.
    load(5, 76);
    EXPECT_LT(kKhz[own()], 1224000u);

    switch_perf_set_low_latency_audio(true);
    EXPECT_TRUE(switch_perf_low_latency_audio());
    gNow += kMs;
    switch_perf_hint(SWITCH_PERF_HINT_TOUCH);
    EXPECT_EQ(kKhz[own()], 1224000u);
    // With low-latency audio, full 600 ms touch hold (+ 280 ms down-hold) remains active at 608 ms.
    load(5, 76);
    EXPECT_EQ(kKhz[own()], 1224000u);
}

TEST_F(SwitchPerfCallouts, ATouchHoldsOnlyUnderContentionAndStopClearsIt)
{
    gWaitWindows = 0;

    // High background load with no window open holds nothing.
    load(100, 10);
    EXPECT_EQ(gWaitWindows.load(), 0u);

    // Light load with a touch holds nothing.
    switch_perf_hint(SWITCH_PERF_HINT_TOUCH);
    load(20, 5);
    EXPECT_EQ(gWaitWindows.load(), 0u);

    // A touch plus contention holds within two 8 ms ticks (and only from the owner's take(), never a callout).
    switch_perf_hint(SWITCH_PERF_HINT_TOUCH);
    load(100, 2);
    EXPECT_EQ(gWaitWindows.load(), unsigned{SWITCH_WAIT_TOUCH});

    // Holds while the touch window lasts, then releases after the boost expires.
    load(25, 30);
    EXPECT_EQ(gWaitWindows.load(), unsigned{SWITCH_WAIT_TOUCH});
    load(100, 55);
    EXPECT_EQ(gWaitWindows.load(), 0u);

    // Game Mode under contention holds without touches, and stop() clears it at once.
    thread_group_data tg = {77, nullptr, 0, 0x800u};
    gCallbacks.load()->thread_group_init(&tg);
    load(80, 2);
    EXPECT_EQ(gWaitWindows.load(), unsigned{SWITCH_WAIT_TOUCH});
    switchperf::stop();
    EXPECT_EQ(gWaitWindows.load(), 0u);
}

// A foreground role opens the launch window; an exec alone (an app extension's, a prewarmed app's) does not.
TEST_F(SwitchPerfCallouts, AForegroundRoleOpensTheLaunchWindowAndAnExecDoesNot)
{
    gWaitWindows = 0;
    switch_perf_hint(SWITCH_PERF_HINT_LAUNCH);
    load(100, 4);
    EXPECT_EQ(gWaitWindows.load(), 0u);

    switch_perf_role(true);
    load(100, 2);
    EXPECT_EQ(gWaitWindows.load(), unsigned{SWITCH_WAIT_LAUNCH});
    load(100, 360);  // 2.9 s of a launch on busy cores
    EXPECT_EQ(gWaitWindows.load(), unsigned{SWITCH_WAIT_LAUNCH});
    load(100, 80);  // past the 3 s bound and the minimum hold
    EXPECT_EQ(gWaitWindows.load(), 0u);

    // After System Boot Complete, SpringBoard starting again (a respring) cannot reopen the boot window.
    switch_perf_hint(SWITCH_PERF_HINT_SHELL);
    load(100, 10);
    EXPECT_EQ(gWaitWindows.load(), 0u);
}

TEST_F(SwitchPerfCallouts, TheTenSecondLineReportsSfiActiveWindowsAndTransitions)
{
    char line[960] = "";
    unsigned lines = 0;
    for (unsigned step = 0; lines < 2 && step < 3000; ++step) {
        const uint64_t start = gNow.load();
        const bool burst = (lines == 1 && step >= 1260 && step < 1280);
        if (lines == 1 && step == 1260)
            switch_perf_hint(SWITCH_PERF_HINT_TOUCH);
        for (uint32_t cpu = 0; cpu < 4; ++cpu)
            contextSwitch(cpu, !burst, start);
        gNow = start + 8 * kMs;
        line[0] = 0;
        tick(gNow);
        switchperf::applied(switchperf::take(line, sizeof(line)));
        if (line[0])
            ++lines;
    }
    const std::string text = line;
    const size_t at = text.find("; sfi ");
    ASSERT_NE(at, std::string::npos) << text;
    unsigned active = 0, windows = 0, transitions = 0;
    ASSERT_EQ(sscanf(text.c_str() + at, "; sfi %u/%u windows (%u transitions)", &active, &windows, &transitions), 3)
        << text;
    EXPECT_GT(active, 0u);
    EXPECT_LT(active, windows);
    EXPECT_EQ(transitions, 2u);
}

namespace {
constexpr unsigned kSustained = kRung - 1;

// The table with the interaction rung, and the budget SwitchThermal's evaluation publishes at tier 0.
class SwitchPerfRung : public SwitchPerfCallouts {
protected:
    void SetUp() override
    {
        startWith(kRungKhz, kRungMv, kRungCount, true, kSustained);
        switch_perf_thermal_budget_khz(kRungKhz[kSustained]);
        load(5, 400);  // idle, and room after start() for touch stamps seconds in the past
    }

    // SwitchTouch: the filter's hint, then the work loop's parsed report moved a contact.
    static void touch()
    {
        switch_perf_hint(SWITCH_PERF_HINT_TOUCH);
        contact();
    }

    static void contact()
    {
        gTouchStamp = gNow.load();
        switch_perf_contact();
    }

    static unsigned decided()
    {
        return switchperf::take(nullptr, 0);
    }
};
}  // namespace

TEST_F(SwitchPerfRung, ATouchRunsTheRungUntilItsBoostEnds)
{
    ASSERT_LT(decided(), kSustained) << "an idle load lowered the clock";
    touch();
    EXPECT_EQ(own(), kRung);
    EXPECT_EQ(switch_perf_cpu_khz(), 1963500u);
    load(5, 70);
    EXPECT_EQ(decided(), kRung) << "560 ms after the touch its 600 ms hold still runs";
    const unsigned signals = gSignals.load();
    load(5, 6);
    EXPECT_GT(gSignals.load(), signals) << "the tick that saw the boost end woke the owner";
    EXPECT_EQ(switch_perf_cpu_khz(), kRungKhz[kSustained]) << "straight to the sustained top, then the down hold";
    load(5, 40);
    EXPECT_LT(decided(), kSustained);
}

TEST_F(SwitchPerfRung, AMovingFingerHoldsTheRungWithOneWake)
{
    touch();
    ASSERT_EQ(own(), kRung);
    const unsigned signals = gSignals.load();
    for (unsigned i = 0; i < 60; ++i) {
        gNow += 8 * kMs;
        touch();
        EXPECT_EQ(own(), kRung) << i;
        tick(gNow);
    }
    EXPECT_EQ(gSignals.load() - signals, 0u) << "the filter's hint and the contact wake the owner only to enter";
}

// A frame miss is interaction only while a finger moves the content or its fling coasts.
TEST_F(SwitchPerfRung, AFrameMissRunsTheRungOnlyWithinAFlingOfATouch)
{
    switch_perf_hint(SWITCH_PERF_HINT_FRAME_MISS);
    EXPECT_EQ(own(), kSustained) << "no touch at all";
    gTouchStamp = gNow - 2900 * kMs;
    switch_perf_hint(SWITCH_PERF_HINT_FRAME_MISS);
    EXPECT_EQ(own(), kRung) << "2.9 s after the finger lifted";
    load(5, 25);
    EXPECT_EQ(switch_perf_cpu_khz(), kRungKhz[kSustained])
        << "3.1 s after it: the frame's boost holds the sustained top";
}

TEST_F(SwitchPerfRung, ATappedLaunchRunsTheRungAndAnUntappedOneDoesNot)
{
    switch_perf_hint(SWITCH_PERF_HINT_LAUNCH);
    EXPECT_EQ(own(), kSustained) << "a launch nobody tapped (background refresh, prewarm)";
    load(5, 250);
    touch();
    load(5, 90);
    switch_perf_hint(SWITCH_PERF_HINT_LAUNCH);
    EXPECT_EQ(own(), kRung) << "720 ms after the tap, its touch hold over";
    load(5, 185);
    EXPECT_EQ(switch_perf_cpu_khz(), kRungKhz[kRung]) << "2.2 s after the tap, the launch's 1.5 s hold runs";
    load(5, 5);
    EXPECT_EQ(switch_perf_cpu_khz(), kRungKhz[kSustained]) << "the launch's hold ended";
    load(5, 60);
    gTouchStamp = gNow - 2500 * kMs;
    switch_perf_hint(SWITCH_PERF_HINT_LAUNCH);
    EXPECT_EQ(own(), kRung);
    load(5, 63);
    EXPECT_EQ(switch_perf_cpu_khz(), kRungKhz[kSustained]) << "the touch window ends the rung while the launch holds";
}

// Load decides among the sustained points alone; a touch hint with no touch interrupt behind it (the display's
// frame-end wake) is no interaction.
TEST_F(SwitchPerfRung, LoadWithoutInteractionStaysAtTheSustainedTop)
{
    load(100, 50);
    EXPECT_EQ(decided(), kSustained);
    gTouchStamp = gNow.load();
    load(100, 50);
    EXPECT_EQ(decided(), kSustained) << "a touch stamp without a boost";
    gTouchStamp = 0;
    switch_perf_hint(SWITCH_PERF_HINT_TOUCH);
    load(100, 10);
    EXPECT_EQ(decided(), kSustained) << "the touch hint without a touch interrupt";
}

TEST_F(SwitchPerfRung, LowPowerModeKeepsTheRungClosed)
{
    switch_perf_set_low_power_mode(true);
    touch();
    EXPECT_EQ(kRungKhz[own()], 1224000u);
    switch_perf_set_low_power_mode(false);
    touch();
    EXPECT_EQ(own(), kRung);
    switch_perf_set_low_power_mode(true);
    EXPECT_EQ(kRungKhz[own()], 1224000u) << "Low Power Mode during the rung lowers the clock at once";
}

// L4T's first cap trip (64 C) asks 1060 mV, more than the LUT's top, and still closes the rung; so do thermalmonitord's
// ceiling, a budget below the sustained top and a budget SwitchThermal has not published yet.
TEST_F(SwitchPerfRung, ThermalLimitsKeepTheRungClosed)
{
    touch();
    ASSERT_EQ(own(), kRung);
    switchperf::limits(0, kRungMv[kRung], false);
    EXPECT_EQ(own(), kSustained) << "the cap trip during the rung";
    touch();
    EXPECT_EQ(own(), kSustained);
    switchperf::limits(0, kRungMv[kRung], true);
    touch();
    EXPECT_EQ(own(), kRung);

    switch_perf_cltm_ceiling(0xf000);
    EXPECT_EQ(kRungKhz[own()], 1581000u) << "a share of the sustained top: 1673 MHz";
    touch();
    EXPECT_EQ(kRungKhz[own()], 1581000u);
    switch_perf_cltm_ceiling(0x10000);
    touch();
    EXPECT_EQ(own(), kRung);

    switch_perf_thermal_budget_khz(1581000);
    EXPECT_EQ(kRungKhz[own()], 1581000u);
    switch_perf_thermal_budget_khz(0);
    touch();
    EXPECT_EQ(own(), kSustained) << "no budget published";
    switch_perf_thermal_budget_khz(kRungKhz[kSustained]);
    touch();
    EXPECT_EQ(own(), kRung);
}

// The owner takes a point and the DFLL lands it while the reason for it ends or starts: the next decision corrects it.
TEST_F(SwitchPerfRung, ABoostEndingOrStartingWhileTheOwnerAppliesIsCorrected)
{
    touch();
    const unsigned rung = switchperf::take(nullptr, 0);
    ASSERT_EQ(rung, kRung);
    for (unsigned w = 0; w < 76; ++w) {
        gNow += 8 * kMs;
        tick(gNow);
    }
    switchperf::applied(rung);
    const unsigned signals = gSignals.load();
    gNow += 8 * kMs;
    tick(gNow);
    EXPECT_GT(gSignals.load(), signals);
    EXPECT_EQ(own(), kSustained);

    load(5, 40);
    const unsigned low = switchperf::take(nullptr, 0);
    ASSERT_LT(low, kSustained);
    gNow += kMs;
    const unsigned before = gSignals.load();
    touch();
    switchperf::applied(low);
    EXPECT_GT(gSignals.load(), before) << "the touch woke the owner";
    EXPECT_EQ(own(), kRung);
}

TEST_F(SwitchPerfRung, TheTenSecondLineCountsTheRungsWindows)
{
    char line[960] = "";
    for (unsigned lines = 0; lines < 2;) {
        gNow += 8 * kMs;
        if (lines == 1)
            touch();
        line[0] = 0;
        tick(gNow);
        switchperf::applied(switchperf::take(line, sizeof(line)));
        if (line[0])
            ++lines;
    }
    const std::string text = line;
    unsigned rung = 0;
    unsigned windows = 0;
    const size_t at = text.find("; 1963 MHz rung ");
    ASSERT_NE(at, std::string::npos) << text;
    ASSERT_EQ(sscanf(text.c_str() + at, "; 1963 MHz rung %u/%u windows", &rung, &windows), 2) << text;
    EXPECT_GT(rung, 0u);
    EXPECT_LE(rung, windows);
}

// Every context at once while a gate closes for good mid-run: after the closing call has returned, no decision the owner
// takes is the rung, and it has left the rung by its next one. Before it the rung did run.
TEST_F(SwitchPerfRung, NoDecisionAfterAGateClosesIsTheRung)
{
    std::atomic<bool> stop{false};
    std::atomic<bool> close{false};
    std::atomic<bool> closed{false};
    std::vector<std::thread> threads;
    threads.emplace_back([&stop] {
        tCpu = 1;
        while (!stop.load(std::memory_order_relaxed)) {
            const uint64_t at = gNow.fetch_add(kMs) + kMs;
            tick(at);
        }
    });
    threads.emplace_back([&stop] {
        tCpu = 0;
        while (!stop.load(std::memory_order_relaxed)) {
            touch();
            std::this_thread::yield();
        }
    });
    threads.emplace_back([&close, &closed] {
        tCpu = 2;
        while (!close.load(std::memory_order_acquire))
            std::this_thread::yield();
        switch_perf_thermal_budget_khz(1581000u);
        closed.store(true, std::memory_order_release);
    });
    unsigned rungBefore = 0;
    unsigned rungAfter = 0;
    unsigned outOfRange = 0;
    for (unsigned i = 0; i < 40000; ++i) {
        if (i == 20000)
            close.store(true, std::memory_order_release);
        const bool wasClosed = closed.load(std::memory_order_acquire);
        const unsigned index = own();
        if (index >= kRungCount)
            ++outOfRange;
        if (index == kRung)
            ++(wasClosed ? rungAfter : rungBefore);
    }
    stop.store(true);
    for (std::thread &thread : threads)
        thread.join();
    EXPECT_EQ(outOfRange, 0u);
    EXPECT_GT(rungBefore, 0u);
    EXPECT_EQ(rungAfter, 0u);
    EXPECT_NE(switch_perf_cpu_khz(), kRungKhz[kRung]);
}

// A gate that closes between the owner's take() and its applied(): limits() compares with the index applied before,
// which is already its new answer, and wakes no one. applied() looks again and the owner leaves the rung, with no tick.
TEST_F(SwitchPerfRung, AGateClosingWhileTheOwnerAppliesTheRungIsLeftAtOnce)
{
    switch_perf_hint(SWITCH_PERF_HINT_FRAME_MISS);
    ASSERT_EQ(own(), kSustained) << "a frame miss with no finger";
    contact();
    const unsigned taken = switchperf::take(nullptr, 0);
    ASSERT_EQ(taken, kRung);
    const unsigned before = gSignals.load();
    switchperf::limits(0, 0, false);
    EXPECT_EQ(gSignals.load(), before) << "the gate's own wake saw nothing move";
    switchperf::applied(taken);
    EXPECT_GT(gSignals.load(), before) << "applied() saw the gate closed";
    EXPECT_EQ(own(), kSustained);
}

// The rung's end is a time the owner arms one wake for; at it the owner leaves the rung though no tick ran.
TEST_F(SwitchPerfRung, TheRungEndsOnTimeWithNoTick)
{
    EXPECT_EQ(switchperf::rungEnds(), 0u) << "not at the rung";
    touch();
    ASSERT_EQ(own(), kRung);
    const uint64_t touchedAt = gNow.load();
    EXPECT_EQ(switchperf::rungEnds(), touchedAt + 600 * kMs) << "the touch's hold ends first";
    gNow += 300 * kMs;
    touch();
    EXPECT_EQ(own(), kRung);
    EXPECT_EQ(switchperf::rungEnds(), touchedAt + 900 * kMs) << "a later touch moves the end";
    gNow = touchedAt + 900 * kMs - 1;
    EXPECT_EQ(own(), kRung);
    gNow = touchedAt + 900 * kMs;
    EXPECT_LT(own(), kRung) << "what the last tick decided: no tick folded these boosts in";
    EXPECT_EQ(switchperf::rungEnds(), 0u);

    gTouchStamp = gNow - 2500 * kMs;
    switch_perf_hint(SWITCH_PERF_HINT_FRAME_MISS);
    ASSERT_EQ(own(), kRung);
    EXPECT_EQ(switchperf::rungEnds(), gNow + 500 * kMs) << "the touch window ends before the frame's 1 s hold";
    gNow += 500 * kMs;
    EXPECT_EQ(own(), kSustained) << "the frame's boost still holds the sustained top";
}

// Sleep stops the governor and mach_absolute_time with it: a touch just before sleep is not recent after the wake.
TEST_F(SwitchPerfRung, ATouchBeforeSleepDoesNotOpenTheRungAfterIt)
{
    touch();
    ASSERT_EQ(own(), kRung);
    switchperf::stop();
    char why[256] = "";
    ASSERT_TRUE(
        switchperf::start(kRungKhz, kRungMv, kRungCount, true, kSustained, &signalOwner, nullptr, why, sizeof(why)))
        << why;
    switchperf::limits(0, 0, true);
    switch_perf_hint(SWITCH_PERF_HINT_FRAME_MISS);
    EXPECT_EQ(own(), kSustained) << "the touch 0 ms of awake time before sleep";
    gNow += kMs;
    touch();
    EXPECT_EQ(own(), kRung);
}

// Until SwitchThermal reports its rung gate the rung is closed.
TEST(SwitchPerfBootWindow, TheRungStaysClosedUntilSwitchThermalReports)
{
    switch_ios::test::ExpectPassesInFreshProcess([] {
        char why[256] = "";
        gNow += 4000 * kMs;
        REQUIRE(switchperf::start(kRungKhz, kRungMv, kRungCount, true, kSustained, &signalOwner, nullptr, why,
                                  sizeof(why)));
        switch_perf_cltm_ceiling(0x10000);
        switch_perf_thermal_budget_khz(kRungKhz[kSustained]);
        switch_perf_hint(SWITCH_PERF_HINT_BOOT_DONE);
        gNow += kMs;
        gTouchStamp = gNow.load();
        switch_perf_hint(SWITCH_PERF_HINT_TOUCH);
        EXPECT_EQ(own(), kSustained) << "no rung gate from SwitchThermal yet";
        switchperf::limits(0, 0, true);
        EXPECT_EQ(own(), kRung);
        switchperf::stop();
    });
}

// The boot runs the sustained top, touches and launches included; the rung opens at System Boot Complete.
TEST(SwitchPerfBootWindow, TheRungStaysClosedUntilBootDone)
{
    switch_ios::test::ExpectPassesInFreshProcess([] {
        char why[256] = "";
        gNow += 4000 * kMs;
        REQUIRE(switchperf::start(kRungKhz, kRungMv, kRungCount, true, kSustained, &signalOwner, nullptr, why,
                                  sizeof(why)));
        switch_perf_cltm_ceiling(0x10000);
        switch_perf_thermal_budget_khz(kRungKhz[kSustained]);
        switchperf::limits(0, 0, true);
        gNow += kMs;
        gTouchStamp = gNow.load();
        switch_perf_hint(SWITCH_PERF_HINT_TOUCH);
        switch_perf_hint(SWITCH_PERF_HINT_LAUNCH);
        EXPECT_EQ(own(), kSustained);
        switch_perf_hint(SWITCH_PERF_HINT_BOOT_DONE);
        gTouchStamp = gNow.load();
        switch_perf_hint(SWITCH_PERF_HINT_TOUCH);
        EXPECT_EQ(own(), kRung);
        switchperf::stop();
    });
}
