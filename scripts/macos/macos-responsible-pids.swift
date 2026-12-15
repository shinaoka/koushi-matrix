// Non-root macOS process responsibility lookup helper (Refs #2503, #2504).
//
// Calls `responsibility_get_pid_responsible_for_pid` for a list of candidate
// WebKit XPC helper PIDs so Node can attribute `com.apple.WebKit.WebContent`,
// `com.apple.WebKit.GPU`, and `com.apple.WebKit.Networking` processes to a
// specific Koushi native host PID without requiring `sudo launchctl procinfo`.
//
// Usage: macos-responsible-pids <pid1> <pid2> ...
// Output: JSON object {"responsible_by_pid": {"<pid>": <responsible_pid>}}

import Darwin
import Foundation

@_silgen_name("responsibility_get_pid_responsible_for_pid")
func responsibility_get_pid_responsible_for_pid(_ pid: pid_t) -> pid_t

var result: [String: Int32] = [:]
for arg in CommandLine.arguments.dropFirst() {
    if let pid = Int32(arg), pid > 0 {
        let resp = responsibility_get_pid_responsible_for_pid(pid)
        if resp > 0 {
            result[String(pid)] = resp
        }
    }
}

let payload: [String: Any] = ["responsible_by_pid": result]
if let data = try? JSONSerialization.data(withJSONObject: payload, options: [.sortedKeys]),
   let text = String(data: data, encoding: .utf8) {
    print(text)
} else {
    fputs("Failed to serialize responsible PID map\n", stderr)
    exit(1)
}
