import XCTest
@testable import ditherGL

final class FileTests: XCTestCase {
    private var folder: URL!

    override func setUpWithError() throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder.appendingPathComponent("web"), withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws { try FileManager.default.removeItem(at: folder) }

    func testServesOnlyFilesInsideTheBundledFolder() throws {
        let root = folder.appendingPathComponent("web")
        try Data("x".utf8).write(to: root.appendingPathComponent("index.html"))
        try Data("x".utf8).write(to: folder.appendingPathComponent("secret"))
        let files = WebFiles(root: root)
        XCTAssertNotNil(files.file(for: WebFiles.start))
        for path in ["missing.js", "", "../secret", "%2e%2e/secret"] {
            XCTAssertNil(files.file(for: URL(string: "dithergl://app/" + path)!), path)
        }
    }

    func testWasmHasTheTypeStreamingNeeds() {
        XCTAssertEqual(WebFiles.mimeType("wasm"), "application/wasm")
        XCTAssertTrue(WebFiles.mimeType("js").hasPrefix("text/javascript"))
    }

    func testARecordingNeverReplacesAnother() throws {
        for expected in ["a.mp4", "a 2.mp4", "a 3.mp4"] {
            let url = Recordings.destination(for: "a.mp4", in: folder)
            XCTAssertEqual(url.lastPathComponent, expected)
            try Data().write(to: url)
        }
    }

    func testARecordingStaysInItsFolder() {
        for name in ["../../b.mp4", "..", "/", ""] {
            let url = Recordings.destination(for: name, in: folder).standardizedFileURL
            XCTAssertEqual(url.deletingLastPathComponent().path, folder.standardizedFileURL.path, name)
        }
    }
}
