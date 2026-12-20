use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::{Duration as ChronoDuration, Utc};
use rand::{rngs::OsRng, RngCore};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{io, time::Duration};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::{TcpListener, TcpStream}};
use thiserror::Error;
use url::Url;

const AUTHORIZE_URL: &str = "https://login.eveonline.com/v2/oauth/authorize";
const METADATA_URL: &str = "https://login.eveonline.com/.well-known/oauth-authorization-server";
const TOKEN_URL: &str = "https://login.eveonline.com/v2/oauth/token";
const KEYRING_SERVICE: &str = "com.evemate.esi";

#[derive(Debug, Error)]
pub enum EsiAuthError {
    #[error("OAuth HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),
    #[error("credential vault error: {0}")]
    Credential(#[from] keyring::Error),
    #[error("local callback I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("JWT validation error: {0}")]
    Jwt(#[from] jsonwebtoken::errors::Error),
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

#[derive(Debug, Clone)]
pub struct EsiTokenIdentity {
    pub character_id: u64,
    pub character_name: String,
    pub scopes: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct JwtClaims {
    sub: String,
    name: String,
    exp: i64,
    #[serde(rename = "azp")]
    authorized_party: String,
    aud: AudienceClaim,
    #[serde(rename = "scp")]
    scopes: ScopeClaim,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum AudienceClaim {
    One(String),
    Many(Vec<String>),
}

impl AudienceClaim {
    fn contains(&self, value: &str) -> bool {
        match self {
            Self::One(item) => item == value,
            Self::Many(items) => items.iter().any(|item| item == value),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum ScopeClaim {
    One(String),
    Many(Vec<String>),
}

impl ScopeClaim {
    fn into_vec(self) -> Vec<String> {
        match self {
            Self::One(item) => item.split_whitespace().map(str::to_string).collect(),
            Self::Many(items) => items,
        }
    }
}

pub struct LocalOAuthCallbackListener {
    listener: TcpListener,
}

impl LocalOAuthCallbackListener {
    pub async fn bind(port: u16) -> Result<Self, EsiAuthError> {
        let listener = TcpListener::bind(("127.0.0.1", port)).await
            .map_err(|error| EsiAuthError::InvalidResponse(format!("could not bind local SSO callback: {error}")))?;
        Ok(Self { listener })
    }

    pub async fn receive(self) -> Result<(String, String), EsiAuthError> {
        let (mut stream, _) = self.listener.accept().await
            .map_err(|error| EsiAuthError::InvalidResponse(format!("SSO callback accept failed: {error}")))?;
        parse_callback_request(&mut stream).await
    }
}

async fn parse_callback_request(stream: &mut TcpStream) -> Result<(String, String), EsiAuthError> {
    let mut buffer = [0_u8; 8192];
    let count = stream.read(&mut buffer).await?;
    if count == 0 {
        return Err(EsiAuthError::InvalidResponse("empty SSO callback request".into()));
    }
    let request = String::from_utf8_lossy(&buffer[..count]);
    let request_line = request.lines().next().unwrap_or_default();
    let path = request_line.split_whitespace().nth(1)
        .ok_or_else(|| EsiAuthError::InvalidResponse("malformed SSO callback request".into()))?;
    let callback_url = Url::parse(&format!("http://127.0.0.1{path}"))
        .map_err(|error| EsiAuthError::InvalidResponse(error.to_string()))?;
    let query: std::collections::HashMap<String, String> =
        callback_url.query_pairs().into_owned().collect();

    if let Some(error) = query.get("error") {
        let message = query.get("error_description").cloned().unwrap_or_else(|| error.clone());
        respond_to_callback(stream, 400, "EVE Mate could not complete EVE SSO. You may close this tab.").await?;
        return Err(EsiAuthError::InvalidResponse(message));
    }

    let code = query.get("code").cloned()
        .ok_or_else(|| EsiAuthError::InvalidResponse("SSO callback did not contain an authorization code".into()))?;
    let state = query.get("state").cloned()
        .ok_or_else(|| EsiAuthError::InvalidResponse("SSO callback did not contain state".into()))?;
    respond_to_callback(stream, 200, "EVE SSO response received. Return to EVE Mate and wait for its connection confirmation before closing the app.").await?;
    Ok((code, state))
}

async fn respond_to_callback(stream: &mut TcpStream, status: u16, message: &str) -> Result<(), EsiAuthError> {
    let body = format!("<!doctype html><html><body style='font-family:sans-serif;background:#101a28;color:#eef;padding:3rem'><h2>{message}</h2></body></html>");
    let reason = if status == 200 { "OK" } else { "Bad Request" };
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(), body
    );
    stream.write_all(response.as_bytes()).await?;
    stream.flush().await?;
    Ok(())
}

#[derive(Debug, Deserialize)]
struct OAuthServerMetadata {
    jwks_uri: String,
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

    /// Validate the EVE SSO v2 JWT signature and application audience using
    /// the JWKS URI published by the SSO metadata endpoint.
    pub async fn verify_access_token(
        &self,
        access_token: &str,
        expected_client_id: &str,
    ) -> Result<EsiTokenIdentity, EsiAuthError> {
        use jsonwebtoken::{decode, decode_header, Algorithm, DecodingKey, Validation};

        let header = decode_header(access_token)?;
        if header.alg != Algorithm::RS256 {
            return Err(EsiAuthError::InvalidResponse("unexpected EVE SSO JWT signing algorithm".into()));
        }
        let kid = header.kid.ok_or_else(|| {
            EsiAuthError::InvalidResponse("EVE SSO JWT header is missing its key ID".into())
        })?;

        let metadata: OAuthServerMetadata = self
            .http
            .get(METADATA_URL)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let jwks: jsonwebtoken::jwk::JwkSet = self
            .http
            .get(metadata.jwks_uri)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let jwk = jwks.find(&kid).ok_or_else(|| {
            EsiAuthError::InvalidResponse("EVE SSO signing key was not found in JWKS".into())
        })?;
        let key = DecodingKey::from_jwk(jwk)?;
        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_audience(&[expected_client_id, "EVE Online"]);
        validation.set_issuer(&[
            "login.eveonline.com",
            "https://login.eveonline.com",
            "https://login.eveonline.com/",
        ]);
        let token = decode::<JwtClaims>(access_token, &key, &validation)?;
        identity_from_claims(token.claims, expected_client_id)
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


fn identity_from_claims(
    claims: JwtClaims,
    expected_client_id: &str,
) -> Result<EsiTokenIdentity, EsiAuthError> {
    if claims.exp <= Utc::now().timestamp() {
        return Err(EsiAuthError::InvalidResponse("EVE SSO access token is expired".into()));
    }
    if claims.authorized_party != expected_client_id
        || !claims.aud.contains(expected_client_id)
        || !claims.aud.contains("EVE Online")
    {
        return Err(EsiAuthError::InvalidResponse(
            "EVE SSO token audience does not match this EVE Mate application".into(),
        ));
    }
    let character_id = claims
        .sub
        .strip_prefix("CHARACTER:EVE:")
        .and_then(|value| value.parse::<u64>().ok())
        .ok_or_else(|| EsiAuthError::InvalidResponse("invalid EVE character subject in JWT".into()))?;

    Ok(EsiTokenIdentity {
        character_id,
        character_name: claims.name,
        scopes: claims.scopes.into_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;


    #[test]
    fn jwt_claims_are_bound_to_the_registered_application() {
        let claims: JwtClaims = serde_json::from_value(serde_json::json!({
            "sub": "CHARACTER:EVE:123456",
            "name": "Test Pilot",
            "exp": Utc::now().timestamp() + 3600,
            "azp": "eve-mate-client",
            "aud": ["EVE Online", "eve-mate-client"],
            "scp": ["esi-wallet.read_character_wallet.v1"]
        })).unwrap();
        let identity = identity_from_claims(claims, "eve-mate-client").unwrap();
        assert_eq!(identity.character_id, 123456);
        assert_eq!(identity.character_name, "Test Pilot");
        assert_eq!(identity.scopes, vec!["esi-wallet.read_character_wallet.v1"]);
    }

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
