// Real macOS WKWebView graphics attribution runner (Refs #2503, #2504).
//
// Opens a real macOS NSWindow + WKWebView at a fixed logical size and display
// backing scale, loads a disposable local 127.0.0.1 URL, executes either:
//   - static_control: hands-off static HTML control page
//   - timeline_3000_rows: Koushi's real <App /> + virtualized 3,000-row
//     TimelineView across scrolling, room switching, window width changes,
//     leaving the room, and post-idle settle checkpoints.
//
// At every checkpoint, captures live WKWebView process IDs, _caLayerTreeAsText,
// _scrollingTreeAsText, DOM compositing trigger counts, multi-PID
// `footprint -j --swapped`, `vmmap --summary`, and `ps -o lstart=` into the
// caller-supplied scratch directory (never inside the repo).

import AppKit
import Darwin
import Foundation
import QuartzCore
import WebKit

struct RunnerConfig {
    var mode: String = "static_control"
    var url: String = "http://127.0.0.1/"
    var width: CGFloat = 1280
    var height: CGFloat = 820
    var outDir: String = "/tmp/koushi-wk-graphics"
    var idleCheckpointsSeconds: [Int] = [10, 60]
    var scrollCycles: Int = 6
    var cycles: Int = 3
    var cycleWidths: [CGFloat] = []
    var roomSequence: [String] = ["Room A", "Room B", "Room A"]
    var rowCount: Int = 3000
}

func parseArgs() -> RunnerConfig {
    var cfg = RunnerConfig()
    for arg in CommandLine.arguments.dropFirst() {
        if arg.hasPrefix("--mode=") {
            cfg.mode = String(arg.dropFirst("--mode=".count))
        } else if arg.hasPrefix("--url=") {
            cfg.url = String(arg.dropFirst("--url=".count))
        } else if arg.hasPrefix("--width="), let v = Double(arg.dropFirst("--width=".count)) {
            cfg.width = CGFloat(v)
        } else if arg.hasPrefix("--height="), let v = Double(arg.dropFirst("--height=".count)) {
            cfg.height = CGFloat(v)
        } else if arg.hasPrefix("--out-dir=") {
            cfg.outDir = String(arg.dropFirst("--out-dir=".count))
        } else if arg.hasPrefix("--idle-seconds=") {
            let raw = String(arg.dropFirst("--idle-seconds=".count))
            cfg.idleCheckpointsSeconds = raw.split(separator: ",").compactMap { Int($0.trimmingCharacters(in: .whitespaces)) }.sorted()
        } else if arg.hasPrefix("--scroll-cycles="), let v = Int(arg.dropFirst("--scroll-cycles=".count)) {
            cfg.scrollCycles = max(1, v)
        } else if arg.hasPrefix("--cycles="), let v = Int(arg.dropFirst("--cycles=".count)) {
            cfg.cycles = v
        } else if arg.hasPrefix("--cycle-widths=") {
            let raw = String(arg.dropFirst("--cycle-widths=".count))
            cfg.cycleWidths = raw.split(separator: ",").compactMap { Double($0.trimmingCharacters(in: .whitespaces)) }.map { CGFloat($0) }
        } else if arg.hasPrefix("--room-sequence=") {
            let raw = String(arg.dropFirst("--room-sequence=".count))
            cfg.roomSequence = raw.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }
        } else if arg.hasPrefix("--row-count="), let v = Int(arg.dropFirst("--row-count=".count)) {
            cfg.rowCount = max(50, v)
        }
    }
    return cfg
}

func runTool(_ path: String, _ args: [String]) -> (status: Int32, stdout: String) {
    let proc = Process()
    proc.executableURL = URL(fileURLWithPath: path)
    proc.arguments = args
    let outPipe = Pipe()
    let errPipe = Pipe()
    proc.standardOutput = outPipe
    proc.standardError = errPipe
    do {
        try proc.run()
    } catch {
        return (-1, "")
    }
    let data = outPipe.fileHandleForReading.readDataToEndOfFile()
    _ = errPipe.fileHandleForReading.readDataToEndOfFile()
    proc.waitUntilExit()
    let text = String(data: data, encoding: .utf8) ?? ""
    return (proc.terminationStatus, text)
}

let DOM_PROBE_JS = """
(() => {
  const reasons = {
    overflow_scroll: 0,
    position_sticky: 0,
    position_fixed: 0,
    backdrop_filter: 0,
    contain_layout_style: 0,
    '3d_transform': 0,
    will_change: 0,
    filter_or_mask: 0,
    opacity_or_isolation: 0,
    media_or_canvas: 0
  };
  const all = document.querySelectorAll('*');
  for (let i = 0; i < all.length; i += 1) {
    const el = all[i];
    const tag = el.tagName;
    if (tag === 'IMG' || tag === 'VIDEO' || tag === 'CANVAS' || tag === 'SVG') {
      reasons.media_or_canvas += 1;
    }
    const cs = window.getComputedStyle(el);
    if (!cs) continue;
    if (cs.position === 'sticky') reasons.position_sticky += 1;
    if (cs.position === 'fixed') reasons.position_fixed += 1;
    const bf = cs.backdropFilter || cs.webkitBackdropFilter || 'none';
    if (bf && bf !== 'none') reasons.backdrop_filter += 1;
    if ((cs.overflowY === 'auto' || cs.overflowY === 'scroll' || cs.overflowX === 'auto' || cs.overflowX === 'scroll') &&
        (el.scrollHeight > el.clientHeight + 2 || el.scrollWidth > el.clientWidth + 2)) {
      reasons.overflow_scroll += 1;
    }
    const contain = cs.contain || 'none';
    if (contain !== 'none') reasons.contain_layout_style += 1;
    const tr = cs.transform || 'none';
    if (tr.includes('matrix3d') || tr.includes('translate3d') || tr.includes('translateZ')) {
      reasons['3d_transform'] += 1;
    }
    const wc = cs.willChange || 'auto';
    if (wc !== 'auto' && wc !== 'none') reasons.will_change += 1;
    const flt = cs.filter || 'none';
    const mask = cs.maskImage || cs.webkitMaskImage || 'none';
    const clip = cs.clipPath || 'none';
    if (flt !== 'none' || mask !== 'none' || clip !== 'none') reasons.filter_or_mask += 1;
    const op = parseFloat(cs.opacity || '1');
    if ((Number.isFinite(op) && op < 1 && op > 0) || cs.isolation === 'isolate' || (cs.mixBlendMode && cs.mixBlendMode !== 'normal')) {
      reasons.opacity_or_isolation += 1;
    }
  }
  const frameRows = document.querySelectorAll('.timeline-item-frame').length;
  const mountedRows = frameRows > 0 ? frameRows : document.querySelectorAll('.timeline-view .message').length;
  const scroller = document.querySelector('.timeline-view') || document.querySelector('.timeline-scroll');
  return JSON.stringify({
    dom_node_count: all.length,
    mounted_timeline_rows: mountedRows,
    scroll_top: scroller ? Math.round(scroller.scrollTop) : 0,
    scroll_height: scroller ? Math.round(scroller.scrollHeight) : 0,
    client_height: scroller ? Math.round(scroller.clientHeight) : 0,
    inner_width: window.innerWidth,
    inner_height: window.innerHeight,
    device_pixel_ratio: window.devicePixelRatio || 1,
    dom_reasons: reasons
  });
})()
"""

@available(macOS 14.0, *)
final class DisplayLinkCadenceSampler: NSObject {
    private weak var view: NSView?
    private var link: CADisplayLink?
    private var timestamps: [Double] = []
    private var startedAt: Double = 0

    init(view: NSView) {
        self.view = view
    }

    func start() {
        timestamps = []
        startedAt = CACurrentMediaTime()
        guard let view = view else { return }
        let l = view.displayLink(target: self, selector: #selector(onDisplayLinkCallback(_:)))
        l.add(to: .main, forMode: .common)
        link = l
    }

    @objc private func onDisplayLinkCallback(_ link: CADisplayLink) {
        timestamps.append(link.timestamp)
    }

    func stop() -> [String: Any] {
        link?.invalidate()
        link = nil
        let durationMs = (CACurrentMediaTime() - startedAt) * 1000.0
        var intervals: [Double] = []
        if timestamps.count >= 2 {
            for i in 1..<timestamps.count {
                intervals.append((timestamps[i] - timestamps[i - 1]) * 1000.0)
            }
        }
        let status = timestamps.count >= 2 ? "available" : "unavailable"
        return [
            "status": status,
            "source": "cadisplaylink",
            "duration_ms": durationMs,
            "callback_count": timestamps.count,
            "intervals_ms": intervals
        ]
    }
}

class GraphicsRunnerDelegate: NSObject, NSApplicationDelegate, WKNavigationDelegate {
    let config: RunnerConfig
    var window: NSWindow!
    var webView: WKWebView!
    var startTime = Date()
    var checkpointIndex = 0
    var startedScenario = false
    var displayLinkCadenceSampler: AnyObject?

    init(config: RunnerConfig) {
        self.config = config
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        try? FileManager.default.createDirectory(atPath: config.outDir, withIntermediateDirectories: true)

        let wkConfig = WKWebViewConfiguration()
        wkConfig.websiteDataStore = WKWebsiteDataStore.nonPersistent()
        let frame = NSRect(x: 0, y: 0, width: config.width, height: config.height)
        window = NSWindow(
            contentRect: frame,
            styleMask: [.titled, .closable, .resizable],
            backing: .buffered,
            defer: false
        )
        window.title = "Koushi WKWebView Graphics Attribution"
        window.orderFront(nil)

        webView = WKWebView(frame: frame, configuration: wkConfig)
        webView.navigationDelegate = self
        webView.autoresizingMask = [.width, .height]
        window.contentView = webView

        guard let url = URL(string: config.url) else {
            fputs("Invalid URL: \(config.url)\n", stderr)
            NSApp.terminate(nil)
            return
        }
        webView.load(URLRequest(url: url))
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        if startedScenario { return }
        startedScenario = true
        startTime = Date()
        DispatchQueue.main.asyncAfter(deadline: .now() + 2.0) {
            if self.config.mode == "timeline_3000_rows" {
                self.runTimelineScenario()
            } else {
                self.runStaticControlScenario()
            }
        }
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        fputs("WKWebView navigation failed: \(error.localizedDescription)\n", stderr)
        exit(1)
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        fputs("WKWebView provisional navigation failed: \(error.localizedDescription)\n", stderr)
        exit(1)
    }

    private func getHelperPid(_ selectorName: String) -> pid_t {
        typealias PidFn = @convention(c) (AnyObject, Selector) -> pid_t
        let sel = NSSelectorFromString(selectorName)
        guard webView.responds(to: sel) else { return 0 }
        return unsafeBitCast(webView.method(for: sel), to: PidFn.self)(webView, sel)
    }

    private func getStringSelector(_ selectorName: String) -> String? {
        let sel = NSSelectorFromString(selectorName)
        guard webView.responds(to: sel) else { return nil }
        return webView.perform(sel)?.takeUnretainedValue() as? String
    }

    private func beginDisplayLinkCadence() {
        if #available(macOS 14.0, *), let existing = displayLinkCadenceSampler as? DisplayLinkCadenceSampler {
            _ = existing.stop()
        }
        displayLinkCadenceSampler = nil
        if #available(macOS 14.0, *) {
            guard let webView = webView else { return }
            let sampler = DisplayLinkCadenceSampler(view: webView)
            sampler.start()
            displayLinkCadenceSampler = sampler
        }
    }

    private func finishDisplayLinkCadenceJson() -> String {
        var obj: [String: Any] = ["status": "unavailable", "source": "none"]
        if #available(macOS 14.0, *), let sampler = displayLinkCadenceSampler as? DisplayLinkCadenceSampler {
            obj = sampler.stop()
        }
        displayLinkCadenceSampler = nil
        if let data = try? JSONSerialization.data(withJSONObject: obj, options: []),
           let text = String(data: data, encoding: .utf8) {
            return text
        }
        return "{\"status\":\"unavailable\",\"source\":\"none\"}"
    }

    private func captureCheckpoint(name: String, completion: @escaping () -> Void) {
        let idx = checkpointIndex
        checkpointIndex += 1
        let elapsed = Date().timeIntervalSince(startTime)
        let isoNow = ISO8601DateFormatter().string(from: Date())
        let displayLinkCadenceJson = finishDisplayLinkCadenceJson()

        webView.evaluateJavaScript(DOM_PROBE_JS) { value, _ in
            let domJsonStr = (value as? String) ?? "{}"
            let caTree = self.getStringSelector("_caLayerTreeAsText") ?? ""
            let scrollTree = self.getStringSelector("_scrollingTreeAsText") ?? ""
            let hostPid = getpid()
            let webPid = self.getHelperPid("_webProcessIdentifier")
            let gpuPid = self.getHelperPid("_gpuProcessIdentifier")
            let netPid = self.getHelperPid("_networkProcessIdentifier")
            let scale = Double(self.window.backingScaleFactor)
            let contentSize = self.window.contentLayoutRect.size

            // Run OS memory probes immediately while WKWebView is live at this checkpoint.
            let fpPath = "\(self.config.outDir)/tmp-fp-\(idx).json"
            var fpArgs = ["-j", fpPath, "--swapped", "-p", "\(hostPid)"]
            if webPid > 0 { fpArgs.append(contentsOf: ["-p", "\(webPid)"]) }
            if gpuPid > 0 { fpArgs.append(contentsOf: ["-p", "\(gpuPid)"]) }
            if netPid > 0 { fpArgs.append(contentsOf: ["-p", "\(netPid)"]) }
            let fpRun = runTool("/usr/bin/footprint", fpArgs)
            let fpJsonStr = (try? String(contentsOfFile: fpPath, encoding: .utf8)) ?? ""
            try? FileManager.default.removeItem(atPath: fpPath)

            var vmSummary = ""
            var psLstart = ""
            if webPid > 0 {
                vmSummary = runTool("/usr/bin/vmmap", ["--summary", "\(webPid)"]).stdout
                psLstart = runTool("/bin/ps", ["-p", "\(webPid)", "-o", "lstart="]).stdout.trimmingCharacters(in: .whitespacesAndNewlines)
            }

            let record: [String: Any] = [
                "index": idx,
                "checkpoint": name,
                "scenario": self.config.mode,
                "timestamp_utc": isoNow,
                "elapsed_s": Int(round(elapsed)),
                "window_size": "\(Int(round(contentSize.width)))x\(Int(round(contentSize.height)))",
                "display_scale": scale,
                "host_pid": Int(hostPid),
                "web_pid": Int(webPid),
                "gpu_pid": Int(gpuPid),
                "net_pid": Int(netPid),
                "ps_lstart": psLstart,
                "footprint_exit": Int(fpRun.status),
                "footprint_json": fpJsonStr,
                "vmmap_web_summary": vmSummary,
                "ca_layer_tree": caTree,
                "scrolling_tree": scrollTree,
                "dom_probe_json": domJsonStr,
                "display_link_callback_cadence_json": displayLinkCadenceJson
            ]

            let outFile = "\(self.config.outDir)/checkpoint-\(String(format: "%02d", idx))-\(name).json"
            if let data = try? JSONSerialization.data(withJSONObject: record, options: []) {
                try? data.write(to: URL(fileURLWithPath: outFile))
            }
            print("CHECKPOINT \(idx) \(name) web_pid=\(webPid) gpu_pid=\(gpuPid) scale=\(scale)")
            fflush(stdout)
            completion()
        }
    }

    private func runIdleCheckpoints(offsets: [Int], prevOffset: Int = 0, completion: @escaping () -> Void) {
        guard let next = offsets.first else {
            completion()
            return
        }
        let waitSec = max(0, next - prevOffset)
        DispatchQueue.main.asyncAfter(deadline: .now() + .seconds(waitSec)) {
            let tag = next == 300 ? "after_idle_300s" : "after_idle_\(next)s"
            self.captureCheckpoint(name: tag) {
                self.runIdleCheckpoints(offsets: Array(offsets.dropFirst()), prevOffset: next, completion: completion)
            }
        }
    }

    private func runStaticControlScenario() {
        captureCheckpoint(name: "before") {
            DispatchQueue.main.asyncAfter(deadline: .now() + 2.0) {
                self.captureCheckpoint(name: "after_immediate") {
                    self.runIdleCheckpoints(offsets: self.config.idleCheckpointsSeconds) {
                        NSApp.terminate(nil)
                    }
                }
            }
        }
    }

    private func evalAsyncJs(_ body: String, completion: @escaping (Any?) -> Void) {
        webView.callAsyncJavaScript(body, arguments: [:], in: nil, in: .page) { result in
            switch result {
            case .success(let val):
                completion(val)
            case .failure(let err):
                fputs("Async JS error: \(err.localizedDescription)\n", stderr)
                completion(nil)
            }
        }
    }

    private func runTimelineScenario() {
        let seedJs = """
        const waitReady = () => new Promise((resolve) => {
          const check = () => {
            if (window.__harness && document.querySelector('.timeline-view')) return resolve();
            setTimeout(check, 100);
          };
          check();
        });
        await waitReady();
        const ACCOUNT_KEY = '@harness-user:example.invalid';
        const ROOM_A_ID = '!harness-room:example.invalid';
        const ROOM_B_ID = '!synthetic-room-b:example.invalid';
        const makeItem = (prefix, idx) => ({
          id: { Event: { event_id: '$' + prefix + '-' + idx + ':example.invalid' } },
          sender: idx % 2 === 0 ? ACCOUNT_KEY : '@member-2:example.invalid',
          sender_label: idx % 2 === 0 ? 'Member 1' : 'Member 2',
          body: 'Synthetic timeline message #' + idx + '\\nRow payload with wrapped copy to exercise virtualized measurement and layer tiling across width changes.',
          timestamp_ms: 1800100000000 + idx * 1000,
          in_reply_to_event_id: null,
          thread_root: null,
          thread_summary: null,
          reactions: idx % 7 === 0 ? [{ key: '👍', count: 2, includes_self: false, senders: [] }] : [],
          can_react: true,
          is_redacted: false,
          is_hidden: false,
          can_redact: true,
          is_edited: false,
          can_edit: true,
          send_state: null
        });
        const roomAItems = Array.from({ length: \(config.rowCount) }, (_, i) => makeItem('rooma', i));
        const roomBItems = Array.from({ length: 12 }, (_, i) => makeItem('roomb', i));

        window.__koushi2504 = {
          ROOM_A_ID,
          ROOM_B_ID,
          roomAKey: { account_key: ACCOUNT_KEY, kind: { Room: { room_id: ROOM_A_ID } } },
          roomBKey: { account_key: ACCOUNT_KEY, kind: { Room: { room_id: ROOM_B_ID } } },
          roomAItems,
          roomBItems,
          generation: 1,
          async switchRoom(nextRoomId, nextRoomName) {
            const snap = window.__harness.currentSnapshot();
            const rooms = snap.state.domain.rooms.some((r) => r.room_id === nextRoomId)
              ? snap.state.domain.rooms
              : [
                  ...snap.state.domain.rooms,
                  {
                    room_id: nextRoomId,
                    display_name: nextRoomName,
                    display_label: nextRoomName,
                    original_display_label: nextRoomName,
                    avatar: null,
                    is_dm: false,
                    dm_user_ids: [],
                    tags: { favourite: null, low_priority: null },
                    unread_count: 0,
                    notification_count: 0,
                    highlight_count: 0,
                    parent_space_ids: [],
                    dm_space_ids: [],
                    is_encrypted: false,
                    joined_members: 2
                  }
                ];
            window.__harness.setSnapshot({
              ...snap,
              state: {
                ...snap.state,
                domain: { ...snap.state.domain, rooms },
                ui: {
                  ...snap.state.ui,
                  navigation: { ...snap.state.ui.navigation, active_space_id: null, active_room_id: nextRoomId },
                  timeline: {
                    ...snap.state.ui.timeline,
                    room_id: nextRoomId,
                    is_subscribed: true,
                    composer: { ...snap.state.ui.timeline.composer, pending_transaction_id: null, draft: '', mode: 'Plain' }
                  },
                  thread: { kind: 'closed' },
                  threads_list: { kind: 'closed' },
                  focused_context: { kind: 'closed' }
                }
              }
            });
            window.__harness.pushStateUpdate();
            await new Promise((r) => setTimeout(r, 80));
            this.generation += 1;
            const isA = nextRoomId === ROOM_A_ID;
            await window.__harness.pushCoreEvent({
              kind: 'Timeline',
              event: {
                InitialItems: {
                  request_id: null,
                  key: isA ? this.roomAKey : this.roomBKey,
                  generation: this.generation,
                  items: isA ? this.roomAItems : this.roomBItems
                }
              }
            });
          }
        };

        await window.__harness.pushCoreEvent({
          kind: 'Timeline',
          event: { InitialItems: { request_id: null, key: window.__koushi2504.roomAKey, generation: 1, items: roomAItems } }
        });
        await new Promise((r) => setTimeout(r, 300));
        const scroller = document.querySelector('.timeline-view');
        return 'seeded:scrollHeight=' + (scroller ? scroller.scrollHeight : 0);
        """

        evalAsyncJs(seedJs) { res in
            print("SEED_RESULT=\(res ?? "nil")")
            fflush(stdout)
            DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) {
                self.captureCheckpoint(name: "before") {
                    self.runScrollPhase()
                }
            }
        }
    }

    private func runScrollPhase() {
        let scrollJs = """
        const scroller = document.querySelector('.timeline-view');
        if (!scroller) return 'no_scroller';
        const maxTop = Math.max(0, scroller.scrollHeight - scroller.clientHeight);
        const steps = 18;
        for (let c = 0; c < \(config.scrollCycles); c += 1) {
          for (let s = 0; s <= steps; s += 1) {
            const frac = 1 - (s / steps);
            scroller.scrollTop = Math.round(maxTop * frac);
            await new Promise((r) => requestAnimationFrame(() => setTimeout(r, 30)));
          }
          for (let s = 0; s <= steps; s += 1) {
            const frac = s / steps;
            scroller.scrollTop = Math.round(maxTop * frac);
            await new Promise((r) => requestAnimationFrame(() => setTimeout(r, 30)));
          }
        }
        return 'scrolled:' + Math.round(scroller.scrollTop) + '/' + Math.round(scroller.scrollHeight);
        """
        evalAsyncJs(scrollJs) { res in
            print("SCROLL_RESULT=\(res ?? "nil")")
            fflush(stdout)
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.8) {
                self.captureCheckpoint(name: "after_scroll") {
                    self.runCyclePhase(cycle: 1)
                }
            }
        }
    }

    private func runCyclePhase(cycle: Int) {
        if cycle > config.cycles {
            self.runLeaveRoomAndIdlePhase()
            return
        }
        self.beginDisplayLinkCadence()
        let widths = config.cycleWidths.isEmpty ? [1440, 960, 1120, config.width] : config.cycleWidths
        self.runWidthChangeStep(widths: widths, idx: 0) {
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) {
                self.captureCheckpoint(name: "cycle_\(cycle)_width") {
                    self.beginDisplayLinkCadence()
                    self.runRoomChangeStep {
                        DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) {
                            self.captureCheckpoint(name: "cycle_\(cycle)_room") {
                                self.runCyclePhase(cycle: cycle + 1)
                            }
                        }
                    }
                }
            }
        }
    }

    private func runWidthChangeStep(widths: [CGFloat], idx: Int, completion: @escaping () -> Void) {
        if idx >= widths.count {
            completion()
            return
        }
        self.window.setContentSize(NSSize(width: widths[idx], height: self.config.height))
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.25) {
            self.runWidthChangeStep(widths: widths, idx: idx + 1, completion: completion)
        }
    }

    private func runRoomChangeStep(completion: @escaping () -> Void) {
        let switchJs = """
        const h = window.__koushi2504;
        if (!h) return 'no_helper';
        await h.switchRoom(h.ROOM_B_ID, '\(config.roomSequence.count > 1 ? config.roomSequence[1] : "Room B")');
        await new Promise((r) => setTimeout(r, 250));
        await h.switchRoom(h.ROOM_A_ID, '\(config.roomSequence.count > 2 ? config.roomSequence[2] : "Room A")');
        await new Promise((r) => setTimeout(r, 250));
        const scroller = document.querySelector('.timeline-view');
        if (scroller) {
          scroller.scrollTop = Math.round((scroller.scrollHeight - scroller.clientHeight) * 0.4);
        }
        await new Promise((r) => setTimeout(r, 150));
        return 'switched';
        """
        evalAsyncJs(switchJs) { res in
            print("SWITCH_RESULT=\(res ?? "nil")")
            fflush(stdout)
            completion()
        }
    }

    private func runLeaveRoomAndIdlePhase() {
        let leaveJs = """
        const h = window.__koushi2504;
        if (!h) return 'no_helper';
        await h.switchRoom(h.ROOM_B_ID, 'Synthetic Room B');
        await new Promise((r) => setTimeout(r, 250));
        const scroller = document.querySelector('.timeline-view');
        return 'left_room:scrollHeight=' + (scroller ? scroller.scrollHeight : 0);
        """
        evalAsyncJs(leaveJs) { res in
            print("LEAVE_RESULT=\(res ?? "nil")")
            fflush(stdout)
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.8) {
                self.captureCheckpoint(name: "after_leave_room_immediate") {
                    self.runIdleCheckpoints(offsets: self.config.idleCheckpointsSeconds) {
                        NSApp.terminate(nil)
                    }
                }
            }
        }
    }
}

let cfg = parseArgs()
let app = NSApplication.shared
app.setActivationPolicy(.accessory)
let delegate = GraphicsRunnerDelegate(config: cfg)
app.delegate = delegate
app.run()
