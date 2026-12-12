//! Credential-store seam for app-level GIF provider API keys (#2202).
//!
//! No function here exposes the secret to state, logs, diagnostics, or events:
//! `load` returns a zeroizing [`GifProviderApiKey`] with redacted `Debug` that
//! is neither `Serialize` nor `Display`.

use koushi_key::{
    GifProviderApiKey, GifProviderSecretId, LocalSecretError, is_missing_credential_error,
};
use koushi_state::{GifPickerFailureKind, GifProviderKind};

use super::StoreActor;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GifProviderSecretError {
    InvalidSecret,
    StoreUnavailable,
}

impl From<LocalSecretError> for GifProviderSecretError {
    fn from(error: LocalSecretError) -> Self {
        match error {
            LocalSecretError::InvalidGifProviderApiKey
            | LocalSecretError::InvalidGifProviderSecretId => Self::InvalidSecret,
            _ => Self::StoreUnavailable,
        }
    }
}

impl GifProviderSecretError {
    pub const fn to_failure_kind(self) -> GifPickerFailureKind {
        match self {
            Self::InvalidSecret => GifPickerFailureKind::InvalidSecret,
            Self::StoreUnavailable => GifPickerFailureKind::StoreUnavailable,
        }
    }
}

impl StoreActor {
    /// Whether the credential store holds an API key for `provider`.
    pub fn gif_provider_api_key_configured(
        &self,
        provider: GifProviderKind,
    ) -> Result<bool, GifProviderSecretError> {
        self.load_gif_provider_api_key(provider)
            .map(|secret| secret.is_some())
    }

    /// Persist or replace the user's API key for `provider`.
    pub fn save_gif_provider_api_key(
        &self,
        provider: GifProviderKind,
        api_key: &str,
    ) -> Result<(), GifProviderSecretError> {
        let id = GifProviderSecretId::parse(provider.as_secret_id())?;
        let secret = GifProviderApiKey::new(api_key)?;
        self.credential_store
            .save_gif_provider_api_key(&id, &secret)
            .map_err(GifProviderSecretError::from)
    }

    /// Load the user's API key for one provider query.
    pub fn load_gif_provider_api_key(
        &self,
        provider: GifProviderKind,
    ) -> Result<Option<GifProviderApiKey>, GifProviderSecretError> {
        let id = GifProviderSecretId::parse(provider.as_secret_id())?;
        match self.credential_store.load_gif_provider_api_key(&id) {
            Ok(secret) => Ok(Some(secret)),
            Err(error) if is_missing_credential_error(&error) => Ok(None),
            Err(error) => Err(GifProviderSecretError::from(error)),
        }
    }

    /// Delete the stored API key for `provider`. Missing entries succeed.
    pub fn delete_gif_provider_api_key(
        &self,
        provider: GifProviderKind,
    ) -> Result<(), GifProviderSecretError> {
        let id = GifProviderSecretId::parse(provider.as_secret_id())?;
        match self.credential_store.delete_gif_provider_api_key(&id) {
            Ok(()) => Ok(()),
            Err(error) if is_missing_credential_error(&error) => Ok(()),
            Err(error) => Err(GifProviderSecretError::from(error)),
        }
    }
}
