use wiremock::{Mock, MockServer, ResponseTemplate, matchers::path};

use super::*;

/// A throwaway minisign key generated only for these tests; its private key is
/// not kept. The versioned signatures below were made with it, with
/// `--app-version`.
const KEY: &str = "untrusted comment: minisign public key: 15CAFD5612981D45
RWRFHZgSVv3KFTrw26ThfkJetqpfYTlGz/Z7ZnimQgP3mZg69SBXkbDm";
/// Another key, not the one the releases are signed with.
const OTHER_KEY: &str = "untrusted comment: minisign public key E7620F1842B4E81F
RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
/// A signature from an older tool that names no version, over `test`.
const LEGACY_SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVSRkhaZ1NWdjNLRldjamVwOTlLM1FDZmZ4R1dWTHM5REVENHZEcTBjbW9SL1BEcGJ5S1VRWUVyL2hMbG5uQVdFS2lydndJMzhBTFBNQUxKczUrTUNnaFZYNE5IOHZaV3dnPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk4NDU4MTk3CWZpbGU6dGVzdC5iaW4KQzdsZlhQZnBVR0p1czBYVHRGNmFRT3F3OGcyRmNHU1Y4S2tjai9FYmxGL3VlR3diQmZMV3ZJNXlDQjNmMCtScWd0aVQ0VGZtZWd5WDNjYTZnMHFhQVE9PQo=";
const SIGNATURE_1_0_0: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVSRkhaZ1NWdjNLRlphbVpWb2todDd3OTRaS0krVUJzNEo2SzA2VFRIbGFDRGtIODg4UEIxcGsrKzZBUG1kYkY0Z2ovZmRUQU5wTFdmTUVZY2JDWEt3bDR5YWx1WUFIc3dRPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk4NDU4MTMwCWZpbGU6dGVzdC5iaW4JdmVyc2lvbjoxLjAuMApNQ1A3SlRhd2VRV3ZoSFdrdXc0ejZaSkpycDVJTVFRSFNjRFcvZThHcTU3ZWROTkwwOGU0Q3pjQ0U1WnlJMVJicFlnOEY0WFB1d0I3MVU1N3V4NnVDQT09Cg==";
const SIGNATURE_1_1_0_BETA_2: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVSRkhaZ1NWdjNLRlpIazhPbmViUXMwUks3ZTk3VE8zVjU5QVl5MXJURCtLUjF3VlhXaWJqdUdWL0RJSVU5UWt1Q0cvWDJCZ3V4UUN3K2s3UjNicUZkWXRqZDJodGVQTUFFPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk4NDU4MTMxCWZpbGU6dGVzdC5iaW4JdmVyc2lvbjoxLjEuMC1iZXRhLjIKR0d3R2wrbzlTTUU3aHlMVXRBU0lWUnBUSjFDWnJVdnF3dWNTM0lTNjhXWElpYndqb0hiZnFDS2Vhdnp0R2dDT3R5bUJBRlFPN0Z4K0k5MFovRXVMQlE9PQo=";
const SIGNATURE_2_0_0: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVSRkhaZ1NWdjNLRlZ0MDM2bFUzaEFxT0U5MWNMVUpZZnRtZ0VKOFBXTGwvMDg2aGRFRWZXR094cHNPTGZUeW9nTUFrTlNpbHQzYW9mMHRaWFZJb29lWWtMUDFURUxuRFFZPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk4NDU4MTMxCWZpbGU6dGVzdC5iaW4JdmVyc2lvbjoyLjAuMApGTWFxVWVaS3psR1VSd29QUjNsd29jclFPT2tEU1BsNlUrL2xoSDVjMFVRTzRUNnhYVG9EVUI1WlJUQnQwQXBnc1UrcWRTRDVGZzlGdjdTNHZGUVFEUT09Cg==";
const SIGNATURE_0_43_0_BETA_7: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVSRkhaZ1NWdjNLRlpSZU9JeHVheU5sclgvYmQwVTZvcEM4V0RDMVI0cEJ0bk1PMzAxdEdoQ0hKdTlFOWllNGkrbVRGcFNtRUFIOThiTzkxeFhiVEJKSmVmSVhyWndMa1FzPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk4NDU4MTMxCWZpbGU6dGVzdC5iaW4JdmVyc2lvbjowLjQzLjAtYmV0YS43Cmx2Rm5KMk1laEJ4R2xtT2ZYWmt4ZDVUaXF6UklIZGdqZ2tsSzlXcGNtZDFTdnRDdEJ0MzhiMzlwbkhRWDdFMUwxQzh3VHMwb2tnR3c4Y1l4ZUxvRkN3PT0K";
const SIGNATURE_WINDOWS: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVSRkhaZ1NWdjNLRmQzeVpyNTZ1cm9rQk5XV0VVajNjODRQb3JpZiswUUFvdnBEdlZkSUdnSkRXQ0hCY0M0czE3R2kzbmZTZ0FQMWhtc3NocjRVTnRoOWdKQ2c2d0N2aVE0PQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk4NDU4MTMyCWZpbGU6d2luLmJpbgl2ZXJzaW9uOjAuNDMuMC1iZXRhLjcKMWpLdlhEMWpVR24vVm4wd01GbDZQT3dMdWRsNDAxSlloY3U1ZURCdEtGb1RqYW05ZVpiVlZVb3B0YzlUbXM1WDRmV0M1czBTZ08vSlM5Mk9MekMwRGc9PQo=";

fn signature_for(version: &str) -> &'static str {
    match version {
        "1.0.0" => SIGNATURE_1_0_0,
        "1.1.0-beta.2" => SIGNATURE_1_1_0_BETA_2,
        "0.43.0-beta.7" => SIGNATURE_0_43_0_BETA_7,
        _ => SIGNATURE_2_0_0,
    }
}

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
            "signature": signature_for(version),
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
    assert!(signed_for(
        "timestamp:1\tfile:a\tversion:1.2.3",
        &version,
        true
    ));
    assert!(signed_for("timestamp:1\tversion:v1.2.3", &version, true));
    assert!(!signed_for("timestamp:1\tversion:1.2.2", &version, true));
    // From tools that did not name it: Windows refuses, macOS looks inside.
    assert!(!signed_for("timestamp:1\tfile:a", &version, true));
    assert!(signed_for("timestamp:1\tfile:a", &version, false));
}

#[tokio::test]
async fn a_windows_archive_without_a_signed_version_is_refused() {
    let server = MockServer::start().await;
    let manifest = serde_json::json!({
        "version": "2.0.0",
        "pub_date": "2026-01-01T00:00:00Z",
        "platforms": {
            "darwin-aarch64": {
                "signature": LEGACY_SIGNATURE,
                "url": format!("{}/archive", server.uri()),
            },
            "windows-x86_64": {
                "signature": LEGACY_SIGNATURE,
                "url": format!("{}/archive", server.uri()),
            },
        },
    });
    Mock::given(path("/feed"))
        .respond_with(ResponseTemplate::new(200).set_body_json(manifest))
        .mount(&server)
        .await;
    Mock::given(path("/archive"))
        .respond_with(ResponseTemplate::new(200).set_body_string("test"))
        .mount(&server)
        .await;
    let feed = format!("{}/feed", server.uri());
    let feeds = feeds("1.0.0");
    let windows = feeds
        .check(&[&feed], "windows-x86_64")
        .await
        .unwrap()
        .unwrap();
    assert!(feeds.download(&windows.update).await.is_err());
    // macOS keeps accepting signatures from older tools without a version.
    let mac = feeds
        .check(&[&feed], "darwin-aarch64")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(feeds.download(&mac.update).await.unwrap(), b"test");
}

#[test]
fn a_build_without_a_usable_key_has_no_feeds() {
    assert!(Feeds::new("", "1.0.0", true).is_none());
    assert!(Feeds::new(&wrapped("nonsense"), "1.0.0", true).is_none());
    assert!(Feeds::new(&wrapped(KEY), "nonsense", true).is_none());
    assert!(Feeds::new("", "1.0.0", false).is_none());
}

const WINDOWS_INSTALLER: &[u8] = b"MZ-synthetic-windows-installer-0.43.0-beta.7";

#[tokio::test]
async fn a_windows_beta_checks_downloads_verifies_and_stages_the_signed_installer() {
    let server = MockServer::start().await;
    let manifest = serde_json::json!({
        "version": "0.43.0-beta.7",
        "pub_date": "2026-01-01T00:00:00Z",
        "platforms": {
            "darwin-aarch64": {
                "signature": SIGNATURE_0_43_0_BETA_7,
                "url": format!("{}/Koushi-macos-arm64.app.tar.gz", server.uri()),
            },
            "windows-x86_64": {
                "signature": SIGNATURE_WINDOWS,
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
    let feeds = Feeds::with(&wrapped(KEY), "0.43.0-beta.6", true, false).unwrap();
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
    let other_key = Feeds::with(&wrapped(OTHER_KEY), "0.43.0-beta.6", true, false).unwrap();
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
            "signature": SIGNATURE_WINDOWS,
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
    let feeds = Feeds::with(&wrapped(KEY), "0.43.0-beta.6", true, false).unwrap();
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
        requires_signed_version: true,
    };
    assert_eq!(
        windows::install_with(WINDOWS_INSTALLER, &release, &[], |_, _| panic!(
            "must not launch"
        )),
        Err(())
    );
}
