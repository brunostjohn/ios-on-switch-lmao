// SPDX-License-Identifier: MIT
// The fetch barrier's region test: whether a fetching draw's pixels can meet those a draw since the last barrier wrote.
// Bounded Core Animation draws (setBytes vertices + fixed transform) resolve their projected window-space AABBs lazily
// when a fetching draw queries meets(), falling back conservatively to the scissor/viewport limit for unbounded,
// over-budget, or overflowed pending draws. A 64x64 bitmask of 32x32 pixel tiles tracks writes past the exact-box table.
//
// Skipping the barrier where no written pixel is fetched is exact on uncompressed (pitch and generic block-linear)
// targets: a texel's bytes change only where the ROP writes that pixel, so a fetch of any other pixel reads the same
// bytes whether or not the earlier writes have landed, from the texture cache or from L2. Compressed targets share
// per-tile compression metadata, so elision requires disjoint 32x32 pixel tiles (meetsTiles), which align to GM20B
// C32/C64/C128 compression tiles across 1x/2x/4x MSAA.
#pragma once
#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstring>
#include <memory>
#include <optional>
#include <vector>

#include "geometry.h"

namespace gm20b {

class WrittenRegion {
public:
    static constexpr uint32_t kMaxDraws = 64, kMaxVertices = GeometrySnapshot::kMaxVertices;
    static constexpr uint32_t kTileShift = 5, kTileGrid = 64, kGridMax = kTileGrid << kTileShift;
    static constexpr uint32_t kMaxPending = 256;
    using Analysis = GeometryAnalysis;

    void clear()
    {
        if (!dirty_)
            return;
        if (!pending_.empty())
            pending_.clear();
        overflowLimit_ = {};
        boxCount_ = 0;
        if (__builtin_expect(dirtyTileRows_ != 0, 0)) {
            if (grid_) {
                for (uint64_t rows = dirtyTileRows_; rows; rows &= rows - 1)
                    grid_->tiles[uint32_t(__builtin_ctzll(rows))] = 0;
            }
            dirtyTileRows_ = 0;
        }
        tileOnly_ = false;
        outOfGrid_ = false;
        outOfGridBox_ = {};
        lastNonOverlappingQuad_ = false;
        dirty_ = false;
    }

    // the list, its capacity for another region (the render encoder's next pass: no allocation a steady frame)
    std::vector<Analysis> release()
    {
        clear();
        return std::move(pending_);
    }

    void adopt(std::vector<Analysis> &&storage)
    {
        pending_ = std::move(storage);
        dirty_ = true;
        clear();
    }

    void setLastNonOverlappingQuad(bool value)
    {
        if (value)
            dirty_ = true;
        lastNonOverlappingQuad_ = value;
    }

    bool lastNonOverlappingQuad() const
    {
        return lastNonOverlappingQuad_;
    }

    void clearRopLayers()
    {
        if (!ropLayers_)
            return;
        for (RopTargetLayers &t : ropLayers_->targets) {
            t.count = 0;
            t.overflow = 0;
        }
    }

    uint8_t ropLayersAt(uint32_t colour, const PixelBox &box) const
    {
        if (!ropLayers_ || colour >= ropLayers_->targets.size())
            return 0;
        const RopTargetLayers &t = ropLayers_->targets[colour];
        uint8_t best = t.overflow;
        if (box.empty())
            return best;
        for (uint8_t i = 0; i < t.count; i++)
            if (t.entries[i].box.overlaps(box))
                best = std::max(best, t.entries[i].layer);
        return best;
    }

    void addRopLayer(uint32_t colour, const PixelBox &box)
    {
        if (colour >= 8 || box.empty())
            return;
        if (!ropLayers_)
            ropLayers_ = std::make_unique<RopLayers>();
        RopTargetLayers &t = ropLayers_->targets[colour];
        const uint8_t cur = ropLayersAt(colour, box);
        const uint8_t next = cur < 255 ? uint8_t(cur + 1) : uint8_t(255);
        if (t.count < kMaxRopBoxes) {
            t.entries[t.count++] = {box, next};
        } else {
            t.overflow = std::max(t.overflow, next);
        }
    }

    void add(const DrawGeometry &g)
    {
        Analysis analysis(g);
        add(analysis);
    }

    void add(const Analysis &analysis)
    {
        const PixelBox &limit = analysis.geometry().limit;
        if (limit.empty())
            return;
        dirty_ = true;
        if (analysis.evaluated() || !analysis.geometry().bounded) {
            recordBox(analysis.cachedBox());
            return;
        }
        if (pending_.size() == kMaxPending) {
            if (overflowLimit_.empty()) {
                overflowLimit_ = limit;
            } else {
                overflowLimit_.x0 = std::min(overflowLimit_.x0, limit.x0);
                overflowLimit_.y0 = std::min(overflowLimit_.y0, limit.y0);
                overflowLimit_.x1 = std::max(overflowLimit_.x1, limit.x1);
                overflowLimit_.y1 = std::max(overflowLimit_.y1, limit.y1);
            }
            return;
        }
        pending_.push_back(analysis);
    }

    // Whether `g`'s pixels may meet a pixel written since the last clear
    bool meets(const DrawGeometry &g)
    {
        Analysis analysis(g);
        return meets(analysis);
    }

    bool meets(Analysis &analysis)
    {
        const DrawGeometry &g = analysis.geometry();
        if (g.limit.empty())
            return false;
        if (!boxCount_ && pending_.empty() && overflowLimit_.empty() && !tileOnly_ && !outOfGrid_)
            return false;
        materializePending();
        PixelBox box;
        if (g.bounded)
            box = analysis.bounds(box) ? box : g.limit;
        else
            box = g.limit;
        if (box.empty())
            return false;
        const bool tileHit = tilesOverlap(box);
        const bool outsideHit = outOfGrid_ && outOfGridBox_.overlaps(box);
        if (!tileHit && !outsideHit)
            return false;
        if (tileOnly_)
            return true;
        if (!grid_)
            return false;
        for (uint32_t i = boxCount_; i-- > 0;)
            if (grid_->boxes[i].overlaps(box))
                return true;
        return false;
    }

    bool meetsTiles(const DrawGeometry &g)
    {
        Analysis analysis(g);
        return meetsTiles(analysis);
    }

    bool meetsTiles(Analysis &analysis)
    {
        const DrawGeometry &g = analysis.geometry();
        if (g.limit.empty())
            return false;
        if (!boxCount_ && pending_.empty() && overflowLimit_.empty() && !tileOnly_ && !outOfGrid_)
            return false;
        materializePending();
        PixelBox box;
        if (g.bounded)
            box = analysis.bounds(box) ? box : g.limit;
        else
            box = g.limit;
        if (box.empty())
            return false;
        if (tilesOverlap(box))
            return true;
        if (!outOfGrid_)
            return false;
        if (tileOnly_)
            return boxesShareTile(outOfGridBox_, box);
        if (!grid_)
            return false;
        for (uint32_t i = boxCount_; i-- > 0;)
            if ((grid_->boxes[i].x1 > kGridMax || grid_->boxes[i].y1 > kGridMax) &&
                boxesShareTile(grid_->boxes[i], box))
                return true;
        return false;
    }

    // Whether a single 2-triangle quad or a batch of pairwise-disjoint quads/triangles (6*Q list or restart-separated
    // strips of 3/4 vertices) has strictly disjoint triangle interiors under fp32 and subpixel snap slack, inside the
    // X/Y guard band.
    static bool nonOverlappingQuads(Analysis &analysis, bool list)
    {
        const DrawGeometry &g = analysis.geometry();
        const uint32_t minCount = list ? 6u : 4u;
        if (!g.bounded || g.count < minCount || g.count > kMaxVertices)
            return false;
        if (list && (g.count % 6u) != 0)
            return false;
        PixelBox box;
        if (!analysis.bounds(box))
            return false;
        const GeometrySnapshot &snap = analysis.snapshot();
        const uint32_t base = analysis.begin();
        if (base + g.count > snap.points.size())
            return false;

        const double cx = g.viewport.originX + 0.5 * g.viewport.width;
        const double cy = g.viewport.originY + 0.5 * g.viewport.height;
        const double gx = std::min(128.0 * std::fabs(g.viewport.width), 16384.0);
        const double gy = std::min(128.0 * std::fabs(g.viewport.height), 16384.0);
        const auto inGuardBand = [&](const WindowPoint &p) {
            return p.unclipped && std::fabs(p.x - cx) + p.slack < gx && std::fabs(p.y - cy) + p.slack < gy &&
                   std::fabs(p.x) + p.slack < 16384.0 && std::fabs(p.y) + p.slack < 16384.0;
        };
        const auto signedArea = [](const WindowPoint &p0, const WindowPoint &p1, const WindowPoint &p2, double &bound) {
            const double dx = p1.x - p0.x, dy = p1.y - p0.y;
            const double ex = p2.x - p0.x, ey = p2.y - p0.y;
            const double s = std::max({p0.slack, p1.slack, p2.slack});
            bound = 2.0 * s * (std::fabs(dx) + std::fabs(dy) + std::fabs(ex) + std::fabs(ey)) + 8.0 * s * s;
            return dx * ey - dy * ex;
        };

        struct SlackBox {
            double x0, y0, x1, y1;
        };

        const auto boxOf = [](const WindowPoint *pts, uint32_t n) -> SlackBox {
            double x0 = pts[0].x - pts[0].slack, x1 = pts[0].x + pts[0].slack;
            double y0 = pts[0].y - pts[0].slack, y1 = pts[0].y + pts[0].slack;
            for (uint32_t i = 1; i < n; ++i) {
                x0 = std::min(x0, pts[i].x - pts[i].slack);
                x1 = std::max(x1, pts[i].x + pts[i].slack);
                y0 = std::min(y0, pts[i].y - pts[i].slack);
                y1 = std::max(y1, pts[i].y + pts[i].slack);
            }
            return {x0, y0, x1, y1};
        };
        const auto checkQuad = [&](uint32_t start, bool isList, SlackBox &outBox) -> bool {
            WindowPoint u, v, a, b;
            if (!isList) {
                u = snap.points[start + 1].at;
                v = snap.points[start + 2].at;
                a = snap.points[start + 0].at;
                b = snap.points[start + 3].at;
            } else {
                const size_t cmpBytes = size_t(g.positions.components) * sizeof(float);
                const auto sameVertex = [&](uint32_t i, uint32_t j) {
                    return memcmp(snap.points[start + i].bits, snap.points[start + j].bits, cmpBytes) == 0;
                };
                bool used1[3] = {};
                uint32_t shared[2] = {};
                uint32_t sharedCount = 0;
                uint32_t aIdx = 3;
                for (uint32_t i = 0; i < 3; ++i) {
                    bool matched = false;
                    for (uint32_t j = 0; j < 3; ++j) {
                        if (!used1[j] && sameVertex(i, 3 + j)) {
                            used1[j] = true;
                            matched = true;
                            if (sharedCount < 2)
                                shared[sharedCount] = i;
                            ++sharedCount;
                            break;
                        }
                    }
                    if (!matched)
                        aIdx = i;
                }
                if (sharedCount != 2 || aIdx >= 3)
                    return false;
                uint32_t bIdx = 6;
                for (uint32_t j = 0; j < 3; ++j)
                    if (!used1[j])
                        bIdx = 3 + j;
                if (bIdx >= 6)
                    return false;
                u = snap.points[start + shared[0]].at;
                v = snap.points[start + shared[1]].at;
                a = snap.points[start + aIdx].at;
                b = snap.points[start + bIdx].at;
            }
            if (!inGuardBand(u) || !inGuardBand(v) || !inGuardBand(a) || !inGuardBand(b))
                return false;
            double errA = 0, errB = 0;
            const double cA = signedArea(u, v, a, errA);
            const double cB = signedArea(u, v, b, errB);
            if (!std::isfinite(cA) || !std::isfinite(cB) || !std::isfinite(errA) || !std::isfinite(errB))
                return false;
            if (!((cA > errA && cB < -errB) || (cA < -errA && cB > errB)))
                return false;
            const WindowPoint pts[4] = {u, v, a, b};
            outBox = boxOf(pts, 4);
            return true;
        };

        std::array<SlackBox, kMaxVertices / 3> parts;
        uint32_t partCount = 0;
        if (list) {
            for (uint32_t off = 0; off < g.count; off += 6) {
                for (uint32_t k = 0; k < 6; ++k)
                    if (snap.points[base + off + k].restart)
                        return false;
                if (partCount == parts.size() || !checkQuad(base + off, true, parts[partCount]))
                    return false;
                ++partCount;
            }
        } else {
            uint32_t i = 0;
            while (i < g.count) {
                while (i < g.count && snap.points[base + i].restart)
                    ++i;
                const uint32_t runStart = i;
                while (i < g.count && !snap.points[base + i].restart)
                    ++i;
                const uint32_t len = i - runStart;
                if (len < 3)
                    continue;
                if (len > 4 || partCount == parts.size())
                    return false;
                if (len == 4) {
                    if (!checkQuad(base + runStart, false, parts[partCount]))
                        return false;
                } else {
                    const WindowPoint pts[3] = {snap.points[base + runStart].at, snap.points[base + runStart + 1].at,
                                                snap.points[base + runStart + 2].at};
                    if (!inGuardBand(pts[0]) || !inGuardBand(pts[1]) || !inGuardBand(pts[2]))
                        return false;
                    parts[partCount] = boxOf(pts, 3);
                }
                ++partCount;
            }
            if (!partCount)
                return false;
        }
        for (uint32_t i = 0; i < partCount; ++i)
            for (uint32_t j = i + 1; j < partCount; ++j)
                if (!(parts[i].x1 <= parts[j].x0 || parts[j].x1 <= parts[i].x0 || parts[i].y1 <= parts[j].y0 ||
                      parts[j].y1 <= parts[i].y0))
                    return false;
        return true;
    }

    static bool nonOverlappingQuad(Analysis &analysis, bool list)
    {
        const DrawGeometry &g = analysis.geometry();
        const uint32_t expected = list ? 6u : 4u;
        return g.count == expected && nonOverlappingQuads(analysis, list);
    }

    static bool bounds(const DrawGeometry &g, PixelBox &out)
    {
        Analysis analysis(g);
        return analysis.bounds(out);
    }

    // Whether the draw covers every pixel of [0, w) x [0, h) for sure: all its vertices one axis-aligned rectangle (a
    // triangle `list` of 6, or a strip of 4 with no restart), within a scissor and viewport that hold the whole area
    static bool covers(const DrawGeometry &g, bool list, uint32_t w, uint32_t h)
    {
        Analysis analysis(g);
        return analysis.covers(list, w, h);
    }

private:
    static bool boxesShareTile(const PixelBox &a, const PixelBox &b)
    {
        return (a.x0 >> kTileShift) <= ((b.x1 - 1u) >> kTileShift) &&
               (b.x0 >> kTileShift) <= ((a.x1 - 1u) >> kTileShift) &&
               (a.y0 >> kTileShift) <= ((b.y1 - 1u) >> kTileShift) &&
               (b.y0 >> kTileShift) <= ((a.y1 - 1u) >> kTileShift);
    }

    static uint64_t rowMask(uint32_t tx0, uint32_t tx1)
    {
        return (~0ull >> (63u - (tx1 - tx0))) << tx0;
    }

    void recordBox(const PixelBox &box)
    {
        if (box.empty())
            return;
        if (!grid_)
            grid_ = std::make_unique<Grid>();
        if (box.x0 < kGridMax && box.y0 < kGridMax) {
            const uint32_t tx0 = box.x0 >> kTileShift;
            const uint32_t tx1 = std::min(box.x1 - 1, kGridMax - 1) >> kTileShift;
            const uint32_t ty0 = box.y0 >> kTileShift;
            const uint32_t ty1 = std::min(box.y1 - 1, kGridMax - 1) >> kTileShift;
            const uint64_t mask = rowMask(tx0, tx1);
            dirtyTileRows_ |= rowMask(ty0, ty1);
            for (uint32_t ty = ty0; ty <= ty1; ++ty)
                grid_->tiles[ty] |= mask;
        }
        if (box.x1 > kGridMax || box.y1 > kGridMax) {
            if (!outOfGrid_) {
                outOfGridBox_ = box;
                outOfGrid_ = true;
            } else {
                outOfGridBox_.x0 = std::min(outOfGridBox_.x0, box.x0);
                outOfGridBox_.y0 = std::min(outOfGridBox_.y0, box.y0);
                outOfGridBox_.x1 = std::max(outOfGridBox_.x1, box.x1);
                outOfGridBox_.y1 = std::max(outOfGridBox_.y1, box.y1);
            }
        }
        if (!tileOnly_) {
            if (boxCount_ < kMaxDraws)
                grid_->boxes[boxCount_++] = box;
            else
                tileOnly_ = true;
        }
    }

    bool tilesOverlap(const PixelBox &box) const
    {
        if (!grid_ || box.x0 >= kGridMax || box.y0 >= kGridMax)
            return false;
        const uint32_t tx0 = box.x0 >> kTileShift;
        const uint32_t tx1 = std::min(box.x1 - 1, kGridMax - 1) >> kTileShift;
        const uint32_t ty0 = box.y0 >> kTileShift;
        const uint32_t ty1 = std::min(box.y1 - 1, kGridMax - 1) >> kTileShift;
        const uint64_t mask = rowMask(tx0, tx1);
        for (uint32_t ty = ty0; ty <= ty1; ++ty)
            if (grid_->tiles[ty] & mask)
                return true;
        return false;
    }

    void materializePending()
    {
        if (!overflowLimit_.empty()) {
            recordBox(overflowLimit_);
            overflowLimit_ = {};
        }
        if (pending_.empty())
            return;
        for (Analysis &a : pending_) {
            PixelBox box;
            recordBox(a.bounds(box) ? box : a.geometry().limit);
        }
        pending_.clear();
    }

    static constexpr uint32_t kMaxRopBoxes = 32;

    struct RopLayerEntry {
        PixelBox box;
        uint8_t layer = 0;
    };

    struct RopTargetLayers {
        std::array<RopLayerEntry, kMaxRopBoxes> entries = {};
        uint8_t count = 0;
        uint8_t overflow = 0;
    };

    struct Grid {
        std::array<PixelBox, kMaxDraws> boxes = {};
        std::array<uint64_t, kTileGrid> tiles = {};
    };

    struct RopLayers {
        std::array<RopTargetLayers, 8> targets = {};
    };

    std::vector<Analysis> pending_;
    PixelBox overflowLimit_ = {};
    std::unique_ptr<Grid> grid_;
    uint64_t dirtyTileRows_ = 0;
    PixelBox outOfGridBox_ = {};
    uint32_t boxCount_ = 0;
    bool tileOnly_ = false;
    bool outOfGrid_ = false;
    bool lastNonOverlappingQuad_ = false;
    bool dirty_ = false;
    std::unique_ptr<RopLayers> ropLayers_;
};

}  // namespace gm20b
