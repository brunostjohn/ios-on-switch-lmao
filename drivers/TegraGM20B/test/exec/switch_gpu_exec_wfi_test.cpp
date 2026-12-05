// SPDX-License-Identifier: MIT
#include <cstdint>
#include <gtest/gtest.h>
#include "drivers/TegraGM20B/TegraGM20BGpu.h"
#include "drivers/TegraGM20B/test/exec/switch_gpu_exec_fixture.h"

namespace
{
const tgm_push kPush = {0x40000000, 16, 0, 0, 0, 0};

struct ExecWfi : public testing::Test {
	switch_exec_chan *chan = nullptr;

	void SetUp() override
	{
		const switch_exec_hooks hooks = {};
		switch_exec_reset(&hooks);
		chan = switch_exec_chan_new(0x100, 0);
		switch_exec_chan_enable_visible(chan);
	}

	switch_exec_wfi_counts submit(uint32_t visibility, const switch_gpu_release *releases,
				      uint32_t release_count, uint32_t *seqno_out = nullptr)
	{
		switch_exec_chan_pointers before = {};
		switch_exec_chan_pointers after = {};
		switch_exec_wfi_counts counts = {};
		uint32_t seqno = 0;

		switch_exec_chan_read(chan, &before);
		EXPECT_EQ(switch_gpu_chan_exec_events(switch_exec_chan_tgm(chan), &kPush, 1,
						      nullptr, 0, nullptr, 0, nullptr, 0, &seqno,
						      nullptr, visibility, releases, release_count,
						      nullptr),
			  0);
		switch_exec_chan_read(chan, &after);
		switch_exec_chan_count_wfis(chan, before.push_cur, after.push_cur, &counts);
		if (seqno_out)
			*seqno_out = seqno;
		return counts;
	}
};

TEST_F(ExecWfi, ExternalFenceEmitsExactlyOneHostWfiAcrossAllReleases)
{
	const switch_gpu_release releases[2] = {
		{0x3000000800ull, 7},
		{0x3000000804ull, 8},
	};
	const auto counts = submit(SWITCH_GPU_SUBMIT_VISIBILITY_EXPLICIT |
					   SWITCH_GPU_SUBMIT_EXTERNAL_VISIBILITY,
				   releases, 2);
	EXPECT_EQ(counts.method_wfis, 1u);
	EXPECT_EQ(counts.fb_flushes, 2u);
	EXPECT_EQ(counts.l2_flushes, 1u);
	EXPECT_EQ(counts.visible_wfi_en, 0u);
	EXPECT_EQ(counts.visible_wfi_dis, 1u);
	EXPECT_EQ(counts.fence_wfi_en, 0u);
	EXPECT_EQ(counts.fence_wfi_dis, 1u);
	EXPECT_EQ(counts.extra_wfi_en, 0u);
	EXPECT_EQ(counts.extra_wfi_dis, 2u);
#if SWITCH_EXEC_WFI_RELEASE
	EXPECT_EQ(counts.start_stamps_en, 0u);
	EXPECT_EQ(counts.start_stamps_dis, 0u);
	EXPECT_EQ(counts.end_stamps_en, 0u);
	EXPECT_EQ(counts.end_stamps_dis, 0u);
	EXPECT_EQ(counts.release_wfi_en, 0u);
#else
	EXPECT_EQ(counts.start_stamps_en, 1u);
	EXPECT_EQ(counts.end_stamps_en, 0u);
	EXPECT_EQ(counts.end_stamps_dis, 1u);
	EXPECT_EQ(counts.release_wfi_en, 1u);
#endif
}

TEST_F(ExecWfi, InternalFenceDrainsOnceThenDisablesWfiOnTrailingReleases)
{
	const switch_gpu_release releases[2] = {
		{0x3000000800ull, 7},
		{0x3000000804ull, 8},
	};
	const auto counts = submit(SWITCH_GPU_SUBMIT_VISIBILITY_EXPLICIT, releases, 2);
	EXPECT_EQ(counts.method_wfis, 0u);
	EXPECT_EQ(counts.fb_flushes, 0u);
	EXPECT_EQ(counts.l2_flushes, 0u);
	EXPECT_EQ(counts.visible_wfi_en, 0u);
	EXPECT_EQ(counts.visible_wfi_dis, 0u);
	EXPECT_EQ(counts.extra_wfi_en, 0u);
	EXPECT_EQ(counts.extra_wfi_dis, 2u);
#if SWITCH_EXEC_WFI_RELEASE
	EXPECT_EQ(counts.start_stamps_en, 0u);
	EXPECT_EQ(counts.start_stamps_dis, 0u);
	EXPECT_EQ(counts.end_stamps_en, 0u);
	EXPECT_EQ(counts.end_stamps_dis, 0u);
	EXPECT_EQ(counts.fence_wfi_en, 1u);
	EXPECT_EQ(counts.fence_wfi_dis, 0u);
	EXPECT_EQ(counts.release_wfi_en, 1u);
#else
	EXPECT_EQ(counts.start_stamps_en, 1u);
	EXPECT_EQ(counts.end_stamps_en, 1u);
	EXPECT_EQ(counts.end_stamps_dis, 0u);
	EXPECT_EQ(counts.fence_wfi_en, 0u);
	EXPECT_EQ(counts.fence_wfi_dis, 1u);
	EXPECT_EQ(counts.release_wfi_en, 2u);
#endif
}

TEST_F(ExecWfi, VolatileFenceEmitsWfiAndFbFlushWithoutL2FlushOrVisibleAdvance)
{
	const switch_gpu_release releases[2] = {
		{0x3000000800ull, 7},
		{0x3000000804ull, 8},
	};
	const auto counts = submit(SWITCH_GPU_SUBMIT_VISIBILITY_EXPLICIT |
					   SWITCH_GPU_SUBMIT_VOLATILE_VISIBILITY,
				   releases, 2);
	EXPECT_EQ(counts.method_wfis, 1u);
	EXPECT_EQ(counts.fb_flushes, 1u);
	EXPECT_EQ(counts.l2_flushes, 0u);
	EXPECT_EQ(counts.visible_wfi_en, 0u);
	EXPECT_EQ(counts.visible_wfi_dis, 0u);
	EXPECT_EQ(counts.fence_wfi_en, 0u);
	EXPECT_EQ(counts.fence_wfi_dis, 1u);
	EXPECT_EQ(counts.extra_wfi_en, 0u);
	EXPECT_EQ(counts.extra_wfi_dis, 2u);
#if SWITCH_EXEC_WFI_RELEASE
	EXPECT_EQ(counts.start_stamps_en, 0u);
	EXPECT_EQ(counts.start_stamps_dis, 0u);
	EXPECT_EQ(counts.end_stamps_en, 0u);
	EXPECT_EQ(counts.end_stamps_dis, 0u);
	EXPECT_EQ(counts.release_wfi_en, 0u);
#else
	EXPECT_EQ(counts.start_stamps_en, 1u);
	EXPECT_EQ(counts.end_stamps_en, 0u);
	EXPECT_EQ(counts.end_stamps_dis, 1u);
	EXPECT_EQ(counts.release_wfi_en, 1u);
#endif
}

TEST_F(ExecWfi, VolatileL2FlushWithoutVisibleWordEmitsOnlyOneL2Flush)
{
	switch_exec_chan *copyChan = switch_exec_chan_new(0x101, 1);
	switch_exec_chan_pointers before = {};
	switch_exec_chan_pointers after = {};
	switch_exec_wfi_counts counts = {};
	uint32_t seqno = 0;

	switch_exec_chan_read(copyChan, &before);
	EXPECT_EQ(switch_gpu_chan_exec_events(switch_exec_chan_tgm(copyChan), &kPush, 1, nullptr, 0,
					      nullptr, 0, nullptr, 0, &seqno, nullptr,
					      SWITCH_GPU_SUBMIT_VISIBILITY_EXPLICIT |
						      SWITCH_GPU_SUBMIT_VOLATILE_VISIBILITY |
						      SWITCH_GPU_SUBMIT_L2_FLUSH_INVALIDATE,
					      nullptr, 0, nullptr),
		  0);
	switch_exec_chan_read(copyChan, &after);
	switch_exec_chan_count_wfis(copyChan, before.push_cur, after.push_cur, &counts);
	EXPECT_EQ(counts.l2_flushes, 1u);
	EXPECT_EQ(counts.visible_wfi_en, 0u);
	EXPECT_EQ(counts.visible_wfi_dis, 0u);
}

TEST_F(ExecWfi, HighChannelStartStampUsesWfiOnlyWhenLowBusyAndSkipsWhenIdle)
{
	switch_exec_chan_high(chan, 1);
	uint32_t seqno = 0;

	const auto idle = submit(SWITCH_GPU_SUBMIT_VISIBILITY_EXPLICIT |
					 SWITCH_GPU_SUBMIT_EXTERNAL_VISIBILITY,
				 nullptr, 0, &seqno);
#if SWITCH_EXEC_WFI_RELEASE
	EXPECT_EQ(idle.start_stamps_en, 0u);
	EXPECT_EQ(idle.start_stamps_dis, 0u);
	EXPECT_EQ(idle.method_wfis, 1u);
	EXPECT_EQ(idle.release_wfi_en, 0u);
	EXPECT_EQ(switch_exec_chan_job_waits(chan, seqno), 1);
#else
	EXPECT_EQ(idle.start_stamps_en, 1u);
	EXPECT_EQ(switch_exec_chan_job_waits(chan, seqno), 0);
#endif

	switch_exec_set_low_busy(7, 1);
	const auto busy = submit(SWITCH_GPU_SUBMIT_VISIBILITY_EXPLICIT |
					 SWITCH_GPU_SUBMIT_EXTERNAL_VISIBILITY,
				 nullptr, 0, &seqno);
#if SWITCH_EXEC_WFI_RELEASE
	EXPECT_EQ(busy.start_stamps_en, 0u);
	EXPECT_EQ(busy.start_stamps_dis, 0u);
	EXPECT_EQ(busy.method_wfis, 1u);
	EXPECT_EQ(busy.release_wfi_en, 0u);
	EXPECT_EQ(switch_exec_chan_job_waits(chan, seqno), 1);
#else
	EXPECT_EQ(busy.start_stamps_en, 1u);
	EXPECT_EQ(switch_exec_chan_job_waits(chan, seqno), 0);
#endif

	switch_exec_chan_kernel(chan, 1);
	const auto kernel = submit(SWITCH_GPU_SUBMIT_VISIBILITY_EXPLICIT |
					   SWITCH_GPU_SUBMIT_EXTERNAL_VISIBILITY,
				   nullptr, 0, &seqno);
#if SWITCH_EXEC_WFI_RELEASE
	EXPECT_EQ(kernel.start_stamps_en, 0u);
	EXPECT_EQ(kernel.start_stamps_dis, 0u);
	EXPECT_EQ(kernel.method_wfis, 1u);
	EXPECT_EQ(kernel.release_wfi_en, 0u);
#else
	EXPECT_EQ(kernel.start_stamps_en, 1u);
#endif
}

// A channel a host1x consumer gave a syncpoint (SwitchGpuTimelineSyncpt.cpp) ends each job it drains with two
// increments, after the drain (host1x's engines read DRAM) and ahead of the fence release: a fence that landed means the
// host issued them, so a channel torn down after it never drops them.
TEST_F(ExecWfi, ADrainedJobIncrementsItsChannelsSyncpointAfterItsDrainAndAheadOfItsFence)
{
	switch_exec_set_syncpt(170);
	uint32_t seqno = 0;
	const auto counts = submit(SWITCH_GPU_SUBMIT_VISIBILITY_EXPLICIT |
					   SWITCH_GPU_SUBMIT_EXTERNAL_VISIBILITY,
				   nullptr, 0, &seqno);
	EXPECT_EQ(counts.l2_flushes, 1u);
	EXPECT_EQ(counts.syncpt_incrs, 2u);
	EXPECT_EQ(counts.syncpt_incrs_after_drain, 2u);
	EXPECT_EQ(counts.syncpt_incrs_after_fence, 0u);
	EXPECT_EQ(counts.syncpt_id, 170u);
	EXPECT_EQ(switch_exec_syncpt_marked(), seqno);
}

// A job that leaves its writes in the L2 (internal) or flushes only the FB (volatile) would let host1x read stale data,
// and a channel no consumer asked about has no syncpoint: none of these increments.
TEST_F(ExecWfi, OnlyAJobThatFlushesTheL2IncrementsAndOnlyOnAChannelWithASyncpoint)
{
	switch_exec_set_syncpt(170);
	const auto internal = submit(SWITCH_GPU_SUBMIT_VISIBILITY_EXPLICIT, nullptr, 0);
	EXPECT_EQ(internal.syncpt_incrs, 0u);
	const auto volatileWrites = submit(SWITCH_GPU_SUBMIT_VISIBILITY_EXPLICIT |
						   SWITCH_GPU_SUBMIT_VOLATILE_VISIBILITY,
					   nullptr, 0);
	EXPECT_EQ(volatileWrites.syncpt_incrs, 0u);
	EXPECT_EQ(switch_exec_syncpt_marked(), 0u);

	switch_exec_set_syncpt(0);
	const auto unasked = submit(SWITCH_GPU_SUBMIT_VISIBILITY_EXPLICIT |
					    SWITCH_GPU_SUBMIT_EXTERNAL_VISIBILITY,
				    nullptr, 0);
	EXPECT_EQ(unasked.l2_flushes, 1u);
	EXPECT_EQ(unasked.syncpt_incrs, 0u);
}

// Host-written input drops the L2's clean lines without evicting unrelated dirty lines. Explicit retirement flushes
// (SWITCH_GPU_SUBMIT_L2_FLUSH_INVALIDATE) flush dirty lines before invalidating with no drain; a TLB change drains first.
TEST_F(ExecWfi, AHostWrittenAcquireInvalidatesTheL2WithoutDrainingTheGpu)
{
	const auto hostWritten = submit(
		SWITCH_GPU_SUBMIT_VISIBILITY_EXPLICIT | SWITCH_GPU_SUBMIT_HOST_WRITTEN, nullptr, 0);
	EXPECT_EQ(hostWritten.l2_invalidates, 1u);
	EXPECT_EQ(hostWritten.l2_flushes, 0u);
	EXPECT_EQ(hostWritten.method_wfis, 0u);
	EXPECT_EQ(hostWritten.fb_flushes, 0u);

	const auto retireFlush =
		submit(SWITCH_GPU_SUBMIT_VISIBILITY_EXPLICIT | SWITCH_GPU_SUBMIT_HOST_WRITTEN |
			       SWITCH_GPU_SUBMIT_L2_FLUSH_INVALIDATE,
		       nullptr, 0);
	EXPECT_EQ(retireFlush.l2_invalidates, 1u);
	EXPECT_EQ(retireFlush.l2_flushes, 1u);
	EXPECT_EQ(retireFlush.method_wfis, 0u);
	EXPECT_EQ(retireFlush.fb_flushes, 0u);

	switch_exec_chan_dirty_tlb(chan);
	const auto tlbMap = submit(SWITCH_GPU_SUBMIT_VISIBILITY_EXPLICIT, nullptr, 0);
	EXPECT_EQ(tlbMap.l2_invalidates, 1u);
	EXPECT_EQ(tlbMap.l2_flushes, 0u);
	EXPECT_EQ(tlbMap.method_wfis, 0u);
	EXPECT_EQ(tlbMap.fb_flushes, 0u);

	switch_exec_chan_unmap_tlb(chan);
	const auto tlbUnmap = submit(SWITCH_GPU_SUBMIT_VISIBILITY_EXPLICIT, nullptr, 0);
	EXPECT_EQ(tlbUnmap.l2_invalidates, 1u);
	EXPECT_EQ(tlbUnmap.l2_flushes, 1u);
	EXPECT_EQ(tlbUnmap.method_wfis, 1u);
	EXPECT_EQ(tlbUnmap.fb_flushes, 2u);

	const auto tlbAll = submit(SWITCH_GPU_SUBMIT_VISIBILITY_EXPLICIT |
					   SWITCH_GPU_SUBMIT_L2_FLUSH_INVALIDATE |
					   SWITCH_GPU_SUBMIT_TLB_INVAL_ALL,
				   nullptr, 0);
	EXPECT_EQ(tlbAll.l2_invalidates, 1u);
	EXPECT_EQ(tlbAll.l2_flushes, 1u);
	EXPECT_EQ(tlbAll.method_wfis, 1u);
	EXPECT_EQ(tlbAll.fb_flushes, 2u);
}
}  // namespace
