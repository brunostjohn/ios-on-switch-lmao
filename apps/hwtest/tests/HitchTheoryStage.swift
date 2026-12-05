import Foundation
import HWTestCommon
import HWTestCore
import HWTestKit
import HWTestShared
import IOSurface
import QuartzCore
import UIKit

enum HitchTheoryTests {
    static let all: [any HWTest] = [
        HitchTheoryVMMadviseChurnTest(),
        HitchTheoryViewMaterialBurstTest(),
        HitchTheorySurfaceSizeChurnTest(),
        HitchTheoryStorageIOScrollTest(),
        HitchTheoryDeadlineRecoveryTest(),
    ]
}

enum HitchTheory {
    static let period = 1.0 / 60.0
    static let hitchThresholdMs = 25.0

    static var usesGlass: Bool {
        if #available(iOS 26.0, *) { return true }
        return false
    }

    static func materialEffect() -> UIVisualEffect {
        if #available(iOS 26.0, *) { return UIGlassEffect(style: .regular) }
        return UIBlurEffect(style: .systemThinMaterial)
    }

    @MainActor
    static func screenBounds(for view: UIView) -> CGRect {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        return view.window?.windowScene?.screen.bounds ?? scene?.screen.bounds ?? view.bounds
    }

    @MainActor
    static func makeDisplayLink(target: Any, selector: Selector) -> CADisplayLink {
        let link = CADisplayLink(target: target, selector: selector)
        link.preferredFrameRateRange = CAFrameRateRange(minimum: 60, maximum: 60, preferred: 60)
        link.add(to: .main, forMode: .common)
        return link
    }

    static func intervalsMs(from times: [Double]) -> [Double] {
        let sorted = times.filter { $0 > 0 }.sorted()
        return zip(sorted.dropFirst(), sorted).map { ($0 - $1) * 1000 }
    }

    static func launchWorker(_ group: DispatchGroup, qos: QualityOfService, _ body: @escaping () -> Void) {
        group.enter()
        let thread = Thread {
            body()
            group.leave()
        }
        thread.qualityOfService = qos
        thread.start()
    }

    static func recordDistribution(_ metrics: inout Metrics, prefix: String, values: [Double]) {
        metrics.set(prefix + "p50_ms", Stats.percentile(values, 0.5), digits: 2)
        metrics.set(prefix + "p99_ms", Stats.percentile(values, 0.99), digits: 2)
        metrics.set(prefix + "max_ms", values.max() ?? 0, digits: 2)
    }

    static func recordPrimaryWindow(_ metrics: inout Metrics, window: HitchTheoryWindow) {
        metrics.set("frames", window.presentMs.count)
        metrics.set("p50_ms", Stats.percentile(window.presentMs, 0.5), digits: 2)
        metrics.set("p99_ms", Stats.percentile(window.presentMs, 0.99), digits: 2)
        metrics.set("max_ms", window.presentMs.max() ?? 0, digits: 2)
        metrics.set("fps_1pct", window.fps1Pct, digits: 1)
        metrics.set("hitches", window.presentHitches)
        metrics.set("present_p99_ms", Stats.percentile(window.presentMs, 0.99), digits: 2)
        metrics.set("present_max_ms", window.presentMs.max() ?? 0, digits: 2)
        metrics.set("present_hist", window.presentPacing.histogramText)
        metrics.set("link_p99_ms", Stats.percentile(window.linkMs, 0.99), digits: 2)
        metrics.set("link_max_ms", window.linkMs.max() ?? 0, digits: 2)
        metrics.set("link_hitches", window.linkHitches)
        metrics.set("late", window.lateCallbacks)
    }

    static func recordBaseline(_ metrics: inout Metrics, window: HitchTheoryWindow) {
        metrics.set("base_frames", window.presentMs.count)
        metrics.set("base_present_p99_ms", Stats.percentile(window.presentMs, 0.99), digits: 2)
        metrics.set("base_present_max_ms", window.presentMs.max() ?? 0, digits: 2)
        metrics.set("base_hitches", window.presentHitches)
    }

    static func overlapCount(
        presentedTimes: [Double],
        thresholdMs: Double,
        events: [(start: Double, end: Double)]
    ) -> Int {
        let sorted = presentedTimes.filter { $0 > 0 }.sorted()
        guard sorted.count > 1, !events.isEmpty else { return 0 }
        var count = 0
        for (prev, curr) in zip(sorted, sorted.dropFirst()) {
            guard (curr - prev) * 1000 > thresholdMs else { continue }
            if events.contains(where: { $0.start <= curr && $0.end >= prev }) { count += 1 }
        }
        return count
    }
}

struct HitchTheoryWindow {
    let presentedTimes: [Double]
    let presentMs: [Double]
    let linkMs: [Double]
    let presentPacing: Pacing
    let linkPacing: Pacing
    let presentHitches: Int
    let linkHitches: Int
    let lateCallbacks: Int
    let fps1Pct: Double
    let lateFrames: LateFrames

    init(presentedTimes: [Double], linkTimes: [Double], lateCallbacks: Int) {
        let sortedPresent = presentedTimes.filter { $0 > 0 }.sorted()
        let sortedLink = linkTimes.filter { $0 > 0 }.sorted()
        self.presentedTimes = sortedPresent
        presentPacing = Pacing(times: sortedPresent, period: HitchTheory.period)
        linkPacing = Pacing(times: sortedLink, period: HitchTheory.period)
        presentMs = presentPacing.intervals
        linkMs = linkPacing.intervals
        presentHitches = presentMs.filter { $0 > HitchTheory.hitchThresholdMs }.count
        linkHitches = linkMs.filter { $0 > HitchTheory.hitchThresholdMs }.count
        self.lateCallbacks = lateCallbacks
        fps1Pct = Stats.onePercentLowFPS(intervalsMs: presentMs)
        lateFrames = LateFrames(presented: sortedPresent, period: HitchTheory.period)
    }
}

struct HitchTheoryTickSample {
    let time: Double
    let late: Bool
}

@MainActor
final class HitchTheoryScrollStage: NSObject {
    enum Layout {
        case list
        case backdropWithPreview
    }

    private let stage: UIView
    private let stripes: UIView
    private let table: UITableView?
    private let previewLayer: CALayer?
    private let probe: FrameProbe
    private var link: CADisplayLink?
    private var ticks: [HitchTheoryTickSample] = []
    private var frame = 0
    var onTick: ((Int) -> Void)?

    init(_ stage: UIView, layout: Layout) {
        self.stage = stage
        let screen = HitchTheory.screenBounds(for: stage)
        stripes = BackdropStripes(frame: screen.insetBy(dx: -64, dy: 0))
        stage.addSubview(stripes)
        switch layout {
        case .list:
            let list = SettingsList.make(screen)
            list.backgroundColor = .clear
            stage.addSubview(list)
            table = list
            previewLayer = nil
        case .backdropWithPreview:
            table = nil
            let glass = UIVisualEffectView(effect: HitchTheory.materialEffect())
            glass.frame = CGRect(x: 24, y: 24, width: screen.width - 48, height: screen.height - 48)
            glass.layer.cornerRadius = 24
            glass.clipsToBounds = true
            stage.addSubview(glass)
            let layer = CALayer()
            layer.frame = CGRect(
                x: 24, y: 24, width: glass.bounds.width - 48, height: glass.bounds.height - 48
            )
            layer.cornerRadius = 16
            layer.masksToBounds = true
            layer.contentsGravity = .resizeAspect
            glass.contentView.layer.addSublayer(layer)
            previewLayer = layer
        }
        probe = FrameProbe(frame: CGRect(x: screen.width - 58, y: 10, width: 48, height: 48))
        stage.layer.addSublayer(probe.layer)
        super.init()
    }

    func start() {
        probe.start()
        link = HitchTheory.makeDisplayLink(target: self, selector: #selector(tick))
    }

    func stop() async {
        onTick = nil
        link?.invalidate()
        link = nil
        previewLayer?.contents = nil
        await probe.stop()
    }

    func addChurnLayer(_ layer: CALayer) {
        stage.layer.addSublayer(layer)
        stage.layer.addSublayer(probe.layer)
    }

    func setPreviewSurface(_ surface: IOSurface) {
        previewLayer?.contents = surface
    }

    func window(from start: Double, to end: Double) -> HitchTheoryWindow {
        let shown = probe.presented(from: start, to: end)
        let inWindow = ticks.filter { $0.time >= start && $0.time <= end }
        return HitchTheoryWindow(
            presentedTimes: shown,
            linkTimes: inWindow.map(\.time),
            lateCallbacks: inWindow.filter(\.late).count
        )
    }

    @objc private func tick(_ link: CADisplayLink) {
        frame += 1
        let now = CACurrentMediaTime()
        ticks.append(HitchTheoryTickSample(time: now, late: now > link.targetTimestamp))
        stripes.transform = CGAffineTransform(translationX: CGFloat(frame % 32) * 2 - 32, y: 0)
        if let table {
            let maxY = max(240, table.contentSize.height - table.bounds.height)
            let wave = (1 - cos(CGFloat(frame) / 60 * .pi)) * 0.5
            table.contentOffset = CGPoint(x: 0, y: wave * maxY)
        }
        onTick?(frame)
    }
}
