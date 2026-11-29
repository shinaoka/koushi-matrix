//! The Pi extension package stays in step with the launcher's IPC protocol and
//! never stores a profile choice (#2127). The package is TypeScript and its own
//! tests run under `npm test` in `pi-extension/`; this pins the one fact both
//! sides must agree on.

const PACKAGE_JSON: &str = include_str!("../pi-extension/package.json");

#[test]
fn the_package_declares_the_protocol_the_launcher_speaks() {
    let manifest: serde_json::Value = serde_json::from_str(PACKAGE_JSON).expect("json");
    assert_eq!(
        manifest["koushi"]["ipcProtocol"],
        koushi_mcp::wire::PROTOCOL_VERSION,
        "a protocol change must move the Pi extension with it (pi-extension/src/wire.ts)"
    );
}

#[test]
fn the_package_loads_one_extension_and_stores_no_profile() {
    let manifest: serde_json::Value = serde_json::from_str(PACKAGE_JSON).expect("json");
    assert_eq!(manifest["pi"]["extensions"][0], "./src/extension.ts");
    assert!(!PACKAGE_JSON.contains("\"secret\""));
    assert!(!PACKAGE_JSON.contains("\"profile\""));
}
