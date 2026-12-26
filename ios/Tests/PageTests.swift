import WebKit
import XCTest
@testable import ditherGL

/// Uses the page running in the app itself, through `window.dithergl.call`.
@MainActor
final class PageTests: XCTestCase {
    private var controller: WebViewController {
        get throws {
            let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
            return try XCTUnwrap(scene?.windows.compactMap { $0.rootViewController as? WebViewController }.first)
        }
    }

    private func js(_ body: String) async throws -> Any? {
        try await controller.webView.callAsyncJavaScript(body, contentWorld: .page)
    }

    private func wait(_ what: String, until condition: () async throws -> Bool) async throws {
        for _ in 0..<240 {
            if try await condition() { return }
            try await Task.sleep(for: .milliseconds(500))
        }
        XCTFail("timed out: \(what)")
    }

    private func waitForStart() async throws {
        try await wait("the app starts") {
            try await self.js("return !!window.dithergl && !document.getElementById('status')") as? Bool == true
        }
    }

    func testStartsAndAnswers() async throws {
        try await waitForStart()
        let zoom = try await js("return (await dithergl.call('view_state')).view.target_zoom") as? Double
        XCTAssertEqual(zoom, 1)
    }

    func testARecordingIsSavedAndOffered() async throws {
        try await waitForStart()
        let before = Set(try FileManager.default.contentsOfDirectory(atPath: Recordings.folder.path))
        _ = try await js("await dithergl.call('recording', {action: 'start'})")
        try await Task.sleep(for: .seconds(3))
        _ = try await js("await dithergl.call('recording', {action: 'stop'})")
        try await wait("the share sheet") { try self.controller.presentedViewController is UIActivityViewController }
        let new = Set(try FileManager.default.contentsOfDirectory(atPath: Recordings.folder.path)).subtracting(before)
        let name = try XCTUnwrap(new.first)
        let size = try FileManager.default.attributesOfItem(atPath: Recordings.folder.appendingPathComponent(name).path)[.size] as? Int
        XCTAssertGreaterThan(size ?? 0, 1000, name)
        try FileManager.default.removeItem(at: Recordings.folder.appendingPathComponent(name))
        try controller.dismiss(animated: false)
    }
}
