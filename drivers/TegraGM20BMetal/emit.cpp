// SPDX-License-Identifier: MIT
// See emit.h. The rules are NVK's (nvk_cmd_draw.c: blend, the write-mask macro, viewport clip control; nvk_shader.c: the
// fragment program's push) applied to what m2v makes of a Metal descriptor.
#include "emit.h"
#include "sample_shading.h"

#include <algorithm>
#include <array>
#include <cstdio>
#include <iterator>
#include <map>

namespace gm20b {
namespace {

constexpr uint32_t kEarlyZ = 0x0210;         // SET_API_MANDATED_EARLY_Z
constexpr uint32_t kSingleCtWrite = 0x0f90;  // SET_SINGLE_CT_WRITE_CONTROL
constexpr uint32_t kBlend = 0x1360;          // SET_BLEND(j)
constexpr uint32_t kViewportClip = 0x193c;   // SET_VIEWPORT_CLIP_CONTROL
constexpr uint32_t kCtWrite = 0x1a00;        // SET_CT_WRITE(j)
constexpr uint32_t kBlendPerTarget =
    0x1e00;  // SET_BLEND_PER_TARGET_SEPARATE_FOR_ALPHA(j), then its ops and coefficients
constexpr uint32_t kRegisterCount[2] = {0x204c, 0x214c};  // SET_PIPELINE_REGISTER_COUNT(vertex B, pixel)
constexpr uint32_t kAttribute = 0x1160;                   // SET_VERTEX_ATTRIBUTE_A(i)
constexpr uint32_t kStreamInstance = 0x1880;              // SET_VERTEX_STREAM_INSTANCE_A(s) .. _B, 4 bytes apart
constexpr uint32_t kStreamFormat = 0x1c00;                // SET_VERTEX_STREAM_A_FORMAT(s) .. _B, 16 bytes apart
constexpr uint32_t kStreamFrequency = 0x1c0c;             // SET_VERTEX_STREAM_A_FREQUENCY(s) .. _B, 16 bytes apart
constexpr uint32_t kOpAdd = 0x8006, kZero = 0x4000;
constexpr uint32_t kViewportClipBase = 0x181c;  // NVK's, z_clamp_zero_one in bit 0

// MTLBlendOperation -> NV9097 OGL op
constexpr uint32_t kOps[] = {0x8006, 0x800a, 0x800b, 0x8007, 0x8008};
// MTLBlendFactor -> NV9097 OGL coefficient, through m2v's VkBlendFactor
constexpr uint32_t kFactors[] = {0x4000, 0x4001, 0x4300, 0x4301, 0x4302, 0x4303, 0x4306, 0x4307, 0x4304, 0x4305,
                                 0x4308, 0xc001, 0xc002, 0xc003, 0xc004, 0xc900, 0xc901, 0xc902, 0xc903};

// "c<j>=format:writeMask:blending:srcRGB:dstRGB:opRGB:srcAlpha:dstAlpha:opAlpha"
struct Color {
    unsigned format, writeMask, blending, factor[6];  // srcRGB, dstRGB, opRGB, srcAlpha, dstAlpha, opAlpha
};

bool identityBlend(const Color &c)
{
    return c.factor[0] == 1 && c.factor[1] == 0 && c.factor[2] == 0 && c.factor[3] == 1 && c.factor[4] == 0 &&
           c.factor[5] == 0;
}

uint32_t bits(const uint8_t *header, unsigned lo, unsigned count)
{
    uint32_t v = 0;
    for (unsigned b = 0; b < count; b++)
        v |= uint32_t(header[(lo + b) / 8] >> ((lo + b) % 8) & 1) << b;
    return v;
}

// SET_CT_WRITE's layout: a component's enable in bits 0, 4, 8, 12 (r, g, b, a)
uint32_t ctWrite(unsigned components)
{
    uint32_t v = 0;
    for (unsigned i = 0; i < 4; i++)
        if (components >> i & 1)
            v |= 1u << (4 * i);
    return v;
}

bool parse(const std::string &key, std::map<unsigned, Color> &colors, unsigned &depthFormat, std::string &why)
{
    depthFormat = 0;
    size_t at = 0;
    while (at < key.size()) {
        size_t end = key.find(' ', at);
        if (end == std::string::npos)
            end = key.size();
        const std::string field = key.substr(at, end - at);
        at = end + 1;
        unsigned j = 0, stencil = 0;
        Color c = {};
        if (field.rfind("ds=", 0) == 0 && sscanf(field.c_str(), "ds=%u/%u", &depthFormat, &stencil) == 2)
            continue;
        if (field[0] != 'c' || field.size() < 3 || field[1] < '0' || field[1] > '7')
            continue;
        if (sscanf(field.c_str(), "c%u=%u:%u:%u:%u:%u:%u:%u:%u:%u", &j, &c.format, &c.writeMask, &c.blending,
                   &c.factor[0], &c.factor[1], &c.factor[2], &c.factor[3], &c.factor[4], &c.factor[5]) != 10 ||
            c.factor[0] >= std::size(kFactors) || c.factor[1] >= std::size(kFactors) ||
            c.factor[3] >= std::size(kFactors) || c.factor[4] >= std::size(kFactors) ||
            c.factor[2] >= std::size(kOps) || c.factor[5] >= std::size(kOps)) {
            why = "a color field it can't read: " + field;
            return false;
        }
        colors[j] = c;
    }
    return true;
}

// MTLVertexFormat -> SET_VERTEX_ATTRIBUTE_A's component bit widths, numerical type and R/B swap, through m2v's VkFormat and
// NVK's nvk_vf_formats; 0 widths: one this has no rule for
struct VertexFormat {
    uint8_t widths, type, swap;
};

VertexFormat vertexFormat(unsigned format, bool scaled)
{
    constexpr uint8_t kSnorm = 1, kUnorm = 2, kSint = 3, kUint = 4, kUscaled = 5, kSscaled = 6, kFloat = 7;
    constexpr uint8_t kR32G32B32A32 = 0x01, kR32G32B32 = 0x02, kR16G16B16A16 = 0x03, kR32G32 = 0x04, kR16G16B16 = 0x05,
                      kR8G8B8A8 = 0x0a, kR16G16 = 0x0f, kR32 = 0x12, kR8G8B8 = 0x13, kR8G8 = 0x18, kR16 = 0x1b,
                      kR8 = 0x1d, kA2B10G10R10 = 0x30, kB10G11R11 = 0x31;
    VertexFormat f = {0, 0, 0};
    bool scalable = false;
    switch (format) {
    case 1:  // UChar2
        f = {kR8G8, kUint, 0};
        scalable = true;
        break;
    case 2:  // UChar3
        f = {kR8G8B8, kUint, 0};
        scalable = true;
        break;
    case 3:  // UChar4
        f = {kR8G8B8A8, kUint, 0};
        scalable = true;
        break;
    case 4:  // Char2
        f = {kR8G8, kSint, 0};
        scalable = true;
        break;
    case 5:  // Char3
        f = {kR8G8B8, kSint, 0};
        scalable = true;
        break;
    case 6:  // Char4
        f = {kR8G8B8A8, kSint, 0};
        scalable = true;
        break;
    case 7:  // UChar2Normalized
        f = {kR8G8, kUnorm, 0};
        break;
    case 8:  // UChar3Normalized
        f = {kR8G8B8, kUnorm, 0};
        break;
    case 9:  // UChar4Normalized
        f = {kR8G8B8A8, kUnorm, 0};
        break;
    case 10:  // Char2Normalized
        f = {kR8G8, kSnorm, 0};
        break;
    case 11:  // Char3Normalized
        f = {kR8G8B8, kSnorm, 0};
        break;
    case 12:  // Char4Normalized
        f = {kR8G8B8A8, kSnorm, 0};
        break;
    case 13:  // UShort2
        f = {kR16G16, kUint, 0};
        scalable = true;
        break;
    case 14:  // UShort3
        f = {kR16G16B16, kUint, 0};
        scalable = true;
        break;
    case 15:  // UShort4
        f = {kR16G16B16A16, kUint, 0};
        scalable = true;
        break;
    case 16:  // Short2
        f = {kR16G16, kSint, 0};
        scalable = true;
        break;
    case 17:  // Short3
        f = {kR16G16B16, kSint, 0};
        scalable = true;
        break;
    case 18:  // Short4
        f = {kR16G16B16A16, kSint, 0};
        scalable = true;
        break;
    case 19:  // UShort2Normalized
        f = {kR16G16, kUnorm, 0};
        break;
    case 20:  // UShort3Normalized
        f = {kR16G16B16, kUnorm, 0};
        break;
    case 21:  // UShort4Normalized
        f = {kR16G16B16A16, kUnorm, 0};
        break;
    case 22:  // Short2Normalized
        f = {kR16G16, kSnorm, 0};
        break;
    case 23:  // Short3Normalized
        f = {kR16G16B16, kSnorm, 0};
        break;
    case 24:  // Short4Normalized
        f = {kR16G16B16A16, kSnorm, 0};
        break;
    case 25:  // Half2
        f = {kR16G16, kFloat, 0};
        break;
    case 26:  // Half3
        f = {kR16G16B16, kFloat, 0};
        break;
    case 27:  // Half4
        f = {kR16G16B16A16, kFloat, 0};
        break;
    case 28:  // Float
        f = {kR32, kFloat, 0};
        break;
    case 29:  // Float2
        f = {kR32G32, kFloat, 0};
        break;
    case 30:  // Float3
        f = {kR32G32B32, kFloat, 0};
        break;
    case 31:  // Float4
        f = {kR32G32B32A32, kFloat, 0};
        break;
    case 32:  // Int
        f = {kR32, kSint, 0};
        break;
    case 33:  // Int2
        f = {kR32G32, kSint, 0};
        break;
    case 34:  // Int3
        f = {kR32G32B32, kSint, 0};
        break;
    case 35:  // Int4
        f = {kR32G32B32A32, kSint, 0};
        break;
    case 36:  // UInt
        f = {kR32, kUint, 0};
        break;
    case 37:  // UInt2
        f = {kR32G32, kUint, 0};
        break;
    case 38:  // UInt3
        f = {kR32G32B32, kUint, 0};
        break;
    case 39:  // UInt4
        f = {kR32G32B32A32, kUint, 0};
        break;
    case 40:  // Int1010102Normalized
        f = {kA2B10G10R10, kSnorm, 0};
        break;
    case 41:  // UInt1010102Normalized
        f = {kA2B10G10R10, kUnorm, 0};
        break;
    case 42:  // UChar4Normalized_BGRA
        f = {kR8G8B8A8, kUnorm, 1};
        break;
    case 45:  // UChar
        f = {kR8, kUint, 0};
        scalable = true;
        break;
    case 46:  // Char
        f = {kR8, kSint, 0};
        scalable = true;
        break;
    case 47:  // UCharNormalized
        f = {kR8, kUnorm, 0};
        break;
    case 48:  // CharNormalized
        f = {kR8, kSnorm, 0};
        break;
    case 49:  // UShort
        f = {kR16, kUint, 0};
        scalable = true;
        break;
    case 50:  // Short
        f = {kR16, kSint, 0};
        scalable = true;
        break;
    case 51:  // UShortNormalized
        f = {kR16, kUnorm, 0};
        break;
    case 52:  // ShortNormalized
        f = {kR16, kSnorm, 0};
        break;
    case 53:  // Half
        f = {kR16, kFloat, 0};
        break;
    case 54:  // FloatRG11B10
        f = {kB10G11R11, kFloat, 0};
        break;
    default:
        return {0, 0, 0};
    }
    if (scaled) {
        if (!scalable)
            return {0, 0, 0};
        f.type = f.type == kUint ? kUscaled : kSscaled;
    }
    return f;
}

// "a<i>=format:offset:buffer:stride:stepFunction:stepRate"
struct Attribute {
    unsigned format, offset, buffer, stride, step, rate;
};

struct StreamInfo {
    unsigned stream, stride, step, rate;
};

}  // namespace

bool emitVertexInput(const std::string &keyFields, const std::vector<uint32_t> &attributes,
                     std::vector<EmitRegister> &out, std::string &why, uint32_t scaledLocations)
{
    std::vector<EmitStream> streams;
    return emitVertexInput(keyFields, attributes, out, streams, why, scaledLocations);
}

bool emitVertexInput(const std::string &keyFields, const std::vector<uint32_t> &attributes,
                     std::vector<EmitRegister> &out, std::vector<EmitStream> &laidOut, std::string &why,
                     uint32_t scaledLocations)
{
    constexpr uint32_t kStreamEnable = 1u << 12, kStepPerVertex = 1, kStepPerInstance = 2;
    constexpr uint32_t kSourceInactive = 1u << 6, kInactive = kSourceInactive | 0x01u << 21 | 7u << 27;
    if (attributes.size() > 32) {
        why = "more than 32 fixed-function vertex attributes";
        return false;
    }
    std::map<unsigned, Attribute> descriptor;
    for (size_t at = 0; at < keyFields.size();) {
        size_t end = keyFields.find(' ', at);
        if (end == std::string::npos)
            end = keyFields.size();
        const std::string field = keyFields.substr(at, end - at);
        at = end + 1;
        unsigned i = 0;
        Attribute a = {};
        if (field.size() > 2 && field[0] == 'a' && field[1] >= '0' && field[1] <= '9' &&
            sscanf(field.c_str(), "a%u=%u:%u:%u:%u:%u:%u", &i, &a.format, &a.offset, &a.buffer, &a.stride, &a.step,
                   &a.rate) == 7)
            descriptor[i] = a;
    }
    std::vector<uint32_t> sorted(attributes);
    std::sort(sorted.begin(), sorted.end());
    std::map<unsigned, StreamInfo> streams;  // Metal buffer index -> its stream, densely in buffer-index order
    for (uint32_t location = 0; location < sorted.size(); location++) {
        const uint32_t index = sorted[location];
        const auto it = descriptor.find(index);
        if (it == descriptor.end()) {
            why = "the vertex function reads attribute " + std::to_string(index) + ", which the descriptor lacks";
            return false;
        }
        const Attribute &a = it->second;
        const bool scaled = (scaledLocations >> location & 1u) != 0;
        const bool validStep = a.step == kStepPerVertex || (a.step == kStepPerInstance && a.rate > 0);
        if (!vertexFormat(a.format, scaled).widths || !validStep) {
            why = "attribute " + std::to_string(index) + " is fetched in the shader (its format or step)";
            return false;
        }
        const auto [slot, inserted] = streams.emplace(a.buffer, StreamInfo{0, a.stride, a.step, a.rate});
        if (!inserted &&
            (slot->second.stride != a.stride || slot->second.step != a.step || slot->second.rate != a.rate)) {
            why = "attributes on vertex buffer " + std::to_string(a.buffer) + " disagree on layout";
            return false;
        }
    }
    unsigned next = 0;
    for (auto &[buffer, info] : streams)
        info.stream = next++;
    for (uint32_t location = 0; location < 32; location++) {
        if (location >= sorted.size()) {
            out.push_back({kAttribute + 4 * location, kInactive, true});
            continue;
        }
        const Attribute &a = descriptor[sorted[location]];
        const VertexFormat f = vertexFormat(a.format, (scaledLocations >> location & 1u) != 0);
        out.push_back({kAttribute + 4 * location,
                       streams[a.buffer].stream | (a.offset & 0x3fff) << 7 | uint32_t(f.widths) << 21 |
                           uint32_t(f.type) << 27 | uint32_t(f.swap) << 31,
                       true});
    }
    // a stream no attribute reads is off, its stride unread
    if (streams.empty())
        out.push_back({kStreamFormat, 0, false});
    laidOut.clear();
    for (const auto &[buffer, info] : streams) {
        const bool bindStride = info.stride == UINT32_MAX;  // TegraGM20BMetalPipelineKey.h's dynamic stride: the draw's
        // SET_VERTEX_STREAM_A_FORMAT's STRIDE is bits 11:0; m2v pulls a layout past maxVertexInputBindingStride (2048)
        if (!bindStride && info.stride > 0xfff) {
            why = "vertex buffer " + std::to_string(buffer) + " fetched by fixed function at a stride past 12 bits";
            return false;
        }
        const bool instanced = info.step == kStepPerInstance;
        out.push_back({kStreamFormat + 0x10 * info.stream, kStreamEnable | (bindStride ? 0 : info.stride), true});
        out.push_back({kStreamInstance + 4 * info.stream, instanced ? 1u : 0u, true});
        out.push_back({kStreamFrequency + 0x10 * info.stream, instanced ? info.rate : 0u, instanced});
        laidOut.push_back({uint8_t(buffer), bindStride});
    }
    return true;
}

bool emitState(const std::string &keyFields, const EmitProgram &vertex, const EmitProgram &fragment,
               std::vector<EmitRegister> &out, std::string &why, const uint32_t *blended)
{
    std::map<unsigned, Color> colors;
    unsigned depthFormat = 0;
    if (!parse(keyFields, colors, depthFormat, why))
        return false;
    // the fragment program's output map: 4 components per target, from bit 576 of its header (NAK sph.rs omap_target)
    const uint32_t outputs = fragment.header ? bits(fragment.header, 576, 32) : 0;
    out.clear();
    std::map<unsigned, uint32_t> writes;
    for (const auto &[j, c] : colors) {
        const unsigned written = outputs >> (4 * j) & 0xF;
        // m2v's write mask: Metal's (red in bit 3) where the program writes the target
        unsigned components = 0;
        if (written && c.writeMask)
            for (unsigned i = 0; i < 4; i++)
                components |= (c.writeMask >> (3 - i) & 1) << i;
        writes[j] = ctWrite(components);
        out.push_back({kCtWrite + 4 * j, writes[j], true});
        // m2v leaves a blend of ONE and ZERO on where the program does not round the target's writes itself
        const bool vulkanBlend = blended ? (*blended >> j & 1) : c.blending && !identityBlend(c);
        const bool blends = vulkanBlend && c.writeMask;
        out.push_back({kBlend + 4 * j, blends, writes[j] && !(c.blending && identityBlend(c))});
        // Metal's alpha factors are always their own; target 0's too, so no record takes it from what the pack leaves
        out.push_back({kBlendPerTarget + 0x20 * j, 1, true});
        // an extended-range format of no alpha blends in its RGBA16Float stand-in by a destination alpha of 1: its factors
        // of the destination alpha are the constants they come to (standin_blend.h alphaOneFactor)
        const bool alphaOne = c.format == 554 || c.format == 555;
        const auto factor = [alphaOne](unsigned f, bool rgb) {
            constexpr unsigned kOne = 1, kZero = 0, kDstAlpha = 8, kOneMinusDstAlpha = 9, kSrcAlphaSaturated = 10;
            if (!alphaOne || (f != kDstAlpha && f != kOneMinusDstAlpha && f != kSrcAlphaSaturated))
                return kFactors[f];
            return kFactors[f == kDstAlpha ? kOne : f == kOneMinusDstAlpha ? kZero : rgb ? kZero : kOne];
        };
        const uint32_t values[6] = {kOps[c.factor[2]], factor(c.factor[0], true),  factor(c.factor[1], true),
                                    kOps[c.factor[5]], factor(c.factor[3], false), factor(c.factor[4], false)};
        const uint32_t off[6] = {kOpAdd, kZero, kZero, kOpAdd, kZero, kZero};
        for (unsigned k = 0; k < 6; k++)
            out.push_back({kBlendPerTarget + 0x20 * j + 4 + 4 * k, blends ? values[k] : off[k], blends && writes[j]});
    }
    // NVK's write-mask macro: one control when every target's mask is the first's
    bool common = true;
    for (const auto &[j, w] : writes)
        common &= w == writes.begin()->second;
    out.push_back({kSingleCtWrite, common, true});
    const bool floatDepth = depthFormat == 252 || depthFormat == 260;  // Depth32Float, Depth32Float_Stencil8
    out.push_back({kViewportClip, kViewportClipBase | !floatDepth, true});
    out.push_back({kEarlyZ, fragment.earlyFragmentTests, true});
    out.push_back({0x1224, fragment.interlockControl, true});
    unsigned samples = 1;
    if (const size_t field = keyFields.find("samples="); field != std::string::npos)
        sscanf(keyFields.c_str() + field, "samples=%u", &samples);
    if (!nativeSamples(samples)) {
        why = "an unsupported raster sample count";
        return false;
    }
    out.push_back({0x0754, sampleShadingControl(fragment.usesSampleShading ? samples : 1), true});
    out.push_back({kRegisterCount[0], vertex.gprs, true});
    out.push_back({kRegisterCount[1], fragment.gprs, true});
    return true;
}

std::set<uint32_t> emittableMethods()
{
    constexpr uint32_t kTargets = 8, kStreams = 32;
    std::set<uint32_t> out = {kEarlyZ,           kSingleCtWrite, kViewportClip, kRegisterCount[0],
                              kRegisterCount[1], 0x1224,         0x0754};
    for (uint32_t j = 0; j < kTargets; j++) {
        out.insert({kCtWrite + 4 * j, kBlend + 4 * j});
        for (uint32_t k = 0; k < 7; k++)
            out.insert(kBlendPerTarget + 0x20 * j + 4 * k);
    }
    for (uint32_t location = 0; location < 32; location++)
        out.insert(kAttribute + 4 * location);
    for (uint32_t stream = 0; stream < kStreams; stream++)
        out.insert({kStreamFormat + 0x10 * stream, kStreamFrequency + 0x10 * stream, kStreamInstance + 4 * stream});
    return out;
}

}  // namespace gm20b
