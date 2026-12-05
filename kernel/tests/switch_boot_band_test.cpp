#include <gmock/gmock.h>
#include <gtest/gtest.h>

#include <map>
#include <string>
#include <vector>

#include "bazel/testing/source_text.h"

using switch_ios::test::Between;
using switch_ios::test::Body;
using switch_ios::test::SourceText;
using testing::Contains;
using testing::HasSubstr;
using testing::Not;

namespace {
constexpr const char *kTrees[] = {
    "../xnu-10063.141.1/osfmk/kern/switch_boot_band.c",
    "../xnu-12377.121.6/osfmk/kern/switch_boot_band.c",
};

std::map<std::string, std::string> BandRules(const std::string &path)
{
    const std::string source = SourceText(path);
    const std::string block = Between(source, "static const struct band_rule band_names[] = {", "};");
    std::map<std::string, std::string> rules;
    size_t pos = 0;
    while ((pos = block.find('{', pos)) != std::string::npos) {
        const size_t q1 = block.find('"', pos);
        const size_t q2 = q1 == std::string::npos ? std::string::npos : block.find('"', q1 + 1);
        const size_t comma = q2 == std::string::npos ? std::string::npos : block.find(',', q2 + 1);
        const size_t close = comma == std::string::npos ? std::string::npos : block.find('}', comma + 1);
        if (close == std::string::npos) {
            ADD_FAILURE() << "malformed entry in band_names of " << path;
            break;
        }
        const std::string name = block.substr(q1 + 1, q2 - q1 - 1);
        std::string wave = block.substr(comma + 1, close - comma - 1);
        wave.erase(0, wave.find_first_not_of(" \t\r\n"));
        wave.erase(wave.find_last_not_of(" \t\r\n") + 1);
        EXPECT_TRUE(rules.emplace(name, wave).second) << "duplicate band_names entry " << name << " in " << path;
        pos = close + 1;
    }
    return rules;
}

std::vector<std::string> BandNames(const std::string &path)
{
    std::vector<std::string> names;
    for (const auto &[name, wave] : BandRules(path)) {
        (void)wave;
        names.push_back(name);
    }
    return names;
}
}  // namespace

// SpringBoard's main thread blocks synchronously on CHSChronoServicesConnection during boot; clamping chronod to
// background CPU priority starves priority inheritance until watchdogd kills SpringBoard at 60 s.
TEST(SwitchBootBand, NeverThrottlesSpringBoardBootDependencies)
{
    for (const char *tree : kTrees) {
        SCOPED_TRACE(tree);
        const std::vector<std::string> names = BandNames(tree);
        ASSERT_FALSE(names.empty());
        EXPECT_THAT(names, Not(Contains("chronod")));
        EXPECT_THAT(names, Not(Contains("SpringBoard")));
        EXPECT_THAT(names, Not(Contains("backboardd")));
        EXPECT_THAT(names, Contains("mobileassetd"));
        EXPECT_THAT(names, Contains("analyticsd"));
    }
}

TEST(SwitchBootBand, KeepsAsyncBootstrapTasksInWave0OnXnu12377AndNeverClampsWidgets)
{
    const auto rules_27 = BandRules("../xnu-12377.121.6/osfmk/kern/switch_boot_band.c");
    ASSERT_TRUE(rules_27.contains("switch-bootstrap"));
    ASSERT_TRUE(rules_27.contains("dpkg"));
    EXPECT_EQ(rules_27.at("switch-bootstrap"), "BAND_WAVE0");
    EXPECT_EQ(rules_27.at("dpkg"), "BAND_WAVE0");

    const auto rules_17 = BandRules("../xnu-10063.141.1/osfmk/kern/switch_boot_band.c");
    EXPECT_FALSE(rules_17.contains("switch-bootstrap"));
    EXPECT_FALSE(rules_17.contains("dpkg"));

    for (const char *tree : kTrees) {
        SCOPED_TRACE(tree);
        const std::string classify = Body(SourceText(tree), "\nswitch_boot_band_classify(const char *path)");
        ASSERT_FALSE(classify.empty());
        EXPECT_THAT(classify, Not(HasSubstr(".appex/")));
        EXPECT_THAT(classify, Not(HasSubstr("BAND_WIDGET")));
    }
}

TEST(SwitchBootBand, ClassifiesDaemonsIntoStaggeredReleaseWaves)
{
    const std::vector<std::string> wave1 = {
        "geod",
        "com.apple.MapKit.SnapshotService",
        "homed",
        "healthd",
        "remindd",
        "routined",
        "appstored",
        "amsaccountsd",
        "amsengagementd",
        "itunesstored",
        "storekitd",
        "itunescloudd",
        "SafariBookmarksSyncAgent",
        "webbookmarksd",
        "gamed",
        "tipsd",
        "linkd",
    };
    const std::vector<std::string> wave2 = {
        "mobileassetd",
        "axassetsd",
        "languageassetd",
        "biomed",
        "cloudd",
        "searchd",
        "spotlightknowledged",
        "modelcatalogd",
        "generativeexperiencesd",
        "duetexpertd",
        "contextstored",
        "siriknowledged",
        "siriinferenced",
        "siriactionsd",
        "suggestd",
        "knowledgeconstructiond",
        "mlhostd",
        "triald",
        "analyticsd",
        "PerfPowerServices",
        "parsecd",
        "searchpartyd",
        "managedappdistributiond",
        "remotemanagementd",
        "AppPredictionIntentsHelperService",
        "ReportCrash",
        "OTAUpdate",
    };

    for (const char *tree : kTrees) {
        SCOPED_TRACE(tree);
        const auto rules = BandRules(tree);
        for (const std::string &name : wave1) {
            ASSERT_TRUE(rules.contains(name)) << name;
            EXPECT_EQ(rules.at(name), "BAND_WAVE1") << name;
        }
        for (const std::string &name : wave2) {
            ASSERT_TRUE(rules.contains(name)) << name;
            EXPECT_EQ(rules.at(name), "BAND_WAVE2") << name;
        }
    }
}

TEST(SwitchBootBand, StaggersWaveReleaseAfterClosingBandImmediately)
{
    for (const char *tree : kTrees) {
        SCOPED_TRACE(tree);
        const std::string source = SourceText(tree);
        EXPECT_THAT(source, HasSubstr("#define BAND_WAVE1_NS   5000000000ull"));
        EXPECT_THAT(source, HasSubstr("#define BAND_WAVE2_NS   12000000000ull"));

        const std::string lift = Body(source, "\nswitch_boot_band_lift(const char *why)");
        ASSERT_FALSE(lift.empty());
        const size_t closed = lift.find("os_atomic_store(&band_closed, true, relaxed);");
        const size_t wave0 = lift.find("band_release_waves(0, 0)");
        const size_t next_wave = lift.find("next = band_next_wave(1);");
        const size_t schedule = lift.find("band_schedule_wave(next);");
        const size_t fallback = lift.find("band_release_waves(next, BAND_WAVES - 1);");
        ASSERT_NE(closed, std::string::npos);
        ASSERT_NE(wave0, std::string::npos);
        ASSERT_NE(next_wave, std::string::npos);
        ASSERT_NE(schedule, std::string::npos);
        ASSERT_NE(fallback, std::string::npos);
        EXPECT_LT(closed, wave0);
        EXPECT_LT(wave0, next_wave);
        EXPECT_LT(next_wave, schedule);

        const std::string fire = Body(source, "band_wave_fire(");
        ASSERT_FALSE(fire.empty());
        EXPECT_THAT(fire, HasSubstr("band_release_waves(wave, wave)"));
        EXPECT_THAT(fire, HasSubstr("band_next_wave((uint8_t)(wave + 1))"));
        EXPECT_THAT(fire, HasSubstr("band_schedule_wave(next)"));

        const std::string wave_map = Body(source, "band_wave_for(int band_class)");
        ASSERT_FALSE(wave_map.empty());
        EXPECT_THAT(wave_map, HasSubstr("case BAND_WAVE0:"));
        EXPECT_THAT(wave_map, HasSubstr("case BAND_WAVE1:"));
    }
}
