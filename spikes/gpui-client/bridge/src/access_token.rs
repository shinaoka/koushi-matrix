//! The access token of this session, for the one who asks for it on screen.
//! It is a private reply to one request: it is never part of a snapshot or an
//! event, and it only exists as an `AuthSecret` (zeroized on drop, redacted in
//! `Debug`).

use std::sync::Arc;

use koushi_state::{AuthSecret, SessionInfo};

use crate::Bridge;

impl Bridge {
    /// Reads the token of `expected`, which must still be the live session.
    /// `done` gets `None` for every failure alike: it never says why, and the
    /// token is not kept anywhere else.
    pub fn session_access_token(
        &self,
        expected: SessionInfo,
        done: impl FnOnce(Option<AuthSecret>) + Send + 'static,
    ) {
        let conn = Arc::clone(&self.conn);
        self.spawn(async move {
            let token = conn
                .current_session_access_token(expected)
                .await
                .ok()
                .map(|token| AuthSecret::new(token.token()));
            done(token);
        });
    }
}
