// SPDX-License-Identifier: MIT
// Guards against hot-path regressions on the Metal facade and submit thread uncovered during backboardd profiling.
#include <gmock/gmock.h>
#include <gtest/gtest.h>

#include <string>

#include "bazel/testing/source_text.h"

using switch_ios::test::Between;
using switch_ios::test::Body;
using switch_ios::test::SourceText;
using testing::HasSubstr;
using testing::Not;

namespace {

TEST(GM20BFacadeHotPathSource, RefusedTextureDefersFormattingToColdRefusalPath)
{
    const std::string device = SourceText("../TegraGM20BMetalDevice.mm");
    const std::string refused = Body(device, "static bool refusedTexture(");
    const size_t metalCheck = refused.find("gm20b::shapes::metalRefusal(s)");
    const size_t firstFormat = refused.find("formatShape(shape);");
    ASSERT_NE(metalCheck, std::string::npos);
    ASSERT_NE(firstFormat, std::string::npos);
    EXPECT_LT(metalCheck, firstFormat);
}

TEST(GM20BFacadeHotPathSource, StandInHelpersAndSealAvoidArcRetainRelease)
{
    const std::string standIns = SourceText("../TegraGM20BMetalStandIns.h");
    EXPECT_THAT(standIns, HasSubstr("inline void *gm20bStorageOwnerPtr(__unsafe_unretained SwitchMetalTexture *t)"));
    EXPECT_THAT(standIns, HasSubstr("inline void *gm20bStandInHolderPtr(__unsafe_unretained SwitchMetalTexture *t)"));
    EXPECT_THAT(standIns,
                HasSubstr("std::vector<std::pair<__unsafe_unretained SwitchMetalTexture *, __unsafe_unretained "
                          "SwitchMetalTexture *>> held_;"));

    const std::string seal = Body(SourceText("../TegraGM20BMetalRangeSeal.mm"), "bool SwitchMetalRangeEncode::seal(");
    EXPECT_THAT(seal, HasSubstr("__unsafe_unretained SwitchMetalTexture *owner = gm20bStorageOwner(t);"));
    EXPECT_THAT(seal, HasSubstr("for (__unsafe_unretained SwitchMetalTexture *t : fresh_)"));
    EXPECT_THAT(seal, Not(HasSubstr("std::vector<std::pair<void *, SwitchMetalTexture *>>")));
}

TEST(GM20BFacadeHotPathSource, DrawIndexedAndRasterSettersBypassCommandLog)
{
    const std::string enc = SourceText("../TegraGM20BMetalRenderEncoder.mm");
    const std::string drawIdx = Body(enc, "static void recordDrawIndexed(");
    EXPECT_THAT(drawIdx, HasSubstr("if (__builtin_expect(!e->_drawReady || cb->_encFailed || e->_ended, 0))"));
    EXPECT_THAT(drawIdx, HasSubstr("gm20bRecordDrawIndexed("));
    EXPECT_THAT(Body(enc, "- (void)setViewport:(MTLViewport)v"), HasSubstr("_cb->_plan.bindViewport("));
    EXPECT_THAT(Body(enc, "- (void)setCullMode:(MTLCullMode)mode"), HasSubstr("_cb->_plan.bindCull("));
    EXPECT_THAT(Body(enc, "- (void)setFrontFacingWinding:(MTLWinding)w"), HasSubstr("_cb->_plan.bindWinding("));
    EXPECT_THAT(Body(enc, "- (void)setTriangleFillMode:(MTLTriangleFillMode)mode"),
                HasSubstr("_cb->_plan.bindFillMode("));
    EXPECT_THAT(Body(enc, "- (void)setDepthClipMode:(MTLDepthClipMode)mode"), HasSubstr("_cb->_plan.bindDepthClip("));
    EXPECT_THAT(Body(enc, "- (void)setBlendColorRed:(float)r"), HasSubstr("_cb->_plan.bindBlendColor("));
    EXPECT_THAT(Body(enc, "- (void)setStencilReferenceValue:(uint32_t)value"), HasSubstr("_cb->_plan.bindStencilRef("));
    EXPECT_THAT(Body(enc, "- (void)setDepthBias:(float)bias"), HasSubstr("_cb->_plan.bindDepthBias("));
}

TEST(GM20BFacadeHotPathSource, RetainPathsDoNotResetSlotLookupAndSplitPlanGatesOnHasSplit)
{
    const std::string cb = SourceText("../TegraGM20BMetalCommandBuffer.mm");
    EXPECT_THAT(Body(cb, "- (void)retain:(__unsafe_unretained id)object"), Not(HasSubstr("setSlotLookup(")));
    EXPECT_THAT(Body(cb, "void gm20bRetainTextureSlow("), Not(HasSubstr("setSlotLookup(")));

    const std::string splitPlan = SourceText("../TegraGM20BMetalSplitPlan.h");
    EXPECT_THAT(splitPlan, HasSubstr("variants->hasSplit"));
    EXPECT_THAT(splitPlan, HasSubstr("!lastVariants->hasSplit"));
}

}  // namespace
