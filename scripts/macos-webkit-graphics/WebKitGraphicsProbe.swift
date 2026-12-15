// WebKit graphics probe for #2504 (parent #2503).
//
// A minimal AppKit host that loads one page into a system WKWebView (the same
// WebKit.framework Koushi's Tauri/wry window uses on macOS), driven by JSON
// commands on stdin and answering JSON lines on stdout. It exists because this
// host has no Instruments/xctrace and no accessibility permission, so neither
// the shipped app's layers nor its input can be inspected or driven from the
// CLI. Everything it prints is an aggregate: counts, byte/area sums and
// process identifiers of its own WebKit helpers — never layer names, page text
// or addresses.
//
// Build: swiftc -O -o /tmp/wkgfx-probe WebKitGraphicsProbe.swift \
//          -framework AppKit -framework WebKit -framework IOSurface
// Commands (one JSON object per line):
//   {"cmd":"load","url":"http://127.0.0.1:PORT/page.html"}
//   {"cmd":"eval","id":1,"js":"return 1+1"}   (async function body)
//   {"cmd":"resize","w":1280,"h":820}
//   {"cmd":"layers","id":2}
//   {"cmd":"pids","id":3}
//   {"cmd":"quit"}

import AppKit
import IOSurface
import QuartzCore
import WebKit

func emit(_ object: [String: Any]) {
  guard let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]),
    let line = String(data: data, encoding: .utf8)
  else { return }
  FileHandle.standardOutput.write((line + "\n").data(using: .utf8)!)
}

/// Calls a zero-argument `pid_t`-returning SPI getter if the object answers it.
func pidSPI(_ object: NSObject?, _ name: String) -> Int? {
  guard let object else { return nil }
  let sel = NSSelectorFromString(name)
  guard object.responds(to: sel), let imp = object.method(for: sel) else { return nil }
  typealias Getter = @convention(c) (AnyObject, Selector) -> Int32
  let pid = unsafeBitCast(imp, to: Getter.self)(object, sel)
  return pid > 0 ? Int(pid) : nil
}

final class LayerCensus {
  var layers = 0
  var withContents = 0
  var hidden = 0
  var areaPt2: Double = 0
  var contentsAreaPx2: Double = 0
  var maxDepth = 0
  var maxScale: CGFloat = 0
  var contentTypes: [String: Int] = [:]
  var classes: [String: Int] = [:]
  var surfaces = 0
  var surfaceBytes = 0
  var surfaceVolatile = 0
  var surfaceVolatileBytes = 0
  var surfaceEmpty = 0
  var surfaceInUse = 0
  var surfaceIDs = Set<UInt32>()

  func walk(_ layer: CALayer, depth: Int) {
    layers += 1
    maxDepth = max(maxDepth, depth)
    if layer.isHidden { hidden += 1 }
    let b = layer.bounds
    areaPt2 += Double(b.width * b.height)
    maxScale = max(maxScale, layer.contentsScale)
    // Class names are WebKit/QuartzCore implementation classes (no page data).
    classes[String(describing: type(of: layer)), default: 0] += 1
    if let contents = layer.contents {
      withContents += 1
      let s = layer.contentsScale
      contentsAreaPx2 += Double(b.width * s * b.height * s)
      let cf = contents as CFTypeRef
      if CFGetTypeID(cf) == IOSurfaceGetTypeID() {
        contentTypes["IOSurface", default: 0] += 1
        let surface = unsafeBitCast(cf, to: IOSurfaceRef.self)
        let id = IOSurfaceGetID(surface)
        if !surfaceIDs.contains(id) {
          surfaceIDs.insert(id)
          surfaces += 1
          let bytes = IOSurfaceGetAllocSize(surface)
          surfaceBytes += bytes
          if IOSurfaceIsInUse(surface) { surfaceInUse += 1 }
          var old: UInt32 = 0
          // kIOSurfacePurgeableKeepCurrent only queries the state.
          if IOSurfaceSetPurgeable(surface, 3 /* kIOSurfacePurgeableKeepCurrent */, &old)
            == KERN_SUCCESS
          {
            if old == 1 /* kIOSurfacePurgeableVolatile */ {
              surfaceVolatile += 1
              surfaceVolatileBytes += bytes
            } else if old == 2 /* kIOSurfacePurgeableEmpty */ {
              surfaceEmpty += 1
            }
          }
        }
      } else {
        let name = String(describing: CFCopyTypeIDDescription(CFGetTypeID(cf)) ?? "unknown" as CFString)
        contentTypes[name, default: 0] += 1
      }
    }
    for sub in layer.sublayers ?? [] { walk(sub, depth: depth + 1) }
    if let mask = layer.mask { walk(mask, depth: depth + 1) }
  }

  var json: [String: Any] {
    [
      "layers": layers, "with_contents": withContents, "hidden": hidden,
      "area_pt2": Int(areaPt2), "contents_area_px2": Int(contentsAreaPx2),
      "contents_rgba8_estimate_bytes": Int(contentsAreaPx2 * 4),
      "max_depth": maxDepth, "max_contents_scale": Double(maxScale),
      "content_types": contentTypes, "classes": classes,
      "iosurfaces": surfaces, "iosurface_bytes": surfaceBytes,
      "iosurface_volatile": surfaceVolatile, "iosurface_volatile_bytes": surfaceVolatileBytes,
      "iosurface_empty": surfaceEmpty, "iosurface_in_use": surfaceInUse,
    ]
  }
}

final class Probe: NSObject, NSApplicationDelegate, WKNavigationDelegate {
  var window: NSWindow!
  var webView: WKWebView!
  let width: CGFloat
  let height: CGFloat
  let initialURL: URL?
  var knownSurfaceIDs = Set<UInt32>()

  init(width: CGFloat, height: CGFloat, url: URL?) {
    self.width = width
    self.height = height
    self.initialURL = url
  }

  func applicationDidFinishLaunching(_ notification: Notification) {
    let config = WKWebViewConfiguration()
    config.websiteDataStore = WKWebsiteDataStore.nonPersistent()
    let frame = NSRect(x: 80, y: 80, width: width, height: height)
    // Matches Koushi's `titleBarStyle: Overlay` (full-size content view).
    window = NSWindow(
      contentRect: frame,
      styleMask: [.titled, .closable, .resizable, .miniaturizable, .fullSizeContentView],
      backing: .buffered, defer: false)
    window.titlebarAppearsTransparent = true
    window.titleVisibility = .hidden
    window.isReleasedWhenClosed = false
    webView = WKWebView(frame: NSRect(origin: .zero, size: frame.size), configuration: config)
    webView.navigationDelegate = self
    webView.autoresizingMask = [.width, .height]
    window.contentView = webView
    // Never steal focus from whoever is using the machine.
    window.orderFrontRegardless()
    if let url = initialURL { webView.load(URLRequest(url: url)) }
    emit(["event": "launched", "ui_pid": Int(getpid())])
    startStdinReader()
  }

  func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
    emit(["event": "loaded"].merging(pids()) { a, _ in a })
  }

  func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
    emit(["event": "webcontent_terminated"])
  }

  func pids() -> [String: Any] {
    var out: [String: Any] = ["ui_pid": Int(getpid())]
    out["webcontent_pid"] = pidSPI(webView, "_webProcessIdentifier") ?? NSNull()
    out["gpu_pid"] =
      pidSPI(webView, "_gpuProcessIdentifier")
      ?? pidSPI(webView.configuration.processPool, "_gpuProcessIdentifier") ?? NSNull()
    out["networking_pid"] =
      pidSPI(webView.configuration.websiteDataStore, "_networkProcessIdentifier")
      ?? pidSPI(webView.configuration.processPool, "_networkProcessIdentifier") ?? NSNull()
    out["backing_scale"] = Double(window.backingScaleFactor)
    out["occlusion_visible"] = window.occlusionState.contains(.visible)
    out["frame_w"] = Double(window.frame.width)
    out["frame_h"] = Double(window.frame.height)
    return out
  }

  func census() -> [String: Any] {
    let census = LayerCensus()
    if let root = window.contentView?.layer ?? webView.layer { census.walk(root, depth: 0) }
    var json = census.json
    let surviving = census.surfaceIDs.intersection(knownSurfaceIDs).count
    json["iosurface_ids_seen_before"] = surviving
    json["iosurface_ids_new"] = census.surfaceIDs.count - surviving
    json["iosurface_ids_gone"] = knownSurfaceIDs.subtracting(census.surfaceIDs).count
    knownSurfaceIDs = census.surfaceIDs
    return json
  }

  func handle(_ line: String) {
    guard let data = line.data(using: .utf8),
      let msg = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
      let cmd = msg["cmd"] as? String
    else {
      emit(["event": "error", "message": "bad command"])
      return
    }
    let id = msg["id"] ?? NSNull()
    switch cmd {
    case "load":
      if let s = msg["url"] as? String, let url = URL(string: s) {
        webView.load(URLRequest(url: url))
        emit(["event": "ack", "id": id])
      }
    case "eval":
      let js = msg["js"] as? String ?? "return null"
      let body = "return JSON.stringify(await (async () => { \(js) })());"
      webView.callAsyncJavaScript(body, arguments: [:], in: nil, in: .page) { result in
        switch result {
        case .success(let value):
          emit(["event": "eval", "id": id, "ok": true, "value": value as? String ?? "null"])
        case .failure(let error):
          emit(["event": "eval", "id": id, "ok": false, "error": String(describing: error)])
        }
      }
    case "resize":
      let w = msg["w"] as? Double ?? Double(width)
      let h = msg["h"] as? Double ?? Double(height)
      var f = window.frame
      f.origin.y += f.height - CGFloat(h)
      f.size = NSSize(width: w, height: h)
      window.setFrame(f, display: true)
      emit(["event": "ack", "id": id, "frame_w": Double(window.frame.width)])
    case "layers":
      CATransaction.flush()
      emit(["event": "layers", "id": id, "census": census()].merging(pids()) { a, _ in a })
    case "pids":
      emit(["event": "pids", "id": id].merging(pids()) { a, _ in a })
    case "quit":
      emit(["event": "bye"])
      exit(0)
    default:
      emit(["event": "error", "id": id, "message": "unknown command"])
    }
  }

  func startStdinReader() {
    Thread.detachNewThread {
      while let line = readLine() {
        DispatchQueue.main.async { self.handle(line) }
      }
      DispatchQueue.main.async { exit(0) }
    }
  }
}

var width: CGFloat = 1280
var height: CGFloat = 820
var url: URL? = nil
var args = CommandLine.arguments.dropFirst().makeIterator()
while let a = args.next() {
  switch a {
  case "--width": width = CGFloat(Double(args.next() ?? "") ?? 1280)
  case "--height": height = CGFloat(Double(args.next() ?? "") ?? 820)
  case "--url": url = URL(string: args.next() ?? "")
  default: break
  }
}
let app = NSApplication.shared
app.setActivationPolicy(.accessory)
let probe = Probe(width: width, height: height, url: url)
app.delegate = probe
app.run()
