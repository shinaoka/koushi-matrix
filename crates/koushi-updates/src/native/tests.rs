use wiremock::{Mock, MockServer, ResponseTemplate, matchers::path};

use super::*;

/// The example of the `minisign-verify` documentation: a signature of `test`.
const KEY: &str = "untrusted comment: minisign public key E7620F1842B4E81F
RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
const SIGNATURE: &str = "untrusted comment: signature from minisign secret key
RUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=
trusted comment: timestamp:1556193335\tfile:test
y/rUw2y8/hOUYjZU71eHp/Wo1KZ40fGy2VJEDl34XMJM+TX48Ss/17u3IvIfbVR1FkZZSNCisQbuQY+bHwhEBg==";

fn wrapped(text: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(text)
}

fn feeds(current: &str) -> Feeds {
    Feeds::with(&wrapped(KEY), current, true, false).unwrap()
}

fn notification_feeds(current: &str) -> Feeds {
    Feeds::with(&wrapped(KEY), current, false, false).unwrap()
}

async fn serve(server: &MockServer, feed: &str, version: &str, archive: &str) {
    let manifest = serde_json::json!({
        "version": version,
        "pub_date": "2026-01-01T00:00:00Z",
        "platforms": { "darwin-aarch64": {
            "signature": wrapped(SIGNATURE),
            "url": format!("{}/archive", server.uri()),
        }},
    });
    Mock::given(path(feed))
        .respond_with(ResponseTemplate::new(200).set_body_json(manifest))
        .mount(server)
        .await;
    Mock::given(path("/archive"))
        .respond_with(ResponseTemplate::new(200).set_body_string(archive))
        .mount(server)
        .await;
}

#[tokio::test]
async fn the_newest_release_of_all_feeds_is_downloaded_and_checked() {
    let server = MockServer::start().await;
    serve(&server, "/stable", "1.0.0", "test").await;
    serve(&server, "/beta", "1.1.0-beta.2", "test").await;
    let (stable, beta) = (
        format!("{}/stable", server.uri()),
        format!("{}/beta", server.uri()),
    );
    let feeds = feeds("1.0.0");
    let both = [stable.as_str(), beta.as_str()];
    let found = feeds.check(&both, "darwin-aarch64").await.unwrap().unwrap();
    assert_eq!(found.version, "1.1.0-beta.2");
    assert!(!found.notification_only);
    assert_eq!(found.release_url, None);
    assert_eq!(feeds.download(&found.update).await.unwrap(), b"test");

    // Nothing newer, and nothing for this computer.
    let stable = [stable.as_str()];
    assert!(
        feeds
            .check(&stable, "darwin-aarch64")
            .await
            .unwrap()
            .is_none()
    );
    assert!(feeds.check(&both, "linux-x86_64").await.unwrap().is_none());
}

#[tokio::test]
async fn an_archive_that_was_not_signed_is_refused() {
    let server = MockServer::start().await;
    serve(&server, "/feed", "2.0.0", "tampered").await;
    let feed = format!("{}/feed", server.uri());
    let feeds = feeds("1.0.0");
    let found = feeds.check(&[&feed], "darwin-aarch64").await.unwrap();
    assert!(feeds.download(&found.unwrap().update).await.is_err());
}

#[tokio::test]
async fn a_feed_that_fails_is_not_taken_for_no_release() {
    let server = MockServer::start().await;
    serve(&server, "/odd", "not a version", "test").await;
    for feed in ["/missing", "/odd"] {
        let feed = format!("{}{feed}", server.uri());
        assert!(
            feeds("1.0.0")
                .check(&[&feed], "darwin-aarch64")
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn non_installable_feeds_produce_notification_only_candidate_and_refuse_download() {
    let server = MockServer::start().await;
    serve(&server, "/stable", "1.0.0", "test").await;
    serve(&server, "/beta", "1.1.0-beta.2", "test").await;
    let (stable, beta) = (
        format!("{}/stable", server.uri()),
        format!("{}/beta", server.uri()),
    );
    let feeds = notification_feeds("1.0.0");
    let both = [stable.as_str(), beta.as_str()];
    let found = feeds.check(&both, "darwin-aarch64").await.unwrap().unwrap();
    assert_eq!(found.version, "1.1.0-beta.2");
    assert!(found.notification_only);
    assert_eq!(
        found.release_url.as_deref(),
        Some("https://github.com/shinaoka/koushi-matrix/releases/tag/v1.1.0-beta.2")
    );
    assert!(feeds.download(&found.update).await.is_err());
    assert!(
        super::tests::feeds("1.0.0")
            .download(&found.update)
            .await
            .is_err()
    );
    assert!(
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .all(|request| request.url.path() != "/archive")
    );
}

#[tokio::test]
async fn only_encrypted_connections_are_used() {
    let server = MockServer::start().await;
    serve(&server, "/feed", "2.0.0", "test").await;
    let feeds = Feeds::new(&wrapped(KEY), "1.0.0", true).unwrap();
    let feed = format!("{}/feed", server.uri());
    assert!(feeds.check(&[&feed], "darwin-aarch64").await.is_err());
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[test]
fn an_archive_signed_for_another_version_is_refused() {
    let version = "1.2.3".parse().unwrap();
    assert!(signed_for("timestamp:1\tfile:a\tversion:1.2.3", &version));
    assert!(signed_for("timestamp:1\tversion:v1.2.3", &version));
    assert!(!signed_for("timestamp:1\tversion:1.2.2", &version));
    // From tools that did not name it.
    assert!(signed_for("timestamp:1\tfile:a", &version));
}

#[test]
fn a_build_without_a_usable_key_has_no_feeds() {
    assert!(Feeds::new("", "1.0.0", true).is_none());
    assert!(Feeds::new(&wrapped("nonsense"), "1.0.0", true).is_none());
    assert!(Feeds::new(&wrapped(KEY), "nonsense", true).is_none());
    assert!(Feeds::new("", "1.0.0", false).is_none());
}

/// A throwaway minisign key generated only for this test; its private key is
/// not kept. Its signature names version `0.43.0-beta.7`.
const WINDOWS_PUBLIC_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXkgRTBEMzA5NzM3QjNGNDhDRgpSV1RQU0Q5N2N3blQ0QS9WR0ttZThUUnVaQTBBY2YybFd3aDI2RGZwZVNMUndQNlhwWFpxbGlGeQo=";
const WINDOWS_SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIG1pbmlzaWduIHNlY3JldCBrZXkKUlVUUFNEOTdjd25UNEpvOXR6SXZqQnpjb0hzaWg4YXNIdmpManVjZTNPZ2NKRmJMdkJ3T2s5UC96MVcrWllJM0ZIdktXeitEYjR4czhWNDF6dk9iN2FjNG1WT1pWQ0szZndRPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzkwMDAwMDAwCWZpbGU6S291c2hpLXdpbmRvd3MteDY0LXVuc2lnbmVkLmV4ZQl2ZXJzaW9uOjAuNDMuMC1iZXRhLjcKNnh6am9RZlk5Z2N2ZWxWVjg4L3IyQ0lMc1NlcmMwdXN6YVYvVyt6bE1QUjJOMzRhRWx3RUVlbkkvc1BDblZOQXlZVzRTVGoyQTl6bEtiTFh5dVBmQkE9PQo=";
const WINDOWS_INSTALLER: &[u8] = b"MZ-synthetic-windows-installer-0.43.0-beta.7";

#[tokio::test]
async fn a_windows_beta_checks_downloads_verifies_and_stages_the_signed_installer() {
    let server = MockServer::start().await;
    let manifest = serde_json::json!({
        "version": "0.43.0-beta.7",
        "pub_date": "2026-01-01T00:00:00Z",
        "platforms": {
            "darwin-aarch64": {
                "signature": wrapped(SIGNATURE),
                "url": format!("{}/Koushi-macos-arm64.app.tar.gz", server.uri()),
            },
            "windows-x86_64": {
                "signature": WINDOWS_SIGNATURE,
                "url": format!("{}/Koushi-windows-x64-unsigned.exe", server.uri()),
            },
        },
    });
    Mock::given(path("/latest-beta.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(manifest))
        .mount(&server)
        .await;
    Mock::given(path("/Koushi-macos-arm64.app.tar.gz"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"test".to_vec()))
        .mount(&server)
        .await;
    Mock::given(path("/Koushi-windows-x64-unsigned.exe"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(WINDOWS_INSTALLER.to_vec()))
        .mount(&server)
        .await;

    let feed = format!("{}/latest-beta.json", server.uri());
    let feeds = Feeds::with(WINDOWS_PUBLIC_KEY, "0.43.0-beta.6", true, false).unwrap();
    let found = feeds
        .check(&[&feed], "windows-x86_64")
        .await
        .unwrap()
        .expect("the Windows beta is offered");
    assert_eq!(found.version, "0.43.0-beta.7");
    assert!(!found.notification_only);
    assert_eq!(found.release_url, None);
    let archive = feeds.download(&found.update).await.unwrap();
    assert_eq!(archive, WINDOWS_INSTALLER);

    let arguments = [
        "--data-dir".to_owned(),
        r"C:\Users\Me\Koushi Data".to_owned(),
        "/callback?state=/R".to_owned(),
    ];
    let mut launched = None;
    let result = windows::install_with(&archive, &found.update, &arguments, |path, arguments| {
        assert_eq!(
            path.extension().and_then(|extension| extension.to_str()),
            Some("exe")
        );
        assert_eq!(std::fs::read(path).unwrap(), WINDOWS_INSTALLER);
        launched = Some(
            arguments
                .iter()
                .map(|argument| argument.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
        );
        Ok(())
    });
    assert_eq!(result, Ok(()));
    assert_eq!(
        launched.unwrap(),
        [
            "/P",
            "/UPDATE",
            "/R",
            "/ARGS",
            "--data-dir",
            r"C:\Users\Me\Koushi Data",
            "/callback?state=/R",
        ]
    );

    // Another key refuses the validly signed Windows installer.
    let other_key = Feeds::with(&wrapped(KEY), "0.43.0-beta.6", true, false).unwrap();
    let other_found = other_key
        .check(&[&feed], "windows-x86_64")
        .await
        .unwrap()
        .unwrap();
    assert!(other_key.download(&other_found.update).await.is_err());

    // macOS keeps reading its own entry from the same mixed feed.
    let mac_feeds = Feeds::with(&wrapped(KEY), "0.43.0-beta.6", true, false).unwrap();
    let mac = mac_feeds
        .check(&[&feed], "darwin-aarch64")
        .await
        .unwrap()
        .expect("the macOS entry is still offered");
    assert_eq!(mac_feeds.download(&mac.update).await.unwrap(), b"test");
    assert!(
        feeds
            .check(&[&feed], "linux-x86_64")
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn a_tampered_windows_installer_is_refused() {
    let server = MockServer::start().await;
    let manifest = serde_json::json!({
        "version": "0.43.0-beta.7",
        "pub_date": "2026-01-01T00:00:00Z",
        "platforms": { "windows-x86_64": {
            "signature": WINDOWS_SIGNATURE,
            "url": format!("{}/Koushi-windows-x64-unsigned.exe", server.uri()),
        }},
    });
    Mock::given(path("/latest-beta.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(manifest))
        .mount(&server)
        .await;
    Mock::given(path("/Koushi-windows-x64-unsigned.exe"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"tampered".to_vec()))
        .mount(&server)
        .await;

    let feed = format!("{}/latest-beta.json", server.uri());
    let feeds = Feeds::with(WINDOWS_PUBLIC_KEY, "0.43.0-beta.6", true, false).unwrap();
    let found = feeds
        .check(&[&feed], "windows-x86_64")
        .await
        .unwrap()
        .unwrap();
    assert!(feeds.download(&found.update).await.is_err());
}

#[test]
fn a_notification_only_windows_release_cannot_be_staged() {
    let release = Release {
        version: "0.43.0-beta.7".parse().unwrap(),
        url: String::new(),
        signature: String::new(),
        can_install: false,
    };
    assert_eq!(
        windows::install_with(WINDOWS_INSTALLER, &release, &[], |_, _| panic!(
            "must not launch"
        )),
        Err(())
    );
}
