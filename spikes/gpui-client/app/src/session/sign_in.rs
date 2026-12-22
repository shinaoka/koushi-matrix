//! The sign-in form. The Matrix ID comes first and names the server; the ways
//! to sign in follow from what that server offers. Core resolves the server
//! and owns the browser attempt.

use koushi_gpui_bridge::{
    protocol::{AccountEvent, CoreEvent},
    state::{AuthDiscoveryState, AuthFailureKind, DelegatedAuthMethod, LoginFlow, LoginFlowKind},
};

use super::*;
use crate::{i18n::tf, row::body::is_openable};

/// A pause in typing before the server is asked.
const DISCOVERY_PAUSE: Duration = Duration::from_millis(400);
/// As in the shipped client, for a name without a server.
const DEFAULT_SERVER: &str = "matrix.org";

const DEVICE_NAME: &str = if cfg!(target_os = "macos") {
    "Koushi GPUI on macOS"
} else if cfg!(target_os = "windows") {
    "Koushi GPUI on Windows"
} else {
    "Koushi GPUI on Linux"
};

/// The way through the browser.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Browser {
    #[default]
    Idle,
    /// Core was asked for an authorization.
    Asked(RequestId),
    /// The browser has it.
    Waiting,
}

pub(super) struct SignIn {
    /// Used only while `other_server` is set.
    pub(super) homeserver: Entity<InputState>,
    pub(super) username: Entity<InputState>,
    device_name: Entity<InputState>,
    other_server: bool,
    browser: Browser,
    /// The server last asked how to sign in, and the wait before asking.
    asked: Option<String>,
    asking: Option<Task<()>>,
}

/// Why the last sign-in failed, be it with a password or in the browser.
pub(super) fn login_failure(state: &AppState) -> Option<SharedString> {
    let error = state
        .errors
        .iter()
        .rev()
        .find(|e| e.code == "login_failed")?;
    Some(
        error
            .reason
            .map_or_else(|| t("room.operationFailed"), uia::failure_text),
    )
}

/// The server in `@name:server`.
fn server_of(matrix_id: &str) -> Option<&str> {
    let (name, server) = matrix_id.trim().strip_prefix('@')?.split_once(':')?;
    let server = server.trim();
    (!name.is_empty() && !server.is_empty()).then_some(server)
}

/// The server to talk to: the one typed in, else the Matrix ID's, else the
/// default, if there may be one.
fn login_server(matrix_id: &str, typed: Option<&str>, default: Option<&str>) -> Option<String> {
    let server = match typed {
        Some(typed) => typed.trim(),
        None => server_of(matrix_id).or(default)?,
    };
    (!server.is_empty()).then(|| server.to_owned())
}

fn shown_server(server: &str) -> SharedString {
    let rest = server
        .strip_prefix("https://")
        .or_else(|| server.strip_prefix("http://"))
        .unwrap_or(server);
    rest.trim_end_matches('/').to_owned().into()
}

fn flow_label(flow: &LoginFlow) -> SharedString {
    match (&flow.display_name, &flow.kind) {
        (Some(name), _) => name.clone().into(),
        (None, LoginFlowKind::Password) => t("auth.flowPassword"),
        (None, LoginFlowKind::Sso) => t("auth.flowSso"),
        (None, LoginFlowKind::Oidc) => t("auth.flowOidc"),
        (None, LoginFlowKind::Token) => t("auth.flowToken"),
        (None, LoginFlowKind::Unknown(_)) => t("auth.flowUnknown"),
    }
}

/// What is known about `server`; an answer for another one does not count.
fn discovered<'a>(auth: &'a AuthDiscoveryState, server: &str) -> &'a AuthDiscoveryState {
    let of = match auth {
        AuthDiscoveryState::Unknown => return auth,
        AuthDiscoveryState::Discovering { homeserver }
        | AuthDiscoveryState::Ready { homeserver, .. }
        | AuthDiscoveryState::Failed { homeserver, .. } => homeserver,
    };
    if of == server {
        auth
    } else {
        &AuthDiscoveryState::Unknown
    }
}

fn browser_flow(auth: &AuthDiscoveryState) -> Option<(&LoginFlow, DelegatedAuthMethod)> {
    let AuthDiscoveryState::Ready { flows, .. } = auth else {
        return None;
    };
    flows.iter().find_map(|flow| match flow.kind {
        LoginFlowKind::Oidc => Some((flow, DelegatedAuthMethod::OAuth)),
        LoginFlowKind::Sso => Some((flow, DelegatedAuthMethod::Sso)),
        _ => None,
    })
}

/// Until the server has said otherwise, a password may be tried.
fn takes_password(auth: &AuthDiscoveryState) -> bool {
    match auth {
        AuthDiscoveryState::Ready { flows, .. } => flows
            .iter()
            .any(|flow| flow.kind == LoginFlowKind::Password),
        _ => true,
    }
}

impl SignIn {
    pub(super) fn new(login: &Login, window: &mut Window, cx: &mut App) -> Self {
        let given = |value: &str, placeholder: SharedString, window: &mut Window, cx: &mut App| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(value.to_owned())
            })
        };
        let username = given(&login.username, t("auth.matrixIdPlaceholder"), window, cx);
        crate::ui::follow_language(&username, "auth.matrixIdPlaceholder", cx);
        Self {
            homeserver: given(&login.homeserver, "".into(), window, cx),
            username,
            device_name: given("", DEVICE_NAME.into(), window, cx),
            other_server: !login.homeserver.is_empty(),
            browser: Browser::default(),
            asked: None,
            asking: None,
        }
    }

    pub(super) fn inputs(&self) -> [&Entity<InputState>; 3] {
        [&self.homeserver, &self.username, &self.device_name]
    }

    fn device_name(&self, cx: &App) -> Option<String> {
        let name = self.device_name.read(cx).value();
        let name = name.trim();
        Some(if name.is_empty() { DEVICE_NAME } else { name }.to_owned())
    }
}

impl SessionView {
    /// The server this screen signs in to.
    fn server(&self, cx: &App) -> Option<String> {
        let state = self.state(cx);
        if let SessionState::Locked(info) = &state.session {
            return Some(info.homeserver.clone());
        }
        let form = &self.sign_in;
        let typed = form.other_server.then(|| Self::value(&form.homeserver, cx));
        let default = (!self.store.read(cx).bridge().is_local_only()).then_some(DEFAULT_SERVER);
        login_server(&Self::value(&form.username, cx), typed.as_deref(), default)
    }

    /// What was typed changed: a browser attempt for something else ends.
    pub(super) fn sign_in_edited(&mut self, cx: &mut Context<Self>) {
        if self.sign_in.browser != Browser::Idle {
            self.cancel_browser(cx);
        }
        self.discover(DISCOVERY_PAUSE, cx);
        cx.notify();
    }

    /// Asks the server for its ways to sign in, once it is known and quiet.
    pub(super) fn discover(&mut self, pause: Duration, cx: &mut Context<Self>) {
        let server = match self.screen {
            Some(Screen::SignIn | Screen::Locked) => self.server(cx),
            _ => None,
        };
        if self.sign_in.asked == server {
            return;
        }
        self.sign_in.asking = server.map(|server| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(pause).await;
                this.update(cx, |this, cx| {
                    if this.server(cx).as_ref() != Some(&server) {
                        return;
                    }
                    let bridge = this.store.read(cx).bridge();
                    // A server that is not allowed is refused when it is used.
                    if bridge.discover_login(server.clone()).is_ok() {
                        this.sign_in.asked = Some(server);
                    }
                })
                .ok();
            })
        });
    }

    fn discover_again(&mut self, cx: &mut Context<Self>) {
        self.sign_in.asked = None;
        self.discover(Duration::ZERO, cx);
    }

    fn use_other_server(&mut self, other: bool, window: &mut Window, cx: &mut Context<Self>) {
        if other && let Some(server) = self.server(cx) {
            self.sign_in
                .homeserver
                .update(cx, |input, cx| input.set_value(server, window, cx));
        }
        self.sign_in.other_server = other;
        self.sign_in_edited(cx);
    }

    /// The request to sign in with the password, if everything is there.
    pub(super) fn submit_password(&mut self, cx: &mut Context<Self>) -> Option<RequestId> {
        let server = self.server(cx)?;
        let username = Self::value(&self.sign_in.username, cx).trim().to_owned();
        let password = Self::value(&self.password, cx);
        if username.is_empty() || password.is_empty() {
            return None;
        }
        let device_name = self.sign_in.device_name(cx);
        let bridge = self.store.read(cx).bridge();
        match bridge.login(server, username, password, device_name) {
            Ok(request) => Some(request),
            // The other tab comes to the front; this one is left as it is.
            Err(LoginRefusal::SignedInAlready) => None,
            Err(LoginRefusal::NotLoopback) => {
                self.refuse_server(cx);
                None
            }
        }
    }

    fn refuse_server(&mut self, cx: &mut Context<Self>) {
        self.error = Some(t("auth.failureUnsupported"));
        cx.notify();
    }

    fn open_browser(&mut self, method: DelegatedAuthMethod, cx: &mut Context<Self>) {
        let Some(server) = self.server(cx) else {
            return;
        };
        let device_name = self.sign_in.device_name(cx);
        let bridge = self.store.read(cx).bridge();
        match bridge.start_browser_sign_in(server, method, device_name) {
            Ok(request) => {
                self.error = None;
                self.sign_in.browser = Browser::Asked(request);
            }
            Err(_) => self.refuse_server(cx),
        }
        cx.notify();
    }

    fn cancel_browser(&mut self, cx: &mut Context<Self>) {
        self.sign_in.browser = Browser::Idle;
        self.store.read(cx).bridge().cancel_browser_sign_in();
        cx.notify();
    }

    /// Core's authorization for the browser.
    pub(super) fn browser_event(&mut self, event: &CoreEvent, cx: &mut Context<Self>) {
        let CoreEvent::Account(AccountEvent::OidcAuthorizationCreated {
            request_id,
            authorization_url,
            state,
        }) = event
        else {
            return;
        };
        if self.sign_in.browser != Browser::Asked(*request_id) {
            return;
        }
        let bridge = self.store.read(cx).bridge();
        // The tab waits for the answer before the browser can give one.
        if bridge
            .expect_browser(authorization_url, state.clone())
            .is_ok()
        {
            self.sign_in.browser = Browser::Waiting;
            cx.open_url(authorization_url);
        } else {
            self.cancel_browser(cx);
            self.error = Some(t("auth.ssoInvalidAuthorizationUrl"));
        }
        cx.notify();
    }

    /// Whether the failed request was this form's.
    pub(super) fn sign_in_failed(&mut self, request: RequestId) -> bool {
        let ours = self.sign_in.browser == Browser::Asked(request);
        if ours {
            self.sign_in.browser = Browser::Idle;
            self.error = Some(t("auth.ssoAuthorizationFailed"));
        }
        ours
    }

    /// The button to the browser with what belongs to it, if the server has
    /// that way.
    pub(super) fn browser_part(
        &self,
        state: &AppState,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let server = self.server(cx)?;
        let auth = discovered(&state.auth, &server);
        let (flow, method) = browser_flow(auth)?;
        let label = tf("auth.continueWithMethod", &[("method", &flow_label(flow))]);
        let asking = matches!(self.sign_in.browser, Browser::Asked(_));
        let registration = match auth {
            AuthDiscoveryState::Ready { delegated, .. } => delegated.registration_url.clone(),
            _ => None,
        };
        let part = v_flex()
            .gap_2()
            .child(
                Button::new("browser-sign-in")
                    .primary()
                    .w_full()
                    .label(label)
                    .loading(asking)
                    .disabled(busy || asking)
                    .on_click(cx.listener(move |this, _, _, cx| this.open_browser(method, cx))),
            )
            .child(help(t("auth.ssoHelp"), cx))
            .when(self.sign_in.browser == Browser::Waiting, |part| {
                part.child(
                    link("cancel-browser", t("auth.cancelBrowserSignIn"))
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_browser(cx))),
                )
            })
            .when_some(
                registration.filter(|url| screen_of(state) == Screen::SignIn && is_openable(url)),
                |part, url| {
                    part.child(
                        link("create-account", t("auth.createAccount"))
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    )
                },
            );
        Some(part.into_any_element())
    }

    pub(super) fn sign_in_form(
        &self,
        state: &AppState,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let form = &self.sign_in;
        let server = self.server(cx);
        let auth = server
            .as_deref()
            .map_or(&AuthDiscoveryState::Unknown, |s| discovered(&state.auth, s));
        let password = takes_password(auth);
        let browser = self.browser_part(state, busy, cx);
        let filled = server.is_some()
            && !Self::value(&form.username, cx).trim().is_empty()
            && !Self::value(&self.password, cx).is_empty();
        let sign_in = Button::new("sign-in")
            .w_full()
            .label(t("auth.continue"))
            .loading(busy)
            .disabled(busy || !filled)
            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)));
        let sign_in = if browser.is_some() {
            sign_in.outline()
        } else {
            sign_in.primary()
        };

        v_flex()
            .gap_4()
            .when(login_failure(state).is_some(), |column| {
                column.child(help(t("auth.loginFailureMatrixIdHint"), cx))
            })
            .child(
                v_flex()
                    .gap_1()
                    .child(Self::field(t("auth.matrixId"), &form.username, busy))
                    .child(help(t("auth.matrixIdHelp"), cx)),
            )
            .child(self.server_part(server.as_deref(), busy, cx))
            .child(self.methods(auth, server.is_some(), cx))
            .child(Self::field(t("auth.deviceName"), &form.device_name, busy))
            .children(browser.map(|browser| {
                v_flex().gap_4().child(browser).when(password, |column| {
                    column.child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().h(px(1.)).bg(cx.theme().border))
                            .child(help(t("auth.orSignInWithPassword"), cx))
                            .child(div().flex_1().h(px(1.)).bg(cx.theme().border)),
                    )
                })
            }))
            .map(|column| {
                if password {
                    column
                        .child(Self::field(t("auth.password"), &self.password, busy))
                        .child(sign_in)
                } else {
                    column.child(help(t("auth.passwordSignInUnavailable"), cx))
                }
            })
            .into_any_element()
    }

    /// The server in use, or the input for another one.
    fn server_part(&self, server: Option<&str>, busy: bool, cx: &mut Context<Self>) -> AnyElement {
        if self.sign_in.other_server {
            return v_flex()
                .gap_1()
                .child(Self::field(
                    t("settings.homeserver"),
                    &self.sign_in.homeserver,
                    busy,
                ))
                .child(
                    link("server-from-id", t("auth.useServerFromMatrixId")).on_click(
                        cx.listener(|this, _, window, cx| this.use_other_server(false, window, cx)),
                    ),
                )
                .into_any_element();
        }
        h_flex()
            .gap_2()
            .px_3()
            .py_2()
            .rounded_md()
            .bg(cx.theme().muted)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(help(t("auth.server"), cx))
                    .child(
                        div()
                            .id("login-server")
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(shown_server(server.unwrap_or_default())),
                    ),
            )
            .child(link("change-server", t("auth.changeServer")).on_click(
                cx.listener(|this, _, window, cx| this.use_other_server(true, window, cx)),
            ))
            .into_any_element()
    }

    /// What the server offers, or why that is not known.
    fn methods(
        &self,
        auth: &AuthDiscoveryState,
        has_server: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let text = match auth {
            AuthDiscoveryState::Unknown => t("auth.notChecked"),
            AuthDiscoveryState::Discovering { .. } => t("auth.checking"),
            AuthDiscoveryState::Ready { flows, .. } if flows.is_empty() => t("auth.noLoginMethods"),
            AuthDiscoveryState::Ready { flows, .. } => flows
                .iter()
                .map(|flow| flow_label(flow).to_string())
                .collect::<Vec<_>>()
                .join(" / ")
                .into(),
            AuthDiscoveryState::Failed {
                kind: AuthFailureKind::Cancelled,
                ..
            } => t("auth.notChecked"),
            AuthDiscoveryState::Failed { kind, .. } => uia::failure_text(*kind),
        };
        h_flex().gap_2().flex_wrap().child(help(text, cx)).when(
            has_server && matches!(auth, AuthDiscoveryState::Failed { .. }),
            |row| {
                row.child(
                    link("check-methods", t("auth.checkLoginMethods"))
                        .on_click(cx.listener(|this, _, _, cx| this.discover_again(cx))),
                )
            },
        )
    }
}

fn help(text: SharedString, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

fn link(id: &'static str, label: SharedString) -> Button {
    Button::new(id).link().small().label(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn the_matrix_id_names_the_server_unless_one_is_typed() {
        let server = |id, typed| login_server(id, typed, Some(DEFAULT_SERVER));
        assert_eq!(
            server("@a:example.invalid", None).unwrap(),
            "example.invalid"
        );
        assert_eq!(server(" @a:host:8448 ", None).unwrap(), "host:8448");
        for unnamed in ["", "a", "@a", "@a:", "@:example.invalid"] {
            assert_eq!(server(unnamed, None).unwrap(), DEFAULT_SERVER, "{unnamed}");
        }
        let typed = server("@a:example.invalid", Some(" http://localhost:1 "));
        assert_eq!(typed.unwrap(), "http://localhost:1");
        // An emptied field is not the default server.
        assert_eq!(server("@a:example.invalid", Some(" ")), None);
        // Nor is there one where only this computer is allowed.
        assert_eq!(login_server("a", None, None), None);
    }

    #[core::prelude::v1::test]
    fn an_answer_for_another_server_does_not_count() {
        let auth = AuthDiscoveryState::Ready {
            homeserver: "one.invalid".into(),
            flows: vec![LoginFlow {
                kind: LoginFlowKind::Oidc,
                delegated_oidc_compatibility: true,
                display_name: None,
            }],
            delegated: Default::default(),
        };
        let own = discovered(&auth, "one.invalid");
        assert!(browser_flow(own).is_some() && !takes_password(own));
        let other = discovered(&auth, "two.invalid");
        assert!(browser_flow(other).is_none() && takes_password(other));
    }
}
