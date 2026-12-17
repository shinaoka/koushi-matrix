use super::*;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn two_frame_fixture_gif() -> Vec<u8> {
    vec![
        b'G', b'I', b'F', b'8', b'9', b'a', 0x02, 0x00, 0x02, 0x00, 0x80, 0x00, 0x00, 0xFF, 0x00,
        0x00, 0x00, 0x00, 0xFF, 0x21, 0xFF, 0x0B, b'N', b'E', b'T', b'S', b'C', b'A', b'P', b'E',
        b'2', b'.', b'0', 0x03, 0x01, 0x00, 0x00, 0x00, 0x21, 0xF9, 0x04, 0x04, 0x0A, 0x00, 0x00,
        0x00, 0x2C, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x02, 0x00, 0x00, 0x02, 0x02, 0x44, 0x01,
        0x00, 0x21, 0xF9, 0x04, 0x04, 0x0A, 0x00, 0x00, 0x00, 0x2C, 0x00, 0x00, 0x00, 0x00, 0x02,
        0x00, 0x02, 0x00, 0x00, 0x02, 0x02, 0x4C, 0x01, 0x00, 0x3B,
    ]
}

#[test]
fn giphy_media_host_allowlist_accepts_only_giphy_media_hosts_and_https() {
    assert!(is_allowed_giphy_media_url(
        "https://media.giphy.com/media/abc123/giphy.gif",
        None
    ));
    assert!(is_allowed_giphy_media_url(
        "https://media0.giphy.com/media/abc123/200w.gif",
        None
    ));
    assert!(is_allowed_giphy_media_url(
        "https://media4.giphy.com/media/abc123/giphy.gif",
        None
    ));
    assert!(is_allowed_giphy_media_url(
        "https://i.giphy.com/abc123.gif",
        None
    ));

    for disallowed in [
        "http://media.giphy.com/media/abc/giphy.gif",
        "https://evil.example.invalid/cat.gif",
        "https://media.giphy.com.evil.example/cat.gif",
        "https://media.giphy.com:8443/media/abc/giphy.gif",
        "https://user:pass@media.giphy.com/media/abc/giphy.gif",
        "https://media.giphy.com/media/abc/page.html",
        "https://giphy.com/gifs/abc",
        "https://api.giphy.com/v1/gifs/trending.gif",
    ] {
        assert!(
            !is_allowed_giphy_media_url(disallowed, None),
            "expected disallowed URL: {disallowed}"
        );
    }
}

#[test]
fn extract_allowed_remote_gifs_respects_opt_in_and_domain_allowlist() {
    let provider = GiphyProvider::production();
    let giphy_url = "https://media.giphy.com/media/abc123/giphy.gif";
    let arbitrary_url = "https://tracker.example.invalid/pixel.gif";

    assert!(extract_allowed_remote_gifs(giphy_url, false, &provider).is_empty());

    let standalone = extract_allowed_remote_gifs(giphy_url, true, &provider);
    assert_eq!(standalone.len(), 1);
    assert_eq!(standalone[0].url, giphy_url);
    assert!(standalone[0].standalone);

    let with_caption = extract_allowed_remote_gifs(
        &format!("check this out {giphy_url} and {arbitrary_url}"),
        true,
        &provider,
    );
    assert_eq!(with_caption.len(), 1);
    assert_eq!(with_caption[0].url, giphy_url);
    assert!(!with_caption[0].standalone);

    assert!(extract_allowed_remote_gifs(arbitrary_url, true, &provider).is_empty());
}

#[tokio::test]
async fn giphy_provider_queries_trending_and_search_with_rating_and_fetches_gif() {
    let server = MockServer::start().await;
    let base = server.uri();
    let media_url = format!("{base}/media/test1/giphy.gif");
    let preview_url = format!("{base}/media/test1/200w.gif");
    let disallowed_url = "https://tracker.example.invalid/nope.gif";

    Mock::given(method("GET"))
        .and(path("/v1/gifs/search"))
        .and(query_param("api_key", "synthetic-test-key"))
        .and(query_param("q", "cats"))
        .and(query_param("rating", "pg-13"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": [
                {
                    "id": "test1",
                    "title": "Happy Cat",
                    "images": {
                        "original": { "url": media_url, "width": "480", "height": "270" },
                        "fixed_width": { "url": preview_url, "width": "200", "height": "112" }
                    }
                },
                {
                    "id": "bad_host",
                    "title": "Tracker",
                    "images": {
                        "original": { "url": disallowed_url, "width": "10", "height": "10" }
                    }
                }
            ],
            "pagination": { "total_count": 10, "count": 2, "offset": 0 }
        })))
        .mount(&server)
        .await;

    let fixture = two_frame_fixture_gif();
    Mock::given(method("GET"))
        .and(path("/media/test1/giphy.gif"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "image/gif")
                .set_body_bytes(fixture.clone()),
        )
        .mount(&server)
        .await;

    let provider =
        GiphyProvider::with_loopback_base_url(&base).expect("loopback provider should initialize");
    let api_key = GifProviderApiKey::new("synthetic-test-key").expect("valid key");
    let response = provider
        .query(
            &api_key,
            &GifQueryRequest {
                kind: GifQueryKind::Search,
                query: "cats".to_owned(),
                rating: GifContentRating::Pg13,
                limit: 12,
                offset: 0,
            },
        )
        .await
        .expect("search should succeed");

    // Disallowed host entry must be filtered out automatically.
    assert_eq!(response.items.len(), 1);
    assert_eq!(response.items[0].id, "test1");
    assert_eq!(response.items[0].media_url, media_url);
    assert_eq!(response.items[0].preview_url, preview_url);
    assert!(response.has_more);

    let fetched = provider
        .fetch_media(&media_url)
        .await
        .expect("media fetch should succeed");
    assert_eq!(fetched.bytes, fixture);
    assert_eq!((fetched.width, fetched.height), (2, 2));

    assert_eq!(
        provider.fetch_media(disallowed_url).await,
        Err(GifPickerFailureKind::DisallowedHost)
    );
}

#[tokio::test]
async fn giphy_provider_maps_error_statuses_and_rejects_non_gif_media() {
    let server = MockServer::start().await;
    let base = server.uri();
    let provider =
        GiphyProvider::with_loopback_base_url(&base).expect("loopback provider should initialize");
    let api_key = GifProviderApiKey::new("synthetic-bad-key").expect("valid key");

    Mock::given(method("GET"))
        .and(path("/v1/gifs/trending"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;

    let err = provider
        .query(
            &api_key,
            &GifQueryRequest {
                kind: GifQueryKind::Trending,
                query: String::new(),
                rating: GifContentRating::Pg,
                limit: 12,
                offset: 0,
            },
        )
        .await
        .expect_err("401 must map to InvalidApiKey");
    assert_eq!(err, GifPickerFailureKind::InvalidApiKey);

    let bad_media_url = format!("{base}/media/notgif/giphy.gif");
    Mock::given(method("GET"))
        .and(path("/media/notgif/giphy.gif"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>not a gif</html>"))
        .mount(&server)
        .await;
    assert_eq!(
        provider.fetch_media(&bad_media_url).await,
        Err(GifPickerFailureKind::InvalidMedia)
    );
}
