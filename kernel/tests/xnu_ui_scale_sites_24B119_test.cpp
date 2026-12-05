// bsd/vm/switch_ui_scale_sites_24B119.h: iOS 27's UI scale sites against 24B119's cache text mappings (the arm64e
// cache as the image ships it, translated offline with every subcache's UUID and mappings kept).
#include <gtest/gtest.h>

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstring>
#include <set>
#include <string>
#include <vector>

#include "kernel/tests/xnu_ui_scale_sites_checks.h"

extern "C" {
#include "translate/arm64e/a64x/a64x.h"
}

using switch_ui_scale_sites::AddressOf;
using switch_ui_scale_sites::BranchTarget;
using switch_ui_scale_sites::TextMapping;
using switch_ui_scale_sites::Word;

TEST(XnuUiScaleSites24B119, NativeCanvasRequiresIPadSupportAndKeepsPhoneCompatibility)
{
    switch_ui_scale_sites::ExpectNativeCanvas(switch_us_cache_24B119, 0x2270c42f4, 0x2270c43f8, 0x2271b1d94);
}

namespace {
// 24B119's subcaches with a patched page. SwitchTimebase's pager (switch_timebase_24B119.h) answers .01's slot 1; the
// other cache text pagers are keyed to 21H461.
const std::vector<TextMapping> kMappings = {
    {".01",
     {0xe7, 0xc1, 0xb4, 0x11, 0xdb, 0x39, 0x30, 0x4d, 0x91, 0x4a, 0x72, 0xe3, 0x1f, 0xa3, 0x1b, 0x86},
     0x180400000,
     0x7d34000,
     1u << 1},
    {".03",
     {0x8f, 0x50, 0x44, 0x24, 0x74, 0xa0, 0x3b, 0x04, 0xb1, 0x03, 0xe8, 0xd2, 0x5a, 0x06, 0xe3, 0x8b},
     0x188400000,
     0x7cac000,
     0},
    {".11",
     {0x13, 0xd1, 0x27, 0xbc, 0x9e, 0xd2, 0x36, 0x63, 0xa6, 0x80, 0xfd, 0x90, 0x2f, 0xbb, 0xd2, 0x51},
     0x1a8400000,
     0x7d18000,
     0},
    {".13",
     {0xa5, 0x8c, 0x59, 0x09, 0x8b, 0xb2, 0x30, 0x14, 0xa7, 0xb5, 0x28, 0xb4, 0x36, 0x43, 0x92, 0x5e},
     0x1b0400000,
     0x7d30000,
     0},
    {".15",
     {0x4f, 0x44, 0xc1, 0x4a, 0x9b, 0x0b, 0x35, 0x03, 0xaa, 0x96, 0x94, 0xef, 0xd6, 0x5b, 0xca, 0x4e},
     0x1b8400000,
     0x7d04000,
     0},
    {".17",
     {0x4a, 0x4b, 0x97, 0x5a, 0xb4, 0x57, 0x33, 0x56, 0x93, 0xa8, 0x4f, 0x80, 0xc9, 0x09, 0x55, 0x7d},
     0x1c0400000,
     0x7d14000,
     0},
    {".36",
     {0xd8, 0x79, 0x2a, 0xca, 0x66, 0xfc, 0x3c, 0xf6, 0xb5, 0x58, 0xc6, 0xf4, 0x75, 0x99, 0x92, 0x10},
     0x220400000,
     0x7d24000,
     0},
    {".65",
     {0x06, 0x08, 0xbd, 0x6b, 0xfc, 0x49, 0x35, 0x50, 0xb8, 0xcd, 0x2f, 0x1f, 0x5d, 0x11, 0xc6, 0xcc},
     0x2a0400000,
     0x7c60000,
     0},
    {".30",
     {0xff, 0x9f, 0xc5, 0x5c, 0xee, 0x05, 0x3e, 0x45, 0xba, 0x2d, 0x82, 0x65, 0xba, 0xb4, 0x57, 0xee},
     0x208400000,
     0x7ca0000,
     0},
    {".23",
     {0xe7, 0x34, 0x8c, 0xb6, 0xe9, 0x43, 0x35, 0x49, 0xba, 0x20, 0x79, 0xbc, 0x7c, 0x3f, 0x94, 0xfb},
     0x1d8400000,
     0x7c9c000,
     0},
};

const switch_us_cache &kCache = switch_us_cache_24B119;

const switch_us_site *Named(const std::string &name)
{
    return switch_ui_scale_sites::Named(kCache, name);
}

double Double(const uint8_t *bytes)
{
    double value = 0;
    std::memcpy(&value, bytes, sizeof(value));
    return value;
}

struct IdiomEntry {
    double width, height;
    unsigned idiom;
};

// _UIKeyboardComputeKeyboardIdiomFromScreenTraits on an iPad: an entry the screen is at least as large as (width plus
// height) gives its idiom unless the screen is exactly its size, the last such entry winning; none leaves 1.
unsigned KeyboardIdiom(const std::vector<IdiomEntry> &table, double width, double height)
{
    unsigned idiom = 1;
    for (const IdiomEntry &entry : table) {
        if (width + height >= entry.width + entry.height && !(width == entry.width && height == entry.height)) {
            idiom = entry.idiom;
        }
    }
    return idiom;
}
}  // namespace

TEST(XnuUiScaleSites24B119, EveryEditIsInItsSitesChunkOfItsSubcache)
{
    EXPECT_STREQ(kCache.build, "24B119");
    EXPECT_EQ(std::memcmp(kCache.magic, "dyld_v1  arm64e", sizeof(kCache.magic)), 0);
    switch_ui_scale_sites::ExpectEveryEditInItsSitesChunk(kCache, kMappings);
    switch_ui_scale_sites::ExpectEditBytesAtEveryScale(kCache);
}

TEST(XnuUiScaleSites24B119, EachSiteIsTheOneSiteOfItsSlotInItsMapping)
{
    switch_ui_scale_sites::ExpectEachSiteTheOneSiteOfItsSlot(kCache, kMappings);
    switch_ui_scale_sites::ExpectNoTwoSitesOfAMappingShareAPage(kCache, kMappings);
}

TEST(XnuUiScaleSites24B119, ScaleOverrideReplacesTheExternalDisplayScale)
{
    // bl isMainDisplay; movi v8.2d, #0; tbnz w0, #0, +0x10; mov x0, x26; bl ...GetExternalDisplayScale; fcvt d8, s0;
    // mov x0, x26
    const switch_us_site *site = Named("FrontBoardServices main display scale override");
    ASSERT_NE(site, nullptr);
    const switch_us_edit &edit = site->edit[0];
    ASSERT_EQ(edit.length, 28u);
    EXPECT_EQ(Word(edit.stock) >> 26, 0x25u);
    EXPECT_EQ(Word(edit.stock + 4), 0x6f00e408u);
    EXPECT_EQ(BranchTarget(AddressOf(*site, edit, 8), Word(edit.stock + 8)), AddressOf(*site, edit, 24));
    EXPECT_EQ(Word(edit.stock + 16) >> 26, 0x25u);
    EXPECT_EQ(Word(edit.stock + 24), 0xaa1a03e0u);
    // the main display (w0 bit 0) keeps num / den, any other display none, both on to the shipped mov x0, x26
    uint8_t out[20] = {};
    ASSERT_EQ(edit.at, 4u);
    ASSERT_TRUE(switch_ui_scale_edit_bytes(edit.kind, switch_ui_scale_named("1.6"), out, edit.size));
    EXPECT_EQ(Word(out), switch_a64_fmov_d_int(8, 8));
    EXPECT_EQ(Word(out + 4), switch_a64_fmov_d_int(1, 5));
    EXPECT_EQ(BranchTarget(AddressOf(*site, edit, 16), Word(out + 12)), AddressOf(*site, edit, 24));
}

TEST(XnuUiScaleSites24B119, MainScreenScaleIsTheScalesFloat)
{
    const switch_us_site *site = Named("MobileGestalt main-screen-scale and screen class");
    ASSERT_NE(site, nullptr);
    ASSERT_EQ(site->edits, 2u);
    const switch_us_edit &read = site->edit[0], &convert = site->edit[1];
    EXPECT_EQ(Word(read.stock), switch_a64_movz_w(4, 1));
    EXPECT_EQ(Word(read.stock + 4) >> 26, 0x25u);
    EXPECT_EQ(Word(read.stock + 8), 0xaa0003f3u);        // mov x19, x0
    EXPECT_EQ(Word(convert.stock + 12), 0x1e220260u);    // scvtf s0, w19
    EXPECT_EQ(Word(convert.patched + 12), 0x1e270260u);  // fmov s0, w19
    uint8_t out[8] = {};
    ASSERT_TRUE(switch_ui_scale_edit_bytes(read.kind, switch_ui_scale_named("1.6"), out, read.size));
    EXPECT_EQ(Word(out), switch_a64_movz_w(19, 0xcccd));
    EXPECT_EQ(Word(out + 4), switch_a64_movk_w_lsl16(19, 0x3fcc));
    // scale 1: the display probe's /chosen/display-scale is 1, so the float is the stock answer
    ASSERT_TRUE(switch_ui_scale_edit_bytes(read.kind, switch_ui_scale_named("1"), out, read.size));
    EXPECT_EQ(Word(out), switch_a64_movz_w(19, 0x0000));
    EXPECT_EQ(Word(out + 4), switch_a64_movk_w_lsl16(19, 0x3f80));
}

// Every main-screen-class miss (an unknown dot pitch, scale or panel, and the scale's float bits, which are never an
// integer scale) reaches the one mov w8, #-1 before the CFData is made; it answers J181's 10.2-inch class instead.
TEST(XnuUiScaleSites24B119, MainScreenClassMissIsJ181s)
{
    EXPECT_EQ(kCache.main_screen_class, 21);
    const switch_us_site *site = Named("MobileGestalt main-screen-scale and screen class");
    ASSERT_NE(site, nullptr);
    EXPECT_TRUE(site->every_scale);
    const switch_us_edit &convert = site->edit[1];
    ASSERT_EQ(convert.at, 0u);
    ASSERT_EQ(convert.size, 16u);
    EXPECT_EQ(AddressOf(*site, convert, 0), 0x1b07bfbe4u);
    EXPECT_EQ(Word(convert.stock), 0x12800008u);  // mov w8, #-1
    EXPECT_EQ(Word(convert.patched), switch_a64_movz_w(8, static_cast<uint16_t>(kCache.main_screen_class)));
    for (unsigned offset : {4u, 8u}) {  // the stores of the panel size, the dot pitch: unchanged
        EXPECT_EQ(Word(convert.patched + offset), Word(convert.stock + offset)) << offset;
    }
    EXPECT_EQ(Word(convert.stock + 16), 0x2d0da3e0u);  // stp s0, s8, [sp, #0x6c]: kept
}

TEST(XnuUiScaleSites24B119, CoreUiRowBytesAndProgressBar)
{
    const std::vector<uint32_t> stock = {0x9e790180u, 0x9e790161u, 0x9e630300u, 0x1e600980u, 0x9e790003u};
    const std::vector<uint32_t> row_bytes = {0x9b187c03u, 0xd503201fu, 0xd503201fu};  // mul x3, x0, x24; nop; nop
    for (const char *name :
         {"CoreUI PDF vector image row bytes and mutable asset scale", "CoreUI SVG vector image row bytes"}) {
        SCOPED_TRACE(name);
        const switch_us_site *site = Named(name);
        ASSERT_NE(site, nullptr);
        const switch_us_edit &edit = site->edit[0];
        for (size_t i = 0; i < stock.size(); i++) {
            EXPECT_EQ(Word(edit.stock + 4 * i) & 0xfffffc1fu, stock[i] & 0xfffffc1fu) << i;
        }
        ASSERT_EQ(edit.at, 8u);
        ASSERT_EQ(edit.size, 12u);
        EXPECT_EQ((std::vector<uint32_t>{Word(edit.patched), Word(edit.patched + 4), Word(edit.patched + 8)}),
                  row_bytes);
    }
    const switch_us_site *bar = Named("ProgressUI progress bar");
    ASSERT_NE(bar, nullptr);
    float size[2] = {};
    std::memcpy(size, bar->edit[0].stock, sizeof(size));
    EXPECT_EQ(size[0], 239.0f);
    EXPECT_EQ(size[1], 4.0f);
}

TEST(XnuUiScaleSites24B119, CoverSheetKitRowIsJ181sHeightClassWithoutAHomeButton)
{
    // +[CSDeviceDetermination categoryFromReferenceBounds:]: bl BSFloatGreaterThanFloat (height over 1024); tbz w0, #0,
    // (the 768x1024 test, else 0x22); mov w0, #0x21
    const switch_us_site *row = Named("CoverSheetKit lock screen layout row");
    ASSERT_NE(row, nullptr);
    ASSERT_EQ(row->edits, 1u);
    const switch_us_edit &edit = row->edit[0];
    ASSERT_EQ(edit.length, 12u);
    EXPECT_EQ(Word(edit.stock) >> 26, 0x25u);
    const uint32_t tbz = Word(edit.stock + 4);
    EXPECT_EQ(tbz & 0xfff8001fu, 0x36000000u);
    EXPECT_EQ(BranchTarget(AddressOf(*row, edit, 4), tbz), 0x1b45a36b8u);
    EXPECT_EQ(Word(edit.stock + 8), switch_a64_movz_w(0, 0x21));
    EXPECT_EQ(edit.at, 4u);
    EXPECT_EQ(edit.size, 4u);
    EXPECT_EQ(Word(edit.patched), 0xd503201fu);  // nop
}

TEST(XnuUiScaleSites24B119, KeyboardIsThe10Point2InchIPadsBelowItsSize)
{
    const switch_us_site *site = Named("UIKitCore keyboard class of the 10.2-inch iPad");
    ASSERT_NE(site, nullptr);
    const switch_us_edit &edit = site->edit[0];
    ASSERT_EQ(edit.length, 24u);
    EXPECT_EQ(Double(edit.stock), 768.0);
    EXPECT_EQ(Double(edit.stock + 8), 1024.0);
    EXPECT_EQ(Word(edit.stock + 16), 26u);
    ASSERT_EQ(edit.at, 0u);
    ASSERT_EQ(edit.size, 16u);
    EXPECT_EQ(Double(edit.patched), 0.0);
    EXPECT_EQ(Double(edit.patched + 8), 0.0);

    // iPadWidthFilterTable as 24B119 ships it after its first entry
    const std::vector<IdiomEntry> rest = {
        {810, 1080, 25}, {834, 1112, 24}, {820, 1180, 24}, {834, 1194, 24}, {954, 1366, 23}};
    std::vector<IdiomEntry> stock = {{768, 1024, 26}}, patched = {{0, 0, 26}};
    stock.insert(stock.end(), rest.begin(), rest.end());
    patched.insert(patched.end(), rest.begin(), rest.end());
    EXPECT_EQ(KeyboardIdiom(stock, 810, 1080), 26u);  // J181
    EXPECT_EQ(KeyboardIdiom(stock, 576, 1024), 1u);   // 1.25
    EXPECT_EQ(KeyboardIdiom(stock, 450, 800), 1u);    // 1.6
    EXPECT_EQ(KeyboardIdiom(patched, 576, 1024), 26u);
    EXPECT_EQ(KeyboardIdiom(patched, 450, 800), 26u);
    // every screen of 768x1024 and over keeps its idiom but 768x1024 itself, which no Switch scale gives
    for (const IdiomEntry &screen :
         {IdiomEntry{720, 1280, 0}, IdiomEntry{810, 1080, 0}, IdiomEntry{834, 1194, 0}, IdiomEntry{1024, 1366, 0}}) {
        EXPECT_EQ(KeyboardIdiom(patched, screen.width, screen.height),
                  KeyboardIdiom(stock, screen.width, screen.height))
            << screen.width << "x" << screen.height;
    }
}

namespace {
struct Size {
    double width, height;
};

// __SBHScreenTypeLookup's fallback for an iPad without a Home button, after no screen type matched exactly: the first
// of SBDisplayMetrics' sizes the reference bounds are at least as wide and as tall as.
unsigned NoHomeButtonIPadScreenType(Size bounds)
{
    const struct {
        Size size;
        unsigned type;
    } ladder[] = {
        {{1192, 1590}, 0x70}, {{1024, 1366}, 0x6e}, {{970, 1389}, 0x6d}, {{954, 1373}, 0x6b},
        {{834, 1194}, 0x6c},  {{820, 1180}, 0x6a},  {{768, 1024}, 0x6f},
    };

    for (const auto &step : ladder) {
        if (bounds.width >= step.size.width && bounds.height >= step.size.height) {
            return step.type;
        }
    }
    return 0x68;
}

constexpr uint64_t kDefaultRootMetrics = 0x1c61e6580;

// b, bl, b.cond, cbz, cbnz, tbz, tbnz, br, blr or ret
bool IsBranch(uint32_t insn)
{
    return (insn & 0x7c000000u) == 0x14000000u || (insn & 0xff000010u) == 0x54000000u ||
           (insn & 0x7c000000u) == 0x34000000u || (insn & 0xfe000000u) == 0xd6000000u;
}

// -[SBGridLayoutSwitcherModifier scale] after the site: the landscape scale across a wider-than-tall container,
// gridSwitcherPageScale otherwise, rounded to whole points of the width; 0 for a zero width.
double PatchedPageScale(double page_scale, double width, double height, double landscape_scale)
{
    width = std::fabs(width);
    const double scale = width > height ? landscape_scale : page_scale;
    const double rounded = std::round(scale * width) / width;
    return std::isnan(rounded) ? width : rounded;
}
}  // namespace

TEST(XnuUiScaleSites24B119, HomeGridIsTheRowOfTheScreenTypeThisScreenGets)
{
    for (const char *name : {"1", "1.25", "1.6"}) {
        const switch_ui_scale *scale = switch_ui_scale_named(name);
        ASSERT_NE(scale, nullptr);
        const Size bounds = {720.0 * scale->den / scale->num, 1280.0 * scale->den / scale->num};
        EXPECT_EQ(NoHomeButtonIPadScreenType(bounds), 0x68u) << name;
    }
    EXPECT_EQ(NoHomeButtonIPadScreenType({744, 1133}), 0x68u);  // iPad mini
    EXPECT_EQ(NoHomeButtonIPadScreenType({820, 1180}), 0x6au);

    const switch_us_site *site = Named("SpringBoardHome home screen grid 3x5");
    ASSERT_NE(site, nullptr);
    ASSERT_EQ(site->edits, 2u);
    const switch_us_edit &root = site->edit[0], &widgets = site->edit[1];
    // _getRootMetrics' iPad rows are 0x90 bytes: the root grid (portrait columns and rows, then landscape) at +0, the
    // grid for pages with widgets (portrait; landscape is its transpose) at +0x48
    EXPECT_EQ(AddressOf(*site, root, 0), kDefaultRootMetrics + 0x10e0);
    EXPECT_EQ(AddressOf(*site, widgets, 0), AddressOf(*site, root, 0) + 0x48);
    EXPECT_EQ(std::vector<uint8_t>(root.stock, root.stock + root.length),
              (std::vector<uint8_t>{5, 6, 6, 5, 0, 0, 0, 0}));
    EXPECT_EQ(std::vector<uint8_t>(widgets.stock, widgets.stock + widgets.length),
              (std::vector<uint8_t>{4, 6, 0, 0, 0, 0, 0, 0}));
    EXPECT_EQ(std::vector<uint8_t>(root.patched, root.patched + root.size), (std::vector<uint8_t>{3, 5, 5, 3}));
    EXPECT_EQ(std::vector<uint8_t>(widgets.patched, widgets.patched + widgets.size), (std::vector<uint8_t>{3, 5}));
    EXPECT_TRUE(site->every_scale);  // as 21H461's grid, which its own pager maps at every scale
}

namespace {
// Greedy primary-then-secondary direction prefetch allocation from +[SBFolderView
// updateVisibleCellsPrefetchingNextIconIfPossible:defaultContentVisibility:prefetchingContext:]: returns how many
// cells of `target_page` stay prefetched when `current_page` is visible and swiping in `swipe_dir` (+1 right, -1 left).
unsigned PrefetchedCellsOnPage(unsigned pages, unsigned cells_per_page, unsigned current_page, int swipe_dir,
                               unsigned budget, unsigned target_page)
{
    if (target_page == current_page) {
        return cells_per_page;
    }
    unsigned remaining = budget;
    auto allocate_dir = [&](int dir) -> unsigned {
        unsigned allocated_for_target = 0;
        for (int p = static_cast<int>(current_page) + dir; p >= 0 && p < static_cast<int>(pages); p += dir) {
            const unsigned take = remaining < cells_per_page ? remaining : cells_per_page;
            remaining -= take;
            if (static_cast<unsigned>(p) == target_page) {
                allocated_for_target = take;
            }
        }
        return allocated_for_target;
    };
    const unsigned primary = allocate_dir(swipe_dir);
    const unsigned secondary = allocate_dir(-swipe_dir);
    return primary + secondary;
}

unsigned UbfmLsl32Shift(uint32_t insn)
{
    const unsigned immr = (insn >> 16) & 0x3fu;
    return (32u - immr) & 0x1fu;
}
}  // namespace

TEST(XnuUiScaleSites24B119, FolderPrefetchBudgetMatchesStockCellCountOnThreeByFiveGrid)
{
    const switch_us_site *grid = Named("SpringBoardHome home screen grid 3x5");
    const switch_us_site *site = Named("SpringBoardHome folder prefetch budget and Today View prefetch dispatch");
    ASSERT_NE(grid, nullptr);
    ASSERT_NE(site, nullptr);
    EXPECT_TRUE(site->every_scale);
    EXPECT_EQ(site->slot, 1u);
    ASSERT_EQ(site->edits, 2u);

    const switch_us_edit &edit = site->edit[0];
    EXPECT_EQ(edit.kind, SWITCH_US_FIXED);
    EXPECT_EQ(AddressOf(*site, edit, 0), 0x1c5e5a8bcu);  // -[SBFolderView maximumPrefetchedCellCount] + 0x18
    ASSERT_EQ(edit.length, 28u);
    ASSERT_EQ(edit.at, 16u);
    ASSERT_EQ(edit.size, 4u);
    EXPECT_EQ(Word(edit.stock), 0xaa0003f3u);      // mov x19, x0
    EXPECT_EQ(Word(edit.stock + 4) >> 26, 0x25u);  // bl objc_msgSend$listGridSize
    EXPECT_EQ(Word(edit.stock + 8), 0x2a0003e0u);  // mov w0, w0
    EXPECT_EQ(Word(edit.stock + 12) >> 26, 0x25u);
    EXPECT_EQ(BranchTarget(AddressOf(*site, edit, 12), Word(edit.stock + 12)),
              0x1c5e5a8e4u);                        // _SBHIconGridSizeGetArea
    EXPECT_EQ(Word(edit.stock + 16), 0x531f7814u);  // lsl w20, w0, #1
    EXPECT_EQ(Word(edit.stock + 20) >> 26, 0x25u);  // bl objc_release
    EXPECT_EQ(Word(edit.stock + 24), 0xaa1403e0u);  // mov x0, x20
    EXPECT_EQ(Word(edit.patched), 0x531e7414u);     // lsl w20, w0, #2

    const unsigned stock_area = static_cast<unsigned>(grid->edit[0].stock[0]) * grid->edit[0].stock[1];
    const unsigned patched_area = static_cast<unsigned>(grid->edit[0].patched[0]) * grid->edit[0].patched[1];
    const unsigned stock_shift = UbfmLsl32Shift(Word(edit.stock + 16));
    const unsigned patched_shift = UbfmLsl32Shift(Word(edit.patched));
    EXPECT_EQ(stock_shift, 1u);
    EXPECT_EQ(patched_shift, 2u);
    const unsigned stock_ipad_budget = stock_area << stock_shift;
    const unsigned broken_budget = patched_area << stock_shift;
    const unsigned restored_budget = patched_area << patched_shift;
    EXPECT_EQ(stock_ipad_budget, 60u);
    EXPECT_EQ(broken_budget, 30u);
    EXPECT_EQ(restored_budget, stock_ipad_budget);

    // On a 4-page 3x5 home screen, swiping page 0 -> page 1 with the halved 30-cell budget exhausts primaryDirection
    // on pages 2..3 and evicts page 0; restoring 60 cells keeps page 0 prefetched on 4- and 5-page home screens.
    EXPECT_EQ(PrefetchedCellsOnPage(4, patched_area, 1, +1, broken_budget, 0), 0u);
    for (unsigned pages : {4u, 5u}) {
        for (unsigned current = 0; current < pages; current++) {
            for (int dir : {-1, +1}) {
                EXPECT_EQ(PrefetchedCellsOnPage(pages, patched_area, current, dir, restored_budget, 0), patched_area)
                    << "pages=" << pages << " current=" << current << " dir=" << dir;
            }
        }
    }
}

namespace {
struct RowRange {
    uint64_t location, length;
    bool operator==(const RowRange &other) const = default;
};

struct GridRange {
    uint64_t start_cell;
    uint32_t size;  // low 16: cols, high 16: rows
};

struct TodayViewCellState {
    unsigned cell_visibility = 2;  // 0 = ShowAll, 1 = Partial, 2 = HideAll
    std::set<uint64_t> visible;
    std::set<uint64_t> prefetched;
    uint32_t grid_size = (0xffffu << 16) | 4u;

    RowRange VisibleRowRange() const
    {
        if (cell_visibility != 1 || visible.empty()) {
            return {0, 0};
        }
        const uint64_t cols = grid_size & 0xffffu;
        const uint64_t first_row = *visible.begin() / cols;
        const uint64_t last_row = *visible.rbegin() / cols;
        return {first_row, last_row - first_row + 1};
    }

    void HideAllIcons()
    {
        cell_visibility = 2;
        visible.clear();
        prefetched.clear();
    }
};

std::set<uint64_t> GridRangeCells(GridRange range, uint32_t grid_size)
{
    std::set<uint64_t> cells;
    const uint64_t grid_cols = grid_size & 0xffffu;
    const uint64_t cols = range.size & 0xffffu;
    const uint64_t rows = (range.size >> 16) & 0xffffu;
    for (uint64_t r = 0; r < rows; r++) {
        const uint64_t row_off = r * grid_cols;
        if (UINT64_MAX - row_off < range.start_cell) {
            continue;
        }
        const uint64_t base = range.start_cell + row_off;
        for (uint64_t c = 0; c < cols; c++) {
            cells.insert(base + c);
        }
    }
    return cells;
}

// Mirrors the 3-stage ARM64 helper chain (rectForIconCoordinate: -> boundedGridSizeForCurrentOrientation ->
// setVisibleGridRange:) and SBIconListView's setCellVisibility:1 empty-to-HideAll collapse.
bool ApplyTodayViewUpdate(TodayViewCellState *state, RowRange requested)
{
    if (requested == state->VisibleRowRange()) {
        return false;
    }
    const uint64_t grid_cols = state->grid_size & 0xffffu;
    const uint64_t grid_rows = (state->grid_size >> 16) & 0xffffu;
    constexpr uint64_t kLookaheadRows = 4;

    const uint64_t pre_end_cell = state->prefetched.empty() ? 0 : (*state->prefetched.rbegin() + 1);
    const uint64_t pre_end_row = grid_cols == 0 ? 0 : ((pre_end_cell + grid_cols - 1) / grid_cols);

    const uint64_t loc_plus_k = requested.location + kLookaheadRows;
    const bool overflow = UINT64_MAX - loc_plus_k < requested.length;
    const uint64_t sat_vis_end = overflow ? UINT64_MAX : (loc_plus_k + requested.length);
    const uint64_t outer_end = std::min(grid_rows, std::max(sat_vis_end, pre_end_row));
    const uint64_t outer_len = (requested.location >= grid_rows || requested.length == 0) ? 0 : outer_end;

    const GridRange vis_range = {
        grid_cols * requested.location,
        static_cast<uint32_t>(((requested.length & 0xffffu) << 16) | grid_cols),
    };
    const GridRange outer_range = {
        0,
        static_cast<uint32_t>(((outer_len & 0xffffu) << 16) | grid_cols),
    };

    std::set<uint64_t> visible = GridRangeCells(vis_range, state->grid_size);
    std::set<uint64_t> prefetched = GridRangeCells(outer_range, state->grid_size);
    for (uint64_t cell : visible) {
        prefetched.erase(cell);
    }

    if (visible.empty() && prefetched.empty()) {
        state->HideAllIcons();
        return true;
    }
    state->cell_visibility = 1;
    state->visible = std::move(visible);
    state->prefetched = std::move(prefetched);
    return true;
}

std::set<uint64_t> RowCells(uint64_t first_row, uint64_t end_row, uint64_t cols)
{
    std::set<uint64_t> cells;
    for (uint64_t c = first_row * cols; c < end_row * cols; c++) {
        cells.insert(c);
    }
    return cells;
}

// ARM64 fcmp/fccmp/b.le sequence at -[CCUIContentModuleContainerViewController viewWillLayoutSubviews] + 0x124.
bool ShouldSkipMinResizeScaling(double min_w, double min_h, double bounds_w, double bounds_h)
{
    if (min_w == 0.0 && min_h == 0.0) {
        return true;
    }
    if (bounds_w > 0.0 && bounds_h > 0.0) {
        return false;
    }
    return true;
}
}  // namespace

TEST(XnuUiScaleSites24B119, TodayViewSeparatesTrueViewportVisibilityFromBoundedPrefetch)
{
    const switch_us_site *dispatch = Named("SpringBoardHome folder prefetch budget and Today View prefetch dispatch");
    const switch_us_site *bounds = Named("SpringBoardHome Today View bounded prefetch row range");
    const switch_us_site *ranges = Named("SpringBoardHome Today View visible and prefetch grid ranges");
    const switch_us_site *apply = Named("SpringBoardHome Today View atomic visible and prefetch update");
    ASSERT_NE(dispatch, nullptr);
    ASSERT_NE(bounds, nullptr);
    ASSERT_NE(ranges, nullptr);
    ASSERT_NE(apply, nullptr);

    EXPECT_EQ(dispatch->slot, 1u);
    EXPECT_EQ(bounds->slot, 2u);
    EXPECT_EQ(ranges->slot, 3u);
    EXPECT_EQ(apply->slot, 4u);
    for (const switch_us_site *s : {dispatch, bounds, ranges, apply}) {
        EXPECT_TRUE(s->every_scale);
        ASSERT_EQ(s->edits, 2u);
    }

    // -[SBIconListView setVisibleRowRange:] (page 0x1c5e54000) stays untouched for SBHLibraryPodFolderView.
    for (size_t i = 0; i < kCache.count; i++) {
        EXPECT_NE(kCache.sites[i].page_vmaddr, 0x1c5e54000u);
    }

    // Stage 1: stock visibleRowRange check stays intact; only bl setVisibleRowRange: redirects to Stage 2.
    const switch_us_edit &call_site = dispatch->edit[1];
    EXPECT_EQ(call_site.kind, SWITCH_US_FIXED);
    EXPECT_EQ(AddressOf(*dispatch, call_site, 0), 0x1c5e5a760u);
    ASSERT_EQ(call_site.length, 32u);
    ASSERT_EQ(call_site.at, 28u);
    ASSERT_EQ(call_site.size, 4u);
    EXPECT_EQ(Word(call_site.stock), 0xeb00035fu);      // cmp x26, x0
    EXPECT_EQ(Word(call_site.stock + 8), 0xeb01037fu);  // cmp x27, x1
    EXPECT_EQ(BranchTarget(AddressOf(*dispatch, call_site, 12), Word(call_site.stock + 12)), 0x1c5e5a790u);
    EXPECT_EQ(Word(call_site.stock + 16), 0xf94017e0u);  // ldr x0, [sp, #0x28]
    EXPECT_EQ(BranchTarget(AddressOf(*dispatch, call_site, 28), Word(call_site.stock + 28)), 0x1c80ed7e0u);
    EXPECT_EQ(Word(call_site.patched) >> 26, 0x25u);
    EXPECT_EQ(BranchTarget(AddressOf(*dispatch, call_site, 28), Word(call_site.patched)), 0x1c5fa9e7cu);

    // Stage 2: -[SBIconListView rectForIconCoordinate:] reads _prefetchedGridCellIndexes.lastIndex and gridSize.
    EXPECT_EQ(AddressOf(*bounds, bounds->edit[0], 0), 0x1c5fa9ea4u);
    EXPECT_EQ(AddressOf(*bounds, bounds->edit[1], 0), 0x1c5fa9ec4u);
    ASSERT_EQ(bounds->edit[0].size, 32u);
    ASSERT_EQ(bounds->edit[1].size, 32u);
    EXPECT_EQ(Word(bounds->edit[0].patched), 0x90137028u);      // adrp x8, #0x1ecdad000
    EXPECT_EQ(Word(bounds->edit[0].patched + 4), 0xb9823509u);  // ldrsw x9, [x8, #0x234]
    EXPECT_EQ(Word(bounds->edit[0].patched + 8), 0xf8696aa0u);  // ldr x0, [x21, x9]
    EXPECT_EQ(BranchTarget(AddressOf(*bounds, bounds->edit[0], 12), Word(bounds->edit[0].patched + 12)), 0x1c5fa9ec0u);
    EXPECT_EQ(BranchTarget(AddressOf(*bounds, bounds->edit[0], 16), Word(bounds->edit[0].patched + 16)),
              0x1c8056990u);                                     // lastIndex
    EXPECT_EQ(Word(bounds->edit[0].patched + 20), 0xb1000408u);  // adds x8, x0, #1
    EXPECT_EQ(Word(bounds->edit[0].patched + 24), 0x9a8843e0u);  // csel x0, xzr, x8, mi
    EXPECT_EQ(Word(bounds->edit[0].patched + 28), 0xaa0003f6u);  // mov x22, x0
    EXPECT_EQ(Word(bounds->edit[1].patched), 0xaa1503e0u);       // mov x0, x21
    EXPECT_EQ(BranchTarget(AddressOf(*bounds, bounds->edit[1], 4), Word(bounds->edit[1].patched + 4)),
              0x1c80d9340u);                                     // gridSizeForCurrentOrientation
    EXPECT_EQ(Word(bounds->edit[1].patched + 8), 0x92403c08u);   // and x8, x0, #0xffff
    EXPECT_EQ(Word(bounds->edit[1].patched + 12), 0x8b0802c9u);  // add x9, x22, x8
    EXPECT_EQ(Word(bounds->edit[1].patched + 16), 0xd1000529u);  // sub x9, x9, #1
    EXPECT_EQ(Word(bounds->edit[1].patched + 20), 0x9ac80921u);  // udiv x1, x9, x8
    EXPECT_EQ(Word(bounds->edit[1].patched + 24), 0x2a0003e4u);  // mov w4, w0
    EXPECT_EQ(BranchTarget(AddressOf(*bounds, bounds->edit[1], 28), Word(bounds->edit[1].patched + 28)), 0x1c5fa68f8u);

    // Stage 3: -[SBIconListView boundedGridSizeForCurrentOrientation] computes monotonic outerLen and tail-calls Stage 4.
    EXPECT_EQ(AddressOf(*ranges, ranges->edit[0], 0), 0x1c5fa68f8u);
    EXPECT_EQ(AddressOf(*ranges, ranges->edit[1], 0), 0x1c5fa6918u);
    ASSERT_EQ(ranges->edit[0].size, 32u);
    ASSERT_EQ(ranges->edit[1].size, 32u);
    EXPECT_EQ(Word(ranges->edit[0].patched), 0x53107c8au);       // lsr w10, w4, #16
    EXPECT_EQ(Word(ranges->edit[0].patched + 4), 0x91001289u);   // add x9, x20, #4
    EXPECT_EQ(Word(ranges->edit[0].patched + 8), 0xab130129u);   // adds x9, x9, x19
    EXPECT_EQ(Word(ranges->edit[0].patched + 12), 0xda9f3129u);  // csinv x9, x9, xzr, lo
    EXPECT_EQ(Word(ranges->edit[0].patched + 16), 0xeb01013fu);  // cmp x9, x1
    EXPECT_EQ(Word(ranges->edit[0].patched + 20), 0x9a818129u);  // csel x9, x9, x1, hi
    EXPECT_EQ(Word(ranges->edit[0].patched + 24), 0xeb0a013fu);  // cmp x9, x10
    EXPECT_EQ(Word(ranges->edit[0].patched + 28), 0x9a898149u);  // csel x9, x10, x9, hi
    EXPECT_EQ(Word(ranges->edit[1].patched), 0xeb0a029fu);       // cmp x20, x10
    EXPECT_EQ(Word(ranges->edit[1].patched + 4), 0xfa403a64u);   // ccmp x19, #0, #4, lo
    EXPECT_EQ(Word(ranges->edit[1].patched + 8), 0x9a8903e1u);   // csel x1, xzr, x9, eq
    EXPECT_EQ(Word(ranges->edit[1].patched + 12), 0x9b147d02u);  // mul x2, x8, x20
    EXPECT_EQ(Word(ranges->edit[1].patched + 16), 0xaa0803e3u);  // mov x3, x8
    EXPECT_EQ(Word(ranges->edit[1].patched + 20), 0xb3703e63u);  // bfi x3, x19, #16, #16
    EXPECT_EQ(Word(ranges->edit[1].patched + 24), 0xaa1503e0u);  // mov x0, x21
    EXPECT_EQ(Word(ranges->edit[1].patched + 28) >> 26, 0x5u);   // b (tail call)
    EXPECT_EQ(BranchTarget(AddressOf(*ranges, ranges->edit[1], 28), Word(ranges->edit[1].patched + 28)), 0x1c5face40u);

    // Stage 4: -[SBIconListView setVisibleGridRange:] builds prefetched = [0, outerLen) \ vis and passes both atomically.
    EXPECT_EQ(AddressOf(*apply, apply->edit[0], 0), 0x1c5face64u);
    EXPECT_EQ(AddressOf(*apply, apply->edit[1], 0), 0x1c5face98u);
    ASSERT_EQ(apply->edit[0].size, 32u);
    ASSERT_EQ(apply->edit[1].at, 12u);
    ASSERT_EQ(apply->edit[1].size, 4u);
    EXPECT_EQ(Word(apply->edit[0].patched), 0xa9007fe4u);       // stp x4, xzr, [sp]
    EXPECT_EQ(Word(apply->edit[0].patched + 4), 0x53103c21u);   // lsl w1, w1, #16
    EXPECT_EQ(Word(apply->edit[0].patched + 8), 0x33003c81u);   // bfxil w1, w4, #0, #16
    EXPECT_EQ(Word(apply->edit[0].patched + 12), 0xd2800000u);  // mov x0, #0
    EXPECT_EQ(BranchTarget(AddressOf(*apply, apply->edit[0], 16), Word(apply->edit[0].patched + 16)),
              0x1c60222dcu);  // SBHIconGridRangeCellIndexesNotInIconGridRange
    EXPECT_EQ(BranchTarget(AddressOf(*apply, apply->edit[0], 20), Word(apply->edit[0].patched + 20)),
              0x1c81198c0u);                                    // objc_claimAutoreleasedReturnValue
    EXPECT_EQ(Word(apply->edit[0].patched + 24), 0xaa0003f6u);  // mov x22, x0
    EXPECT_EQ(Word(apply->edit[0].patched + 28), 0xf94003e2u);  // ldr x2, [sp]
    EXPECT_EQ(Word(apply->edit[1].stock + 12), 0xd2800004u);    // mov x4, #0
    EXPECT_EQ(Word(apply->edit[1].patched), 0xaa1603e4u);       // mov x4, x22
    EXPECT_EQ(BranchTarget(AddressOf(*apply, apply->edit[1], 16), Word(apply->edit[1].stock + 16)),
              0x1c80e8620u);  // setCellVisibility:visibleGridCellIndexes:prefetchedGridCellIndexes:

    // Behavioral model: bounded initial open, non-evicting scroll down/up/repeat, grid shrink clamp, clean reset.
    TodayViewCellState state;
    ASSERT_TRUE(ApplyTodayViewUpdate(&state, {0, 4}));
    EXPECT_EQ(state.cell_visibility, 1u);
    EXPECT_EQ(state.visible, RowCells(0, 4, 4));
    EXPECT_EQ(state.prefetched, RowCells(4, 8, 4));
    EXPECT_EQ(state.VisibleRowRange(), (RowRange{0, 4}));
    EXPECT_FALSE(ApplyTodayViewUpdate(&state, {0, 4}));

    // Scrolling down keeps only the actual viewport in visible; scrolled-past rows stay prefetched, never evicted.
    ASSERT_TRUE(ApplyTodayViewUpdate(&state, {3, 4}));
    EXPECT_EQ(state.visible, RowCells(3, 7, 4));
    std::set<uint64_t> expected_prefetch = RowCells(0, 3, 4);
    const std::set<uint64_t> below = RowCells(7, 11, 4);
    expected_prefetch.insert(below.begin(), below.end());
    EXPECT_EQ(state.prefetched, expected_prefetch);
    for (uint64_t cell : state.visible) {
        EXPECT_EQ(state.prefetched.count(cell), 0u);
    }

    // Scrolling deep down retains all rows [0, 20) \ visible without evicting rows 0..7.
    ASSERT_TRUE(ApplyTodayViewUpdate(&state, {12, 4}));
    EXPECT_EQ(state.visible, RowCells(12, 16, 4));
    std::set<uint64_t> deep_prefetch = RowCells(0, 12, 4);
    const std::set<uint64_t> deep_below = RowCells(16, 20, 4);
    deep_prefetch.insert(deep_below.begin(), deep_below.end());
    EXPECT_EQ(state.prefetched, deep_prefetch);

    // Reversing all the way back up retains rows 4..19 in prefetched (zero eviction on scroll reversal).
    ASSERT_TRUE(ApplyTodayViewUpdate(&state, {0, 4}));
    EXPECT_EQ(state.visible, RowCells(0, 4, 4));
    EXPECT_EQ(state.prefetched, RowCells(4, 20, 4));

    // Scrolling down to the bottom and stepping back up preserves all rows through gridRows.
    TodayViewCellState full_scroll;
    full_scroll.grid_size = (18u << 16) | 4u;
    ASSERT_TRUE(ApplyTodayViewUpdate(&full_scroll, {0, 5}));
    EXPECT_EQ(full_scroll.prefetched, RowCells(5, 9, 4));
    ASSERT_TRUE(ApplyTodayViewUpdate(&full_scroll, {13, 5}));
    EXPECT_EQ(full_scroll.visible, RowCells(13, 18, 4));
    EXPECT_EQ(full_scroll.prefetched, RowCells(0, 13, 4));
    ASSERT_TRUE(ApplyTodayViewUpdate(&full_scroll, {12, 5}));
    EXPECT_EQ(full_scroll.visible, RowCells(12, 17, 4));
    std::set<uint64_t> rev_step = RowCells(0, 12, 4);
    const std::set<uint64_t> tail = RowCells(17, 18, 4);
    rev_step.insert(tail.begin(), tail.end());
    EXPECT_EQ(full_scroll.prefetched, rev_step);
    ASSERT_TRUE(ApplyTodayViewUpdate(&full_scroll, {0, 5}));
    EXPECT_EQ(full_scroll.visible, RowCells(0, 5, 4));
    EXPECT_EQ(full_scroll.prefetched, RowCells(5, 18, 4));

    // Grid shrink clamps retained prefetch end to new gridRows.
    full_scroll.grid_size = (10u << 16) | 4u;
    ASSERT_TRUE(ApplyTodayViewUpdate(&full_scroll, {1, 5}));
    EXPECT_EQ(full_scroll.visible, RowCells(1, 6, 4));
    std::set<uint64_t> shrunk = RowCells(0, 1, 4);
    const std::set<uint64_t> shrunk_below = RowCells(6, 10, 4);
    shrunk.insert(shrunk_below.begin(), shrunk_below.end());
    EXPECT_EQ(full_scroll.prefetched, shrunk);

    // Stopping scroll drops stock +1 lookahead row from visible to prefetched (visibleRowRange detects the change).
    ASSERT_TRUE(ApplyTodayViewUpdate(&state, {12, 5}));
    EXPECT_EQ(state.VisibleRowRange(), (RowRange{12, 5}));
    ASSERT_TRUE(ApplyTodayViewUpdate(&state, {12, 4}));
    EXPECT_EQ(state.visible, RowCells(12, 16, 4));
    EXPECT_EQ(state.prefetched.count(16 * 4), 1u);

    // Empty viewport (NSNotFound, 0) collapses to HideAll with both sets cleared.
    constexpr uint64_t kNSNotFound = UINT64_MAX >> 1;
    ASSERT_TRUE(ApplyTodayViewUpdate(&state, {kNSNotFound, 0}));
    EXPECT_EQ(state.cell_visibility, 2u);
    EXPECT_TRUE(state.visible.empty());
    EXPECT_TRUE(state.prefetched.empty());

    // Reopening after cleanupViews/hideAllIcons starts fresh with bounded ahead prefetch only.
    state.HideAllIcons();
    ASSERT_TRUE(ApplyTodayViewUpdate(&state, {0, 4}));
    EXPECT_EQ(state.visible, RowCells(0, 4, 4));
    EXPECT_EQ(state.prefetched, RowCells(4, 8, 4));

    // Finite gridRows upper clamping and overflow/OOB guards.
    TodayViewCellState small_grid;
    small_grid.grid_size = (10u << 16) | 4u;
    ASSERT_TRUE(ApplyTodayViewUpdate(&small_grid, {8, 2}));
    EXPECT_EQ(small_grid.visible, RowCells(8, 10, 4));
    EXPECT_EQ(small_grid.prefetched, RowCells(0, 8, 4));

    ASSERT_TRUE(ApplyTodayViewUpdate(&small_grid, {10, 4}));  // visLoc >= gridRows -> empty prefetch
    EXPECT_TRUE(small_grid.prefetched.empty());

    small_grid.HideAllIcons();
    ASSERT_TRUE(ApplyTodayViewUpdate(&small_grid, {2, UINT64_MAX}));  // 64-bit wrap saturates outer_end to gridRows
    EXPECT_EQ(small_grid.prefetched, RowCells(0, 2, 4));
}

TEST(XnuUiScaleSites24B119, IconServicesDescriptorScaleTailCallsSanitizedScale)
{
    const switch_us_site *site = Named("IconServices integer sanitized descriptor scale");
    ASSERT_NE(site, nullptr);
    EXPECT_FALSE(site->every_scale);
    EXPECT_EQ(site->slot, 5u);
    ASSERT_EQ(site->edits, 1u);

    const switch_us_edit &edit = site->edit[0];
    EXPECT_EQ(edit.kind, SWITCH_US_FIXED);
    EXPECT_EQ(AddressOf(*site, edit, 0), 0x1c24c32f0u);
    ASSERT_EQ(edit.length, 24u);
    ASSERT_EQ(edit.at, 12u);
    ASSERT_EQ(edit.size, 4u);
    EXPECT_EQ(Word(edit.stock + 12), 0xfd400c00u);  // ldr d0, [x0, #0x18]
    EXPECT_EQ(Word(edit.stock + 16), 0xd65f03c0u);  // ret
    EXPECT_EQ(Word(edit.patched) >> 26, 0x5u);      // b
    EXPECT_EQ(BranchTarget(AddressOf(*site, edit, 12), Word(edit.patched)), 0x1c2512fa4u);

    // -[ISImageDescriptor sanitizedScale] (0x1c2512fa4): clamp(ceil(scale), 1.0, 3.0).
    auto sanitized = [](double s) {
        return std::min(std::max(std::ceil(s), 1.0), 3.0);
    };
    EXPECT_DOUBLE_EQ(sanitized(0.0), 1.0);
    EXPECT_DOUBLE_EQ(sanitized(1.0), 1.0);
    EXPECT_DOUBLE_EQ(sanitized(1.25), 2.0);
    EXPECT_DOUBLE_EQ(sanitized(1.6), 2.0);
    EXPECT_DOUBLE_EQ(sanitized(2.0), 2.0);
    EXPECT_DOUBLE_EQ(sanitized(3.0), 3.0);
    EXPECT_DOUBLE_EQ(sanitized(4.0), 3.0);
}

TEST(XnuUiScaleSites24B119, ControlCenterModuleScaleSkipsEmptyBounds)
{
    const switch_us_site *site = Named("ControlCenterUI non-singular module container scale");
    ASSERT_NE(site, nullptr);
    EXPECT_TRUE(site->every_scale);
    EXPECT_EQ(site->slot, 3u);
    ASSERT_EQ(site->edits, 1u);
    const switch_us_edit &edit = site->edit[0];
    EXPECT_EQ(edit.kind, SWITCH_US_FIXED);
    EXPECT_EQ(AddressOf(*site, edit, 0), 0x226c680d4u);
    ASSERT_EQ(edit.length, 20u);
    ASSERT_EQ(edit.at, 8u);
    ASSERT_EQ(edit.size, 12u);

    EXPECT_EQ(Word(edit.stock), 0x1e6e2020u);                     // fcmp d1, d14
    EXPECT_EQ(Word(edit.stock + 4), 0x1e6f0400u);                 // fccmp d0, d15, #0, eq
    EXPECT_EQ(Word(edit.stock + 16) & 0xff00001fu, 0x54000000u);  // b.eq 0x226c68120
    EXPECT_EQ(BranchTarget(AddressOf(*site, edit, 16), Word(edit.stock + 16)), 0x226c68120u);

    EXPECT_EQ(Word(edit.patched), 0x1e6e1504u);                    // fccmp d8, d14, #4, ne
    EXPECT_EQ(Word(edit.patched + 4), 0x1e6fc564u);                // fccmp d11, d15, #4, gt
    EXPECT_EQ(Word(edit.patched + 8) & 0xff00001fu, 0x5400000du);  // b.le 0x226c68120
    EXPECT_EQ(BranchTarget(AddressOf(*site, edit, 16), Word(edit.patched + 8)), 0x226c68120u);

    EXPECT_TRUE(ShouldSkipMinResizeScaling(0.0, 0.0, 142.0, 142.0));
    EXPECT_TRUE(ShouldSkipMinResizeScaling(64.0, 64.0, 0.0, 0.0));
    EXPECT_TRUE(ShouldSkipMinResizeScaling(64.0, 64.0, 0.0, 142.0));
    EXPECT_TRUE(ShouldSkipMinResizeScaling(64.0, 64.0, 142.0, 0.0));
    EXPECT_TRUE(ShouldSkipMinResizeScaling(64.0, 64.0, std::nan(""), 142.0));
    EXPECT_FALSE(ShouldSkipMinResizeScaling(64.0, 64.0, 48.0, 48.0));
    EXPECT_FALSE(ShouldSkipMinResizeScaling(64.0, 0.0, 48.0, 48.0));
}

TEST(XnuUiScaleSites24B119, ControlCenterStatusBarDefersMetricsUntilBoundsAreNonEmpty)
{
    const switch_us_site *site = Named("ControlCenterUI defer status bar metrics until bounds are non-empty");
    ASSERT_NE(site, nullptr);
    EXPECT_TRUE(site->every_scale);
    EXPECT_EQ(site->slot, 4u);
    ASSERT_EQ(site->edits, 1u);
    const switch_us_edit &edit = site->edit[0];
    EXPECT_EQ(edit.kind, SWITCH_US_FIXED);
    EXPECT_EQ(AddressOf(*site, edit, 0), 0x226c6e458u);
    ASSERT_EQ(edit.length, 28u);
    ASSERT_EQ(edit.at, 4u);
    ASSERT_EQ(edit.size, 20u);

    EXPECT_EQ(Word(edit.stock) & 0xfff8001fu, 0x36000000u);  // tbz w0, #0, 0x226c6e484
    EXPECT_EQ(BranchTarget(AddressOf(*site, edit, 0), Word(edit.stock)), 0x226c6e484u);
    EXPECT_EQ(Word(edit.stock + 16) >> 26, 0x25u);  // bl os_log_type_enabled

    EXPECT_EQ(Word(edit.patched), 0xd025dac8u);       // adrp x8, 0x2727c8000
    EXPECT_EQ(Word(edit.patched + 4), 0xb9845108u);   // ldrsw x8, [x8, #0x450] (_maxCompactScaleFactor)
    EXPECT_EQ(Word(edit.patched + 8), 0x1e6e1000u);   // fmov d0, #1.0
    EXPECT_EQ(Word(edit.patched + 12), 0xfc286a60u);  // str d0, [x19, x8]
    EXPECT_EQ(Word(edit.patched + 16) >> 26, 0x5u);   // b epilogue (leaves _needsMetricsUpdate = 1)
    EXPECT_EQ(BranchTarget(AddressOf(*site, edit, 20), Word(edit.patched + 16)), 0x226c6e7a8u);
}

TEST(XnuUiScaleSites24B119, SwitcherPageScaleKeepsTheShippedCallsAndExit)
{
    const switch_us_site *site = Named("SpringBoard app switcher landscape card scale");
    ASSERT_NE(site, nullptr);
    ASSERT_EQ(site->edits, 1u);
    const switch_us_edit &edit = site->edit[0];
    ASSERT_EQ(edit.length, 32u);
    EXPECT_EQ(AddressOf(*site, edit, 0), 0x227ae0a98u + 0x38);  // -[SBGridLayoutSwitcherModifier scale]
    EXPECT_EQ(Word(edit.stock) >> 26, 0x25u);                   // bl CGRectGetWidth
    EXPECT_EQ(Word(edit.stock + 4), 0x4ea01c09u);               // mov v9.16b, v0.16b
    EXPECT_EQ(Word(edit.stock + 8) >> 26, 0x25u);               // bl BSFloatIsZero
    EXPECT_EQ(Word(edit.stock + 12), 0x6f00e400u);              // movi v0.2d, #0
    EXPECT_EQ(BranchTarget(AddressOf(*site, edit, 16), Word(edit.stock + 16)), AddressOf(*site, edit, 32));
    EXPECT_EQ(Word(edit.stock + 20), 0x1e690900u);  // fmul d0, d8, d9
    EXPECT_EQ(Word(edit.stock + 24), 0x1e664000u);  // frinta d0, d0
    EXPECT_EQ(Word(edit.stock + 28), 0x1e691800u);  // fdiv d0, d0, d9
    // the patched words fall through to the epilogue the tbnz left for, with the scale in d0
    ASSERT_EQ(edit.at, 0u);
    uint8_t out[32] = {};
    ASSERT_TRUE(switch_ui_scale_edit_bytes(edit.kind, switch_ui_scale_named("1.25"), out, edit.size));
    for (unsigned i = 0; i < 32; i += 4) {
        EXPECT_FALSE(IsBranch(Word(out + i))) << i;
    }
}

TEST(XnuUiScaleSites24B119, SwitcherCardsAreTheLandscapeScaleOnlyInLandscape)
{
    for (const char *name : {"1.25", "1.6"}) {
        SCOPED_TRACE(name);
        const switch_ui_scale *scale = switch_ui_scale_named(name);
        ASSERT_NE(scale, nullptr);
        const double pixels = static_cast<double>(scale->num) / scale->den;
        const double width = 1280 / pixels, height = 720 / pixels;
        const double landscape_scale = static_cast<double>(scale->grid_num) / scale->grid_den;
        EXPECT_EQ(PatchedPageScale(0.3, width, height, landscape_scale), landscape_scale);
        EXPECT_NEAR(PatchedPageScale(0.3, height, width, landscape_scale), 0.3, 0.5 / height);
        EXPECT_EQ(PatchedPageScale(0.3, 0, 0, landscape_scale), 0);
        EXPECT_EQ(PatchedPageScale(0.3, -width, height, landscape_scale), landscape_scale);
    }
    // 1.25: 256 x 144 point cards in landscape (320 x 180 pixels)
    EXPECT_EQ(1024 * PatchedPageScale(0.3, 1024, 576, 0.25), 256);
    EXPECT_EQ(576 * PatchedPageScale(0.3, 1024, 576, 0.25), 144);
}

TEST(XnuUiScaleSites24B119, PlaceholderAndTimelineDeadlinesAreScaledInBothCopies)
{
    const switch_us_site *site = Named("WidgetKit placeholder and timeline batch deadlines");
    ASSERT_NE(site, nullptr);
    EXPECT_TRUE(site->every_scale);
    ASSERT_EQ(site->edits, 2u);
    // the getter and DefaultWatchdogTimeoutProvider's function, each + 0x48
    EXPECT_EQ(AddressOf(*site, site->edit[0], 0), 0x18bd532d4u + 0x48);
    EXPECT_EQ(AddressOf(*site, site->edit[1], 0), 0x18bd537b8u + 0x48);
    // fmov d2, #20.0; fmaxnm d0, d0, d2; cmp w9, #0; fcsel d0, d1, d0, eq; ret/b; scvtf d0, x8; fmov d1, #30.0; fmul d0, d0, d1
    const uint32_t middle[2] = {0xd65f03c0u, 0x14000008u};
    for (unsigned e = 0; e < site->edits; e++) {
        SCOPED_TRACE(e);
        const switch_us_edit &edit = site->edit[e];
        ASSERT_EQ(edit.length, 32u);
        EXPECT_EQ(edit.kind, SWITCH_US_FIXED);
        ASSERT_EQ(edit.at, 0u);
        ASSERT_EQ(edit.size, 32u);
        EXPECT_EQ(Word(edit.stock), 0x1e669002u);
        EXPECT_EQ(Word(edit.stock + 4), 0x1e626800u);
        EXPECT_EQ(Word(edit.stock + 8), 0x7100013fu);
        EXPECT_EQ(Word(edit.stock + 12), 0x1e600c20u);
        EXPECT_EQ(Word(edit.stock + 16), middle[e]);
        EXPECT_EQ(Word(edit.stock + 20), 0x9e620100u);
        EXPECT_EQ(Word(edit.stock + 24), 0x1e67d001u);
        EXPECT_EQ(Word(edit.stock + 28), 0x1e610800u);

        EXPECT_EQ(Word(edit.patched), 0x1e629002u);      // fmov d2, #5.0
        EXPECT_EQ(Word(edit.patched + 4), 0x1e620800u);  // fmul d0, d0, d2
        EXPECT_EQ(std::memcmp(edit.patched + 8, edit.stock + 8, 12), 0);
        EXPECT_EQ(Word(edit.patched + 20), 0x52800b49u);  // mov w9, #90
        EXPECT_EQ(Word(edit.patched + 24), 0x9b097d08u);  // mul x8, x8, x9
        EXPECT_EQ(Word(edit.patched + 28), 0x9e620100u);  // scvtf d0, x8
    }
    const double n = 13;
    EXPECT_EQ(std::fmax(n + 10, 20), 23);
    EXPECT_EQ((n + 10) * 5, 115);
    EXPECT_EQ(90 * 1, 90);
    EXPECT_EQ(90 * 2, 180);
}

TEST(XnuUiScaleSites24B119, WidgetDescriptorAndRelevanceStaticTimeoutsAreExtended)
{
    const switch_us_site *site = Named("WidgetKit widget descriptor and relevance deadlines");
    ASSERT_NE(site, nullptr);
    EXPECT_TRUE(site->every_scale);
    ASSERT_EQ(site->edits, 3u);
    EXPECT_EQ(AddressOf(*site, site->edit[0], 0), 0x18bdd7e80u);
    EXPECT_EQ(AddressOf(*site, site->edit[1], 0), 0x18bdd7ea0u);
    EXPECT_EQ(AddressOf(*site, site->edit[2], 0), 0x18bdd7ec8u);

    const double expectStock0[4] = {10.0, 10.0, 10.0, 10.0};
    const double expectPatched0[4] = {45.0, 60.0, 45.0, 45.0};
    for (int i = 0; i < 4; ++i) {
        EXPECT_EQ(Double(site->edit[0].stock + 8 * i), expectStock0[i]);
        EXPECT_EQ(Double(site->edit[0].patched + 8 * i), expectPatched0[i]);
    }
    EXPECT_EQ(Double(site->edit[1].stock), 10.0);
    EXPECT_EQ(Double(site->edit[1].stock + 8), 15.0);
    EXPECT_EQ(Double(site->edit[1].patched), 45.0);
    EXPECT_EQ(Double(site->edit[1].patched + 8), 60.0);

    const double expectStock2[4] = {5.0, 10.0, 30.0, 10.0};
    const double expectPatched2[4] = {30.0, 30.0, 30.0, 45.0};
    for (int i = 0; i < 4; ++i) {
        EXPECT_EQ(Double(site->edit[2].stock + 8 * i), expectStock2[i]);
        EXPECT_EQ(Double(site->edit[2].patched + 8 * i), expectPatched2[i]);
    }
}

TEST(XnuUiScaleSites24B119, NewsCoreFallsBackToUsStorefrontForUnsupportedRegions)
{
    const switch_us_site *site = Named("NewsCore US storefront fallback for unsupported regions");
    ASSERT_NE(site, nullptr);
    EXPECT_TRUE(site->every_scale);
    ASSERT_EQ(site->edits, 2u);
    EXPECT_EQ(AddressOf(*site, site->edit[0], 0), 0x1dfa93ca0u);
    EXPECT_EQ(AddressOf(*site, site->edit[1], 0), 0x1dfa93cc0u);

    const switch_us_edit &e0 = site->edit[0], &e1 = site->edit[1];
    ASSERT_EQ(e0.length, 32u);
    ASSERT_EQ(e1.length, 32u);
    // cbz x0, 0x1dfa93cfc; ldr x8, [x19, #0x50]; bl objc_retain_x8; cbz x0, 0x1dfa93cfc;
    // mov x19, x0; bl FCSupportedStoreFrontIDs; bl objc_claimAutoreleasedReturnValue; mov x20, x0
    EXPECT_EQ(BranchTarget(AddressOf(*site, e0, 0), Word(e0.patched)), 0x1dfa93cfcu);
    EXPECT_EQ(Word(e0.patched + 4), 0xf9402a68u);
    EXPECT_EQ(BranchTarget(AddressOf(*site, e0, 8), Word(e0.patched + 8)), 0x1e00a3330u);
    EXPECT_EQ(BranchTarget(AddressOf(*site, e0, 12), Word(e0.patched + 12)), 0x1dfa93cfcu);
    EXPECT_EQ(Word(e0.patched + 16), 0xaa0003f3u);
    EXPECT_EQ(BranchTarget(AddressOf(*site, e0, 20), Word(e0.patched + 20)), 0x1df810da4u);
    EXPECT_EQ(BranchTarget(AddressOf(*site, e0, 24), Word(e0.patched + 24)), 0x1e00a3110u);
    EXPECT_EQ(Word(e0.patched + 28), 0xaa0003f4u);

    // mov x2, x19; bl containsObject:; mov x21, x0; bl objc_release_x20;
    // mov x0, x19; tbnz w21, #0, 0x1dfa93d0c; bl objc_release_x19; b 0x1dfa93cfc
    EXPECT_EQ(Word(e1.patched), 0xaa1303e2u);
    EXPECT_EQ(BranchTarget(AddressOf(*site, e1, 4), Word(e1.patched + 4)), 0x1e000b580u);
    EXPECT_EQ(Word(e1.patched + 8), 0xaa0003f5u);
    EXPECT_EQ(BranchTarget(AddressOf(*site, e1, 12), Word(e1.patched + 12)), 0x1e00a3190u);
    EXPECT_EQ(Word(e1.patched + 16), 0xaa1303e0u);
    EXPECT_EQ(BranchTarget(AddressOf(*site, e1, 20), Word(e1.patched + 20)), 0x1dfa93d0cu);
    EXPECT_EQ(BranchTarget(AddressOf(*site, e1, 24), Word(e1.patched + 24)), 0x1e00a3180u);
    EXPECT_EQ(BranchTarget(AddressOf(*site, e1, 28), Word(e1.patched + 28)), 0x1dfa93cfcu);
}

namespace {
// The archiver's limit in pixels for a widget of `points` and a display scale (the site's caller's arithmetic): 2.2
// and 2 times the widget's pixels, each at least 80
double ArchivedImageLimit(Size points, double scale)
{
    return std::fmax(2.2 * points.width * scale, 80) * std::fmax(2.0 * points.height * scale, 80);
}
}  // namespace

TEST(XnuUiScaleSites24B119, ArchivedImageLimitIsAt2xInsteadOfTheDisplaysScale)
{
    const switch_us_site *site = Named("WidgetKit archived image limit of a 2x screen");
    ASSERT_NE(site, nullptr);
    EXPECT_TRUE(site->every_scale);
    ASSERT_EQ(site->edits, 1u);
    const switch_us_edit &edit = site->edit[0];
    ASSERT_EQ(edit.length, 32u);
    EXPECT_EQ(edit.kind, SWITCH_US_FIXED);
    // bl size (its CGSize in d0, d1); mov v10.16b, v0.16b; mov v11.16b, v1.16b; mov x0, x20; bl scale;
    // fmul d10, d10, d0; mov x0, x20; bl scale
    EXPECT_EQ(Word(edit.stock) >> 26, 0x25u);
    EXPECT_EQ(Word(edit.stock + 4), 0x4ea01c0au);
    EXPECT_EQ(Word(edit.stock + 8), 0x4ea11c2bu);
    EXPECT_EQ(Word(edit.stock + 12), 0xaa1403e0u);
    EXPECT_EQ(Word(edit.stock + 16) >> 26, 0x25u);
    EXPECT_EQ(Word(edit.stock + 20), 0x1e60094au);
    EXPECT_EQ(Word(edit.stock + 24), 0xaa1403e0u);
    EXPECT_EQ(Word(edit.stock + 28) >> 26, 0x25u);
    // both sends go to the same objc stub
    EXPECT_EQ(BranchTarget(AddressOf(*site, edit, 16), Word(edit.stock + 16)),
              BranchTarget(AddressOf(*site, edit, 28), Word(edit.stock + 28)));
    ASSERT_EQ(edit.at, 16u);
    ASSERT_EQ(edit.size, 16u);
    EXPECT_EQ(Word(edit.patched), switch_a64_fmov_d_int(0, 2));
    EXPECT_EQ(std::memcmp(edit.patched + 4, edit.stock + 20, 8), 0);
    EXPECT_EQ(Word(edit.patched + 12), switch_a64_fmov_d_int(0, 2));

    // boot 15: GameCenter's 310 x 310 artwork in the lock screen's 103.5 point small widget
    const Size widget = {103.5, 103.5};
    EXPECT_NEAR(ArchivedImageLimit(widget, 1.25), 73646.71875, 1e-6);
    EXPECT_GT(310.0 * 310.0, ArchivedImageLimit(widget, 1.25));
    EXPECT_LE(310.0 * 310.0, ArchivedImageLimit(widget, 2));
}

namespace {
enum class KeylineRow {
    k1xOr2x,
    k3x,
    kMagenta
};

// The keyline's ladder for one interface style: 1.0 and 2.0 share a row, 3.0 has its own, and stock UIKit fills any
// other scale with opaque magenta.
KeylineRow KeylineRowFor(double scale, bool patched)
{
    if (scale == 1.0 || scale == 2.0) {
        return KeylineRow::k1xOr2x;
    }
    if (scale == 3.0) {
        return KeylineRow::k3x;
    }
    return patched ? KeylineRow::k1xOr2x : KeylineRow::kMagenta;
}
}  // namespace

TEST(XnuUiScaleSites24B119, ScrollEdgeKeylineTakesThe2xRowAtEveryScaleBut3)
{
    const switch_us_site *site = Named("UIKitCore scroll edge keyline of a 2x screen");
    ASSERT_NE(site, nullptr);
    ASSERT_EQ(site->edits, 2u);
    EXPECT_FALSE(site->every_scale);
    const switch_us_edit &dark = site->edit[0], &light = site->edit[1];
    for (const switch_us_edit *edit : {&dark, &light}) {
        SCOPED_TRACE(edit == &dark ? "dark" : "light");
        ASSERT_EQ(edit->length, 24u);
        ASSERT_EQ(edit->kind, SWITCH_US_FIXED);
        EXPECT_EQ(Word(edit->stock), switch_a64_fmov_d_int(0, 2));
        EXPECT_EQ(Word(edit->stock + 4), 0x1e602140u);                // fcmp d10, d0
        EXPECT_EQ(Word(edit->stock + 8) & 0xff00001fu, 0x54000000u);  // b.eq
        EXPECT_EQ(Word(edit->stock + 12), switch_a64_fmov_d_int(0, 3));
        EXPECT_EQ(Word(edit->stock + 16), 0x1e602140u);
        EXPECT_EQ(Word(edit->stock + 20) & 0xff00001fu, 0x54000001u);  // b.ne
        ASSERT_EQ(edit->at, 20u);
        ASSERT_EQ(edit->size, 4u);
        EXPECT_EQ(Word(edit->patched) & 0xff00001fu, 0x54000001u);
        // past 3.0, to where 2.0 goes
        EXPECT_EQ(BranchTarget(AddressOf(*site, *edit, 20), Word(edit->patched)),
                  BranchTarget(AddressOf(*site, *edit, 8), Word(edit->stock + 8)));
    }
    // stock dark goes on to the light ladder's 1.0 test (fmov d0, #1.0; fcmp d10, d0; b.eq), whose last b.ne is the
    // magenta fill
    EXPECT_EQ(BranchTarget(AddressOf(*site, dark, 20), Word(dark.stock + 20)), AddressOf(*site, light, 0) - 12);
    EXPECT_GT(BranchTarget(AddressOf(*site, light, 20), Word(light.stock + 20)), AddressOf(*site, light, 24));

    for (const char *name : {"1.25", "1.6"}) {
        const switch_ui_scale *scale = switch_ui_scale_named(name);
        ASSERT_NE(scale, nullptr);
        const double pixels = static_cast<double>(scale->num) / scale->den;
        EXPECT_EQ(KeylineRowFor(pixels, false), KeylineRow::kMagenta) << name;
        EXPECT_EQ(KeylineRowFor(pixels, true), KeylineRow::k1xOr2x) << name;
    }
    for (const double apple : {1.0, 2.0, 3.0}) {
        EXPECT_EQ(KeylineRowFor(apple, true), KeylineRowFor(apple, false)) << apple;
    }
}

TEST(XnuUiScaleSites24B119, TableReloadUsesEffectiveFocusAndKeepsItsResetAndDragCalls)
{
    const switch_us_site *site = Named("UIKitCore table reload focus request only when effective focus is allowed");
    ASSERT_NE(site, nullptr);
    EXPECT_TRUE(site->every_scale);
    ASSERT_EQ(site->edits, 2u);
    EXPECT_EQ(site->slot, 3u);
    EXPECT_EQ(switch_ui_scale_sites::TextSlots("../xnu-12377.121.6/osfmk/vm/vm_shared_region.c"), 8u);
    EXPECT_EQ(switch_ui_scale_sites::TextSlots("../xnu-10063.141.1/osfmk/vm/vm_shared_region.c"), 5u);
    const switch_us_edit &first = site->edit[0], &second = site->edit[1];
    EXPECT_EQ(AddressOf(*site, first, 0), 0x184c56508u);
    EXPECT_EQ(AddressOf(*site, second, 0), AddressOf(*site, first, 32));
    for (const switch_us_edit *edit : {&first, &second}) {
        EXPECT_EQ(edit->length, 32u);
        EXPECT_EQ(edit->at, 0u);
        EXPECT_EQ(edit->kind, SWITCH_US_FIXED);
    }
    ASSERT_EQ(first.size, 32u);
    ASSERT_EQ(second.size, 16u);
    EXPECT_EQ(Word(first.patched), 0xaa1303e0u);  // mov x0, x19 (table)
    EXPECT_EQ(BranchTarget(AddressOf(*site, first, 4), Word(first.patched + 4)), 0x188022d50u);
    EXPECT_EQ(Word(first.patched + 8), 0x34000060u);  // cbz w0: only the focus request is skipped
    EXPECT_EQ(BranchTarget(AddressOf(*site, first, 8), Word(first.patched + 8)), AddressOf(*site, first, 20));
    EXPECT_EQ(Word(first.patched + 12), Word(first.patched));
    EXPECT_EQ(BranchTarget(AddressOf(*site, first, 16), Word(first.patched + 16)),
              BranchTarget(AddressOf(*site, first, 4), Word(first.stock + 4)));
    EXPECT_EQ(BranchTarget(AddressOf(*site, first, 16), Word(first.patched + 16)), 0x1880e55c0u);
    EXPECT_EQ(Word(first.patched + 20), Word(first.stock + 8));
    EXPECT_EQ(Word(first.patched + 24), Word(first.stock + 12));
    EXPECT_EQ(Word(first.patched + 28), 0x694056c8u);  // ldpsw x8, x21, [x22]
    EXPECT_EQ(Word(first.stock + 16), 0xb98002c8u);    // ldrsw x8, [x22]
    EXPECT_EQ(Word(second.stock), 0xb98006c8u);        // ldrsw x8, [x22, #4]
    EXPECT_EQ(Word(second.patched), 0xf8686a60u);      // ldr x0, [x19, x8]
    EXPECT_EQ(Word(second.patched + 8), 0xf8756a60u);  // ldr x0, [x19, x21]
    EXPECT_EQ(BranchTarget(AddressOf(*site, second, 4), Word(second.patched + 4)),
              BranchTarget(AddressOf(*site, first, 28), Word(first.stock + 28)));
    EXPECT_EQ(BranchTarget(AddressOf(*site, second, 4), Word(second.patched + 4)), 0x18809cbc0u);
    EXPECT_EQ(Word(second.patched + 12), Word(second.stock + 12));
    EXPECT_EQ(BranchTarget(AddressOf(*site, second, 12), Word(second.patched + 12)), 0x188080c70u);
    // The retained drag token and the subsequent table reset still start at the stock continuation.
    EXPECT_EQ(BranchTarget(AddressOf(*site, second, 16), Word(second.stock + 16)), 0x188143850u);
    EXPECT_EQ(Word(second.stock + 20), 0xaa0003f4u);
    EXPECT_EQ(Word(second.stock + 24), 0xaa1303e0u);
    EXPECT_EQ(BranchTarget(AddressOf(*site, second, 28), Word(second.stock + 28)), 0x188053c80u);
}

TEST(XnuUiScaleSites24B119, KeyboardLayoutClassUsesSmallPadForIPadBelow730AndKeepsIPhoneCompact)
{
    const switch_us_site *site = Named("UIKitCore iPad keyboard layout class below 730 points");
    ASSERT_NE(site, nullptr);
    EXPECT_TRUE(site->every_scale);
    EXPECT_EQ(site->slot, 4u);
    ASSERT_EQ(site->edits, 2u);
    EXPECT_EQ(site->page_vmaddr, 0x184aa4000u);
    EXPECT_EQ(site->page_fileoff, 0x46a4000u);
    EXPECT_EQ(site->chunk_offset, 0u);

    const switch_us_edit &idiom_branch = site->edit[0], &width_branch = site->edit[1];
    EXPECT_EQ(idiom_branch.kind, SWITCH_US_FIXED);
    EXPECT_EQ(width_branch.kind, SWITCH_US_FIXED);
    EXPECT_EQ(AddressOf(*site, idiom_branch, 0), 0x184aa47b4u);
    EXPECT_EQ(AddressOf(*site, width_branch, 0), 0x184aa47f8u);
    ASSERT_EQ(idiom_branch.length, 16u);
    ASSERT_EQ(idiom_branch.at, 8u);
    ASSERT_EQ(idiom_branch.size, 4u);
    ASSERT_EQ(width_branch.length, 16u);
    ASSERT_EQ(width_branch.at, 12u);
    ASSERT_EQ(width_branch.size, 4u);

    // Edit 0: mov x0, x19; bl idiom; cbz x0, 0x184aa47d0; mov x0, x19 -> cbz x0, 0x184aa4784 (returns 2)
    EXPECT_EQ(Word(idiom_branch.stock), 0xaa1303e0u);
    EXPECT_EQ(Word(idiom_branch.stock + 4) >> 26, 0x25u);
    EXPECT_EQ(Word(idiom_branch.stock + 8) & 0xff00001fu, 0xb4000000u);
    EXPECT_EQ(BranchTarget(AddressOf(*site, idiom_branch, 8), Word(idiom_branch.stock + 8)), 0x184aa47d0u);
    EXPECT_EQ(Word(idiom_branch.stock + 12), 0xaa1303e0u);
    EXPECT_EQ(Word(idiom_branch.patched) & 0xff00001fu, 0xb4000000u);
    EXPECT_EQ(BranchTarget(AddressOf(*site, idiom_branch, 8), Word(idiom_branch.patched)), 0x184aa4784u);

    // Edit 1: adrp x8; ldr d0, [x8, #0xf18] (730.0); fcmp d9, d0; b.mi 0x184aa4784 -> nop (falls through to < 815 -> 4)
    EXPECT_EQ(Word(width_branch.stock + 8), 0x1e602120u);
    EXPECT_EQ(Word(width_branch.stock + 12) & 0xff00001fu, 0x54000004u);
    EXPECT_EQ(BranchTarget(AddressOf(*site, width_branch, 12), Word(width_branch.stock + 12)), 0x184aa4784u);
    EXPECT_EQ(Word(width_branch.patched), 0xd503201fu);

    auto layout_class = [](int idiom, double min_side, bool patched) -> int {
        if (idiom == 0 && patched) {
            return 2;
        }
        if (idiom != 0 && idiom != 1) {
            return 0;
        }
        if (!patched && min_side < 730.0) {
            return 2;
        }
        if (min_side < 815.0) {
            return 4;
        }
        return 8;
    };
    for (const char *name : {"1", "1.25", "1.6"}) {
        const switch_ui_scale *scale = switch_ui_scale_named(name);
        ASSERT_NE(scale, nullptr);
        const double min_side = 720.0 * scale->den / scale->num;
        EXPECT_EQ(layout_class(1, min_side, false), 2) << name;
        EXPECT_EQ(layout_class(1, min_side, true), 4) << name;
        EXPECT_EQ(layout_class(0, min_side, true), 2) << name;
    }
    EXPECT_EQ(layout_class(1, 834.0, true), layout_class(1, 834.0, false));
}

TEST(XnuUiScaleSites24B119, OnlyHardwareAndCompatibilitySitesApplyAtScaleOne)
{
    for (size_t i = 0; i < kCache.count; i++) {
        const std::string name = switch_ui_scale_sites::NameOf(kCache.sites[i]);
        const bool every_scale = name == "SpringBoardHome home screen grid 3x5" ||
                                 name == "SpringBoardHome folder prefetch budget and Today View prefetch dispatch" ||
                                 name == "SpringBoardHome Today View bounded prefetch row range" ||
                                 name == "SpringBoardHome Today View visible and prefetch grid ranges" ||
                                 name == "SpringBoardHome Today View atomic visible and prefetch update" ||
                                 name == "MobileGestalt main-screen-scale and screen class" ||
                                 name == "WidgetKit placeholder and timeline batch deadlines" ||
                                 name == "WidgetKit widget descriptor and relevance deadlines" ||
                                 name == "WidgetKit archived image limit of a 2x screen" ||
                                 name == "SampleAnalysis mach timebase of a 19.2 MHz counter" ||
                                 name == "SpringBoard iPad native canvas selection" ||
                                 name == "SpringBoard iPad native canvas eligibility" ||
                                 name == "ControlCenterUI non-singular module container scale" ||
                                 name == "ControlCenterUI defer status bar metrics until bounds are non-empty" ||
                                 name == "UIKitCore table reload focus request only when effective focus is allowed" ||
                                 name == "UIKitCore iPad keyboard layout class below 730 points" ||
                                 name == "CoreMotion motion capabilities of J181 without its motion coprocessor" ||
                                 name == "QuartzCore imageblock compute for the blur chain" ||
                                 name == "QuartzCore variable blur mips as compute" ||
                                 name == "NewsCore US storefront fallback for unsupported regions";
        EXPECT_EQ(kCache.sites[i].every_scale, every_scale) << name;
    }
}

TEST(XnuUiScaleSites24B119, SampleAnalysisKnowsTheX1Timebase)
{
    const switch_us_site *site = Named("SampleAnalysis mach timebase of a 19.2 MHz counter");
    ASSERT_NE(site, nullptr);
    ASSERT_EQ(site->edits, 2u);
    EXPECT_TRUE(site->every_scale);
    const switch_us_edit &pairs = site->edit[0], &rates = site->edit[1];
    uint32_t stock[4] = {}, patched[2] = {};
    std::memcpy(stock, pairs.stock, sizeof(stock));
    std::memcpy(patched, pairs.patched, sizeof(patched));
    EXPECT_EQ(stock[0], 1u);
    EXPECT_EQ(stock[1], 1u);
    EXPECT_EQ(static_cast<double>(stock[2]) / stock[3], 1e9 / 24e6);
    EXPECT_EQ(static_cast<double>(patched[0]) / patched[1], 1e9 / 19.2e6);
    EXPECT_EQ(Double(rates.stock), 1e-7);
    EXPECT_EQ(Double(rates.stock + 8), 24e6);
    EXPECT_EQ(Double(rates.patched), 19.2e6);
}

TEST(XnuUiScaleSites24B119, CoreUiAndSecureSlotCeilingScaleConversions)
{
    struct Case {
        const char *name;
        unsigned edit_index;
        uint64_t address;
        uint32_t stock_insn;
        uint32_t patched_insn;
    };

    const Case cases[] = {
        {"CoreUI PDF vector image row bytes and mutable asset scale", 1, 0x1bc064dd8u, 0x1e780002u, 0x1e680002u},
        {"CoreUI PDF vector image row bytes and mutable asset scale", 2, 0x1bc065138u, 0x1e790008u, 0x1e690008u},
        {"CoreUI rendition key lookup ceiling scale", 0, 0x1bc03286cu, 0x9e780108u, 0x9e680108u},
        {"CoreUI best-match image selection ceiling scale", 0, 0x1bc0f8858u, 0x9e780000u, 0x9e680000u},
        {"CoreUI icon layer stack ceiling scale", 0, 0x1bc069568u, 0x9e78001au, 0x9e68001au},
        {"UIKitCore secure slot display scale ceiling", 0, 0x1849fb44cu, 0x1e640008u, 0x1e680008u},
    };
    for (const Case &c : cases) {
        SCOPED_TRACE(c.name);
        const switch_us_site *site = Named(c.name);
        ASSERT_NE(site, nullptr);
        EXPECT_FALSE(site->every_scale);
        ASSERT_GT(site->edits, c.edit_index);
        const switch_us_edit &edit = site->edit[c.edit_index];
        EXPECT_EQ(edit.kind, SWITCH_US_FIXED);
        EXPECT_EQ(edit.size, 4u);
        EXPECT_EQ(AddressOf(*site, edit, edit.at), c.address);
        EXPECT_EQ(Word(edit.stock + edit.at), c.stock_insn);
        EXPECT_EQ(Word(edit.patched), c.patched_insn);
        // Only the FP-to-int rounding mode field (bits 20..16, rmode/opcode) changes; registers and width stay identical.
        EXPECT_EQ(c.stock_insn & 0xffe0ffffu, c.patched_insn & 0xffe0ffffu);
    }

    auto ceil_scale = [](double scale) {
        return static_cast<int>(std::ceil(scale));
    };
    EXPECT_EQ(ceil_scale(0.0), 0);
    EXPECT_EQ(ceil_scale(1.0), 1);
    EXPECT_EQ(ceil_scale(1.25), 2);
    EXPECT_EQ(ceil_scale(1.6), 2);
    EXPECT_EQ(ceil_scale(2.0), 2);
    EXPECT_EQ(ceil_scale(3.0), 3);
}

TEST(XnuUiScaleSites24B119, SpringBoardLaunchImagePrefers2xTableAtFractionalScale)
{
    const switch_us_site *site = Named("SpringBoard launch image 2x preference table at fractional scale");
    ASSERT_NE(site, nullptr);
    EXPECT_FALSE(site->every_scale);
    EXPECT_EQ(site->slot, 5u);
    ASSERT_EQ(site->edits, 2u);

    const switch_us_edit &imm = site->edit[0], &select = site->edit[1];
    EXPECT_EQ(AddressOf(*site, imm, imm.at), 0x2278a8578u);
    EXPECT_EQ(Word(imm.stock + imm.at), switch_a64_fmov_d_int(0, 2));
    EXPECT_EQ(Word(imm.patched), switch_a64_fmov_d_int(0, 1));

    EXPECT_EQ(AddressOf(*site, select, select.at), 0x2278a8594u);
    EXPECT_EQ(Word(select.stock + select.at), 0x9a8a1129u);      // csel x9, x9, x10, ne
    EXPECT_EQ(Word(select.stock + select.at + 4), 0x1e602100u);  // fcmp d8, d0
    EXPECT_EQ(Word(select.stock + select.at + 8), 0x9a89011bu);  // csel x27, x8, x9, eq
    EXPECT_EQ(Word(select.patched), 0x9a8a1108u);                // csel x8, x8, x10, ne
    EXPECT_EQ(Word(select.patched + 4), 0x1e602100u);            // fcmp d8, d0
    EXPECT_EQ(Word(select.patched + 8), 0x9a89c11bu);            // csel x27, x8, x9, gt

    auto table_for = [](double scale, bool patched) -> int {
        if (!patched) {
            const int x9 = (scale != 3.0) ? 1 : 3;
            return (scale == 2.0) ? 2 : x9;
        }
        const int x8 = (scale != 3.0) ? 2 : 3;
        return (scale > 1.0) ? x8 : 1;
    };
    EXPECT_EQ(table_for(1.25, false), 1);
    EXPECT_EQ(table_for(1.6, false), 1);
    EXPECT_EQ(table_for(1.25, true), 2);
    EXPECT_EQ(table_for(1.6, true), 2);
    for (double stock_scale : {0.0, 1.0, 2.0, 3.0}) {
        EXPECT_EQ(table_for(stock_scale, true), table_for(stock_scale, false)) << stock_scale;
    }
}

// Core Animation's compute paths over imageblocks. Its Metal context answers ContextProperty 0x29 from bit 3 of its
// feature word (-supportsFamily: MTLGPUFamilyApple4; the case at 0x1843438b4 is that property's alone in 24B119's jump
// table at 0x1843438ec), and the variable blur's mip levels test the bit themselves beside their own switch.
TEST(XnuUiScaleSites24B119, CoreAnimationTakesItsImageblockComputePathsUnderItsOwnSwitches)
{
    const switch_us_site *property = Named("QuartzCore imageblock compute for the blur chain");
    const switch_us_site *mips = Named("QuartzCore variable blur mips as compute");
    ASSERT_NE(property, nullptr);
    ASSERT_NE(mips, nullptr);
    EXPECT_TRUE(property->every_scale);
    EXPECT_TRUE(mips->every_scale);
    EXPECT_EQ(property->slot, 6u);
    EXPECT_EQ(mips->slot, 7u);

    ASSERT_EQ(property->edits, 1u);
    const switch_us_edit &answer = property->edit[0];
    EXPECT_EQ(answer.kind, SWITCH_US_FIXED);
    EXPECT_EQ(AddressOf(*property, answer, 0), 0x1843438b4u);
    ASSERT_EQ(answer.length, 12u);
    EXPECT_EQ(Word(answer.stock), 0xb94e2d08u);      // ldr w8, [x8, #0xe2c]: the feature word
    EXPECT_EQ(Word(answer.stock + 4), 0x53030d00u);  // ubfx w0, w8, #3, #1: its Apple4 bit
    EXPECT_EQ(Word(answer.stock + 8), 0xd65f03c0u);  // ret
    ASSERT_EQ(answer.at, 4u);
    ASSERT_EQ(answer.size, 4u);
    const uint32_t yes = Word(answer.patched);
    EXPECT_EQ(yes & 0xffe0001fu, 0x52800000u) << "movz w0";
    EXPECT_EQ((yes >> 5) & 0xffffu, 1u);

    ASSERT_EQ(mips->edits, 1u);
    const switch_us_edit &level = mips->edit[0];
    EXPECT_EQ(level.kind, SWITCH_US_FIXED);
    EXPECT_EQ(AddressOf(*mips, level, 0), 0x1845da8b4u);
    ASSERT_EQ(level.length, 20u);
    EXPECT_EQ(Word(level.stock), 0x395ad929u);      // ldrb w9, [x9, #0x6b6]: CA_DISABLE_COMPUTE_DOWNSAMPLE_BLUR
    EXPECT_EQ(Word(level.stock + 4), 0x5200012au);  // eor w10, w9, #0x1
    EXPECT_EQ(Word(level.stock + 8), 0xb94e2e69u);  // ldr w9, [x19, #0xe2c]: the feature word
    EXPECT_EQ(Word(level.stock + 16) & 0xff00001fu, 0x54000000u) << "b.eq";
    EXPECT_EQ(BranchTarget(AddressOf(*mips, level, 16), Word(level.stock + 16)), 0x1845db598u);
    ASSERT_EQ(level.at, 12u);
    ASSERT_EQ(level.size, 4u);

    // ands wzr, w10, <w9 or w10>, <shift> #<amount>, then b.eq: whether a level is rendered, not dispatched
    auto rendered = [](uint32_t tst, bool disabled, uint32_t features) {
        EXPECT_EQ(tst & 0xff2003ffu, 0x6a00015fu) << "tst w10, a shifted register";
        const uint32_t w10 = disabled ? 0u : 1u, rm = (tst >> 16) & 0x1f, amount = (tst >> 10) & 0x3f;
        EXPECT_TRUE(rm == 9 || rm == 10);
        const uint32_t value = rm == 9 ? features : w10;
        const uint32_t operand = ((tst >> 22) & 3) == 1 ? value >> amount : value << amount;
        return (w10 & operand) == 0;
    };
    const uint32_t shipped = Word(level.stock + 12), patched = Word(level.patched);
    const uint32_t apple3 = 0x7u, apple4 = 0xfu;
    EXPECT_TRUE(rendered(shipped, false, apple3));
    EXPECT_FALSE(rendered(shipped, false, apple4));
    EXPECT_TRUE(rendered(shipped, true, apple4));
    for (uint32_t features : {apple3, apple4}) {
        EXPECT_FALSE(rendered(patched, false, features)) << features;
        EXPECT_TRUE(rendered(patched, true, features)) << features << ": Apple's switch still turns the path off";
    }

    // The image's cache is translated offline (translate/arm64e), and the kernel compares the translated page: every
    // instruction the two sites must find is one the translation leaves as Apple wrote it, and so is each one written
    for (const switch_us_site *site : {property, mips}) {
        const switch_us_edit &edit = site->edit[0];
        for (unsigned at = 0; at < edit.length; at += 4)
            EXPECT_EQ(a64x_classify(Word(edit.stock + at)), A64X_OK) << site->applied << " + " << at;
        EXPECT_EQ(a64x_classify(Word(edit.patched)), A64X_OK) << site->applied;
    }
}
