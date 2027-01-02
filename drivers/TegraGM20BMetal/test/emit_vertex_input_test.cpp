// SPDX-License-Identifier: MIT
#include <gtest/gtest.h>
#include <array>
#include <string>
#include <vector>
#include "../emit.h"
#include "../record_parts.h"

namespace {

constexpr uint32_t kAttribute = 0x1160;
constexpr uint32_t kStreamInstance = 0x1880;
constexpr uint32_t kStreamFormat = 0x1c00;
constexpr uint32_t kStreamFrequency = 0x1c0c;
constexpr uint32_t kStreamEnable = 1u << 12;

bool findRegister(const std::vector<gm20b::EmitRegister> &regs, uint32_t method, gm20b::EmitRegister &out)
{
    for (const gm20b::EmitRegister &r : regs) {
        if (r.method == method) {
            out = r;
            return true;
        }
    }
    return false;
}

uint32_t attrWord(uint32_t stream, uint32_t offset, uint8_t widths, uint8_t type, uint8_t swap = 0)
{
    return stream | (offset & 0x3fff) << 7 | uint32_t(widths) << 21 | uint32_t(type) << 27 | uint32_t(swap) << 31;
}

gm20b::CapturedProgram dummyProgram(const char *id)
{
    gm20b::CapturedProgram p;
    p.id = id;
    p.image.assign(96, 0);
    p.cbufTypes = {gm20b::CbufRoot};
    return p;
}

TEST(EmitVertexInput, EncodesAllSupportedMetalVertexFormats)
{
    constexpr uint8_t kSnorm = 1, kUnorm = 2, kSint = 3, kUint = 4, kFloat = 7;

    struct Case {
        unsigned format;
        uint8_t widths, type, swap;
    };

    const Case cases[] = {
        {1, 0x18, kUint, 0},   {2, 0x13, kUint, 0},   {3, 0x0a, kUint, 0},   {4, 0x18, kSint, 0},
        {5, 0x13, kSint, 0},   {6, 0x0a, kSint, 0},   {7, 0x18, kUnorm, 0},  {8, 0x13, kUnorm, 0},
        {9, 0x0a, kUnorm, 0},  {10, 0x18, kSnorm, 0}, {11, 0x13, kSnorm, 0}, {12, 0x0a, kSnorm, 0},
        {13, 0x0f, kUint, 0},  {14, 0x05, kUint, 0},  {15, 0x03, kUint, 0},  {16, 0x0f, kSint, 0},
        {17, 0x05, kSint, 0},  {18, 0x03, kSint, 0},  {19, 0x0f, kUnorm, 0}, {20, 0x05, kUnorm, 0},
        {21, 0x03, kUnorm, 0}, {22, 0x0f, kSnorm, 0}, {23, 0x05, kSnorm, 0}, {24, 0x03, kSnorm, 0},
        {25, 0x0f, kFloat, 0}, {26, 0x05, kFloat, 0}, {27, 0x03, kFloat, 0}, {28, 0x12, kFloat, 0},
        {29, 0x04, kFloat, 0}, {30, 0x02, kFloat, 0}, {31, 0x01, kFloat, 0}, {32, 0x12, kSint, 0},
        {33, 0x04, kSint, 0},  {34, 0x02, kSint, 0},  {35, 0x01, kSint, 0},  {36, 0x12, kUint, 0},
        {37, 0x04, kUint, 0},  {38, 0x02, kUint, 0},  {39, 0x01, kUint, 0},  {40, 0x30, kSnorm, 0},
        {41, 0x30, kUnorm, 0}, {42, 0x0a, kUnorm, 1}, {45, 0x1d, kUint, 0},  {46, 0x1d, kSint, 0},
        {47, 0x1d, kUnorm, 0}, {48, 0x1d, kSnorm, 0}, {49, 0x1b, kUint, 0},  {50, 0x1b, kSint, 0},
        {51, 0x1b, kUnorm, 0}, {52, 0x1b, kSnorm, 0}, {53, 0x1b, kFloat, 0}, {54, 0x31, kFloat, 0},
    };
    for (const Case &c : cases) {
        std::vector<gm20b::EmitRegister> regs;
        std::string why;
        const std::string key = "a0=" + std::to_string(c.format) + ":12:0:32:1:1";
        ASSERT_TRUE(gm20b::emitVertexInput(key, {0}, regs, why)) << "format " << c.format << ": " << why;
        gm20b::EmitRegister reg = {};
        ASSERT_TRUE(findRegister(regs, kAttribute, reg));
        EXPECT_EQ(reg.value, attrWord(0, 12, c.widths, c.type, c.swap)) << "format " << c.format;
        EXPECT_TRUE(reg.read);
    }
    for (const unsigned unsupported : {0u, 43u, 44u, 55u, 99u}) {
        std::vector<gm20b::EmitRegister> regs;
        std::string why;
        const std::string key = "a0=" + std::to_string(unsupported) + ":0:0:16:1:1";
        EXPECT_FALSE(gm20b::emitVertexInput(key, {0}, regs, why)) << "format " << unsupported;
    }
}

TEST(EmitVertexInput, EncodesScaledIntegerFormatsAndRejectsUnscalableOnes)
{
    constexpr uint8_t kUscaled = 5, kSscaled = 6;

    struct Case {
        unsigned format;
        uint8_t widths, type;
    };

    const Case cases[] = {
        {1, 0x18, kUscaled},  {2, 0x13, kUscaled},  {3, 0x0a, kUscaled},  {4, 0x18, kSscaled},
        {5, 0x13, kSscaled},  {6, 0x0a, kSscaled},  {13, 0x0f, kUscaled}, {14, 0x05, kUscaled},
        {15, 0x03, kUscaled}, {16, 0x0f, kSscaled}, {17, 0x05, kSscaled}, {18, 0x03, kSscaled},
        {45, 0x1d, kUscaled}, {46, 0x1d, kSscaled}, {49, 0x1b, kUscaled}, {50, 0x1b, kSscaled},
    };
    for (const Case &c : cases) {
        std::vector<gm20b::EmitRegister> regs;
        std::string why;
        const std::string key = "a0=29:0:0:16:1:1 a3=" + std::to_string(c.format) + ":8:0:16:1:1";
        ASSERT_TRUE(gm20b::emitVertexInput(key, {0, 3}, regs, why, 1u << 1)) << "format " << c.format << ": " << why;
        gm20b::EmitRegister loc1 = {};
        ASSERT_TRUE(findRegister(regs, kAttribute + 4, loc1));
        EXPECT_EQ(loc1.value, attrWord(0, 8, c.widths, c.type)) << "format " << c.format;
    }
    for (const unsigned nonScalable : {9u, 28u, 32u, 36u, 41u, 53u, 54u}) {
        std::vector<gm20b::EmitRegister> regs;
        std::string why;
        const std::string key = "a0=" + std::to_string(nonScalable) + ":0:0:16:1:1";
        EXPECT_FALSE(gm20b::emitVertexInput(key, {0}, regs, why, 1u)) << "format " << nonScalable;
    }
}

TEST(EmitVertexInput, EmitsPerInstanceStreamsAndRestoresThemInRecords)
{
    const std::string key = "a0=37:0:0:24:2:1 a1=37:8:0:24:2:1 a3=13:16:0:24:2:1 a4=3:20:0:24:2:1 "
                            "a5=45:24:1:16:1:1 a6=29:0:2:8:2:4";
    std::vector<gm20b::EmitRegister> regs;
    std::vector<gm20b::EmitStream> streams;
    std::string why;
    ASSERT_TRUE(gm20b::emitVertexInput(key, {0, 1, 3, 4, 5, 6}, regs, streams, why)) << why;
    ASSERT_EQ(streams.size(), 3u);
    EXPECT_EQ(streams[0].buffer, 0u);
    EXPECT_EQ(streams[1].buffer, 1u);
    EXPECT_EQ(streams[2].buffer, 2u);

    gm20b::EmitRegister r = {};
    ASSERT_TRUE(findRegister(regs, kStreamFormat, r));
    EXPECT_EQ(r.value, kStreamEnable | 24u);
    ASSERT_TRUE(findRegister(regs, kStreamInstance, r));
    EXPECT_EQ(r.value, 1u);
    EXPECT_TRUE(r.read);
    ASSERT_TRUE(findRegister(regs, kStreamFrequency, r));
    EXPECT_EQ(r.value, 1u);
    EXPECT_TRUE(r.read);

    ASSERT_TRUE(findRegister(regs, kStreamInstance + 4, r));
    EXPECT_EQ(r.value, 0u);
    EXPECT_TRUE(r.read);
    ASSERT_TRUE(findRegister(regs, kStreamFrequency + 0x10, r));
    EXPECT_EQ(r.value, 0u);
    EXPECT_FALSE(r.read);

    ASSERT_TRUE(findRegister(regs, kStreamInstance + 8, r));
    EXPECT_EQ(r.value, 1u);
    EXPECT_TRUE(r.read);
    ASSERT_TRUE(findRegister(regs, kStreamFrequency + 0x20, r));
    EXPECT_EQ(r.value, 4u);
    EXPECT_TRUE(r.read);

    const auto emittable = gm20b::emittableMethods();
    EXPECT_NE(emittable.count(kStreamInstance), 0u);
    EXPECT_NE(emittable.count(kStreamFrequency), 0u);
    EXPECT_NE(emittable.count(kStreamInstance + 4 * 31), 0u);
    EXPECT_NE(emittable.count(kStreamFrequency + 0x10 * 31), 0u);

    static const gm20b::CapturedProgram vs = dummyProgram("vs"), fs = dummyProgram("fs");
    gm20b::RecordParts parts;
    parts.programs[0] = &vs;
    parts.programs[1] = &fs;
    gm20b::PackRules rules;
    rules.varying = {kStreamFormat, kStreamFormat + 0x10, kStreamFormat + 0x20};
    for (const gm20b::EmitRegister &reg : regs)
        if (reg.read || rules.varying.count(reg.method))
            parts.regs[reg.method] = reg.value;
    gm20b::RuntimeRecord rec;
    ASSERT_TRUE(gm20b::assembleRecord(parts, "samples=1 c0=70:15:0 ds=0/0 " + key + " | v vs | f fs", rules, rec, why))
        << why;
    auto hasPair = [](const std::vector<std::pair<uint32_t, uint32_t>> &pairs, uint32_t m, uint32_t v) {
        for (const auto &p : pairs)
            if (p.first == m && p.second == v)
                return true;
        return false;
    };
    EXPECT_TRUE(hasPair(rec.extras, kStreamInstance, 1u));
    EXPECT_TRUE(hasPair(rec.extras, kStreamFrequency, 1u));
    EXPECT_TRUE(hasPair(rec.extras, kStreamInstance + 8, 1u));
    EXPECT_TRUE(hasPair(rec.extras, kStreamFrequency + 0x20, 4u));
    EXPECT_TRUE(hasPair(rec.restore, kStreamInstance, 0u));
    EXPECT_TRUE(hasPair(rec.restore, kStreamFrequency, 0u));
    EXPECT_TRUE(hasPair(rec.restore, kStreamInstance + 8, 0u));
    EXPECT_TRUE(hasPair(rec.restore, kStreamFrequency + 0x20, 0u));
    EXPECT_FALSE(hasPair(rec.extras, kStreamInstance + 4, 0u));
    EXPECT_FALSE(hasPair(rec.extras, kStreamFrequency + 0x10, 0u));
}

TEST(EmitVertexInput, RejectsInvalidStepsZeroRateAndDisagreeingBufferLayouts)
{
    std::vector<gm20b::EmitRegister> regs;
    std::string why;
    EXPECT_FALSE(gm20b::emitVertexInput("a0=29:0:0:8:0:0", {0}, regs, why));
    EXPECT_FALSE(gm20b::emitVertexInput("a0=29:0:0:8:2:0", {0}, regs, why));
    EXPECT_FALSE(gm20b::emitVertexInput("a0=29:0:0:8:3:1", {0}, regs, why));
    EXPECT_FALSE(gm20b::emitVertexInput("a0=29:0:0:16:1:1 a1=29:8:0:16:2:1", {0, 1}, regs, why));
    EXPECT_FALSE(gm20b::emitVertexInput("a0=29:0:0:16:2:1 a1=29:8:0:16:2:2", {0, 1}, regs, why));
}

}  // namespace
