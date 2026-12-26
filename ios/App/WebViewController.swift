import AVFoundation
import UIKit
import WebKit

/// Shows the bundled web version full screen and does what a browser would do around it:
/// saves its downloads, opens outside links in Safari and restarts it if iOS stops the page.
final class WebViewController: UIViewController {
    private(set) var webView: WKWebView!
    private var saving: [ObjectIdentifier: URL] = [:]

    override var prefersStatusBarHidden: Bool { view.bounds.width > view.bounds.height }
    override var preferredStatusBarStyle: UIStatusBarStyle { .lightContent }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = UIColor(white: 0x1a / 255, alpha: 1)
        // Music and videos play even with the ring switch on silent, as in other media apps.
        try? AVAudioSession.sharedInstance().setCategory(.playback)

        let configuration = WKWebViewConfiguration()
        configuration.setURLSchemeHandler(
            WebFiles(root: Bundle.main.bundleURL.appendingPathComponent("web")), forURLScheme: WebFiles.scheme)
        configuration.allowsInlineMediaPlayback = true
        configuration.mediaTypesRequiringUserActionForPlayback = []
        webView = WKWebView(frame: .zero, configuration: configuration)
        webView.navigationDelegate = self
        webView.uiDelegate = self
        webView.isOpaque = false
        webView.backgroundColor = view.backgroundColor
        // The page handles every gesture itself.
        webView.scrollView.isScrollEnabled = false
        webView.scrollView.contentInsetAdjustmentBehavior = .never
        #if DEBUG
        webView.isInspectable = true
        #endif

        webView.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(webView)
        let safe = view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([
            webView.topAnchor.constraint(equalTo: safe.topAnchor),
            webView.bottomAnchor.constraint(equalTo: safe.bottomAnchor),
            webView.leadingAnchor.constraint(equalTo: safe.leadingAnchor),
            webView.trailingAnchor.constraint(equalTo: safe.trailingAnchor),
        ])
        webView.load(URLRequest(url: WebFiles.start))
    }

    private func share(_ file: URL) {
        let sheet = UIActivityViewController(activityItems: [file], applicationActivities: nil)
        // On iPad the sheet is a popover and needs a place to point from.
        sheet.popoverPresentationController?.sourceView = view
        sheet.popoverPresentationController?.sourceRect = CGRect(x: view.bounds.midX, y: view.bounds.midY, width: 1, height: 1)
        sheet.popoverPresentationController?.permittedArrowDirections = []
        (presentedViewController ?? self).present(sheet, animated: true)
    }

    private func report(_ message: String) {
        let alert = UIAlertController(title: "ditherGL", message: message, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "OK", style: .default))
        (presentedViewController ?? self).present(alert, animated: true)
    }
}

extension WebViewController: WKNavigationDelegate, WKUIDelegate {
    func webView(
        _ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
        decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void
    ) {
        guard let url = action.request.url else { return decisionHandler(.cancel) }
        if action.shouldPerformDownload { return decisionHandler(.download) }
        if url.scheme == WebFiles.scheme { return decisionHandler(.allow) }
        if ["https", "http"].contains(url.scheme) { UIApplication.shared.open(url) }
        decisionHandler(.cancel)
    }

    /// `target=_blank` links: outside pages open in Safari, never in a second web view.
    func webView(
        _ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
        for action: WKNavigationAction, windowFeatures: WKWindowFeatures
    ) -> WKWebView? {
        if let url = action.request.url, ["https", "http"].contains(url.scheme) { UIApplication.shared.open(url) }
        return nil
    }

    func webView(_ webView: WKWebView, navigationAction: WKNavigationAction, didBecome download: WKDownload) {
        download.delegate = self
    }

    /// iOS stops the page's process when memory runs short; without this the screen stays blank.
    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        webView.load(URLRequest(url: WebFiles.start))
    }
}

extension WebViewController: WKDownloadDelegate {
    func download(
        _ download: WKDownload, decideDestinationUsing response: URLResponse, suggestedFilename: String,
        completionHandler: @escaping @MainActor (URL?) -> Void
    ) {
        let file = Recordings.destination(for: suggestedFilename, in: Recordings.folder)
        saving[ObjectIdentifier(download)] = file
        completionHandler(file)
    }

    func downloadDidFinish(_ download: WKDownload) {
        if let file = saving.removeValue(forKey: ObjectIdentifier(download)) { share(file) }
    }

    func download(_ download: WKDownload, didFailWithError error: any Error, resumeData: Data?) {
        saving.removeValue(forKey: ObjectIdentifier(download))
        report("The file could not be saved: \(error.localizedDescription)")
    }
}
