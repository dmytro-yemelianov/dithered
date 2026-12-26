import WebKit

/// Serves the web version bundled with the app at `dithergl://app/`. ES modules and wasm cannot
/// be loaded from `file:` URLs, and a scheme of our own also gives the page a stable origin.
final class WebFiles: NSObject, WKURLSchemeHandler {
    static let scheme = "dithergl"
    static let start = URL(string: "dithergl://app/index.html")!

    private let root: URL

    init(root: URL) {
        self.root = root.standardizedFileURL
    }

    static func mimeType(_ ext: String) -> String {
        switch ext.lowercased() {
        case "html": "text/html; charset=utf-8"
        case "js": "text/javascript; charset=utf-8"
        case "wasm": "application/wasm"
        case "png": "image/png"
        case "webmanifest": "application/manifest+json"
        default: "application/octet-stream"
        }
    }

    /// The bundled file for `url`, or nil when it is missing or outside the bundled folder.
    func file(for url: URL) -> URL? {
        let file = root.appendingPathComponent(url.path).standardizedFileURL
        var isFolder: ObjCBool = false
        guard file.path.hasPrefix(root.path + "/"),
              FileManager.default.fileExists(atPath: file.path, isDirectory: &isFolder), !isFolder.boolValue
        else { return nil }
        return file
    }

    func webView(_ webView: WKWebView, start task: any WKURLSchemeTask) {
        guard let url = task.request.url, let file = file(for: url),
              let data = try? Data(contentsOf: file, options: .mappedIfSafe),
              let response = HTTPURLResponse(url: url, statusCode: 200, httpVersion: "HTTP/1.1", headerFields: [
                  "Content-Type": Self.mimeType(file.pathExtension),
                  "Content-Length": String(data.count),
              ])
        else {
            task.didFailWithError(URLError(.fileDoesNotExist))
            return
        }
        task.didReceive(response)
        task.didReceive(data)
        task.didFinish()
    }

    /// `start` answers in full before it returns, so there is never anything to stop.
    func webView(_ webView: WKWebView, stop task: any WKURLSchemeTask) {}
}
