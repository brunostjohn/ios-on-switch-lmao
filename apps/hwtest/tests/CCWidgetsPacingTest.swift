import CoreVideo
import Foundation
import HWTestCommon
import HWTestCore
import HWTestGPU
import HWTestKit
import HWTestShared
import IOSurface
import Metal
import QuartzCore
import UIKit

struct CCWidgetsPacingTest: HWTest {
    let id = "ui.cc_widgets_pacing"
    let name = "Control-Center-style multi-glass reveal and live widget grid scroll pacing"
    let subsystem = Subsystem.compositor
    var timeout: TimeInterval { 30 }

    static let revealRounds = 5, widgetCount = 8, gridSeconds = 3.0, hitchThresholdMs = 25.0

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
    static func makeLink(target: Any, selector: Selector) -> CADisplayLink {
        let link = CADisplayLink(target: target, selector: selector)
        link.preferredFrameRateRange = CAFrameRateRange(minimum: 60, maximum: 60, preferred: 60)
        link.add(to: .main, forMode: .common)
        return link
    }

    func run(_ context: TestContext) async throws -> Outcome {
        let reveal = try await runRevealPart(context)
        let grid = try await runWidgetGridPart(context)
        await context.clearStage()
        return Self.judge(
            openMs: reveal.openMs, openBuildMs: reveal.buildMs, openFlushMs: reveal.flushMs,
            openPresentMs: reveal.presentMs, revealMs: reveal.intervalsMs, gridMs: grid.presentMs, linkMs: grid.linkMs
        )
    }

    private func runRevealPart(
        _ context: TestContext
    ) async throws -> (
        openMs: [Double], buildMs: [Double], flushMs: [Double], presentMs: [Double], intervalsMs: [Double]
    ) {
        let stage = await context.onStage(fullScreen: true) { CCRevealStage($0) }
        await MainActor.run { stage.start() }
        try await Task.sleep(nanoseconds: 300_000_000)
        var openMs: [Double] = [], buildMs: [Double] = [], flushMs: [Double] = [], presentMs: [Double] = []
        var intervalsMs: [Double] = []
        for _ in 0 ..< Self.revealRounds {
            let (triggerAt, builtAt, commitAt) = await MainActor.run { stage.showOverlay() }
            try await Task.sleep(nanoseconds: 420_000_000)
            await MainActor.run { stage.hideOverlay() }
            try await Task.sleep(nanoseconds: 300_000_000)
            let roundEnd = CACurrentMediaTime()
            let (firstShown, shown) = await MainActor.run {
                (stage.firstPresented(after: commitAt), stage.presented(from: triggerAt, to: roundEnd))
            }
            if firstShown > 0 {
                openMs.append((firstShown - triggerAt) * 1000)
                buildMs.append((builtAt - triggerAt) * 1000)
                flushMs.append((commitAt - builtAt) * 1000)
                presentMs.append((firstShown - commitAt) * 1000)
            }
            let sorted = shown.filter { $0 > 0 }.sorted()
            intervalsMs += zip(sorted.dropFirst(), sorted).map { ($0 - $1) * 1000 }
            try await Task.sleep(nanoseconds: 160_000_000)
        }
        await stage.stop()
        return (openMs, buildMs, flushMs, presentMs, intervalsMs)
    }

    private func runWidgetGridPart(_ context: TestContext) async throws -> (presentMs: [Double], linkMs: [Double]) {
        let gpu = try? GPU.make()
        let stage = await context.onStage(fullScreen: true) { WidgetGridStage($0, gpu: gpu, count: Self.widgetCount) }
        await MainActor.run { stage.start() }
        try await Task.sleep(nanoseconds: 300_000_000)
        let from = CACurrentMediaTime()
        try await Task.sleep(nanoseconds: UInt64(Self.gridSeconds * 1e9))
        let to = CACurrentMediaTime()
        try await Task.sleep(nanoseconds: 150_000_000)
        await stage.stop()
        return await MainActor.run { stage.summary(from: from, to: to) }
    }

    static func judge(
        openMs: [Double], openBuildMs: [Double] = [], openFlushMs: [Double] = [], openPresentMs: [Double] = [],
        revealMs: [Double], gridMs: [Double], linkMs: [Double]
    ) -> Outcome {
        let warm = Array(openMs.dropFirst()), warmMax = warm.max() ?? 0
        let revealMax = revealMs.max() ?? 0, reveal1Pct = Stats.onePercentLowFPS(intervalsMs: revealMs)
        let gridP99 = Stats.percentile(gridMs, 0.99), gridMax = gridMs.max() ?? 0
        let grid1Pct = Stats.onePercentLowFPS(intervalsMs: gridMs)

        var metrics = Metrics()
        metrics.set("material", usesGlass ? "glass" : "blur")
        metrics.set("open_cold_ms", openMs.first ?? 0, digits: 1)
        metrics.set("open_warm_p50_ms", Stats.percentile(warm, 0.5), digits: 1)
        metrics.set("open_warm_max_ms", warmMax, digits: 1)
        if openBuildMs.count > 1 {
            metrics.set("open_build_p50_ms", Stats.percentile(Array(openBuildMs.dropFirst()), 0.5), digits: 1)
            metrics.set("open_flush_p50_ms", Stats.percentile(Array(openFlushMs.dropFirst()), 0.5), digits: 1)
            metrics.set("open_present_p50_ms", Stats.percentile(Array(openPresentMs.dropFirst()), 0.5), digits: 1)
        }
        metrics.set("reveal_frames", revealMs.count)
        metrics.set("reveal_p99_ms", Stats.percentile(revealMs, 0.99), digits: 2)
        metrics.set("reveal_max_ms", revealMax, digits: 2)
        metrics.set("reveal_fps_1pct", reveal1Pct, digits: 1)
        metrics.set("reveal_hitches", revealMs.filter { $0 > hitchThresholdMs }.count)
        metrics.set("grid_frames", gridMs.count)
        metrics.set("grid_p50_ms", Stats.percentile(gridMs, 0.5), digits: 2)
        metrics.set("grid_p99_ms", gridP99, digits: 2)
        metrics.set("grid_max_ms", gridMax, digits: 2)
        metrics.set("grid_fps_1pct", grid1Pct, digits: 1)
        metrics.set("grid_hitches", gridMs.filter { $0 > hitchThresholdMs }.count)
        metrics.set("grid_link_p99_ms", Stats.percentile(linkMs, 0.99), digits: 2)
        metrics.set("grid_link_max_ms", linkMs.max() ?? 0, digits: 2)
        return .judged(
            [
                ("all 5 reveals presented (\(openMs.count))", openMs.count == revealRounds),
                ("warm reveal max < 250 ms (\(String(format: "%.1f", warmMax)) ms)", warmMax < 250),
                ("reveal captured >= 60 frames (\(revealMs.count))", revealMs.count >= 60),
                ("reveal max frame < 150 ms (\(String(format: "%.1f", revealMax)) ms)", revealMax < 150),
                ("reveal 1%-low fps >= 20 (\(String(format: "%.1f", reveal1Pct)))", reveal1Pct >= 20),
                ("grid captured >= 120 frames (\(gridMs.count))", gridMs.count >= 120),
                ("grid p99 < 50 ms (\(String(format: "%.1f", gridP99)) ms)", gridP99 < 50),
                ("grid max < 150 ms (\(String(format: "%.1f", gridMax)) ms)", gridMax < 150),
                ("grid 1%-low fps >= 20 (\(String(format: "%.1f", grid1Pct)))", grid1Pct >= 20),
            ], metrics
        )
    }
}

@MainActor
private final class CCRevealStage: NSObject {
    private static let tiles: [(String, String, UIColor)] = [
        ("Wi-Fi", "wifi", .systemBlue), ("Bluetooth", "dot.radiowaves.left.and.right", .systemBlue),
        ("AirDrop", "airplayaudio", .systemCyan), ("Focus", "moon.fill", .systemIndigo),
        ("Brightness", "sun.max.fill", .systemYellow), ("Volume", "speaker.wave.3.fill", .systemPink),
        ("Timer", "timer", .systemOrange), ("Camera", "camera.fill", .systemTeal),
    ]
    private let stage, stripes: UIView
    private let probe: FrameProbe
    private var overlay: UIView?
    private var link: CADisplayLink?
    private var frame = 0

    init(_ stage: UIView) {
        self.stage = stage
        let screen = CCWidgetsPacingTest.screenBounds(for: stage)
        stripes = BackdropStripes(frame: screen.insetBy(dx: -64, dy: 0))
        stage.addSubview(stripes)
        probe = FrameProbe(frame: CGRect(x: screen.width - 58, y: 10, width: 48, height: 48))
        stage.layer.addSublayer(probe.layer)
        super.init()
    }

    func start() {
        probe.start()
        link = CCWidgetsPacingTest.makeLink(target: self, selector: #selector(tick))
    }

    func stop() async {
        link?.invalidate()
        link = nil
        overlay?.removeFromSuperview()
        overlay = nil
        await probe.stop()
    }

    func showOverlay() -> (trigger: Double, built: Double, commit: Double) {
        overlay?.removeFromSuperview()
        let trigger = CACurrentMediaTime(), screen = CCWidgetsPacingTest.screenBounds(for: stage)
        let container = UIView(frame: screen)
        let cols = 4, rows = 2, margin: CGFloat = 32, gap: CGFloat = 16
        let tileW = (screen.width - margin * 2 - gap * CGFloat(cols - 1)) / CGFloat(cols)
        let tileH = min(140, (screen.height - margin * 2 - gap) / CGFloat(rows))
        let startY = (screen.height - (tileH * CGFloat(rows) + gap)) / 2
        for (index, item) in Self.tiles.enumerated() {
            let rect = CGRect(
                x: margin + CGFloat(index % cols) * (tileW + gap),
                y: startY + CGFloat(index / cols) * (tileH + gap), width: tileW, height: tileH
            )
            container.addSubview(Self.makeTile(item, frame: rect))
        }
        container.alpha = 0
        container.transform = CGAffineTransform(translationX: 0, y: -32).scaledBy(x: 0.94, y: 0.94)
        stage.addSubview(container)
        stage.layer.addSublayer(probe.layer)
        overlay = container
        UIView.animate(withDuration: 0.28, delay: 0, options: [.curveEaseOut]) {
            container.alpha = 1
            container.transform = .identity
        }
        let built = CACurrentMediaTime()
        CATransaction.flush()
        return (trigger, built, CACurrentMediaTime())
    }

    private static func makeTile(_ item: (String, String, UIColor), frame: CGRect) -> UIView {
        let tile = UIVisualEffectView(effect: CCWidgetsPacingTest.materialEffect())
        tile.frame = frame
        tile.layer.cornerRadius = 22
        tile.clipsToBounds = true
        let icon = UIImageView(image: UIImage(systemName: item.1))
        icon.tintColor = item.2
        icon.frame = CGRect(x: 16, y: 16, width: 28, height: 28)
        icon.contentMode = .scaleAspectFit
        tile.contentView.addSubview(icon)
        let title = UILabel(frame: CGRect(x: 16, y: frame.height - 38, width: frame.width - 32, height: 24))
        title.text = item.0
        title.font = .systemFont(ofSize: 15, weight: .semibold)
        title.textColor = .white
        tile.contentView.addSubview(title)
        return tile
    }

    func hideOverlay() {
        guard let current = overlay else { return }
        UIView.animate(
            withDuration: 0.22, delay: 0, options: [.curveEaseIn],
            animations: {
                current.alpha = 0
                current.transform = CGAffineTransform(translationX: 0, y: -24).scaledBy(x: 0.96, y: 0.96)
            },
            completion: { _ in current.removeFromSuperview() }
        )
        CATransaction.flush()
        overlay = nil
    }

    func firstPresented(after time: Double) -> Double {
        probe.all.first { $0.committed >= time && $0.presented > 0 }?.presented ?? 0
    }

    func presented(from start: Double, to end: Double) -> [Double] { probe.presented(from: start, to: end) }

    @objc private func tick(_ link: CADisplayLink) {
        frame += 1
        stripes.transform = CGAffineTransform(translationX: CGFloat(frame % 32) * 2 - 32, y: 0)
    }
}

@MainActor
private final class WidgetGridStage: NSObject {
    private struct WidgetTile {
        let surfaceLayer: CALayer
        let surfaces: [IOSurface]
        let textures: [MTLTexture]
        var flip = 0
    }

    private let scroll: UIScrollView
    private let probe: FrameProbe
    private let gpu: GPU?
    private let pipeline: MTLRenderPipelineState?
    private var tiles: [WidgetTile] = [], ticks: [Double] = []
    private var link: CADisplayLink?
    private var frame = 0, maxOffset: CGFloat = 200

    init(_ stage: UIView, gpu: GPU?, count: Int) {
        let screen = CCWidgetsPacingTest.screenBounds(for: stage)
        self.gpu = gpu
        pipeline = try? gpu?.render(fragment: "solid_fragment", format: .bgra8Unorm)
        stage.addSubview(BackdropStripes(frame: screen))
        scroll = UIScrollView(frame: screen)
        scroll.backgroundColor = .clear
        stage.addSubview(scroll)
        let cols = 2, rows = (count + 1) / 2, margin: CGFloat = 24, gap: CGFloat = 16
        let tileW = (screen.width - margin * 2 - gap) / CGFloat(cols), tileH = max(170, screen.height * 0.34)
        let contentH = margin * 2 + CGFloat(rows) * tileH + CGFloat(rows - 1) * gap
        scroll.contentSize = CGSize(width: screen.width, height: contentH)
        maxOffset = max(120, contentH - screen.height)
        probe = FrameProbe(frame: CGRect(x: screen.width - 58, y: 10, width: 48, height: 48))
        stage.layer.addSublayer(probe.layer)
        super.init()
        for index in 0 ..< count {
            let rect = CGRect(
                x: margin + CGFloat(index % cols) * (tileW + gap),
                y: margin + CGFloat(index / cols) * (tileH + gap), width: tileW, height: tileH
            )
            buildTile(index: index, frame: rect)
        }
    }

    private func buildTile(index: Int, frame: CGRect) {
        let card = UIView(frame: frame)
        card.layer.cornerRadius = 22
        card.clipsToBounds = true
        let blur = UIVisualEffectView(effect: CCWidgetsPacingTest.materialEffect())
        blur.frame = card.bounds
        card.addSubview(blur)
        let surfaceLayer = CALayer()
        surfaceLayer.frame = CGRect(x: 12, y: 44, width: frame.width - 24, height: frame.height - 56)
        surfaceLayer.cornerRadius = 12
        surfaceLayer.masksToBounds = true
        card.layer.addSublayer(surfaceLayer)
        let title = UILabel(frame: CGRect(x: 14, y: 12, width: frame.width - 28, height: 24))
        title.text = "Widget \(index + 1) · Live Surface"
        title.font = .systemFont(ofSize: 15, weight: .bold)
        title.textColor = .white
        card.addSubview(title)
        scroll.addSubview(card)
        let (surfaces, textures) = Self.makeWidgetBuffers(device: gpu?.device, index: index)
        surfaceLayer.contents = surfaces.first
        tiles.append(WidgetTile(surfaceLayer: surfaceLayer, surfaces: surfaces, textures: textures))
    }

    static func makeWidgetBuffers(device: MTLDevice?, index: Int) -> ([IOSurface], [MTLTexture]) {
        var surfaces: [IOSurface] = [], textures: [MTLTexture] = []
        let w = 256, h = 160, rowBytes = w * 4
        let desc = MTLTextureDescriptor.texture2DDescriptor(
            pixelFormat: .bgra8Unorm, width: w, height: h, mipmapped: false
        )
        desc.usage = [.renderTarget, .shaderRead]
        desc.storageMode = .shared
        for buf in 0 ..< 2 {
            let props: [IOSurfacePropertyKey: Any] = [
                .width: w, .height: h, .bytesPerElement: 4, .bytesPerRow: rowBytes,
                .allocSize: rowBytes * h, .pixelFormat: kCVPixelFormatType_32BGRA,
            ]
            guard let surface = IOSurface(properties: props) else { continue }
            fillSurface(surface, w: w, h: h, seed: index * 31 + buf * 13)
            surfaces.append(surface)
            if let tex = device?.makeTexture(
                descriptor: desc, iosurface: unsafeBitCast(surface, to: IOSurfaceRef.self), plane: 0
            ) { textures.append(tex) }
        }
        return (surfaces, textures)
    }

    static func fillSurface(_ surface: IOSurface, w: Int, h: Int, seed: Int) {
        surface.lock(options: [], seed: nil)
        for y in 0 ..< h {
            let row = surface.baseAddress + y * surface.bytesPerRow
            for x in 0 ..< w {
                let pixel = 0xFF00_0000 | (UInt32((x + seed) & 0xFF) << 16)
                    | (UInt32((y * 2 + seed) & 0xFF) << 8) | UInt32((180 + seed) & 0xFF)
                row.storeBytes(of: pixel, toByteOffset: x * 4, as: UInt32.self)
            }
        }
        surface.unlock(options: [], seed: nil)
    }

    func start() {
        probe.start()
        link = CCWidgetsPacingTest.makeLink(target: self, selector: #selector(tick))
    }

    func stop() async {
        link?.invalidate()
        link = nil
        await probe.stop()
    }

    func summary(from start: Double, to end: Double) -> (presentMs: [Double], linkMs: [Double]) {
        let shown = probe.presented(from: start, to: end).filter { $0 > 0 }.sorted()
        let linkWindow = ticks.filter { $0 >= start && $0 <= end }
        return (
            zip(shown.dropFirst(), shown).map { ($0 - $1) * 1000 },
            zip(linkWindow.dropFirst(), linkWindow).map { ($0 - $1) * 1000 }
        )
    }

    private func applySurface(index: Int, flip: Int) {
        guard index < tiles.count, flip < tiles[index].surfaces.count else { return }
        tiles[index].surfaceLayer.contents = tiles[index].surfaces[flip]
    }

    @objc private func tick(_ link: CADisplayLink) {
        frame += 1
        ticks.append(CACurrentMediaTime())
        let wave = (1 - cos(CGFloat(frame) / 45 * .pi)) * 0.5
        scroll.contentOffset = CGPoint(x: 0, y: wave * maxOffset)
        if frame % 4 == 0, !tiles.isEmpty { updateWidget(index: (frame / 4) % tiles.count) }
    }

    private func updateWidget(index: Int) {
        guard let gpu, let pipeline, tiles[index].textures.count == 2 else { return }
        let nextFlip = 1 - tiles[index].flip
        tiles[index].flip = nextFlip
        guard let commands = gpu.queue.makeCommandBuffer() else { return }
        let hue = Double((frame + index * 19) % 120) / 120
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = tiles[index].textures[nextFlip]
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].clearColor = MTLClearColor(
            red: 0.15 + hue * 0.3, green: 0.25, blue: 0.55 - hue * 0.2, alpha: 1
        )
        pass.colorAttachments[0].storeAction = .store
        if let enc = commands.makeRenderCommandEncoder(descriptor: pass) {
            enc.setRenderPipelineState(pipeline)
            let x0 = Float((frame % 40) - 20) / 25
            let quad = GPU.quad(x0: x0 - 0.3, y0: -0.5, x1: x0 + 0.3, y1: 0.5, z: 0.5)
            GPU.draw(enc, corners: quad, color: SIMD4(1, 0.7, 0.2, 1))
            enc.endEncoding()
        }
        commands.addCompletedHandler { [weak self] _ in
            Task { @MainActor [weak self] in self?.applySurface(index: index, flip: nextFlip) }
        }
        commands.commit()
    }
}
