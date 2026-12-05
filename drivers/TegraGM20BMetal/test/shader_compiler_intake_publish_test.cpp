// SPDX-License-Identifier: MIT
#include "../compiler/compiler_intake.h"
#include "../compiler/compiler_publish.h"
#include "../compiler/compiler_store.h"

#include <gtest/gtest.h>

#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstdlib>
#include <filesystem>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

namespace {

using switch_compiler::Band;
using switch_compiler::Intake;
using switch_compiler::Publisher;
using switch_compiler::Store;
using switch_compiler::TakenRequest;

TakenRequest makeTaken(uint64_t id, Band band, size_t bytes = 16)
{
    TakenRequest req;
    req.bytes.assign(bytes, char('a' + (id % 26)));
    req.waiter.id = id;
    req.waiter.client = id;
    req.waiter.band = band;
    req.pid = int32_t(id);
    return req;
}

TEST(ShaderCompilerIntake, SlowBackgroundPrepareDoesNotBlockTakeOrInteractivePrepare)
{
    std::mutex mu;
    std::condition_variable cv;
    bool slowEntered = false;
    bool releaseSlow = false;
    bool fastDone = false;
    Band slowRunBand = Band::Background;
    Band fastRunBand = Band::Background;
    thread_local Band currentBand = Band::Background;

    Intake::Hooks hooks;
    hooks.setBand = [](Band b) {
        currentBand = b;
    };
    hooks.run = [&](TakenRequest &&req) {
        if (req.waiter.id == 1) {
            std::unique_lock<std::mutex> l(mu);
            slowRunBand = currentBand;
            slowEntered = true;
            cv.notify_all();
            cv.wait(l, [&] {
                return releaseSlow;
            });
            return;
        }
        std::lock_guard<std::mutex> l(mu);
        fastRunBand = currentBand;
        fastDone = true;
        cv.notify_all();
    };

    Intake intake(std::move(hooks), Intake::kWorkers);
    ASSERT_TRUE(intake.enqueue(makeTaken(1, Band::Background)));
    {
        std::unique_lock<std::mutex> l(mu);
        ASSERT_TRUE(cv.wait_for(l, std::chrono::seconds(2), [&] {
            return slowEntered;
        }));
    }

    ASSERT_TRUE(intake.enqueue(makeTaken(2, Band::Interactive)));
    {
        std::unique_lock<std::mutex> l(mu);
        ASSERT_TRUE(cv.wait_for(l, std::chrono::seconds(2), [&] {
            return fastDone;
        }));
        EXPECT_EQ(slowRunBand, Band::Utility);
        EXPECT_EQ(fastRunBand, Band::Interactive);
        releaseSlow = true;
    }
    cv.notify_all();
    intake.drain();
}

TEST(ShaderCompilerIntake, QueuedItemsDequeueByHighestBandThenFifo)
{
    std::mutex mu;
    std::condition_variable cv;
    bool firstEntered = false;
    bool releaseFirst = false;
    std::vector<uint64_t> order;

    Intake::Hooks hooks;
    hooks.run = [&](TakenRequest &&req) {
        if (req.waiter.id == 100) {
            std::unique_lock<std::mutex> l(mu);
            firstEntered = true;
            cv.notify_all();
            cv.wait(l, [&] {
                return releaseFirst;
            });
            return;
        }
        std::lock_guard<std::mutex> l(mu);
        order.push_back(req.waiter.id);
    };

    Intake intake(std::move(hooks), 1);
    ASSERT_TRUE(intake.enqueue(makeTaken(100, Band::Utility)));
    {
        std::unique_lock<std::mutex> l(mu);
        ASSERT_TRUE(cv.wait_for(l, std::chrono::seconds(2), [&] {
            return firstEntered;
        }));
    }

    ASSERT_TRUE(intake.enqueue(makeTaken(1, Band::Background)));
    ASSERT_TRUE(intake.enqueue(makeTaken(2, Band::Utility)));
    ASSERT_TRUE(intake.enqueue(makeTaken(3, Band::Interactive)));
    ASSERT_TRUE(intake.enqueue(makeTaken(4, Band::Initiated)));
    ASSERT_TRUE(intake.enqueue(makeTaken(5, Band::Interactive)));

    {
        std::lock_guard<std::mutex> l(mu);
        releaseFirst = true;
    }
    cv.notify_all();
    intake.drain();
    EXPECT_EQ(order, (std::vector<uint64_t>{3, 5, 4, 2, 1}));
}

TEST(ShaderCompilerIntake, BackpressureCapsPendingBytesWithoutDeadlockingOversizedItem)
{
    std::mutex mu;
    std::condition_variable cv;
    bool firstEntered = false;
    bool releaseFirst = false;
    std::atomic<bool> secondEnqueued{false};
    std::vector<uint64_t> seen;

    Intake::Hooks hooks;
    hooks.run = [&](TakenRequest &&req) {
        if (req.waiter.id == 1) {
            std::unique_lock<std::mutex> l(mu);
            firstEntered = true;
            cv.notify_all();
            cv.wait(l, [&] {
                return releaseFirst;
            });
        }
        std::lock_guard<std::mutex> l(mu);
        seen.push_back(req.waiter.id);
    };

    Intake intake(std::move(hooks), 1, 1024);
    ASSERT_TRUE(intake.enqueue(makeTaken(1, Band::Utility, 16)));
    {
        std::unique_lock<std::mutex> l(mu);
        ASSERT_TRUE(cv.wait_for(l, std::chrono::seconds(2), [&] {
            return firstEntered;
        }));
    }

    // Oversized item fits when the queue is empty so take never deadlocks on a large request.
    ASSERT_TRUE(intake.enqueue(makeTaken(2, Band::Utility, 4096)));

    std::thread producer([&] {
        EXPECT_TRUE(intake.enqueue(makeTaken(3, Band::Interactive, 16)));
        secondEnqueued.store(true, std::memory_order_release);
    });
    std::this_thread::sleep_for(std::chrono::milliseconds(20));
    EXPECT_FALSE(secondEnqueued.load(std::memory_order_acquire));

    {
        std::lock_guard<std::mutex> l(mu);
        releaseFirst = true;
    }
    cv.notify_all();
    producer.join();
    intake.drain();
    EXPECT_TRUE(secondEnqueued.load(std::memory_order_acquire));
    EXPECT_EQ(seen, (std::vector<uint64_t>{1, 2, 3}));
}

TEST(ShaderCompilerPublisher, ForegroundPublishCompletesConcurrentlyDuringSlowCompaction)
{
    std::mutex mu;
    std::condition_variable cv;
    bool makeRoomEntered = false;
    bool releaseMakeRoom = false;
    std::atomic<uint64_t> mappingGen{1};
    std::atomic<uint64_t> registeredGen{1};
    std::atomic<uint32_t> addedCount{0};

    Publisher publisher({
        [&](std::string &) {
            std::unique_lock<std::mutex> l(mu);
            makeRoomEntered = true;
            cv.notify_all();
            cv.wait(l, [&] {
                return releaseMakeRoom;
            });
            mappingGen.store(2, std::memory_order_release);
            return true;
        },
        [&](std::string &) {
            registeredGen.store(mappingGen.load(std::memory_order_acquire), std::memory_order_release);
            return true;
        },
        [&] {
            return registeredGen.load(std::memory_order_acquire);
        },
        [&] {
            addedCount.fetch_add(1, std::memory_order_relaxed);
        },
    });

    std::atomic<bool> fullDone{false};
    std::thread slowFull([&] {
        std::string why;
        bool ok = publisher.publish(
            [&](uint64_t &writtenGen) {
                const uint64_t gen = mappingGen.load(std::memory_order_acquire);
                if (gen < 2)
                    return Store::Put::Full;
                writtenGen = gen;
                return Store::Put::Added;
            },
            why);
        EXPECT_TRUE(ok) << why;
        fullDone.store(true, std::memory_order_release);
    });

    {
        std::unique_lock<std::mutex> l(mu);
        ASSERT_TRUE(cv.wait_for(l, std::chrono::seconds(2), [&] {
            return makeRoomEntered;
        }));
    }

    // Foreground publish fitting into the current mapping must not block on slowFull's compaction.
    std::string fgWhy;
    ASSERT_TRUE(publisher.publish(
        [&](uint64_t &writtenGen) {
            writtenGen = 1;
            return Store::Put::Added;
        },
        fgWhy));
    EXPECT_FALSE(fullDone.load(std::memory_order_acquire));

    {
        std::lock_guard<std::mutex> l(mu);
        releaseMakeRoom = true;
    }
    cv.notify_all();
    slowFull.join();
    EXPECT_TRUE(fullDone.load(std::memory_order_acquire));
    EXPECT_EQ(registeredGen.load(std::memory_order_acquire), 2u);
    EXPECT_EQ(addedCount.load(std::memory_order_relaxed), 2u);
}

TEST(ShaderCompilerPublisher, ConcurrentFullWaitersCoalesceIntoSingleCompaction)
{
    std::mutex mu;
    std::condition_variable cv;
    bool makeRoomEntered = false;
    bool releaseMakeRoom = false;
    std::atomic<uint64_t> mappingGen{1};
    std::atomic<uint64_t> registeredGen{1};
    std::atomic<uint32_t> makeRoomCalls{0};
    std::atomic<uint32_t> registerCalls{0};

    Publisher publisher({
        [&](std::string &) {
            makeRoomCalls.fetch_add(1, std::memory_order_relaxed);
            std::unique_lock<std::mutex> l(mu);
            makeRoomEntered = true;
            cv.notify_all();
            cv.wait(l, [&] {
                return releaseMakeRoom;
            });
            mappingGen.store(2, std::memory_order_release);
            return true;
        },
        [&](std::string &) {
            registerCalls.fetch_add(1, std::memory_order_relaxed);
            registeredGen.store(mappingGen.load(std::memory_order_acquire), std::memory_order_release);
            return true;
        },
        [&] {
            return registeredGen.load(std::memory_order_acquire);
        },
        nullptr,
    });

    auto fullPublish = [&] {
        std::string why;
        EXPECT_TRUE(publisher.publish(
            [&](uint64_t &writtenGen) {
                const uint64_t gen = mappingGen.load(std::memory_order_acquire);
                if (gen < 2)
                    return Store::Put::Full;
                writtenGen = gen;
                return Store::Put::Added;
            },
            why))
            << why;
    };

    std::thread t1(fullPublish);
    {
        std::unique_lock<std::mutex> l(mu);
        ASSERT_TRUE(cv.wait_for(l, std::chrono::seconds(2), [&] {
            return makeRoomEntered;
        }));
    }
    std::thread t2(fullPublish);
    std::this_thread::sleep_for(std::chrono::milliseconds(20));

    {
        std::lock_guard<std::mutex> l(mu);
        releaseMakeRoom = true;
    }
    cv.notify_all();
    t1.join();
    t2.join();
    EXPECT_EQ(makeRoomCalls.load(), 1u);
    EXPECT_EQ(registerCalls.load(), 1u);
}

TEST(ShaderCompilerPublisher, WriteOnNewMappingTriggersRegistrationBeforeReturning)
{
    std::atomic<uint64_t> registeredGen{1};
    std::atomic<uint32_t> registerCalls{0};

    Publisher publisher({
        [](std::string &) {
            return false;
        },
        [&](std::string &) {
            registerCalls.fetch_add(1, std::memory_order_relaxed);
            registeredGen.store(2, std::memory_order_release);
            return true;
        },
        [&] {
            return registeredGen.load(std::memory_order_acquire);
        },
        nullptr,
    });

    std::string why;
    ASSERT_TRUE(publisher.publish(
        [](uint64_t &writtenGen) {
            writtenGen = 2;
            return Store::Put::Added;
        },
        why));
    EXPECT_EQ(registerCalls.load(), 1u);
    EXPECT_EQ(registeredGen.load(), 2u);
}

TEST(ShaderCompilerPublisher, StoreMappingGenAdvancesOnMakeRoom)
{
    std::string pattern = std::string(getenv("TEST_TMPDIR") ?: "/tmp") + "/store-gen-XXXXXX";
    ASSERT_NE(mkdtemp(pattern.data()), nullptr);
    const std::filesystem::path root = pattern;

    Store store;
    gm20b::Digest rules{};
    rules.fill(0x55);
    std::string error;
    ASSERT_TRUE(store.open(root.string(), 0x1234ull, rules, error)) << error;
    const uint64_t gen1 = store.mappingGen();
    EXPECT_EQ(gen1, 1u);

    gm20b::Digest name{};
    name.fill(0x11);
    uint64_t writtenGen = 0;
    ASSERT_EQ(store.put(name, "payload", &writtenGen), Store::Put::Added);
    EXPECT_EQ(writtenGen, gen1);

    ASSERT_TRUE(store.makeRoom(error)) << error;
    const uint64_t gen2 = store.mappingGen();
    EXPECT_GT(gen2, gen1);

    const uint8_t *base = nullptr;
    uint64_t bytes = 0, queriedGen = 0;
    store.mapping(base, bytes, &queriedGen);
    EXPECT_NE(base, nullptr);
    EXPECT_EQ(queriedGen, gen2);

    writtenGen = 0;
    name[0] = 0x22;
    ASSERT_EQ(store.put(name, "payload2", &writtenGen), Store::Put::Added);
    EXPECT_EQ(writtenGen, gen2);

    std::filesystem::remove_all(root);
}

TEST(ShaderCompilerPublisher, BackgroundCompactionCoalescesWithFullAndNoOpFallsThroughToMakeRoom)
{
    std::mutex mu;
    std::condition_variable cv;
    bool bgEntered = false;
    bool releaseBg = false;
    std::atomic<uint64_t> mappingGen{1};
    std::atomic<uint64_t> registeredGen{1};
    std::atomic<uint32_t> makeRoomCalls{0};
    std::atomic<uint32_t> registerCalls{0};

    Publisher publisher({
        [&](std::string &) {
            makeRoomCalls.fetch_add(1, std::memory_order_relaxed);
            mappingGen.fetch_add(1, std::memory_order_release);
            return true;
        },
        [&](std::string &) {
            registerCalls.fetch_add(1, std::memory_order_relaxed);
            registeredGen.store(mappingGen.load(std::memory_order_acquire), std::memory_order_release);
            return true;
        },
        [&] {
            return registeredGen.load(std::memory_order_acquire);
        },
        nullptr,
    });

    // Case 1: background compaction does real work; a concurrent Full waiter coalesces without calling makeRoom.
    std::thread bgCompact([&] {
        std::string why;
        EXPECT_TRUE(publisher.compactBackground(
            [&](bool &compacted, std::string &) {
                std::unique_lock<std::mutex> l(mu);
                bgEntered = true;
                cv.notify_all();
                cv.wait(l, [&] {
                    return releaseBg;
                });
                mappingGen.store(2, std::memory_order_release);
                compacted = true;
                return true;
            },
            why))
            << why;
    });
    {
        std::unique_lock<std::mutex> l(mu);
        ASSERT_TRUE(cv.wait_for(l, std::chrono::seconds(2), [&] {
            return bgEntered;
        }));
    }
    std::thread fullWaiter([&] {
        std::string why;
        EXPECT_TRUE(publisher.publish(
            [&](uint64_t &writtenGen) {
                const uint64_t gen = mappingGen.load(std::memory_order_acquire);
                if (gen < 2)
                    return Store::Put::Full;
                writtenGen = gen;
                return Store::Put::Added;
            },
            why))
            << why;
    });
    std::this_thread::sleep_for(std::chrono::milliseconds(20));
    {
        std::lock_guard<std::mutex> l(mu);
        releaseBg = true;
    }
    cv.notify_all();
    bgCompact.join();
    fullWaiter.join();
    EXPECT_EQ(makeRoomCalls.load(), 0u);
    EXPECT_EQ(registerCalls.load(), 1u);

    // Case 2: background compaction finds nothing to compact; a waiting Full publisher falls through to makeRoom.
    bgEntered = false;
    releaseBg = false;
    std::thread bgNoOp([&] {
        std::string why;
        EXPECT_TRUE(publisher.compactBackground(
            [&](bool &compacted, std::string &) {
                std::unique_lock<std::mutex> l(mu);
                bgEntered = true;
                cv.notify_all();
                cv.wait(l, [&] {
                    return releaseBg;
                });
                compacted = false;
                return true;
            },
            why))
            << why;
    });
    {
        std::unique_lock<std::mutex> l(mu);
        ASSERT_TRUE(cv.wait_for(l, std::chrono::seconds(2), [&] {
            return bgEntered;
        }));
    }
    std::thread fullWaiter2([&] {
        std::string why;
        EXPECT_TRUE(publisher.publish(
            [&](uint64_t &writtenGen) {
                const uint64_t gen = mappingGen.load(std::memory_order_acquire);
                if (gen < 3)
                    return Store::Put::Full;
                writtenGen = gen;
                return Store::Put::Added;
            },
            why))
            << why;
    });
    std::this_thread::sleep_for(std::chrono::milliseconds(20));
    {
        std::lock_guard<std::mutex> l(mu);
        releaseBg = true;
    }
    cv.notify_all();
    bgNoOp.join();
    fullWaiter2.join();
    EXPECT_EQ(makeRoomCalls.load(), 1u);
    EXPECT_EQ(registerCalls.load(), 2u);
    EXPECT_EQ(registeredGen.load(), 3u);
}

}  // namespace
