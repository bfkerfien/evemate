use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::{Duration as ChronoDuration, Utc};
use rand::{rngs::OsRng, RngCore};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::Duration;
use thiserror::Error;
use url::Url;

const AUTHORIZE_URL: &str = "https://login.eveonline.com/v2/oauth/authorize";
const TOKEN_URL: &str = "https://login.eveonline.com/v2/oauth/token";
const KEYRING_SERVICE: &str = "com.evemate.esi";

#[derive(Debug, Error)]
pub enum EsiAuthError {
    #[error("OAuth HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),
    #[error("credential vault error: {0}")]
    Credential(#[from] keyring::Error),
    #[error("token data could not be serialized: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid OAuth response: {0}")]
    InvalidResponse(String),
    #[error("OAuth state did not match the authorization request")]
    StateMismatch,
}

#[derive(Debug, Clone)]
pub struct OAuthAuthorizationRequest {
    pub authorization_url: Url,
    pub state: String,
    pub code_verifier: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EsiTokenSet {
    pub access_token: String,
    pub refresh_token: String,
    pub token_type: String,
    pub expires_at_unix: i64,
    pub scope: Option<String>,
}

impl EsiTokenSet {
    pub fn is_expired_or_near_expiry(&self) -> bool {
        self.expires_at_unix <= Utc::now().timestamp() + 60
    }
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: String,
    token_type: String,
    expires_in: i64,
    scope: Option<String>,
}

#[derive(Clone)]
pub struct EsiOAuthClient {
    http: Client,
}

impl Default for EsiOAuthClient {
    fn default() -> Self {
        Self::new().expect("valid default HTTP client")
    }
}

impl EsiOAuthClient {
    pub fn new() -> Result<Self, EsiAuthError> {
        Ok(Self {
            http: Client::builder()
                .timeout(Duration::from_secs(30))
                .build()?,
        })
    }

    pub fn begin_authorization(
        client_id: &str,
        redirect_uri: &str,
        scopes: &[&str],
    ) -> Result<OAuthAuthorizationRequest, EsiAuthError> {
        if client_id.trim().is_empty() {
            return Err(EsiAuthError::InvalidResponse("EVE SSO client ID is required".into()));
        }

        let mut verifier_bytes = [0_u8; 32];
        let mut state_bytes = [0_u8; 32];
        OsRng.fill_bytes(&mut verifier_bytes);
        OsRng.fill_bytes(&mut state_bytes);

        let code_verifier = URL_SAFE_NO_PAD.encode(verifier_bytes);
        let state = URL_SAFE_NO_PAD.encode(state_bytes);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(code_verifier.as_bytes()));

        let mut url = Url::parse(AUTHORIZE_URL)
            .map_err(|error| EsiAuthError::InvalidResponse(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", client_id)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("scope", &scopes.join(" "))
            .append_pair("state", &state)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256");

        Ok(OAuthAuthorizationRequest {
            authorization_url: url,
            state,
            code_verifier,
        })
    }

    pub fn verify_state(
        request: &OAuthAuthorizationRequest,
        returned_state: &str,
    ) -> Result<(), EsiAuthError> {
        if request.state == returned_state {
            Ok(())
        } else {
            Err(EsiAuthError::StateMismatch)
        }
    }

    pub async fn exchange_authorization_code(
        &self,
        client_id: &str,
        redirect_uri: &str,
        code: &str,
        code_verifier: &str,
    ) -> Result<EsiTokenSet, EsiAuthError> {
        let response = self
            .http
            .post(TOKEN_URL)
            .form(&[
                ("grant_type", "authorization_code"),
                ("client_id", client_id),
                ("redirect_uri", redirect_uri),
                ("code", code),
                ("code_verifier", code_verifier),
            ])
            .send()
            .await?
            .error_for_status()?;
        self.parse_token_response(response).await
    }

    pub async fn refresh(
        &self,
        client_id: &str,
        refresh_token: &str,
    ) -> Result<EsiTokenSet, EsiAuthError> {
        let response = self
            .http
            .post(TOKEN_URL)
            .form(&[
                ("grant_type", "refresh_token"),
                ("client_id", client_id),
                ("refresh_token", refresh_token),
            ])
            .send()
            .await?
            .error_for_status()?;
        self.parse_token_response(response).await
    }

    async fn parse_token_response(
        &self,
        response: reqwest::Response,
    ) -> Result<EsiTokenSet, EsiAuthError> {
        let token: TokenResponse = response.json().await?;
        if token.access_token.is_empty() || token.refresh_token.is_empty() || token.expires_in <= 0 {
            return Err(EsiAuthError::InvalidResponse(
                "EVE SSO returned incomplete token information".into(),
            ));
        }
        Ok(EsiTokenSet {
            access_token: token.access_token,
            refresh_token: token.refresh_token,
            token_type: token.token_type,
            expires_at_unix: (Utc::now() + ChronoDuration::seconds(token.expires_in)).timestamp(),
            scope: token.scope,
        })
    }
}

pub struct EsiTokenVault;

impl EsiTokenVault {
    pub fn store(owner_kind: &str, owner_id: u64, tokens: &EsiTokenSet) -> Result<(), EsiAuthError> {
        let entry = Self::entry(owner_kind, owner_id)?;
        entry.set_password(&serde_json::to_string(tokens)?)?;
        Ok(())
    }

    pub fn load(owner_kind: &str, owner_id: u64) -> Result<EsiTokenSet, EsiAuthError> {
        let entry = Self::entry(owner_kind, owner_id)?;
        let secret = entry.get_password()?;
        Ok(serde_json::from_str(&secret)?)
    }

    pub fn delete(owner_kind: &str, owner_id: u64) -> Result<(), EsiAuthError> {
        let entry = Self::entry(owner_kind, owner_id)?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    fn entry(owner_kind: &str, owner_id: u64) -> Result<keyring::Entry, EsiAuthError> {
        if !matches!(owner_kind, "character" | "corporation") || owner_id == 0 {
            return Err(EsiAuthError::InvalidResponse("invalid ESI token owner".into()));
        }
        Ok(keyring::Entry::new(
            KEYRING_SERVICE,
            &format!("{owner_kind}-{owner_id}"),
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorization_uses_pkce_and_state() {
        let request = EsiOAuthClient::begin_authorization(
            "eve-mate-client",
            "http://127.0.0.1:49152/callback",
            &["esi-wallet.read_character_wallet.v1"],
        )
        .unwrap();

        let query: std::collections::HashMap<String, String> =
            request.authorization_url.query_pairs().into_owned().collect();
        assert_eq!(query.get("code_challenge_method").unwrap(), "S256");
        assert!(query.contains_key("code_challenge"));
        assert_eq!(query.get("state").unwrap(), &request.state);
        assert!(EsiOAuthClient::verify_state(&request, &request.state).is_ok());
        assert!(matches!(
            EsiOAuthClient::verify_state(&request, "wrong-state"),
            Err(EsiAuthError::StateMismatch)
        ));
    }
}
