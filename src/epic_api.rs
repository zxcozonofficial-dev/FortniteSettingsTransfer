use std::fmt;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use reqwest::Method;
use reqwest::blocking::{Client, Response};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, RETRY_AFTER};
use serde::{Deserialize, Serialize};
use serde_json::Value;

// Provenance: verified live against account-public-service-prod.ol.epicgames.com on 2026-12-14.
// fortniteNewSwitchGameClient returned 200 OK for client_credentials and deviceAuthorization.
pub const EPIC_OAUTH_CLIENT_ID: &str = "98f7e42c2e3a4f86a74eb43fbb41ed39";
pub const EPIC_OAUTH_CLIENT_SECRET: &str = "0a2449a2-001a-451e-afec-3e812901c4d7";

pub const ACCOUNT_SERVICE_BASE: &str = "https://account-public-service-prod.ol.epicgames.com";

/// Fortnite's per-user cloud storage ("cloudstorage/user/{accountId}") lives on the Fortnite
/// service. Both hosts route to it; the first one is tried first and the second is a fallback.
pub const FORTNITE_SERVICE_BASES: [&str; 2] = [
    "https://fortnite-public-service-prod11.ol.epicgames.com",
    "https://fngw-mcp-gc-livefn.ol.epicgames.com",
];

/// The file the game keeps keybinds, sensitivity, HUD and other in-game options in.
pub const CLIENT_SETTINGS_FILE: &str = "ClientSettings.Sav";

/// Refuse to upload anything bigger than this (real files are tens to hundreds of KB).
pub const MAX_UPLOAD_BYTES: usize = 16 * 1024 * 1024;

/// Request body for `send_with_retry`.
#[derive(Clone, Copy)]
enum Body<'a> {
    None,
    Form(&'a [(&'a str, &'a str)]),
    Bytes(&'a [u8]),
}
const DEFAULT_TIMEOUT_SECS: u64 = 15;

#[derive(Debug, Clone)]
pub struct EpicApiError {
    pub message: String,
    pub status_code: Option<u16>,
    pub error_code: Option<String>,
}

impl fmt::Display for EpicApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for EpicApiError {}

#[derive(Debug, Clone)]
pub struct DeviceAuthPrompt {
    pub user_code: String,
    pub device_code: String,
    #[allow(dead_code)]
    pub verification_uri: String,
    pub verification_uri_complete: String,
    pub expires_in: u64,
    pub interval: u64,
}

#[derive(Debug, Clone)]
pub struct AuthSession {
    pub access_token: String,
    pub refresh_token: String,
    pub account_id: String,
    pub display_name: String,
    pub expires_at_unix: f64,
    /// When the refresh token stops working (ISO-8601 from Epic), empty if unknown.
    pub refresh_expires_at: String,
}

impl AuthSession {
    pub fn is_expiring_soon(&self, margin_secs: f64) -> bool {
        now_unix() + margin_secs >= self.expires_at_unix
    }
}

pub fn now_unix() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn encode_basic_auth(client_id: &str, client_secret: &str) -> String {
    BASE64.encode(format!("{client_id}:{client_secret}"))
}

pub fn parse_retry_after(headers: &HeaderMap, default_secs: f64) -> f64 {
    let Some(val) = headers.get(RETRY_AFTER).and_then(|v| v.to_str().ok()) else {
        return default_secs;
    };
    val.trim()
        .parse::<f64>()
        .map(|secs| secs.clamp(1.0, 120.0))
        .unwrap_or(default_secs)
}

/// Epic's throttling errors say how long to wait, e.g. `errors.com.epicgames.common.throttled`
/// with `messageVars: ["47"]` or "... please try again in 47 second(s).". Returns seconds.
pub fn parse_throttle_wait(body: &str) -> Option<f64> {
    let json: Value = serde_json::from_str(body).ok()?;
    let from_vars = json
        .get("messageVars")
        .and_then(|v| v.as_array())
        .and_then(|vars| {
            vars.iter()
                .find_map(|v| v.as_str()?.trim().parse::<f64>().ok())
        });
    let from_msg = || {
        let msg = json.get("errorMessage")?.as_str()?;
        let idx = msg.find(" in ")?;
        msg[idx + 4..]
            .split_whitespace()
            .next()?
            .parse::<f64>()
            .ok()
    };
    from_vars
        .or_else(from_msg)
        .filter(|s| s.is_finite() && *s >= 0.0)
        .map(|s| s.clamp(1.0, 300.0))
}

/// Long-lived sign-in credential issued by Epic's `deviceAuth` endpoint.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DeviceAuth {
    pub account_id: String,
    pub device_id: String,
    pub secret: String,
}

impl EpicApiError {
    /// True when Epic rejected the credential itself (as opposed to a network / server hiccup).
    pub fn is_auth_rejected(&self) -> bool {
        matches!(self.status_code, Some(400 | 401 | 403 | 404))
    }
}

#[derive(Clone)]
pub struct EpicClient {
    basic_auth: String,
    http: Client,
}

impl EpicClient {
    pub fn new() -> Result<Self, EpicApiError> {
        let http = Client::builder()
            .user_agent(concat!(
                "FortniteSettingsTransfer/",
                env!("CARGO_PKG_VERSION")
            ))
            .timeout(Duration::from_secs(DEFAULT_TIMEOUT_SECS))
            .build()
            .map_err(|e| EpicApiError {
                message: format!("Failed to initialize HTTP client: {e}"),
                status_code: None,
                error_code: None,
            })?;
        Ok(Self {
            basic_auth: encode_basic_auth(EPIC_OAUTH_CLIENT_ID, EPIC_OAUTH_CLIENT_SECRET),
            http,
        })
    }

    fn map_error_response(resp: Response) -> EpicApiError {
        let status = resp.status().as_u16();
        let body = resp.text().unwrap_or_default();
        if let Ok(json) = serde_json::from_str::<Value>(&body) {
            let err_code = json
                .get("errorCode")
                .and_then(|v| v.as_str())
                .map(ToString::to_string);
            let msg = json
                .get("errorMessage")
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
                .or_else(|| err_code.clone())
                .unwrap_or_else(|| format!("HTTP {status}"));
            return EpicApiError {
                message: msg,
                status_code: Some(status),
                error_code: err_code,
            };
        }
        let snippet = body.trim();
        let msg = if snippet.is_empty() {
            format!("HTTP {status}")
        } else {
            format!("HTTP {status}: {}", &snippet[..snippet.len().min(200)])
        };
        EpicApiError {
            message: msg,
            status_code: Some(status),
            error_code: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn send_with_retry<F>(
        &self,
        method: Method,
        url: &str,
        auth_header: &str,
        body: Body<'_>,
        query: Option<&[(&str, &str)]>,
        max_retries: usize,
        mut on_rate_limit: F,
    ) -> Result<Response, EpicApiError>
    where
        F: FnMut(f64, usize),
    {
        let mut attempt = 0usize;
        loop {
            attempt += 1;
            let mut req = self
                .http
                .request(method.clone(), url)
                .header(AUTHORIZATION, auth_header);
            if let Some(q) = query {
                req = req.query(q);
            }
            match body {
                Body::None => {}
                Body::Form(f) => {
                    req = req
                        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
                        .form(f);
                }
                Body::Bytes(b) => {
                    req = req
                        .header(CONTENT_TYPE, "application/octet-stream")
                        .body(b.to_vec());
                }
            }

            let resp = match req.send() {
                Ok(r) => r,
                Err(e) => {
                    if attempt >= max_retries {
                        return Err(EpicApiError {
                            message: format!("Network error: {e}"),
                            status_code: None,
                            error_code: None,
                        });
                    }
                    thread::sleep(Duration::from_secs((attempt as u64 * 2).min(8)));
                    continue;
                }
            };

            let status = resp.status().as_u16();
            if status == 429 && attempt < max_retries {
                // Wait exactly as long as Epic says (header or error body). Without a hint,
                // back off exponentially instead of re-hitting the limit every few seconds.
                let headers = resp.headers().clone();
                let body = resp.text().unwrap_or_default();
                let fallback = (5.0 * 2f64.powi(attempt as i32 - 1)).min(60.0);
                let hinted = parse_retry_after(&headers, -1.0);
                let wait_secs = if hinted > 0.0 {
                    hinted
                } else {
                    parse_throttle_wait(&body).unwrap_or(fallback)
                } + 0.5;
                on_rate_limit(wait_secs, attempt);
                thread::sleep(Duration::from_secs_f64(wait_secs));
                continue;
            }
            if matches!(status, 500 | 502 | 503 | 504) && attempt < max_retries {
                thread::sleep(Duration::from_secs((attempt as u64 * 2).min(10)));
                continue;
            }
            if (200..300).contains(&status) {
                return Ok(resp);
            }
            return Err(Self::map_error_response(resp));
        }
    }

    pub fn start_device_login(&self) -> Result<DeviceAuthPrompt, EpicApiError> {
        let token_url = format!("{ACCOUNT_SERVICE_BASE}/account/api/oauth/token");
        let basic = format!("basic {}", self.basic_auth);
        let tok_resp = self.send_with_retry(
            Method::POST,
            &token_url,
            &basic,
            Body::Form(&[("grant_type", "client_credentials")]),
            None,
            3,
            |_, _| {},
        )?;
        let tok_json: Value = tok_resp.json().map_err(|e| EpicApiError {
            message: format!("Invalid token JSON: {e}"),
            status_code: None,
            error_code: None,
        })?;
        let client_token = tok_json
            .get("access_token")
            .and_then(|v| v.as_str())
            .ok_or_else(|| EpicApiError {
                message: "Missing access_token in client_credentials response".into(),
                status_code: None,
                error_code: None,
            })?;

        let dev_url = format!("{ACCOUNT_SERVICE_BASE}/account/api/oauth/deviceAuthorization");
        let bearer = format!("bearer {client_token}");
        let dev_resp = self.send_with_retry(
            Method::POST,
            &dev_url,
            &bearer,
            Body::Form(&[("prompt", "login")]),
            None,
            3,
            |_, _| {},
        )?;
        let data: Value = dev_resp.json().map_err(|e| EpicApiError {
            message: format!("Invalid deviceAuthorization JSON: {e}"),
            status_code: None,
            error_code: None,
        })?;

        let get_str = |key: &str| -> Result<String, EpicApiError> {
            data.get(key)
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
                .ok_or_else(|| EpicApiError {
                    message: format!("Missing '{key}' in deviceAuthorization response"),
                    status_code: None,
                    error_code: None,
                })
        };

        Ok(DeviceAuthPrompt {
            user_code: get_str("user_code")?,
            device_code: get_str("device_code")?,
            verification_uri: get_str("verification_uri")?,
            verification_uri_complete: get_str("verification_uri_complete")?,
            expires_in: data
                .get("expires_in")
                .and_then(|v| v.as_u64())
                .unwrap_or(600),
            interval: data
                .get("interval")
                .and_then(|v| v.as_u64())
                .unwrap_or(10)
                .max(5),
        })
    }

    pub fn poll_device_login_once(
        &self,
        device_code: &str,
    ) -> Result<Option<AuthSession>, EpicApiError> {
        let token_url = format!("{ACCOUNT_SERVICE_BASE}/account/api/oauth/token");
        let resp = self
            .http
            .post(&token_url)
            .header(AUTHORIZATION, format!("basic {}", self.basic_auth))
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
            .form(&[("grant_type", "device_code"), ("device_code", device_code)])
            .send()
            .map_err(|e| EpicApiError {
                message: format!("Network error during login poll: {e}"),
                status_code: None,
                error_code: None,
            })?;

        if resp.status().as_u16() == 200 {
            let json: Value = resp.json().map_err(|e| EpicApiError {
                message: format!("Invalid OAuth token JSON: {e}"),
                status_code: None,
                error_code: None,
            })?;
            return Ok(Some(Self::parse_session(&json)?));
        }

        let err = Self::map_error_response(resp);
        if matches!(
            err.error_code.as_deref(),
            Some("errors.com.epicgames.account.oauth.authorization_pending")
                | Some("errors.com.epicgames.not_found")
        ) {
            return Ok(None);
        }
        Err(err)
    }

    pub fn refresh_session(&self, session: &AuthSession) -> Result<AuthSession, EpicApiError> {
        if session.refresh_token.is_empty() {
            return Err(EpicApiError {
                message: "Session expired and no refresh token is available".into(),
                status_code: Some(401),
                error_code: None,
            });
        }
        let token_url = format!("{ACCOUNT_SERVICE_BASE}/account/api/oauth/token");
        let basic = format!("basic {}", self.basic_auth);
        let resp = self.send_with_retry(
            Method::POST,
            &token_url,
            &basic,
            Body::Form(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", session.refresh_token.as_str()),
            ]),
            None,
            3,
            |_, _| {},
        )?;
        let json: Value = resp.json().map_err(|e| EpicApiError {
            message: format!("Invalid refresh token JSON: {e}"),
            status_code: None,
            error_code: None,
        })?;
        Self::parse_session(&json)
    }

    pub fn ensure_valid_session(&self, session: &mut AuthSession) -> Result<(), EpicApiError> {
        if session.is_expiring_soon(120.0) {
            *session = self.refresh_session(session)?;
        }
        Ok(())
    }

    pub fn logout(&self, access_token: &str) {
        let url = format!("{ACCOUNT_SERVICE_BASE}/account/api/oauth/sessions/kill/{access_token}");
        let _ = self
            .http
            .delete(&url)
            .header(AUTHORIZATION, format!("bearer {access_token}"))
            .timeout(Duration::from_secs(6))
            .send();
    }

    fn parse_session(payload: &Value) -> Result<AuthSession, EpicApiError> {
        let access_token = payload
            .get("access_token")
            .and_then(|v| v.as_str())
            .ok_or_else(|| EpicApiError {
                message: "Missing access_token in OAuth payload".into(),
                status_code: None,
                error_code: None,
            })?
            .to_string();
        let account_id = payload
            .get("account_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| EpicApiError {
                message: "Missing account_id in OAuth payload".into(),
                status_code: None,
                error_code: None,
            })?
            .to_string();
        let display_name = payload
            .get("displayName")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&account_id)
            .to_string();
        let refresh_token = payload
            .get("refresh_token")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let expires_in = payload
            .get("expires_in")
            .and_then(|v| v.as_f64())
            .unwrap_or(7200.0);

        let refresh_expires_at = payload
            .get("refresh_expires_at")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        Ok(AuthSession {
            access_token,
            refresh_token,
            account_id,
            display_name,
            expires_at_unix: now_unix() + expires_in,
            refresh_expires_at,
        })
    }

    /// Creates a long-lived "device auth" credential for this account, so the app can sign in
    /// again after a restart without the browser. Revoked by `delete_device_auth` on sign-out.
    pub fn create_device_auth(&self, session: &AuthSession) -> Result<DeviceAuth, EpicApiError> {
        let url = format!(
            "{ACCOUNT_SERVICE_BASE}/account/api/public/account/{}/deviceAuth",
            session.account_id
        );
        let bearer = format!("bearer {}", session.access_token);
        let resp = self
            .http
            .post(&url)
            .header(AUTHORIZATION, bearer)
            .header(CONTENT_TYPE, "application/json")
            .body("{}")
            .send()
            .map_err(|e| EpicApiError {
                message: format!("Network error: {e}"),
                status_code: None,
                error_code: None,
            })?;
        if !resp.status().is_success() {
            return Err(Self::map_error_response(resp));
        }
        let json: Value = resp.json().map_err(|e| EpicApiError {
            message: format!("Invalid deviceAuth JSON: {e}"),
            status_code: None,
            error_code: None,
        })?;
        let field = |k: &str| {
            json.get(k)
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
                .ok_or_else(|| EpicApiError {
                    message: format!("Missing '{k}' in deviceAuth response"),
                    status_code: None,
                    error_code: None,
                })
        };
        Ok(DeviceAuth {
            account_id: field("accountId")?,
            device_id: field("deviceId")?,
            secret: field("secret")?,
        })
    }

    /// Signs in with a saved device auth (`grant_type=device_auth`).
    pub fn login_with_device_auth(&self, da: &DeviceAuth) -> Result<AuthSession, EpicApiError> {
        let token_url = format!("{ACCOUNT_SERVICE_BASE}/account/api/oauth/token");
        let basic = format!("basic {}", self.basic_auth);
        let resp = self.send_with_retry(
            Method::POST,
            &token_url,
            &basic,
            Body::Form(&[
                ("grant_type", "device_auth"),
                ("account_id", da.account_id.as_str()),
                ("device_id", da.device_id.as_str()),
                ("secret", da.secret.as_str()),
            ]),
            None,
            3,
            |_, _| {},
        )?;
        let json: Value = resp.json().map_err(|e| EpicApiError {
            message: format!("Invalid OAuth token JSON: {e}"),
            status_code: None,
            error_code: None,
        })?;
        Self::parse_session(&json)
    }

    /// Revokes a device auth on Epic's side (best effort).
    pub fn delete_device_auth(&self, session: &AuthSession, device_id: &str) {
        let url = format!(
            "{ACCOUNT_SERVICE_BASE}/account/api/public/account/{}/deviceAuth/{device_id}",
            session.account_id
        );
        let _ = self
            .http
            .delete(&url)
            .header(AUTHORIZATION, format!("bearer {}", session.access_token))
            .timeout(Duration::from_secs(8))
            .send();
    }
}

/// One entry of `GET /fortnite/api/cloudstorage/user/{accountId}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudFile {
    /// Name used in the download / upload URL.
    pub unique_filename: String,
    /// Human file name, e.g. `ClientSettings.Sav`.
    pub filename: String,
    /// SHA-1 (hex) as reported by Epic, may be empty.
    pub hash: String,
    /// SHA-256 (hex) as reported by Epic, may be empty.
    pub hash256: String,
    pub length: u64,
    /// ISO-8601 upload time as reported by Epic, may be empty.
    pub uploaded: String,
}

impl CloudFile {
    pub fn uploaded_short(&self) -> String {
        // "2026-12-15T18:04:11.123Z" -> "2026-12-15 18:04"
        let s = self.uploaded.replace('T', " ");
        s.chars().take(16).collect()
    }
}

pub fn parse_cloud_file_list(payload: &Value) -> Vec<CloudFile> {
    let Some(items) = payload.as_array() else {
        return Vec::new();
    };
    let text = |v: &Value, k: &str| -> String {
        v.get(k)
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let mut out: Vec<CloudFile> = items
        .iter()
        .filter_map(|it| {
            let unique = text(it, "uniqueFilename");
            let filename = text(it, "filename");
            let unique = if unique.is_empty() {
                filename.clone()
            } else {
                unique
            };
            if unique.is_empty() {
                return None;
            }
            Some(CloudFile {
                filename: if filename.is_empty() {
                    unique.clone()
                } else {
                    filename
                },
                unique_filename: unique,
                hash: text(it, "hash").to_ascii_lowercase(),
                hash256: text(it, "hash256").to_ascii_lowercase(),
                length: it.get("length").and_then(|x| x.as_u64()).unwrap_or(0),
                uploaded: text(it, "uploaded"),
            })
        })
        .collect();
    out.sort_by_key(|f| f.filename.to_lowercase());
    out
}

/// Finds a file by its human or unique name (case-insensitive).
pub fn find_cloud_file<'a>(files: &'a [CloudFile], name: &str) -> Option<&'a CloudFile> {
    files
        .iter()
        .find(|f| f.filename.eq_ignore_ascii_case(name))
        .or_else(|| {
            files
                .iter()
                .find(|f| f.unique_filename.eq_ignore_ascii_case(name))
        })
}

/// Cloud file names go straight into a URL path segment: allow only plain names.
pub fn is_safe_cloud_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name != "."
        && name != ".."
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn api_error(message: impl Into<String>) -> EpicApiError {
    EpicApiError {
        message: message.into(),
        status_code: None,
        error_code: None,
    }
}

impl EpicClient {
    fn cloud_url(base: &str, account_id: &str, file: Option<&str>) -> String {
        match file {
            Some(f) => format!("{base}/fortnite/api/cloudstorage/user/{account_id}/{f}"),
            None => format!("{base}/fortnite/api/cloudstorage/user/{account_id}"),
        }
    }

    /// One cloud-storage request against one specific host (no host fallback).
    pub fn cloud_request_at(
        &self,
        base: &str,
        session: &mut AuthSession,
        method: Method,
        file: Option<&str>,
        bytes: Option<&[u8]>,
    ) -> Result<Response, EpicApiError> {
        if let Some(f) = file.filter(|f| !is_safe_cloud_name(f)) {
            return Err(api_error(format!("Refusing unsafe cloud file name {f:?}")));
        }
        self.ensure_valid_session(session)?;
        let url = Self::cloud_url(base, &session.account_id, file);
        let send = |session: &AuthSession| {
            let bearer = format!("bearer {}", session.access_token);
            let body = match bytes {
                Some(b) => Body::Bytes(b),
                None => Body::None,
            };
            self.send_with_retry(method.clone(), &url, &bearer, body, None, 6, |_, _| {})
        };
        match send(session) {
            // Epic can revoke an access token before it expires (starting Fortnite on the same
            // account does this). Renew it once with the refresh token and try again.
            Err(e) if e.status_code == Some(401) && !session.refresh_token.is_empty() => {
                match self.refresh_session(session) {
                    Ok(fresh) => *session = fresh,
                    Err(r) if r.is_auth_rejected() => {
                        return Err(EpicApiError {
                            message: "Epic ended this sign-in (this happens when Fortnite \
                                      signs in on the same account). Sign in again."
                                .into(),
                            status_code: Some(401),
                            error_code: r.error_code,
                        });
                    }
                    Err(r) => return Err(r),
                }
                send(session)
            }
            other => other,
        }
    }

    /// Like `cloud_request_at`, trying each Fortnite host in turn. A host is skipped only when it
    /// could not be reached or answered with a non-Epic error (no `errorCode`); an Epic error such
    /// as a missing permission is final. Returns the host that answered.
    fn cloud_request(
        &self,
        session: &mut AuthSession,
        method: Method,
        file: Option<&str>,
        bytes: Option<&[u8]>,
    ) -> Result<(String, Response), EpicApiError> {
        let mut last_err = None;
        for base in FORTNITE_SERVICE_BASES {
            match self.cloud_request_at(base, session, method.clone(), file, bytes) {
                Ok(resp) => return Ok((base.to_string(), resp)),
                Err(e) if e.error_code.is_none() && !matches!(e.status_code, Some(401)) => {
                    last_err = Some(e);
                }
                Err(e) => return Err(e),
            }
        }
        Err(last_err.unwrap_or_else(|| api_error("No Fortnite service host answered")))
    }

    /// `GET cloudstorage/user/{accountId}`: the account's cloud files (settings saves).
    pub fn list_cloud_files(
        &self,
        session: &mut AuthSession,
    ) -> Result<Vec<CloudFile>, EpicApiError> {
        let (_, resp) = self.cloud_request(session, Method::GET, None, None)?;
        let json: Value = resp
            .json()
            .map_err(|e| api_error(format!("Invalid cloud storage list JSON: {e}")))?;
        Ok(parse_cloud_file_list(&json))
    }

    /// `GET cloudstorage/user/{accountId}/{file}`: raw file bytes.
    pub fn download_cloud_file(
        &self,
        session: &mut AuthSession,
        unique_filename: &str,
    ) -> Result<Vec<u8>, EpicApiError> {
        let (_, resp) = self.cloud_request(session, Method::GET, Some(unique_filename), None)?;
        let bytes = resp
            .bytes()
            .map_err(|e| api_error(format!("Download of {unique_filename} failed: {e}")))?;
        if bytes.len() > MAX_UPLOAD_BYTES {
            return Err(api_error(format!(
                "{unique_filename} is unexpectedly large ({} bytes)",
                bytes.len()
            )));
        }
        Ok(bytes.to_vec())
    }

    /// `PUT cloudstorage/user/{accountId}/{file}`: replaces the file with `bytes`.
    pub fn upload_cloud_file(
        &self,
        session: &mut AuthSession,
        unique_filename: &str,
        bytes: &[u8],
    ) -> Result<(), EpicApiError> {
        if bytes.is_empty() {
            return Err(api_error("Refusing to upload an empty file"));
        }
        if bytes.len() > MAX_UPLOAD_BYTES {
            return Err(api_error(format!(
                "Refusing to upload {} bytes (limit {MAX_UPLOAD_BYTES})",
                bytes.len()
            )));
        }
        self.cloud_request(session, Method::PUT, Some(unique_filename), Some(bytes))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn throttle_wait_from_epic_body() {
        let body = r#"{"errorCode":"errors.com.epicgames.common.throttled","errorMessage":"Operation access is limited by throttling policy, please try again in 47 second(s).","messageVars":["47"],"numericErrorCode":1041}"#;
        assert_eq!(parse_throttle_wait(body), Some(47.0));
        let msg_only = r#"{"errorMessage":"please try again in 12 second(s)."}"#;
        assert_eq!(parse_throttle_wait(msg_only), Some(12.0));
        assert_eq!(parse_throttle_wait("not json"), None);
        assert_eq!(parse_throttle_wait(r#"{"errorMessage":"nope"}"#), None);
    }

    #[test]
    fn retry_after_clamps_correctly() {
        let mut hdrs = HeaderMap::new();
        hdrs.insert(RETRY_AFTER, "12".parse().unwrap());
        assert_eq!(parse_retry_after(&hdrs, 5.0), 12.0);

        hdrs.insert(RETRY_AFTER, "9999".parse().unwrap());
        assert_eq!(parse_retry_after(&hdrs, 5.0), 120.0);

        hdrs.insert(RETRY_AFTER, "invalid".parse().unwrap());
        assert_eq!(parse_retry_after(&hdrs, 7.5), 7.5);
    }
    #[test]
    fn parses_cloud_listing() {
        let raw = serde_json::json!([
            {"uniqueFilename": "ClientSettings.Sav", "filename": "ClientSettings.Sav",
             "hash": "ABCDEF", "hash256": "00FF", "length": 51234,
             "contentType": "application/octet-stream", "uploaded": "2026-12-15T18:04:11.123Z",
             "storageType": "S3", "accountId": "acc", "doNotCache": false},
            {"uniqueFilename": "a1b2c3", "filename": "ClientSettingsSwitch.Sav", "length": 10},
            {"filename": ""},
            {"something": "else"}
        ]);
        let files = parse_cloud_file_list(&raw);
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].filename, "ClientSettings.Sav");
        assert_eq!(files[0].hash, "abcdef");
        assert_eq!(files[0].hash256, "00ff");
        assert_eq!(files[0].length, 51234);
        assert_eq!(files[0].uploaded_short(), "2026-12-15 18:04");
        assert_eq!(
            find_cloud_file(&files, "clientsettings.sav")
                .unwrap()
                .length,
            51234
        );
        assert_eq!(
            find_cloud_file(&files, "a1b2c3").unwrap().filename,
            "ClientSettingsSwitch.Sav"
        );
        assert!(find_cloud_file(&files, "nope.sav").is_none());
        assert!(parse_cloud_file_list(&serde_json::json!({"not": "a list"})).is_empty());
    }

    #[test]
    fn cloud_names_are_checked() {
        assert!(is_safe_cloud_name("ClientSettings.Sav"));
        assert!(is_safe_cloud_name("a1b2-c3_d4"));
        for bad in [
            "", ".", "..", "../x", "a/b", "a\\b", "a?b", "a%2Fb", "a b", "a#b",
        ] {
            assert!(!is_safe_cloud_name(bad), "{bad:?} should be rejected");
        }
    }
}
