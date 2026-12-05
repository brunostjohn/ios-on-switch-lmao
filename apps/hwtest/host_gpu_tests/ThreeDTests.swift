import Foundation
import HWTestCore
import HWTestGPU
import HWTestGPUModels
import Metal
import XCTest

final class ThreeDTests: XCTestCase {
    private func makeGPU() async throws -> GPU {
        let dir =
            (ProcessInfo.processInfo.environment["TEST_SRCDIR"].map { $0 + "/_main/" } ?? "") + "apps/hwtest/shaders"
        let device = try XCTUnwrap(MTLCreateSystemDefaultDevice())
        let source = try String(contentsOfFile: dir + "/ThreeD.metal", encoding: .utf8)
        return GPU(
            device: device,
            queue: try XCTUnwrap(device.makeCommandQueue()),
            library: try await device.makeLibrary(source: source, options: MTLCompileOptions())
        )
    }

    func testPipeline() async throws {
        let gpu = try await makeGPU()
        let r = try await ThreeDPipelineRun.pipeline(gpu)
        for (name, ok) in r.checks() {
            XCTAssertTrue(ok, "gpu.3d.pipeline failed '\(name)': \(r)")
        }
    }

    func testShadowsLighting() async throws {
        let gpu = try await makeGPU()
        let r = try await ThreeDLightingRun.shadowsLighting(gpu)
        for (name, ok) in r.checks() {
            XCTAssertTrue(ok, "gpu.3d.shadows_lighting failed '\(name)': \(r)")
        }
    }

    func testInstancedMsaa() async throws {
        let gpu = try await makeGPU()
        let r = try await ThreeDPipelineRun.instancedMsaa(gpu)
        for (name, ok) in r.checks() {
            XCTAssertTrue(ok, "gpu.3d.instanced_msaa failed '\(name)': \(r)")
        }
    }

    func testDeferredMrt() async throws {
        let gpu = try await makeGPU()
        let r = try await ThreeDLightingRun.deferredMrt(gpu)
        for (name, ok) in r.checks() {
            XCTAssertTrue(ok, "gpu.3d.deferred_mrt failed '\(name)': \(r)")
        }
    }
}
