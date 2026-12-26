import Foundation

/// Where files the page saves go: Documents, which the Files app shows under "On My iPhone".
enum Recordings {
    static var folder: URL { FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0] }

    /// A free path in `folder` for `name`: "a.mp4", then "a 2.mp4", "a 3.mp4"…
    static func destination(for name: String, in folder: URL) -> URL {
        let last = (name as NSString).lastPathComponent
        let safe = ["", "/", ".", ".."].contains(last) ? "recording" : last
        let stem = (safe as NSString).deletingPathExtension
        let ext = (safe as NSString).pathExtension
        var url = folder.appendingPathComponent(safe)
        var n = 2
        while FileManager.default.fileExists(atPath: url.path) {
            url = folder.appendingPathComponent(ext.isEmpty ? "\(stem) \(n)" : "\(stem) \(n).\(ext)")
            n += 1
        }
        return url
    }
}
