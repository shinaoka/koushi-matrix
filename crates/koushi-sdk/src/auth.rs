use crate::client_session::{build_client, oidc_client_registration_data};
use crate::e2ee::install_room_key_diagnostic_observer;
use crate::{MatrixClientSession, MatrixClientStoreConfig, logout};
use koushi_state::{
    AuthFailureDetail, AuthFailureStage, AuthMatrixErrorKind, AuthMethod, DelegatedAuthLinks,
    DelegatedAuthMethod, LoginFlow, LoginFlowKind, LoginRequest, SessionInfo,
};
use matrix_sdk::ruma::api::client::discovery::get_authorization_server_metadata::v1::Prompt as OAuthPrompt;
use matrix_sdk::utils::UrlOrQuery;
use serde::Deserialize;
use std::{fmt, net::IpAddr, time::Duration};
use thiserror::Error;
use url::Url;

const LOGIN_DISCOVERY_PATH: &str = "_matrix/client/v3/login";
const AUTHORIZATION_SERVER_METADATA_PATH: &str = "_matrix/client/v1/auth_metadata";

const WELL_KNOWN_CLIENT_PATH: &str = ".well-known/matrix/client";

/// The well-known document is a nicety (account-management links); it must
/// never delay login, so it gets a much shorter budget than flow discovery.
const WELL_KNOWN_CLIENT_TIMEOUT: Duration = Duration::from_secs(3);

const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(10);

pub(super) const SYNC_INVITE_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

pub(super) const SYNC_INVITE_PROBE_CONNECTION_ID: &str = "koushi-invite";

pub(super) const SYNC_INVITE_PROBE_LIST_KEY: &str = "koushi_invites";

pub(super) const MATRIX_ROOM_LIST_SNAPSHOT_LIMIT: usize = 4096;

pub const LOCAL_USER_ALIASES_ACCOUNT_DATA_TYPE: &str = "app.koushi.local_aliases";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LoginDiscovery {
    pub homeserver: String,
    pub flows: Vec<LoginFlow>,
    pub delegated: DelegatedAuthLinks,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MatrixLoginDiscovery {
    pub homeserver: String,
    pub flows: Vec<MatrixLoginFlow>,
    pub delegated: DelegatedAuthLinks,
}

#[derive(Clone, Eq, PartialEq)]
pub struct OidcAuthorization {
    pub authorization_url: String,
    pub state: String,
    /// The delegated method that actually started (#1267). `OAuth` for an
    /// authorization-code flow, `Sso` for a legacy SSO redirect.
    pub method: AuthMethod,
    /// True only when the OAuth attempt was classified as unsupported and the
    /// legacy SSO fallback was used.
    pub legacy_sso_fallback: bool,
}

impl fmt::Debug for OidcAuthorization {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OidcAuthorization")
            .field("authorization_url", &"AuthorizationUrl(..)")
            .field("state", &"CsrfState(..)")
            .field("method", &self.method)
            .finish()
    }
}

#[derive(Clone)]
pub enum PendingOidcLogin {
    OAuth {
        client: matrix_sdk::Client,
        search_index_directory: Option<std::path::PathBuf>,
        search_index_key: Option<crate::MatrixSearchIndexKey>,
        homeserver: String,
        requested_device_id: Option<String>,
        /// The identity this login must turn out to be. An aborted attempt
        /// leaves a store without one, which is nothing to compare with.
        saved_identity: Option<crate::login_store::SavedCryptoStoreIdentity>,
    },
    Sso {
        client: matrix_sdk::Client,
        search_index_directory: Option<std::path::PathBuf>,
        search_index_key: Option<crate::MatrixSearchIndexKey>,
        homeserver: String,
        requested_device_id: Option<String>,
        /// The identity this login must turn out to be. An aborted attempt
        /// leaves a store without one, which is nothing to compare with.
        saved_identity: Option<crate::login_store::SavedCryptoStoreIdentity>,
    },
}

impl PendingOidcLogin {
    pub fn homeserver(&self) -> &str {
        match self {
            Self::OAuth { homeserver, .. } | Self::Sso { homeserver, .. } => homeserver,
        }
    }
}

impl fmt::Debug for PendingOidcLogin {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = formatter.debug_struct("PendingOidcLogin");
        match self {
            Self::OAuth { .. } => debug.field("kind", &"OAuth"),
            Self::Sso { .. } => debug.field("kind", &"Sso"),
        }
        .field("client", &"MatrixClient(..)")
        .field("homeserver", &"Homeserver(..)")
        .finish()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MatrixLoginFlow {
    pub kind: MatrixLoginFlowKind,
    pub delegated_oidc_compatibility: bool,
    pub display_name: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MatrixLoginFlowKind {
    Password,
    Sso,
    Oidc,
    Token,
    Unknown(String),
}

#[derive(Clone, Debug)]
pub struct Homeserver {
    base_url: Url,
}

impl Homeserver {
    pub fn parse(input: &str) -> Result<Self, LoginDiscoveryError> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(LoginDiscoveryError::InvalidHomeserver(
                "homeserver is empty".to_owned(),
            ));
        }

        let candidate = if trimmed.contains("://") {
            trimmed.to_owned()
        } else {
            format!("https://{trimmed}")
        };
        let mut base_url = Url::parse(&candidate)
            .map_err(|error| LoginDiscoveryError::InvalidHomeserver(error.to_string()))?;

        if !matches!(base_url.scheme(), "http" | "https") {
            return Err(LoginDiscoveryError::UnsupportedHomeserverScheme);
        }
        if base_url.host_str().is_none() {
            return Err(LoginDiscoveryError::InvalidHomeserver(
                "homeserver URL is missing a host".to_owned(),
            ));
        }
        if !base_url.username().is_empty() || base_url.password().is_some() {
            return Err(LoginDiscoveryError::InvalidHomeserver(
                "homeserver URL must not include credentials".to_owned(),
            ));
        }
        if base_url.scheme() == "http" && !is_loopback_homeserver(&base_url) {
            return Err(LoginDiscoveryError::InsecureHomeserverScheme);
        }
        if base_url.query().is_some() || base_url.fragment().is_some() {
            return Err(LoginDiscoveryError::InvalidHomeserver(
                "homeserver URL must not include query or fragment".to_owned(),
            ));
        }

        if !base_url.path().ends_with('/') {
            let mut path = base_url.path().to_owned();
            path.push('/');
            base_url.set_path(&path);
        }

        Ok(Self { base_url })
    }

    pub fn normalized(&self) -> String {
        let mut normalized = self.base_url.to_string();
        if normalized.ends_with('/') {
            normalized.pop();
        }
        normalized
    }

    /// True for a server name such as `example.org[:port]`, i.e. a URL with
    /// no path beyond `/`, which is eligible for well-known discovery.
    fn is_bare_server_name(&self) -> bool {
        self.base_url.path() == "/"
    }

    pub fn login_discovery_url(&self) -> Url {
        self.base_url
            .join(LOGIN_DISCOVERY_PATH)
            .expect("login discovery path should be relative")
    }

    pub fn authorization_server_metadata_url(&self) -> Url {
        self.base_url
            .join(AUTHORIZATION_SERVER_METADATA_PATH)
            .expect("authorization server metadata path should be relative")
    }

    /// `/.well-known/matrix/client` at the origin root (the homeserver
    /// scheme+host, not the client-server base path).
    pub fn well_known_client_url(&self) -> Url {
        let mut origin = self.base_url.clone();
        origin.set_path("");
        origin.set_query(None);
        origin.set_fragment(None);
        origin
            .join(WELL_KNOWN_CLIENT_PATH)
            .expect("well-known client path should be relative")
    }
}

/// Server names (`example.org`, `https://example.org/`) are resolved through
/// `/.well-known/matrix/client` like Element X does, so a Matrix ID domain that
/// delegates its client API elsewhere reaches the advertised homeserver.
/// Inputs with a path are explicit homeserver URLs and skip discovery; a
/// missing or unusable well-known document falls back to the input itself.
pub async fn resolve_homeserver(input: &str) -> Result<Homeserver, LoginDiscoveryError> {
    let homeserver = Homeserver::parse(input)?;
    if !homeserver.is_bare_server_name() {
        return Ok(homeserver);
    }
    let Ok(client) = reqwest::Client::builder()
        .timeout(WELL_KNOWN_CLIENT_TIMEOUT)
        .user_agent("matrix-desktop-prelogin/0.1")
        .build()
    else {
        return Ok(homeserver);
    };
    let Ok(response) = client.get(homeserver.well_known_client_url()).send().await else {
        return Ok(homeserver);
    };
    let status = response.status().as_u16();
    let body = response.text().await.unwrap_or_default();
    Ok(well_known_homeserver(status, &body).unwrap_or(homeserver))
}

/// Blocking form of [`resolve_homeserver`] for the pre-login discovery path.
/// Also returns the server name's well-known document when one was fetched,
/// so delegated-auth links come from the domain the user typed rather than
/// from the delegated homeserver host.
fn resolve_homeserver_blocking_with_well_known(
    input: &str,
) -> Result<(Homeserver, Option<serde_json::Value>), LoginDiscoveryError> {
    let homeserver = Homeserver::parse(input)?;
    if !homeserver.is_bare_server_name() {
        return Ok((homeserver, None));
    }
    let Ok(client) = reqwest::blocking::Client::builder()
        .timeout(WELL_KNOWN_CLIENT_TIMEOUT)
        .user_agent("matrix-desktop-prelogin/0.1")
        .build()
    else {
        return Ok((homeserver, None));
    };
    let Ok(response) = client.get(homeserver.well_known_client_url()).send() else {
        return Ok((homeserver, None));
    };
    let status = response.status().as_u16();
    let body = response.text().unwrap_or_default();
    let document = (status == 200)
        .then(|| serde_json::from_str::<serde_json::Value>(&body).ok())
        .flatten();
    match well_known_homeserver(status, &body) {
        Some(resolved) => Ok((resolved, document)),
        None => Ok((homeserver, document)),
    }
}

/// The advertised `m.homeserver.base_url`, held to the same rules as a typed
/// homeserver (https unless loopback, no credentials, query, or fragment).
fn well_known_homeserver(status: u16, body: &str) -> Option<Homeserver> {
    if status != 200 {
        return None;
    }
    let value = serde_json::from_str::<serde_json::Value>(body).ok()?;
    let base_url = value.get("m.homeserver")?.get("base_url")?.as_str()?;
    Homeserver::parse(base_url).ok()
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum LoginDiscoveryError {
    #[error("homeserver URL is invalid: {0}")]
    InvalidHomeserver(String),
    #[error("homeserver URL scheme must be http or https")]
    UnsupportedHomeserverScheme,
    #[error("homeserver URL must use https unless it is localhost or loopback")]
    InsecureHomeserverScheme,
    #[error("login discovery request failed: {0}")]
    RequestFailed(String),
    #[error("login discovery failed with HTTP {status}: {message}")]
    HttpStatus { status: u16, message: String },
    #[error("login discovery response is missing flows")]
    MissingFlows,
    #[error("login discovery response is invalid: {0}")]
    InvalidResponse(String),
}

#[derive(Debug, Error)]
pub enum PasswordLoginError {
    #[error(transparent)]
    InvalidHomeserver(#[from] LoginDiscoveryError),
    #[error("saved crypto store preflight refused: {0:?}")]
    SavedCryptoStore(crate::SavedCryptoStorePreflight),
    #[error("password login runtime failed: {0}")]
    Runtime(String),
    #[error("password login failed: {0}")]
    Sdk(String),
    #[error("SDK session is not available")]
    MissingSession,
    #[error("session serialization failed: {0}")]
    Serialization(String),
    /// A typed, privacy-safe authentication failure (#1268). The detail carries
    /// only bounded fields, so it is safe to classify, log, and project.
    #[error("authentication failed")]
    Auth(AuthFailureDetail),
}

impl PasswordLoginError {
    /// The bounded, privacy-safe detail for this failure. `method` supplies the
    /// authentication method for variants that do not carry one (local store,
    /// runtime, and missing-session failures); a failure that already carries a
    /// typed detail keeps it.
    pub fn failure_detail(&self, method: AuthMethod) -> AuthFailureDetail {
        match self {
            Self::Auth(detail) => *detail,
            Self::InvalidHomeserver(error) => classify_login_discovery_error(error, method),
            Self::SavedCryptoStore(_) => {
                AuthFailureDetail::local(method, AuthFailureStage::LocalStore)
            }
            Self::Serialization(_) => {
                AuthFailureDetail::local(method, AuthFailureStage::LocalStore)
            }
            Self::Runtime(_) => {
                AuthFailureDetail::local_retryable(method, AuthFailureStage::PasswordLogin)
            }
            Self::MissingSession => {
                AuthFailureDetail::local(method, AuthFailureStage::PasswordLogin)
            }
            // Residual raw text is never inspected: it is reported as a local,
            // unclassified failure with no status and no Matrix error kind.
            Self::Sdk(_) => AuthFailureDetail::local(method, AuthFailureStage::PasswordLogin),
        }
    }

    /// The typed detail when this failure was produced by the authentication
    /// adapter. Used by tests and diagnostics to prove no raw text is carried.
    pub fn typed_detail(&self) -> Option<AuthFailureDetail> {
        match self {
            Self::Auth(detail) => Some(*detail),
            _ => None,
        }
    }
}

/// Map a server-reported Matrix error kind onto the bounded allowlist. Anything
/// outside the allowlist is reported as `Unknown`; the raw kind is never
/// carried, so server vocabulary cannot leak into the UI or diagnostics.
fn map_matrix_error_kind(kind: &matrix_sdk::ruma::api::error::ErrorKind) -> AuthMatrixErrorKind {
    use matrix_sdk::ruma::api::error::ErrorKind;
    match kind {
        ErrorKind::Forbidden => AuthMatrixErrorKind::Forbidden,
        ErrorKind::Unauthorized => AuthMatrixErrorKind::Unauthorized,
        ErrorKind::UnknownToken(_) => AuthMatrixErrorKind::UnknownToken,
        ErrorKind::MissingToken => AuthMatrixErrorKind::MissingToken,
        ErrorKind::LimitExceeded(_) => AuthMatrixErrorKind::LimitExceeded,
        ErrorKind::NotFound => AuthMatrixErrorKind::NotFound,
        ErrorKind::Unrecognized => AuthMatrixErrorKind::Unrecognized,
        ErrorKind::BadJson => AuthMatrixErrorKind::BadJson,
        _ => AuthMatrixErrorKind::Unknown,
    }
}

/// Map a server `retry_after` hint onto whole seconds. Only the duration
/// crosses the boundary, so no server text is carried.
fn map_retry_after(retry_after: Option<&matrix_sdk::ruma::api::error::RetryAfter>) -> Option<u64> {
    use matrix_sdk::ruma::api::error::RetryAfter;

    match retry_after? {
        RetryAfter::Delay(delay) => Some(delay.as_secs()),
        RetryAfter::DateTime(at) => at
            .duration_since(std::time::SystemTime::now())
            .ok()
            .map(|wait| wait.as_secs()),
    }
}

/// Classify a received HTTP response failure. A response is never reported as
/// a transport failure.
fn classify_http_error(
    error: &matrix_sdk::HttpError,
    method: AuthMethod,
    stage: AuthFailureStage,
) -> AuthFailureDetail {
    use matrix_sdk::HttpError;
    use matrix_sdk::ruma::api::client::uiaa::UiaaResponse;
    use matrix_sdk::ruma::api::error::FromHttpResponseError;

    match error {
        HttpError::Reqwest(error) => {
            if error.is_timeout() {
                AuthFailureDetail::timeout(method, stage)
            } else {
                AuthFailureDetail::no_response(method, stage)
            }
        }
        HttpError::Api(error) => match error.as_ref() {
            FromHttpResponseError::Server(UiaaResponse::MatrixError(error)) => {
                let status = error.status_code.as_u16();
                let retryable = status == 429 || status >= 500;
                let retry_after = match error.error_kind() {
                    Some(matrix_sdk::ruma::api::error::ErrorKind::LimitExceeded(limit)) => {
                        map_retry_after(limit.retry_after.as_ref())
                    }
                    _ => None,
                };
                AuthFailureDetail::http_response(
                    method,
                    stage,
                    Some(status),
                    error.error_kind().map(map_matrix_error_kind),
                    retryable,
                )
                .with_retry_after(retry_after)
            }
            // A user-interactive-auth response rejects the request as not
            // (fully) authenticated.
            FromHttpResponseError::Server(UiaaResponse::AuthResponse(_)) => {
                AuthFailureDetail::http_response(
                    method,
                    stage,
                    Some(401),
                    Some(AuthMatrixErrorKind::Unauthorized),
                    false,
                )
            }
            FromHttpResponseError::Deserialization(_) => {
                AuthFailureDetail::http_response(method, stage, None, None, false)
            }
            _ => AuthFailureDetail::http_response(method, stage, None, None, false),
        },
        HttpError::Cached(inner) => classify_http_error(inner, method, stage),
        HttpError::IntoHttp(_) | HttpError::RefreshToken(_) => {
            AuthFailureDetail::local(method, stage)
        }
    }
}

/// Classify a `matrix_sdk::Error` from an authentication request (password
/// login, OAuth/SSO callback, SSO URL creation).
fn classify_matrix_error(
    error: &matrix_sdk::Error,
    method: AuthMethod,
    stage: AuthFailureStage,
) -> AuthFailureDetail {
    match error {
        matrix_sdk::Error::Http(error) => classify_http_error(error, method, stage),
        matrix_sdk::Error::OAuth(error) => classify_oauth_error(error, stage),
        matrix_sdk::Error::Timeout => AuthFailureDetail::timeout(method, stage),
        matrix_sdk::Error::Io(_) => AuthFailureDetail::no_response(method, stage),
        matrix_sdk::Error::AuthenticationRequired => AuthFailureDetail::local(method, stage),
        _ => AuthFailureDetail::local(method, stage),
    }
}

/// Classify a login-discovery failure. Discovery is a plain HTTP exchange, so
/// transport and status are preserved exactly, and the malformed/unsupported
/// cases stay local with no server vocabulary.
fn classify_login_discovery_error(
    error: &LoginDiscoveryError,
    method: AuthMethod,
) -> AuthFailureDetail {
    match error {
        LoginDiscoveryError::RequestFailed(_) => {
            AuthFailureDetail::no_response(method, AuthFailureStage::ResolveHomeserver)
        }
        LoginDiscoveryError::HttpStatus { status, .. } => {
            let retryable = *status == 429 || *status >= 500;
            AuthFailureDetail::http_response(
                method,
                AuthFailureStage::ResolveHomeserver,
                Some(*status),
                None,
                retryable,
            )
        }
        LoginDiscoveryError::MissingFlows | LoginDiscoveryError::InvalidResponse(_) => {
            AuthFailureDetail::http_response(
                method,
                AuthFailureStage::ResolveHomeserver,
                None,
                None,
                false,
            )
        }
        LoginDiscoveryError::InvalidHomeserver(_)
        | LoginDiscoveryError::UnsupportedHomeserverScheme
        | LoginDiscoveryError::InsecureHomeserverScheme => {
            AuthFailureDetail::local(method, AuthFailureStage::ResolveHomeserver)
        }
    }
}

/// The specific unsupported-method condition that may fall back from OAuth to
/// legacy SSO: the homeserver's authorization-server metadata endpoint reports
/// that OAuth is not implemented. Every other OAuth start failure is surfaced.
fn is_unsupported_oauth_method(error: &matrix_sdk::authentication::oauth::OAuthError) -> bool {
    use matrix_sdk::authentication::oauth::error::OAuthDiscoveryError;
    matches!(
        error,
        matrix_sdk::authentication::oauth::OAuthError::Discovery(OAuthDiscoveryError::NotSupported)
    )
}

/// Classify an OAuth start/callback failure into the bounded detail.
fn classify_oauth_error(
    error: &matrix_sdk::authentication::oauth::OAuthError,
    stage: AuthFailureStage,
) -> AuthFailureDetail {
    use matrix_sdk::authentication::oauth::OAuthError;
    use matrix_sdk::authentication::oauth::error::{
        OAuthAuthorizationCodeError, OAuthClientRegistrationError, OAuthDiscoveryError,
    };

    let method = AuthMethod::OAuth;
    match error {
        OAuthError::Discovery(OAuthDiscoveryError::NotSupported) => {
            // The classified unsupported method: not retryable as OAuth, and
            // never classified as a transport/server failure.
            AuthFailureDetail::local(method, stage)
        }
        OAuthError::Discovery(OAuthDiscoveryError::Http(error)) => {
            classify_http_error(error, method, stage)
        }
        OAuthError::Discovery(OAuthDiscoveryError::Json(_)) => {
            AuthFailureDetail::http_response(method, stage, None, None, false)
        }
        OAuthError::Discovery(OAuthDiscoveryError::Validation(_)) => {
            AuthFailureDetail::http_response(method, stage, None, None, false)
        }
        OAuthError::Discovery(OAuthDiscoveryError::Url(_)) => {
            AuthFailureDetail::local(method, stage)
        }
        OAuthError::Discovery(OAuthDiscoveryError::Oidc(_)) => {
            AuthFailureDetail::http_response(method, stage, None, None, true)
        }
        OAuthError::ClientRegistration(
            OAuthClientRegistrationError::NotSupported
            | OAuthClientRegistrationError::IntoJson(_)
            | OAuthClientRegistrationError::FromJson(_),
        ) => AuthFailureDetail::local(method, stage),
        OAuthError::ClientRegistration(OAuthClientRegistrationError::OAuth(_)) => {
            AuthFailureDetail::http_response(method, stage, None, None, false)
        }
        OAuthError::AuthorizationCode(OAuthAuthorizationCodeError::Cancelled)
        | OAuthError::AuthorizationCode(OAuthAuthorizationCodeError::InvalidState)
        | OAuthError::AuthorizationCode(OAuthAuthorizationCodeError::RedirectUri(_)) => {
            // Nothing was sent to the token endpoint: the callback was
            // cancelled, malformed, or carried a state no live authorization
            // minted. Reporting these as server responses would tell the user
            // the homeserver rejected a request that never left the machine.
            AuthFailureDetail::local(method, stage)
        }
        OAuthError::AuthorizationCode(OAuthAuthorizationCodeError::RequestToken(error)) => {
            classify_oauth_request_error(error, method, stage)
        }
        // The authorization server answered the redirect with an OAuth error,
        // or the SDK gained a variant this classifier does not know yet.
        OAuthError::AuthorizationCode(_) => {
            AuthFailureDetail::http_response(method, stage, None, None, false)
        }
        OAuthError::RefreshToken(error) => classify_oauth_request_error(error, method, stage),
        OAuthError::NotRegistered | OAuthError::NotAuthenticated | OAuthError::SessionMismatch => {
            AuthFailureDetail::local(method, stage)
        }
        OAuthError::Logout(_) => AuthFailureDetail::local(method, stage),
        _ => AuthFailureDetail::local(method, stage),
    }
}

/// Classify an `oauth2` token request failure. The nested HTTP client error can
/// distinguish a timeout from no response.
fn classify_oauth_request_error(
    error: &matrix_sdk::authentication::oauth::error::OAuthRequestError<
        matrix_sdk::authentication::oauth::error::BasicErrorResponseType,
    >,
    method: AuthMethod,
    stage: AuthFailureStage,
) -> AuthFailureDetail {
    use matrix_sdk::authentication::oauth::error::{HttpClientError, RequestTokenError};

    match error {
        RequestTokenError::ServerResponse(_) => {
            AuthFailureDetail::http_response(method, stage, None, None, false)
        }
        RequestTokenError::Request(HttpClientError::Reqwest(error)) => {
            if error.is_timeout() {
                AuthFailureDetail::timeout(method, stage)
            } else {
                AuthFailureDetail::no_response(method, stage)
            }
        }
        RequestTokenError::Request(_) => AuthFailureDetail::no_response(method, stage),
        RequestTokenError::Parse(_, _) => {
            AuthFailureDetail::http_response(method, stage, None, None, false)
        }
        RequestTokenError::Other(_) => AuthFailureDetail::local(method, stage),
    }
}

#[derive(Deserialize)]
struct LoginDiscoveryResponse {
    flows: Vec<RawLoginFlow>,
}

#[derive(Deserialize)]
struct RawLoginFlow {
    #[serde(rename = "type")]
    flow_type: String,
    #[serde(default, rename = "org.matrix.msc3824.delegated_oidc_compatibility")]
    delegated_oidc_compatibility: bool,
    #[serde(default)]
    display_name: Option<String>,
}

#[derive(Deserialize)]
struct MatrixErrorResponse {
    error: Option<String>,
}

pub fn discover_login_flows(homeserver: &str) -> Result<LoginDiscovery, LoginDiscoveryError> {
    let (homeserver, well_known) = resolve_homeserver_blocking_with_well_known(homeserver)?;
    let client = reqwest::blocking::Client::builder()
        .timeout(DISCOVERY_TIMEOUT)
        .user_agent("matrix-desktop-prelogin/0.1")
        .build()
        .map_err(|error| LoginDiscoveryError::RequestFailed(error.to_string()))?;
    let response = client
        .get(homeserver.login_discovery_url())
        .send()
        .map_err(|error| LoginDiscoveryError::RequestFailed(error.to_string()))?;

    let status = response.status().as_u16();
    let body = response
        .text()
        .map_err(|error| LoginDiscoveryError::RequestFailed(error.to_string()))?;
    let (flows, oauth_metadata) = match parse_login_discovery_http_response(status, &body) {
        Ok(flows) => {
            let oauth = flows.iter().any(|flow| flow.kind == LoginFlowKind::Oidc);
            let metadata = oauth
                .then(|| fetch_oauth_metadata(&client, &homeserver))
                .flatten();
            (flows, metadata)
        }
        Err(error @ LoginDiscoveryError::HttpStatus { status: 404, .. }) => {
            let metadata = fetch_oauth_metadata(&client, &homeserver);
            match metadata.as_ref().and_then(oauth_login_flow) {
                Some(flows) => (flows, metadata),
                None => return Err(error),
            }
        }
        Err(error) => return Err(error),
    };
    // #475: delegated account-management/registration links come from the
    // well-known client document; failure to fetch or parse it must never
    // block login (the links are a nicety, so this fails open to empty).
    let mut delegated = well_known
        .as_ref()
        .map(parse_well_known_client)
        .unwrap_or_else(|| discover_delegated_auth_links(&homeserver));
    delegated.can_create_account = oauth_metadata.as_ref().is_some_and(offers_account_creation);

    Ok(LoginDiscovery {
        homeserver: homeserver.normalized(),
        flows,
        delegated,
    })
}

fn fetch_oauth_metadata(
    client: &reqwest::blocking::Client,
    homeserver: &Homeserver,
) -> Option<serde_json::Value> {
    let response = client
        .get(homeserver.authorization_server_metadata_url())
        .send()
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    serde_json::from_str(&response.text().ok()?).ok()
}

/// Whether the browser can be sent straight to creating an account.
fn offers_account_creation(metadata: &serde_json::Value) -> bool {
    metadata
        .get("prompt_values_supported")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|values| values.iter().any(|value| value == "create"))
}

/// OAuth-only homeservers are allowed to reject the legacy `/login` flow
/// discovery endpoint. Matrix's authorization-server metadata endpoint is the
/// authoritative fallback in that case (#896).
fn oauth_login_flow(value: &serde_json::Value) -> Option<Vec<LoginFlow>> {
    let authorization_endpoint = value.get("authorization_endpoint")?.as_str()?;
    let token_endpoint = value.get("token_endpoint")?.as_str()?;
    if !is_discovered_http_url(authorization_endpoint) || !is_discovered_http_url(token_endpoint) {
        return None;
    }

    Some(vec![LoginFlow {
        kind: LoginFlowKind::Oidc,
        delegated_oidc_compatibility: false,
        display_name: None,
    }])
}

fn is_discovered_http_url(value: &str) -> bool {
    Url::parse(value).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
}

/// Fetch and parse the `/.well-known/matrix/client` delegated-auth metadata.
/// Any error (network, status, malformed body, missing metadata, unsupported
/// scheme) yields empty links so login discovery never depends on it.
fn discover_delegated_auth_links(homeserver: &Homeserver) -> DelegatedAuthLinks {
    fetch_well_known_client(homeserver).unwrap_or_default()
}

fn fetch_well_known_client(homeserver: &Homeserver) -> Option<DelegatedAuthLinks> {
    let response = reqwest::blocking::Client::builder()
        .timeout(WELL_KNOWN_CLIENT_TIMEOUT)
        .user_agent("matrix-desktop-prelogin/0.1")
        .build()
        .ok()?
        .get(homeserver.well_known_client_url())
        .send()
        .ok()?;
    if response.status().as_u16() != 200 {
        return None;
    }
    let body = response.text().ok()?;
    let value = serde_json::from_str::<serde_json::Value>(&body).ok()?;
    Some(parse_well_known_client(&value))
}

/// Resolve the server-owned account/device-management destination for the
/// authenticated session. Absence and every discovery failure are a missing
/// capability, never a session failure.
/// The settled outcome of active-session account-management discovery.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AccountManagementDestination {
    /// A usable, credential-free HTTP(S) destination.
    Present(String),
    /// The server authoritatively offers no destination: no OAuth server
    /// metadata, and a well-known client document that is missing (404) or
    /// names no authentication service (#2304).
    Absent,
    /// Discovery failed, timed out, or found an authentication service
    /// without a usable destination. Nothing may be assumed either way.
    Unresolved,
}

impl AccountManagementDestination {
    pub fn into_url(self) -> Option<String> {
        match self {
            Self::Present(url) => Some(url),
            Self::Absent | Self::Unresolved => None,
        }
    }
}

pub async fn resolve_active_session_account_management_url(
    session: &MatrixClientSession,
) -> Option<String> {
    resolve_active_session_account_management_destination(session)
        .await
        .into_url()
}

pub async fn resolve_active_session_account_management_destination(
    session: &MatrixClientSession,
) -> AccountManagementDestination {
    use matrix_sdk::ruma::api::client::discovery::get_authorization_server_metadata::v1::AccountManagementActionData;

    // Like Element Web, discover delegated management even when this session
    // logged in through the legacy password/SSO API instead of native OAuth.
    let metadata = tokio::time::timeout(
        WELL_KNOWN_CLIENT_TIMEOUT,
        session.client().oauth().server_metadata(),
    )
    .await;
    let oauth_not_supported = match &metadata {
        Ok(Ok(metadata)) => {
            if let Some(url) = metadata
                .account_management_url_with_action(AccountManagementActionData::DevicesList)
                && let Some(url) = parse_discovered_http_url_str(url.as_str())
            {
                return AccountManagementDestination::Present(url);
            }
            false
        }
        Ok(Err(error)) => error.is_not_supported(),
        Err(_) => false,
    };
    if session.client().oauth().full_session().is_some() {
        return AccountManagementDestination::Unresolved;
    }

    let Ok(homeserver) = Homeserver::parse(&session.info.homeserver) else {
        return AccountManagementDestination::Unresolved;
    };
    let Ok(client) = reqwest::Client::builder()
        .timeout(WELL_KNOWN_CLIENT_TIMEOUT)
        .user_agent("matrix-desktop-active-session/0.1")
        .build()
    else {
        return AccountManagementDestination::Unresolved;
    };
    let Ok(response) = client.get(homeserver.well_known_client_url()).send().await else {
        return AccountManagementDestination::Unresolved;
    };
    let absent_if_supported = |oauth_not_supported: bool| {
        if oauth_not_supported {
            AccountManagementDestination::Absent
        } else {
            AccountManagementDestination::Unresolved
        }
    };
    match response.status().as_u16() {
        200 => {}
        404 => return absent_if_supported(oauth_not_supported),
        _ => return AccountManagementDestination::Unresolved,
    }
    let Ok(body) = response.text().await else {
        return AccountManagementDestination::Unresolved;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&body) else {
        return AccountManagementDestination::Unresolved;
    };
    if let Some(url) = parse_account_management_url_from_well_known(&value) {
        return AccountManagementDestination::Present(url);
    }
    let names_authentication_service = value.get("m.authentication").is_some()
        || value.get("org.matrix.msc2965.authentication").is_some();
    if names_authentication_service {
        AccountManagementDestination::Unresolved
    } else {
        absent_if_supported(oauth_not_supported)
    }
}

pub fn login_with_password_blocking(
    request: &LoginRequest,
) -> Result<MatrixClientSession, PasswordLoginError> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| PasswordLoginError::Runtime(error.to_string()))?;

    runtime.block_on(login_with_password(request))
}

pub fn logout_blocking(session: &MatrixClientSession) -> Result<(), PasswordLoginError> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| PasswordLoginError::Runtime(error.to_string()))?;

    runtime.block_on(logout(session))
}

pub async fn login_with_password(
    request: &LoginRequest,
) -> Result<MatrixClientSession, PasswordLoginError> {
    login_with_password_with_store(request, None).await
}

pub async fn login_with_password_with_store(
    request: &LoginRequest,
    store_config: Option<&MatrixClientStoreConfig>,
) -> Result<MatrixClientSession, PasswordLoginError> {
    login_with_password_on_store(request, store_config, None, false).await
}

/// Authenticate on the supplied persistent store, optionally reusing its
/// existing Matrix device. A requested device is never retried as a fresh
/// device after local or server identity refusal.
pub async fn login_with_password_with_store_and_device(
    request: &LoginRequest,
    store_config: Option<&MatrixClientStoreConfig>,
    requested_device_id: Option<&str>,
) -> Result<MatrixClientSession, PasswordLoginError> {
    login_with_password_on_store(request, store_config, requested_device_id, true).await
}

/// Authenticate a newly allocated device on its already-journaled persistent
/// store. The missing crypto database is expected here; SDK activation creates
/// it for this fresh identity. A database left without an Olm account by a
/// failed earlier attempt is still a fresh identity.
pub async fn login_with_password_with_new_device(
    request: &LoginRequest,
    store_config: &MatrixClientStoreConfig,
    device_id: &str,
) -> Result<MatrixClientSession, PasswordLoginError> {
    let resumes_existing_identity = !matches!(
        crate::login_store::preflight_saved_crypto_store(store_config, None, Some(device_id)).await,
        crate::SavedCryptoStorePreflight::Missing | crate::SavedCryptoStorePreflight::Empty
    );
    login_with_password_on_store(
        request,
        Some(store_config),
        Some(device_id),
        resumes_existing_identity,
    )
    .await
}

async fn login_with_password_on_store(
    request: &LoginRequest,
    store_config: Option<&MatrixClientStoreConfig>,
    requested_device_id: Option<&str>,
    preflight_saved_store: bool,
) -> Result<MatrixClientSession, PasswordLoginError> {
    let homeserver = Homeserver::parse(&request.homeserver)?;
    let saved_identity = if preflight_saved_store {
        let device_id = requested_device_id.ok_or(PasswordLoginError::SavedCryptoStore(
            crate::SavedCryptoStorePreflight::Missing,
        ))?;
        let store_config = store_config.ok_or(PasswordLoginError::SavedCryptoStore(
            crate::SavedCryptoStorePreflight::Missing,
        ))?;
        let expected_user_id = request
            .username
            .starts_with('@')
            .then_some(request.username.as_str());
        Some(
            crate::login_store::load_saved_crypto_store_identity(
                store_config,
                expected_user_id,
                Some(device_id),
            )
            .await
            .map_err(PasswordLoginError::SavedCryptoStore)?,
        )
    } else {
        None
    };

    let client = build_client(&homeserver, store_config).await?;

    let mut login = client
        .matrix_auth()
        .login_username(&request.username, request.password.expose_secret());
    if let Some(device_id) = requested_device_id {
        login = login.device_id(device_id);
    }
    if let Some(device_display_name) =
        koushi_state::normalize_device_display_name(request.device_display_name.as_deref())
    {
        login = login.initial_device_display_name(&device_display_name);
    }
    // #2226: the SDK's login builder retries by default. A rate-limited
    // refusal (`M_LIMIT_EXCEEDED` with `retry_after_ms`) would then sleep
    // through the retry budget before the caller ever saw the typed failure,
    // which is only observable as a timeout. Login is one interactive attempt;
    // surface the server's refusal immediately and let the user retry.
    login = login.request_config(matrix_sdk::config::RequestConfig::new().disable_retry());

    let response = login.send().await.map_err(|error| {
        PasswordLoginError::Auth(classify_matrix_error(
            &error,
            AuthMethod::Password,
            AuthFailureStage::PasswordLogin,
        ))
    })?;
    if requested_device_id.is_some_and(|expected| response.device_id.as_str() != expected)
        || request.username.starts_with('@') && response.user_id.as_str() != request.username
    {
        return Err(PasswordLoginError::SavedCryptoStore(
            crate::SavedCryptoStorePreflight::IdentityMismatch,
        ));
    }
    if let Some(saved_identity) = saved_identity.as_ref()
        && crate::login_store::compare_server_device_keys_with_saved_identity(
            &client,
            saved_identity,
        )
        .await
            != crate::LocalServerDeviceKeyComparison::Match
    {
        return Err(PasswordLoginError::SavedCryptoStore(
            crate::SavedCryptoStorePreflight::IdentityMismatch,
        ));
    }

    let user_id = response.user_id.to_string();
    let device_id = response.device_id.to_string();
    client
        .send_queue()
        .require_secure_backup_for_encrypted_sends(false);
    let diagnostic_counters = install_room_key_diagnostic_observer(&client).await;

    Ok(MatrixClientSession {
        client,
        diagnostic_counters,
        search_index_directory: store_config
            .and_then(MatrixClientStoreConfig::search_index_directory),
        search_index_key: store_config.and_then(MatrixClientStoreConfig::search_index_key),
        search_membership: std::sync::Arc::default(),
        info: SessionInfo {
            homeserver: homeserver.normalized(),
            user_id,
            device_id,
            authentication_method: koushi_state::SessionAuthenticationMethod::Password,
        },
    })
}

pub async fn start_oidc_login(
    homeserver: &str,
    redirect_uri: &str,
    method: DelegatedAuthMethod,
) -> Result<(PendingOidcLogin, OidcAuthorization), PasswordLoginError> {
    start_oidc_login_with_store(homeserver, redirect_uri, None, None, false, method, false).await
}

/// Start OAuth/SSO on one persistent client. The pending value owns that same
/// client through callback completion; no second memory client is created.
///
/// The delegated method is the user's bounded choice (#1267): `Sso` starts the
/// legacy SSO redirect directly, and `OAuth` starts the authorization-code
/// flow. OAuth falls back to legacy SSO **only** for the classified
/// unsupported-method condition (the authorization-server metadata endpoint
/// reports OAuth is not implemented); transport, timeout, metadata-validation,
/// registration, and server-response failures are surfaced as a typed,
/// privacy-safe `PasswordLoginError::Auth`, never a silent method switch.
///
/// With `create_account`, OAuth starts with the server's page for a new
/// account. It answers like a sign-in does.
pub async fn start_oidc_login_with_store(
    homeserver: &str,
    redirect_uri: &str,
    store_config: Option<&MatrixClientStoreConfig>,
    requested_device_id: Option<&str>,
    reuse_saved_device: bool,
    method: DelegatedAuthMethod,
    create_account: bool,
) -> Result<(PendingOidcLogin, OidcAuthorization), PasswordLoginError> {
    let homeserver = Homeserver::parse(homeserver)?;
    let verify_existing_identity = reuse_saved_device
        || store_config.is_some_and(|config| config.crypto_database_path().is_file());
    let saved_identity = if verify_existing_identity {
        let device_id = requested_device_id.ok_or(PasswordLoginError::SavedCryptoStore(
            crate::SavedCryptoStorePreflight::Missing,
        ))?;
        let store_config = store_config.ok_or(PasswordLoginError::SavedCryptoStore(
            crate::SavedCryptoStorePreflight::Missing,
        ))?;
        match crate::login_store::load_saved_crypto_store_identity(
            store_config,
            None,
            Some(device_id),
        )
        .await
        {
            Ok(identity) => Some(identity),
            // An aborted earlier attempt on this pending allocation created
            // the crypto database without ever authenticating. There is no
            // identity to protect; let this login initialize the store. A
            // locked-session resume (`reuse_saved_device`) still refuses,
            // because that session claims an authenticated device.
            Err(crate::SavedCryptoStorePreflight::Empty) if !reuse_saved_device => None,
            Err(error) => return Err(PasswordLoginError::SavedCryptoStore(error)),
        }
    } else {
        None
    };
    let redirect_uri = Url::parse(redirect_uri).map_err(|_| {
        PasswordLoginError::Auth(AuthFailureDetail::local(
            AuthMethod::OAuth,
            AuthFailureStage::OidcStart,
        ))
    })?;
    let client = build_client(&homeserver, store_config).await?;
    let requested_device_id = requested_device_id.map(str::to_owned);

    match method {
        DelegatedAuthMethod::Sso => {
            let authorization_url = client
                .matrix_auth()
                .get_sso_login_url(redirect_uri.as_str(), None)
                .await
                .map_err(|error| {
                    PasswordLoginError::Auth(classify_matrix_error(
                        &error,
                        AuthMethod::Sso,
                        AuthFailureStage::SsoStart,
                    ))
                })?;
            Ok((
                PendingOidcLogin::Sso {
                    client,
                    search_index_directory: store_config
                        .and_then(MatrixClientStoreConfig::search_index_directory),
                    search_index_key: store_config
                        .and_then(MatrixClientStoreConfig::search_index_key),
                    homeserver: homeserver.normalized(),
                    requested_device_id,
                    saved_identity,
                },
                OidcAuthorization {
                    authorization_url,
                    state: String::new(),
                    method: AuthMethod::Sso,
                    legacy_sso_fallback: false,
                },
            ))
        }
        DelegatedAuthMethod::OAuth => {
            let mut login = client.oauth().login(
                redirect_uri.clone(),
                requested_device_id.as_deref().map(Into::into),
                Some(oidc_client_registration_data(redirect_uri.clone())),
                None,
            );
            if create_account {
                login = login.prompt(vec![OAuthPrompt::Create]);
            }
            let built = login.build().await;
            match built {
                Ok(authorization) => Ok((
                    PendingOidcLogin::OAuth {
                        client,
                        search_index_directory: store_config
                            .and_then(MatrixClientStoreConfig::search_index_directory),
                        search_index_key: store_config
                            .and_then(MatrixClientStoreConfig::search_index_key),
                        homeserver: homeserver.normalized(),
                        requested_device_id,
                        saved_identity,
                    },
                    OidcAuthorization {
                        authorization_url: authorization.url.to_string(),
                        state: authorization.state.secret().to_owned(),
                        method: AuthMethod::OAuth,
                        legacy_sso_fallback: false,
                    },
                )),
                Err(error) if is_unsupported_oauth_method(&error) => {
                    // The one classified fallback: the server reports OAuth is
                    // not implemented, so the legacy SSO redirect is the
                    // compatible method this homeserver actually offers.
                    let authorization_url = client
                        .matrix_auth()
                        .get_sso_login_url(redirect_uri.as_str(), None)
                        .await
                        .map_err(|error| {
                            PasswordLoginError::Auth(classify_matrix_error(
                                &error,
                                AuthMethod::Sso,
                                AuthFailureStage::SsoStart,
                            ))
                        })?;
                    Ok((
                        PendingOidcLogin::Sso {
                            client,
                            search_index_directory: store_config
                                .and_then(MatrixClientStoreConfig::search_index_directory),
                            search_index_key: store_config
                                .and_then(MatrixClientStoreConfig::search_index_key),
                            homeserver: homeserver.normalized(),
                            requested_device_id,
                            saved_identity,
                        },
                        OidcAuthorization {
                            authorization_url,
                            state: String::new(),
                            method: AuthMethod::Sso,
                            legacy_sso_fallback: true,
                        },
                    ))
                }
                Err(error) => Err(PasswordLoginError::Auth(classify_oauth_error(
                    &error,
                    AuthFailureStage::OidcStart,
                ))),
            }
        }
    }
}

pub async fn finish_oidc_login(
    pending: PendingOidcLogin,
    callback_url: &str,
) -> Result<MatrixClientSession, PasswordLoginError> {
    let callback_url = Url::parse(callback_url).map_err(|_| {
        PasswordLoginError::Auth(AuthFailureDetail::local(
            AuthMethod::OAuth,
            AuthFailureStage::OidcCallback,
        ))
    })?;
    let (
        client,
        search_index_directory,
        search_index_key,
        homeserver,
        authentication_method,
        requested_device_id,
        saved_identity,
    ) = match pending {
        PendingOidcLogin::OAuth {
            client,
            homeserver,
            search_index_directory,
            search_index_key,
            requested_device_id,
            saved_identity,
        } => {
            client
                .oauth()
                .finish_login(callback_url.into())
                .await
                .map_err(|error| {
                    PasswordLoginError::Auth(classify_matrix_error(
                        &error,
                        AuthMethod::OAuth,
                        AuthFailureStage::OidcCallback,
                    ))
                })?;
            (
                client,
                search_index_directory,
                search_index_key,
                homeserver,
                koushi_state::SessionAuthenticationMethod::OAuth,
                requested_device_id,
                saved_identity,
            )
        }
        PendingOidcLogin::Sso {
            client,
            homeserver,
            search_index_directory,
            search_index_key,
            requested_device_id,
            saved_identity,
        } => {
            let mut login = client
                .matrix_auth()
                .login_with_sso_callback(UrlOrQuery::Url(callback_url))
                .map_err(|_| {
                    PasswordLoginError::Auth(AuthFailureDetail::local(
                        AuthMethod::Sso,
                        AuthFailureStage::OidcCallback,
                    ))
                })?
                .request_refresh_token();
            if let Some(device_id) = requested_device_id.as_deref() {
                login = login.device_id(device_id);
            }
            login.send().await.map_err(|error| {
                PasswordLoginError::Auth(classify_matrix_error(
                    &error,
                    AuthMethod::Sso,
                    AuthFailureStage::OidcCallback,
                ))
            })?;
            (
                client,
                search_index_directory,
                search_index_key,
                homeserver,
                koushi_state::SessionAuthenticationMethod::Sso,
                requested_device_id,
                saved_identity,
            )
        }
    };

    let user_id = client
        .user_id()
        .ok_or(PasswordLoginError::MissingSession)?
        .to_string();
    let device_id = client
        .device_id()
        .ok_or(PasswordLoginError::MissingSession)?
        .to_string();
    if requested_device_id
        .as_deref()
        .is_some_and(|expected| device_id != expected)
    {
        return Err(PasswordLoginError::SavedCryptoStore(
            crate::SavedCryptoStorePreflight::IdentityMismatch,
        ));
    }
    if let Some(saved_identity) = saved_identity.as_ref()
        && crate::login_store::compare_server_device_keys_with_saved_identity(
            &client,
            saved_identity,
        )
        .await
            != crate::LocalServerDeviceKeyComparison::Match
    {
        return Err(PasswordLoginError::SavedCryptoStore(
            crate::SavedCryptoStorePreflight::IdentityMismatch,
        ));
    }
    client
        .send_queue()
        .require_secure_backup_for_encrypted_sends(false);
    let diagnostic_counters = install_room_key_diagnostic_observer(&client).await;

    Ok(MatrixClientSession {
        client,
        diagnostic_counters,
        search_index_directory,
        search_index_key,
        search_membership: std::sync::Arc::default(),
        info: SessionInfo {
            homeserver,
            user_id,
            device_id,
            authentication_method,
        },
    })
}

pub fn parse_login_discovery_http_response(
    status: u16,
    body: &str,
) -> Result<Vec<LoginFlow>, LoginDiscoveryError> {
    if status != 200 {
        return Err(LoginDiscoveryError::HttpStatus {
            status,
            message: matrix_error_message(body),
        });
    }

    let value = serde_json::from_str::<serde_json::Value>(body)
        .map_err(|error| LoginDiscoveryError::InvalidResponse(error.to_string()))?;
    parse_login_discovery(&value)
}

pub fn parse_login_discovery(
    value: &serde_json::Value,
) -> Result<Vec<LoginFlow>, LoginDiscoveryError> {
    Ok(map_login_flows_to_desktop(parse_matrix_login_flows(value)?))
}

/// Parse the pre-login registration link from a `/.well-known/matrix/client`
/// document (#475). Both the finalized `m.authentication` key and the older
/// `org.matrix.msc2965.authentication` key are accepted. Authenticated account
/// management is deliberately resolved by the active-session path instead.
pub fn parse_well_known_client(value: &serde_json::Value) -> DelegatedAuthLinks {
    let authentication = value
        .get("m.authentication")
        .or_else(|| value.get("org.matrix.msc2965.authentication"));
    let Some(authentication) = authentication else {
        return DelegatedAuthLinks::default();
    };
    DelegatedAuthLinks {
        registration_url: parse_discovered_http_url(authentication.get("registration")),
        can_create_account: false,
    }
}

fn parse_account_management_url_from_well_known(value: &serde_json::Value) -> Option<String> {
    let authentication = value
        .get("m.authentication")
        .or_else(|| value.get("org.matrix.msc2965.authentication"))?;
    parse_discovered_http_url(authentication.get("account"))
}

/// A discovered URL is usable only when it parses and uses http/https.
/// Anything else (missing, malformed, `javascript:`, `file:`, …) is None so
/// the UI never renders a broken or dangerous link.
fn parse_discovered_http_url(value: Option<&serde_json::Value>) -> Option<String> {
    parse_discovered_http_url_str(value?.as_str()?)
}

fn parse_discovered_http_url_str(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    // Never let embedded credentials cross the discovery/snapshot boundary.
    if !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    Some(url.to_string())
}

pub fn parse_matrix_login_flows(
    value: &serde_json::Value,
) -> Result<Vec<MatrixLoginFlow>, LoginDiscoveryError> {
    if !value.get("flows").is_some_and(serde_json::Value::is_array) {
        return Err(LoginDiscoveryError::MissingFlows);
    }

    let response = serde_json::from_value::<LoginDiscoveryResponse>(value.clone())
        .map_err(|error| LoginDiscoveryError::InvalidResponse(error.to_string()))?;

    Ok(response
        .flows
        .into_iter()
        .map(|flow| MatrixLoginFlow {
            kind: parse_flow_kind(flow.flow_type),
            delegated_oidc_compatibility: flow.delegated_oidc_compatibility,
            display_name: flow.display_name,
        })
        .collect())
}

pub fn map_login_flows_to_desktop(flows: Vec<MatrixLoginFlow>) -> Vec<LoginFlow> {
    flows
        .into_iter()
        .map(|flow| LoginFlow {
            kind: match (flow.kind, flow.delegated_oidc_compatibility) {
                // MSC3824 advertises the stable login endpoint as `m.login.sso`
                // for legacy clients while telling OAuth-aware clients to use
                // delegated OIDC. The desktop supports that OAuth path, so its
                // user-facing flow must be OIDC rather than legacy SSO.
                (MatrixLoginFlowKind::Sso, true) => LoginFlowKind::Oidc,
                (MatrixLoginFlowKind::Password, _) => LoginFlowKind::Password,
                (MatrixLoginFlowKind::Sso, _) => LoginFlowKind::Sso,
                (MatrixLoginFlowKind::Oidc, _) => LoginFlowKind::Oidc,
                (MatrixLoginFlowKind::Token, _) => LoginFlowKind::Token,
                (MatrixLoginFlowKind::Unknown(value), _) => LoginFlowKind::Unknown(value),
            },
            delegated_oidc_compatibility: flow.delegated_oidc_compatibility,
            display_name: flow.display_name,
        })
        .collect()
}

fn parse_flow_kind(flow_type: String) -> MatrixLoginFlowKind {
    match flow_type.as_str() {
        "m.login.password" => MatrixLoginFlowKind::Password,
        "m.login.sso" => MatrixLoginFlowKind::Sso,
        "m.login.oidc" | "m.login.oauth2" => MatrixLoginFlowKind::Oidc,
        "m.login.token" => MatrixLoginFlowKind::Token,
        _ => MatrixLoginFlowKind::Unknown(flow_type),
    }
}

fn is_loopback_homeserver(url: &Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };

    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

fn matrix_error_message(body: &str) -> String {
    serde_json::from_str::<MatrixErrorResponse>(body)
        .ok()
        .and_then(|response| response.error)
        .filter(|message| !message.trim().is_empty())
        .unwrap_or_else(|| "homeserver did not return login flows".to_owned())
}

#[cfg(test)]
#[path = "auth/active_session_account_management_tests.rs"]
mod active_session_account_management_tests;

#[cfg(test)]
mod homeserver_resolution_tests {
    use serde_json::json;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path},
    };

    use super::{discover_login_flows, resolve_homeserver};

    async fn homeserver_with_password_flow() -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/_matrix/client/v3/login"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "flows": [{ "type": "m.login.password" }] })),
            )
            .mount(&server)
            .await;
        server
    }

    #[tokio::test]
    async fn server_name_follows_well_known_delegation() {
        let delegated = homeserver_with_password_flow().await;
        let domain = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/.well-known/matrix/client"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "m.homeserver": { "base_url": delegated.uri() },
                "m.authentication": { "registration": "https://account.example.test/register" }
            })))
            .mount(&domain)
            .await;

        for input in [domain.uri(), format!("{}/", domain.uri())] {
            assert_eq!(
                resolve_homeserver(&input)
                    .await
                    .expect("resolve")
                    .normalized(),
                delegated.uri()
            );
        }

        let domain_uri = domain.uri();
        let discovery = tokio::task::spawn_blocking(move || discover_login_flows(&domain_uri))
            .await
            .expect("discovery task")
            .expect("discovery");
        assert_eq!(discovery.homeserver, delegated.uri());
        assert_eq!(
            discovery.delegated.registration_url.as_deref(),
            Some("https://account.example.test/register"),
            "delegated-auth links come from the typed domain's well-known"
        );
    }

    #[tokio::test]
    async fn missing_or_unusable_well_known_falls_back_to_the_input() {
        for response in [
            ResponseTemplate::new(404),
            ResponseTemplate::new(200).set_body_string("not-json"),
            ResponseTemplate::new(200).set_body_json(json!({})),
            ResponseTemplate::new(200).set_body_json(
                json!({ "m.homeserver": { "base_url": "http://insecure.example" } }),
            ),
        ] {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/.well-known/matrix/client"))
                .respond_with(response)
                .mount(&server)
                .await;
            assert_eq!(
                resolve_homeserver(&server.uri())
                    .await
                    .expect("resolve")
                    .normalized(),
                server.uri()
            );
        }
    }

    #[tokio::test]
    async fn explicit_homeserver_url_with_a_path_skips_discovery() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/.well-known/matrix/client"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&server)
            .await;
        let explicit = format!("{}/matrix", server.uri());
        assert_eq!(
            resolve_homeserver(&explicit)
                .await
                .expect("resolve")
                .normalized(),
            explicit
        );
    }
}
