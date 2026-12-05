import Foundation
import HWTestCommon
import HWTestCore
import HWTestKit
import HWTestShared
import QuartzCore
import UIKit

struct HitchTheoryViewMaterialBurstTest: HWTest {
    let id = "hitch.theory.view_material_burst"
    let name = "Hitch theory B: isolated plain views vs SF Symbols vs material burst and flush"
    let subsystem = Subsystem.compositor
    var timeout: TimeInterval { 45 }

    static let roundsPerArm = 5

    func run(_ context: TestContext) async throws -> Outcome {
        let stage = await context.onStage(fullScreen: true) { ViewMaterialBurstStage($0) }
        await MainActor.run { stage.start() }
        try await Task.sleep(nanoseconds: 300_000_000)

        var reports: [BurstArmKind: BurstArmSummary] = [:]
        for kind in BurstArmKind.allCases {
            reports[kind] = try await runArm(kind, on: stage)
        }
        await stage.stop()
        await context.clearStage()
        return Self.judge(reports)
    }

    private func runArm(_ kind: BurstArmKind, on stage: ViewMaterialBurstStage) async throws -> BurstArmSummary {
        var buildMs: [Double] = [], flushMs: [Double] = []
        var presentDelayMs: [Double] = [], openTotalMs: [Double] = []
        var presentIntervals: [Double] = [], linkIntervals: [Double] = []
        var presentedCount = 0

        for _ in 0 ..< Self.roundsPerArm {
            let stamp = await MainActor.run { stage.showBurst(kind) }
            try await Task.sleep(nanoseconds: 320_000_000)
            await MainActor.run { stage.hideBurst() }
            try await Task.sleep(nanoseconds: 240_000_000)
            let roundEnd = CACurrentMediaTime()
            let (firstShown, intervals) = await MainActor.run { () -> (Double, (present: [Double], link: [Double])) in
                stage.forceClearOverlay()
                return (stage.firstPresented(after: stamp.commit), stage.intervals(from: stamp.trigger, to: roundEnd))
            }
            buildMs.append((stamp.built - stamp.trigger) * 1000)
            flushMs.append((stamp.commit - stamp.built) * 1000)
            if firstShown > 0 {
                presentedCount += 1
                presentDelayMs.append((firstShown - stamp.commit) * 1000)
                openTotalMs.append((firstShown - stamp.trigger) * 1000)
            }
            presentIntervals += intervals.present
            linkIntervals += intervals.link
            try await Task.sleep(nanoseconds: 100_000_000)
        }
        return BurstArmSummary(
            kind: kind,
            roundsPresented: presentedCount,
            buildMs: buildMs,
            flushMs: flushMs,
            presentDelayMs: presentDelayMs,
            openTotalMs: openTotalMs,
            presentIntervalsMs: presentIntervals,
            linkIntervalsMs: linkIntervals
        )
    }

    static func judge(_ reports: [BurstArmKind: BurstArmSummary]) -> Outcome {
        let plain = reports[.plain]!, symbols = reports[.symbols]!
        let material = reports[.material]!, full = reports[.full]!
        let allPresent = BurstArmKind.allCases.flatMap { reports[$0]?.presentIntervalsMs ?? [] }
        let allLink = BurstArmKind.allCases.flatMap { reports[$0]?.linkIntervalsMs ?? [] }
        let warmFlush = Array(material.flushMs.dropFirst()) + Array(full.flushMs.dropFirst())
        let fullWarmOpen = Array(full.openTotalMs.dropFirst())

        let presentP99 = Stats.percentile(allPresent, 0.99)
        let presentMax = allPresent.max() ?? 0
        let fps1Pct = Stats.onePercentLowFPS(intervalsMs: allPresent)
        let hitches = allPresent.filter { $0 > HitchTheory.hitchThresholdMs }.count
        let fullWarmMax = fullWarmOpen.max() ?? 0
        let totalPresented = BurstArmKind.allCases.reduce(0) { $0 + (reports[$1]?.roundsPresented ?? 0) }

        var metrics = Metrics()
        metrics.set("material", HitchTheory.usesGlass ? "glass" : "blur")
        Self.recordArm(&metrics, prefix: "plain_", summary: plain)
        Self.recordArm(&metrics, prefix: "symbols_", summary: symbols)
        Self.recordArm(&metrics, prefix: "material_", summary: material)
        metrics.set("plain_flush_p50_ms", Stats.percentile(Array(plain.flushMs.dropFirst()), 0.5), digits: 2)
        metrics.set("symbols_flush_p50_ms", Stats.percentile(Array(symbols.flushMs.dropFirst()), 0.5), digits: 2)
        metrics.set("flush_p50_ms", Stats.percentile(warmFlush, 0.5), digits: 2)
        metrics.set("flush_max_ms", warmFlush.max() ?? 0, digits: 2)
        metrics.set("full_build_p50_ms", Stats.percentile(Array(full.buildMs.dropFirst()), 0.5), digits: 2)
        metrics.set("full_present_p50_ms", Stats.percentile(Array(full.presentDelayMs.dropFirst()), 0.5), digits: 1)
        metrics.set("full_open_cold_ms", full.openTotalMs.first ?? 0, digits: 1)
        metrics.set("full_open_p50_ms", Stats.percentile(fullWarmOpen, 0.5), digits: 1)
        metrics.set("full_open_max_ms", fullWarmMax, digits: 1)
        metrics.set("full_hitches", full.presentIntervalsMs.filter { $0 > HitchTheory.hitchThresholdMs }.count)
        metrics.set("frames", allPresent.count)
        metrics.set("p50_ms", Stats.percentile(allPresent, 0.5), digits: 2)
        metrics.set("p99_ms", presentP99, digits: 2)
        metrics.set("max_ms", presentMax, digits: 2)
        metrics.set("present_p99_ms", presentP99, digits: 2)
        metrics.set("present_max_ms", presentMax, digits: 2)
        metrics.set("fps_1pct", fps1Pct, digits: 1)
        metrics.set("hitches", hitches)
        metrics.set("link_max_ms", allLink.max() ?? 0, digits: 2)

        let expectedRounds = BurstArmKind.allCases.count * roundsPerArm
        return .judged(
            [
                ("all \(expectedRounds) burst rounds presented (\(totalPresented))", totalPresented == expectedRounds),
                ("captured >= 120 frames (\(allPresent.count))", allPresent.count >= 120),
                ("warm full burst open max < 250 ms (\(String(format: "%.1f", fullWarmMax)) ms)", fullWarmMax < 250),
                ("present p99 < 50 ms (\(String(format: "%.1f", presentP99)) ms)", presentP99 < 50),
                ("present max < 150 ms (\(String(format: "%.1f", presentMax)) ms)", presentMax < 150),
                ("1%-low fps >= 20 (\(String(format: "%.1f", fps1Pct)))", fps1Pct >= 20),
            ],
            metrics
        )
    }

    private static func recordArm(_ metrics: inout Metrics, prefix: String, summary: BurstArmSummary) {
        let warmBuild = Array(summary.buildMs.dropFirst())
        let warmOpen = Array(summary.openTotalMs.dropFirst())
        metrics.set(prefix + "cold_ms", summary.buildMs.first ?? 0, digits: 2)
        metrics.set(prefix + "p50_ms", Stats.percentile(warmBuild, 0.5), digits: 2)
        metrics.set(prefix + "open_p50_ms", Stats.percentile(warmOpen, 0.5), digits: 1)
        metrics.set(prefix + "hitches", summary.presentIntervalsMs.filter { $0 > HitchTheory.hitchThresholdMs }.count)
    }
}

enum BurstArmKind: String, CaseIterable {
    case plain
    case symbols
    case material
    case full
}

struct BurstCommitStamp {
    let trigger: Double
    let built: Double
    let commit: Double
}

struct BurstArmSummary {
    let kind: BurstArmKind
    let roundsPresented: Int
    let buildMs: [Double]
    let flushMs: [Double]
    let presentDelayMs: [Double]
    let openTotalMs: [Double]
    let presentIntervalsMs: [Double]
    let linkIntervalsMs: [Double]
}

@MainActor
private final class ViewMaterialBurstStage: NSObject {
    private static let tiles: [(String, String, UIColor)] = [
        ("Wi-Fi", "wifi", .systemBlue),
        ("Bluetooth", "dot.radiowaves.left.and.right", .systemBlue),
        ("AirDrop", "airplayaudio", .systemCyan),
        ("Focus", "moon.fill", .systemIndigo),
        ("Brightness", "sun.max.fill", .systemYellow),
        ("Volume", "speaker.wave.3.fill", .systemPink),
        ("Timer", "timer", .systemOrange),
        ("Camera", "camera.fill", .systemTeal),
    ]

    private let stage: UIView
    private let stripes: UIView
    private let probe: FrameProbe
    private var overlay: UIView?
    private var link: CADisplayLink?
    private var ticks: [Double] = []
    private var frame = 0

    init(_ stage: UIView) {
        self.stage = stage
        let screen = HitchTheory.screenBounds(for: stage)
        stripes = BackdropStripes(frame: screen.insetBy(dx: -64, dy: 0))
        stage.addSubview(stripes)
        probe = FrameProbe(frame: CGRect(x: screen.width - 58, y: 10, width: 48, height: 48))
        stage.layer.addSublayer(probe.layer)
        super.init()
    }

    func start() {
        probe.start()
        link = HitchTheory.makeDisplayLink(target: self, selector: #selector(tick))
    }

    func stop() async {
        link?.invalidate()
        link = nil
        overlay?.removeFromSuperview()
        overlay = nil
        await probe.stop()
    }

    func showBurst(_ kind: BurstArmKind) -> BurstCommitStamp {
        overlay?.removeFromSuperview()
        let trigger = CACurrentMediaTime()
        let screen = HitchTheory.screenBounds(for: stage)
        let container = UIView(frame: screen)
        let cols = 4, rows = 2
        let margin: CGFloat = 32, gap: CGFloat = 16
        let tileW = (screen.width - margin * 2 - gap * CGFloat(cols - 1)) / CGFloat(cols)
        let tileH = min(140, (screen.height - margin * 2 - gap) / CGFloat(rows))
        let startY = (screen.height - (tileH * CGFloat(rows) + gap)) / 2

        for (index, item) in Self.tiles.enumerated() {
            let rect = CGRect(
                x: margin + CGFloat(index % cols) * (tileW + gap),
                y: startY + CGFloat(index / cols) * (tileH + gap),
                width: tileW,
                height: tileH
            )
            container.addSubview(Self.makeTile(item, frame: rect, kind: kind))
        }
        container.alpha = 0
        container.transform = CGAffineTransform(translationX: 0, y: -28).scaledBy(x: 0.94, y: 0.94)
        stage.addSubview(container)
        stage.layer.addSublayer(probe.layer)
        overlay = container
        UIView.animate(withDuration: 0.24, delay: 0, options: [.curveEaseOut]) {
            container.alpha = 1
            container.transform = .identity
        }
        let built = CACurrentMediaTime()
        CATransaction.flush()
        return BurstCommitStamp(trigger: trigger, built: built, commit: CACurrentMediaTime())
    }

    func hideBurst() {
        guard let current = overlay else { return }
        overlay = nil
        UIView.animate(
            withDuration: 0.16,
            delay: 0,
            options: [.curveEaseIn],
            animations: {
                current.alpha = 0
                current.transform = CGAffineTransform(translationX: 0, y: -20).scaledBy(x: 0.96, y: 0.96)
            },
            completion: { _ in current.removeFromSuperview() }
        )
        CATransaction.flush()
    }

    func forceClearOverlay() {
        overlay?.removeFromSuperview()
        overlay = nil
    }

    func firstPresented(after time: Double) -> Double {
        probe.all.first { $0.committed >= time && $0.presented > 0 }?.presented ?? 0
    }

    func intervals(from start: Double, to end: Double) -> (present: [Double], link: [Double]) {
        let shown = HitchTheory.intervalsMs(from: probe.presented(from: start, to: end))
        let links = HitchTheory.intervalsMs(from: ticks.filter { $0 >= start && $0 <= end })
        return (shown, links)
    }

    private static func makeTile(
        _ item: (String, String, UIColor), frame: CGRect, kind: BurstArmKind
    ) -> UIView {
        let useMaterial = kind == .material || kind == .full
        let useSymbols = kind == .symbols || kind == .full
        let tile: UIView
        let contentHost: UIView
        if useMaterial {
            let effectView = UIVisualEffectView(effect: HitchTheory.materialEffect())
            effectView.frame = frame
            tile = effectView
            contentHost = effectView.contentView
        } else {
            let plain = UIView(frame: frame)
            plain.backgroundColor = UIColor(white: 0.18, alpha: 0.88)
            tile = plain
            contentHost = plain
        }
        tile.layer.cornerRadius = 22
        tile.clipsToBounds = true

        if useSymbols {
            let icon = UIImageView(image: UIImage(systemName: item.1))
            icon.tintColor = item.2
            icon.frame = CGRect(x: 16, y: 16, width: 28, height: 28)
            icon.contentMode = .scaleAspectFit
            contentHost.addSubview(icon)
        } else {
            let badge = UIView(frame: CGRect(x: 16, y: 16, width: 28, height: 28))
            badge.backgroundColor = item.2
            badge.layer.cornerRadius = 14
            contentHost.addSubview(badge)
        }

        let title = UILabel(frame: CGRect(x: 16, y: frame.height - 38, width: frame.width - 32, height: 24))
        title.text = item.0
        title.font = .systemFont(ofSize: 15, weight: .semibold)
        title.textColor = .white
        contentHost.addSubview(title)
        return tile
    }

    @objc private func tick(_ link: CADisplayLink) {
        frame += 1
        ticks.append(CACurrentMediaTime())
        stripes.transform = CGAffineTransform(translationX: CGFloat(frame % 32) * 2 - 32, y: 0)
    }
}
