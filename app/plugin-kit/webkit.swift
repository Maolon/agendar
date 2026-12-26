import Foundation
import WebKit

private struct MountedFile: Decodable {
    let url: String
    let base64: String
    let contentType: String
}

private struct Configuration: Decodable {
    let mainHTML: String
    let runnerHTML: String
    let runnerMJS: String
    let mountURL: String
    let files: [MountedFile]
    let wasm: Bool
    let timeoutMs: Int
    let pidFile: String
}

private struct Resource {
    let bytes: Data
    let contentType: String?
    let policy: String
    let cors: Bool
}

private final class SchemeHandler: NSObject, WKURLSchemeHandler {
    private var resources: [String: Resource] = [:]
    private let errorPolicy = "sandbox; default-src 'none'"

    init(configuration: Configuration) throws {
        super.init()
        guard let mount = URL(string: configuration.mountURL),
              let runnerScript = URL(string: configuration.mountURL.replacingOccurrences(of: "runner.html", with: "runner.mjs")) else {
            throw NSError(domain: "PluginKit", code: 2)
        }
        let runnerPolicy = "sandbox allow-scripts; default-src 'none'; script-src agendar-plugin:\(configuration.wasm ? " 'wasm-unsafe-eval'" : ""); worker-src blob:; connect-src agendar-plugin:; frame-src 'none'; child-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'"
        resources[mount.path] = Resource(bytes: Data(configuration.runnerHTML.utf8), contentType: "text/html; charset=utf-8", policy: runnerPolicy, cors: false)
        resources[runnerScript.path] = Resource(bytes: Data(configuration.runnerMJS.utf8), contentType: "text/javascript", policy: errorPolicy, cors: true)
        for file in configuration.files {
            guard let url = URL(string: file.url), let bytes = Data(base64Encoded: file.base64) else {
                throw NSError(domain: "PluginKit", code: 2)
            }
            resources[url.path] = Resource(bytes: bytes, contentType: file.contentType, policy: errorPolicy, cors: true)
        }
    }

    func webView(_ webView: WKWebView, start urlSchemeTask: WKURLSchemeTask) {
        let request = urlSchemeTask.request
        if ProcessInfo.processInfo.environment["AGENDAR_PLUGIN_KIT_DEBUG"] == "1" {
            FileHandle.standardError.write(Data("scheme: \(request.httpMethod ?? "GET") \(request.url?.absoluteString ?? "nil")\n".utf8))
        }
        guard let url = request.url,
              (request.httpMethod ?? "GET") == "GET" || (request.httpMethod ?? "GET") == "HEAD",
              url.query == nil,
              let resource = resources[url.path] else {
            respond(to: urlSchemeTask, resource: Resource(bytes: Data(), contentType: nil, policy: errorPolicy, cors: false), status: 404)
            return
        }
        respond(to: urlSchemeTask, resource: resource, status: 200)
    }

    func webView(_ webView: WKWebView, stop urlSchemeTask: WKURLSchemeTask) {}

    private func respond(to task: WKURLSchemeTask, resource: Resource, status: Int) {
        guard let url = task.request.url else { return }
        var headers = [
            "Content-Security-Policy": resource.policy,
            "X-Content-Type-Options": "nosniff",
            "Cache-Control": "no-store",
        ]
        if status != 404 { headers["Referrer-Policy"] = "no-referrer" }
        if let contentType = resource.contentType { headers["Content-Type"] = contentType }
        if resource.cors { headers["Access-Control-Allow-Origin"] = "*" }
        guard let response = HTTPURLResponse(url: url, statusCode: status, httpVersion: "HTTP/1.1", headerFields: headers) else {
            task.didFailWithError(NSError(domain: "PluginKit", code: 2))
            return
        }
        task.didReceive(response)
        if task.request.httpMethod != "HEAD", status != 404 { task.didReceive(resource.bytes) }
        task.didFinish()
    }
}

private final class Controller: NSObject, WKScriptMessageHandler, WKNavigationDelegate {
    private let configuration: Configuration
    private var webView: WKWebView?
    private var window: NSWindow?
    private var completed = false

    init(configuration: Configuration) { self.configuration = configuration }

    func run() throws {
        NSApplication.shared.setActivationPolicy(.regular)
        NSApplication.shared.finishLaunching()
        NSApplication.shared.activate()
        let handler = try SchemeHandler(configuration: configuration)
        let webConfiguration = WKWebViewConfiguration()
        webConfiguration.setURLSchemeHandler(handler, forURLScheme: "agendar-plugin")
        webConfiguration.websiteDataStore = .nonPersistent()
        webConfiguration.defaultWebpagePreferences.allowsContentJavaScript = true
        let content = WKUserContentController()
        content.add(self, name: "conformance")
        webConfiguration.userContentController = content
        let view = WKWebView(frame: CGRect(x: 0, y: 0, width: 1200, height: 800), configuration: webConfiguration)
        view.navigationDelegate = self
        webView = view
        // A detached WKWebView gets no rAF callbacks. This borderless zero-alpha
        // host is never key or visible, but WebKit does not mark it occluded.
        let window = NSWindow(contentRect: CGRect(x: 0, y: 0, width: 1, height: 1),
                              styleMask: [.borderless], backing: .buffered, defer: false)
        window.alphaValue = 0
        window.isOpaque = false
        window.level = .normal
        window.hasShadow = false
        window.hidesOnDeactivate = false
        window.collectionBehavior = [.moveToActiveSpace]
        window.ignoresMouseEvents = true
        window.contentView = view
        NSApplication.shared.unhide(nil)
        window.deminiaturize(nil)
        window.makeKeyAndOrderFront(nil)
        window.orderFrontRegardless()
        window.displayIfNeeded()
        view.displayIfNeeded()
        NSApplication.shared.activate()
        self.window = window
        if ProcessInfo.processInfo.environment["AGENDAR_PLUGIN_KIT_DEBUG"] == "1" {
            DispatchQueue.main.asyncAfter(deadline: .now() + .seconds(2)) {
                FileHandle.standardError.write(Data("window: visible=\(window.isVisible) appActive=\(NSApplication.shared.isActive) hidden=\(NSApplication.shared.isHidden) occlusion=\(window.occlusionState.rawValue) visibleOcclusion=\(window.occlusionState.contains(.visible)) screen=\(window.screen != nil)\n".utf8))
            }
        }
        view.loadHTMLString(configuration.mainHTML, baseURL: nil)
        DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(configuration.timeoutMs)) { [weak self] in
            self?.exitWith(#"{"error":{"code":"timeout","message":"Headless WebKit did not finish before the runner timeout."}}"#, code: 2)
        }
        NSApplication.shared.run()
    }

    func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
        // Only the first-party host document reports; runner frames cannot.
        guard message.frameInfo.isMainFrame else { return }
        if let body = message.body as? [String: Any], let debug = body["debug"] {
            FileHandle.standardError.write(Data("host: \(debug)\n".utf8))
            return
        }
        guard let body = message.body as? [String: Any], let report = body["report"] else {
            exitWith(#"{"error":{"code":"bridge","message":"The WebKit host returned an invalid report."}}"#, code: 2)
            return
        }
        do {
            let data = try JSONSerialization.data(withJSONObject: report, options: [.sortedKeys])
            exitWith(String(decoding: data, as: UTF8.self), code: 0)
        } catch {
            exitWith(#"{"error":{"code":"bridge","message":"The WebKit report was not JSON serializable."}}"#, code: 2)
        }
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        exitWith(#"{"error":{"code":"navigation","message":"The headless host document failed to load."}}"#, code: 2)
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        exitWith(#"{"error":{"code":"navigation","message":"The headless host document could not start."}}"#, code: 2)
    }

    private func exitWith(_ output: String, code: Int32) {
        if completed { return }
        completed = true
        FileHandle.standardOutput.write(Data((output + "\n").utf8))
        exit(code)
    }
}

let arguments = CommandLine.arguments
guard arguments.count == 2 else {
    FileHandle.standardError.write(Data("usage: plugin-kit-webkit <config.json>\n".utf8))
    exit(2)
}
do {
    let data = try Data(contentsOf: URL(fileURLWithPath: arguments[1]))
    let configuration = try JSONDecoder().decode(Configuration.self, from: data)
    try String(ProcessInfo.processInfo.processIdentifier).write(toFile: configuration.pidFile, atomically: true, encoding: .utf8)
    try Controller(configuration: configuration).run()
} catch {
    FileHandle.standardError.write(Data("plugin-kit-webkit: invalid configuration or WebKit setup: \(error)\n".utf8))
    exit(2)
}
