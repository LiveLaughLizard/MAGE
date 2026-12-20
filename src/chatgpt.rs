//! Sign in with ChatGPT: MAGE uses the user's ChatGPT plan through OpenAI's official
//! flow for open-source apps (developers.openai.com/siwc).
//!
//! * Sign-in is OAuth with PKCE in the browser, back to a listener on 127.0.0.1. The
//!   first sign-in registers MAGE for this computer (`dynamic_agent_client`) and
//!   OpenAI hands back a client id, kept for later sign-ins.
//! * Plan usage needs the `chatgpt.tokens.use.direct` scope in the grant.
//! * Access tokens last an hour; the refresh token (30 days, replaced on each use)
//!   gets a new one shortly before they run out.
//! * Requests go to the normal OpenAI Responses API (api.openai.com/v1) with the
//!   access token, with `store: false`, streaming, and no output limit.
//!
//! The tokens are kept in `credentials.toml` (readable only by the user) as JSON under
//! `chatgpt`.

use anyhow::{Context, anyhow, bail};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Digest;

const AUTH_BASE: &str = "https://auth.openai.com";
/// The API the token is for, and where requests go.
pub const API_BASE: &str = "https://api.openai.com/v1";
const SCOPE: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
/// The scope that lets requests use the plan.
const PLAN_SCOPE: &str = "chatgpt.tokens.use.direct";
/// The client id for a first sign-in; OpenAI registers the app and returns its own.
const REGISTER: &str = "dynamic_agent_client";
/// The port OpenAI's examples use; any other works when it's taken.
const PORT: u16 = 1455;
/// Where the user manages their plan's usage.
pub const MANAGE_USAGE: &str = "https://chatgpt.com/settings/usage";

// The plan is shared across tabs. Never estimate it from local token counts.
static WEEKLY: std::sync::Mutex<Option<Weekly>> = std::sync::Mutex::new(None);

#[derive(Clone, Copy)]
struct Weekly {
    left: u8,
    reset: Option<i64>,
}

impl Weekly {
    fn remaining(self, now: i64) -> Option<u8> {
        self.reset.is_none_or(|end| now < end).then_some(self.left)
    }
}

pub fn weekly_remaining() -> Option<u8> {
    WEEKLY
        .lock()
        .unwrap()
        .and_then(|w| w.remaining(chrono::Utc::now().timestamp()))
}

fn weekly_headers(headers: &reqwest::header::HeaderMap) -> Option<Weekly> {
    ["primary", "secondary"].into_iter().find_map(|slot| {
        let get = |field: &str| {
            headers
                .get(format!("x-codex-{slot}-{field}"))?
                .to_str()
                .ok()
        };
        let minutes: i64 = get("window-minutes")?.parse().ok()?;
        let used: f64 = get("used-percent")?.parse().ok()?;
        if minutes != 7 * 24 * 60 || !(0.0..=100.0).contains(&used) {
            return None;
        }
        Some(Weekly {
            left: (100.0 - used).round() as u8,
            reset: get("reset-at").and_then(|s| s.parse().ok()),
        })
    })
}

pub fn observe_limits(headers: &reqwest::header::HeaderMap) {
    if let Some(window) = weekly_headers(headers) {
        *WEEKLY.lock().unwrap() = Some(window);
    }
}

/// The authorization server (tests use a local one).
fn auth_base() -> String {
    std::env::var("MAGE_CHATGPT_AUTH_URL").unwrap_or_else(|_| AUTH_BASE.into())
}

/// What's kept: the registration (kept across sign-outs) and the tokens.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Saved {
    /// The client id OpenAI issued for this computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// This computer's opaque id (`urn:uuid:…`), made once.
    #[serde(default)]
    pub host_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<Tokens>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
    #[serde(default)]
    pub id_token: String,
    /// When the access token runs out (unix seconds).
    pub expires_at: i64,
    #[serde(default)]
    pub email: Option<String>,
}

fn load() -> Saved {
    crate::config::credentials_path()
        .and_then(|path| crate::config::load_private_value(&path, "chatgpt"))
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default()
}

fn save(saved: &Saved) -> anyhow::Result<()> {
    let path = crate::config::credentials_path().ok_or_else(|| anyhow!("no config folder"))?;
    crate::config::save_private_value(&path, "chatgpt", Some(&serde_json::to_string(saved)?))
}

/// The signed-in account's email (or "signed in"), when there is a sign-in.
pub fn signed_in() -> Option<String> {
    load()
        .tokens
        .map(|t| t.email.unwrap_or_else(|| "signed in".into()))
}

fn base64url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// A random string for PKCE, state and nonce.
fn random() -> String {
    let mut bytes = Vec::with_capacity(32);
    bytes.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    bytes.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    base64url(&bytes)
}

/// One sign-in attempt's secrets.
struct Attempt {
    verifier: String,
    state: String,
    nonce: String,
    redirect: String,
}

/// The browser address that starts the sign-in.
fn authorize_url(saved: &Saved, attempt: &Attempt) -> String {
    let challenge = base64url(&sha2::Sha256::digest(attempt.verifier.as_bytes()));
    let mut url = reqwest::Url::parse(&format!("{}/api/accounts/authorize", auth_base()))
        .expect("a valid address");
    {
        let mut query = url.query_pairs_mut();
        match &saved.client_id {
            Some(id) => {
                query.append_pair("client_id", id);
            }
            None => {
                query.append_pair("client_id", REGISTER);
                query.append_pair("agent_name_hint", "MAGE");
            }
        }
        query
            .append_pair("ext_agent_host_id", &saved.host_id)
            .append_pair("response_type", "code")
            .append_pair("redirect_uri", &attempt.redirect)
            .append_pair("scope", SCOPE)
            .append_pair("resource", API_BASE)
            .append_pair("state", &attempt.state)
            .append_pair("nonce", &attempt.nonce)
            .append_pair("code_challenge_method", "S256")
            .append_pair("code_challenge", &challenge);
    }
    url.into()
}

/// What the browser brought back to the callback.
#[derive(Debug, PartialEq)]
struct Callback {
    code: String,
    client_id: Option<String>,
}

/// Reads the callback address the browser came back to.
fn read_callback(address: &str, attempt: &Attempt) -> anyhow::Result<Callback> {
    let url = reqwest::Url::parse(address)?;
    let get = |name: &str| {
        url.query_pairs()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.into_owned())
    };
    if get("state").as_deref() != Some(attempt.state.as_str()) {
        bail!("the sign-in answer didn't match this sign-in; try again");
    }
    if let Some(error) = get("error") {
        if error == "access_denied" {
            bail!("sign-in was cancelled");
        }
        bail!(
            "sign-in failed: {}",
            get("error_description").unwrap_or(error)
        );
    }
    Ok(Callback {
        code: get("code").ok_or_else(|| anyhow!("the sign-in answer had no code"))?,
        client_id: get("client_id"),
    })
}

/// The claims of an ID token. It comes straight from OpenAI's token endpoint over
/// TLS, which OpenID Connect accepts in place of checking its signature.
fn id_claims(id_token: &str) -> Option<Value> {
    let payload = id_token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// The token endpoint's answer, as kept.
fn tokens_from(answer: &Value, nonce: Option<&str>) -> anyhow::Result<Tokens> {
    let granted = answer["scope"].as_str().unwrap_or("");
    if !granted.split_whitespace().any(|s| s == PLAN_SCOPE) {
        bail!(
            "this ChatGPT account can't use its plan in other apps yet (OpenAI didn't grant \
             plan usage); you can still use an OpenAI API key"
        );
    }
    let id_token = answer["id_token"].as_str().unwrap_or("").to_owned();
    let claims = id_claims(&id_token);
    if let Some(nonce) = nonce
        && claims.as_ref().and_then(|c| c["nonce"].as_str()) != Some(nonce)
    {
        bail!("the sign-in's ID token didn't match this sign-in; try again");
    }
    Ok(Tokens {
        access_token: answer["access_token"]
            .as_str()
            .ok_or_else(|| anyhow!("no access token in OpenAI's answer"))?
            .to_owned(),
        refresh_token: answer["refresh_token"].as_str().unwrap_or("").to_owned(),
        expires_at: chrono::Utc::now().timestamp() + answer["expires_in"].as_i64().unwrap_or(3600),
        email: claims.and_then(|c| c["email"].as_str().map(str::to_owned)),
        id_token,
    })
}

async fn post_form(
    http: &reqwest::Client,
    url: &str,
    form: &[(&str, &str)],
) -> anyhow::Result<Value> {
    // Form-encoded, the way a URL's query is.
    let mut encoder = reqwest::Url::parse("http://form.invalid/").expect("a valid address");
    encoder.query_pairs_mut().extend_pairs(form);
    let response = http
        .post(url)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(encoder.query().unwrap_or("").to_owned())
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await?;
    let status = response.status();
    let body: Value = response.json().await.unwrap_or_default();
    if !status.is_success() {
        let code = body["error"]
            .as_str()
            .or(body["error"]["code"].as_str())
            .unwrap_or("error")
            .to_owned();
        let detail = body["error_description"]
            .as_str()
            .or(body["error"]["message"].as_str())
            .unwrap_or("");
        return Err(anyhow!(TokenError {
            code,
            detail: format!("HTTP {status} {detail}").trim().to_owned()
        }));
    }
    Ok(body)
}

/// An error from the token endpoint, with OAuth's code.
#[derive(Debug)]
struct TokenError {
    code: String,
    detail: String,
}

impl std::fmt::Display for TokenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.code, self.detail)
    }
}

impl std::error::Error for TokenError {}

/// Signs in through the browser: `open` is given the address to visit. Returns the
/// account's email.
pub async fn sign_in(http: &reqwest::Client, open: impl FnOnce(&str)) -> anyhow::Result<String> {
    let mut saved = load();
    if saved.host_id.is_empty() {
        saved.host_id = format!("urn:uuid:{}", uuid::Uuid::new_v4());
        save(&saved)?;
    }
    let listener = match tokio::net::TcpListener::bind(("127.0.0.1", PORT)).await {
        Ok(listener) => listener,
        Err(_) => tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?,
    };
    let attempt = Attempt {
        verifier: random(),
        state: random(),
        nonce: random(),
        // OpenAI wants the address, not `localhost`.
        redirect: format!(
            "http://127.0.0.1:{}/auth/callback",
            listener.local_addr()?.port()
        ),
    };
    open(&authorize_url(&saved, &attempt));
    let address = tokio::time::timeout(
        std::time::Duration::from_secs(600),
        crate::mcp::accept_callback(&listener, "/auth/callback", "ChatGPT"),
    )
    .await
    .map_err(|_| anyhow!("sign-in wasn't finished within 10 minutes"))??;
    let callback = read_callback(&address, &attempt)?;
    // A returning sign-in keeps its client id; a different one means a mix-up.
    let client_id = match (&saved.client_id, callback.client_id) {
        (Some(ours), Some(theirs)) if *ours != theirs => {
            bail!("OpenAI answered for a different app registration; try again")
        }
        (Some(ours), _) => ours.clone(),
        (None, Some(issued)) => issued,
        (None, None) => bail!("OpenAI didn't register MAGE on this computer; try again"),
    };
    let answer = post_form(
        http,
        &format!("{}/api/accounts/oauth/token", auth_base()),
        &[
            ("grant_type", "authorization_code"),
            ("client_id", &client_id),
            ("code", &callback.code),
            ("code_verifier", &attempt.verifier),
            ("redirect_uri", &attempt.redirect),
            ("resource", API_BASE),
        ],
    )
    .await
    .context("finishing sign-in")?;
    let tokens = tokens_from(&answer, Some(&attempt.nonce))?;
    let email = tokens
        .email
        .clone()
        .unwrap_or_else(|| "your account".into());
    saved.client_id = Some(client_id);
    saved.tokens = Some(tokens);
    save(&saved)?;
    *WEEKLY.lock().unwrap() = None;
    Ok(email)
}

/// Refresh errors after which only signing in again helps.
const ENDED: [&str; 6] = [
    "invalid_grant",
    "invalid_refresh_token",
    "token_expired",
    "refresh_token_expired",
    "refresh_token_invalidated",
    "refresh_token_reused",
];

/// A current access token, refreshed when it's about to run out.
pub async fn access_token() -> anyhow::Result<String> {
    // The refresh token changes on every refresh, so only one runs at a time.
    static REFRESH: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = REFRESH.lock().await;
    let mut saved = load();
    let Some(tokens) = saved.tokens.clone() else {
        bail!("not signed in to ChatGPT: {}", SIGN_IN_HINT);
    };
    if tokens.expires_at - chrono::Utc::now().timestamp() > 120 {
        return Ok(tokens.access_token);
    }
    let client_id = saved
        .client_id
        .clone()
        .ok_or_else(|| anyhow!("no ChatGPT registration: {}", SIGN_IN_HINT))?;
    let http = reqwest::Client::new();
    let answer = post_form(
        &http,
        &format!("{}/api/accounts/oauth/token", auth_base()),
        &[
            ("grant_type", "refresh_token"),
            ("client_id", &client_id),
            ("refresh_token", &tokens.refresh_token),
            ("resource", API_BASE),
        ],
    )
    .await;
    let answer = match answer {
        Ok(answer) => answer,
        Err(error) => {
            if let Some(token_error) = error.downcast_ref::<TokenError>()
                && ENDED.contains(&token_error.code.as_str())
            {
                saved.tokens = None;
                save(&saved)?;
                *WEEKLY.lock().unwrap() = None;
                bail!("your ChatGPT sign-in has ended: {}", SIGN_IN_HINT);
            }
            // A network hiccup or an outage: keep the sign-in for next time.
            return Err(error.context("refreshing the ChatGPT sign-in"));
        }
    };
    let mut fresh = tokens_from(&answer, None)?;
    if fresh.refresh_token.is_empty() {
        fresh.refresh_token = tokens.refresh_token;
    }
    if fresh.id_token.is_empty() {
        fresh.id_token = tokens.id_token;
    }
    fresh.email = fresh.email.or(tokens.email);
    let token = fresh.access_token.clone();
    saved.tokens = Some(fresh);
    save(&saved)?;
    Ok(token)
}

pub const SIGN_IN_HINT: &str =
    "sign in again in Settings → Providers → ChatGPT, or with `mage providers login chatgpt`";

/// A sign-in that was just forgotten, for OpenAI to revoke.
pub struct Ended {
    client_id: String,
    refresh_token: String,
}

/// Forgets the tokens at once (the registration is kept for the next sign-in).
/// Returns what to revoke, when there was a sign-in.
pub fn forget() -> anyhow::Result<Option<Ended>> {
    *WEEKLY.lock().unwrap() = None;
    let mut saved = load();
    let Some(tokens) = saved.tokens.take() else {
        return Ok(None);
    };
    save(&saved)?;
    Ok(saved.client_id.map(|client_id| Ended {
        client_id,
        refresh_token: tokens.refresh_token,
    }))
}

impl Ended {
    /// Asks OpenAI to revoke the refresh token. A failure is logged: the tokens are
    /// already gone from this computer.
    pub async fn revoke(self, http: &reqwest::Client) {
        let revoke = async {
            let config: Value = http
                .get(format!("{}/.well-known/openid-configuration", auth_base()))
                .timeout(std::time::Duration::from_secs(15))
                .send()
                .await?
                .json()
                .await?;
            let endpoint = config["revocation_endpoint"]
                .as_str()
                .ok_or_else(|| anyhow!("no revocation endpoint"))?;
            post_form(
                http,
                endpoint,
                &[
                    ("token", &self.refresh_token),
                    ("token_type_hint", "refresh_token"),
                    ("client_id", &self.client_id),
                ],
            )
            .await
        };
        if let Err(error) = revoke.await {
            tracing::warn!("couldn't revoke the ChatGPT sign-in: {error:#}");
        }
    }
}

/// Signs out: the tokens are forgotten and OpenAI is asked to revoke them.
pub async fn sign_out(http: &reqwest::Client) -> anyhow::Result<()> {
    if let Some(ended) = forget()? {
        ended.revoke(http).await;
    }
    Ok(())
}

/// What to tell the user about a plan error code from the API, if it's one.
pub fn explain(code: &str) -> Option<String> {
    Some(match code {
        "subscription_sharing_usage_limit_exceeded" => format!(
            "Usage limit reached. Review your plan or this app's limit in ChatGPT settings: {MANAGE_USAGE}"
        ),
        "subscription_sharing_user_not_eligible" => {
            "This ChatGPT account can't use its plan in other apps.".into()
        }
        "subscription_sharing_usage_unavailable" | "subscription_sharing_user_unavailable" => {
            "ChatGPT plan usage is unavailable right now; try again shortly.".into()
        }
        "subscription_sharing_invalid_user" => {
            format!("ChatGPT didn't accept the sign-in: {SIGN_IN_HINT}")
        }
        "subscription_sharing_unsupported_capability" => {
            "ChatGPT plan usage doesn't support part of this request.".into()
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_report_a_weekly_balance_until_reset() {
        let mut h = reqwest::header::HeaderMap::new();
        h.insert("x-codex-primary-window-minutes", "300".parse().unwrap());
        h.insert("x-codex-primary-used-percent", "98".parse().unwrap());
        assert!(weekly_headers(&h).is_none());
        h.insert("x-codex-secondary-window-minutes", "10080".parse().unwrap());
        h.insert("x-codex-secondary-used-percent", "26.8".parse().unwrap());
        h.insert("x-codex-secondary-reset-at", "200".parse().unwrap());
        let week = weekly_headers(&h).unwrap();
        assert_eq!(week.remaining(199), Some(73));
        assert_eq!(week.remaining(200), None);
        h.insert("x-codex-secondary-used-percent", "NaN".parse().unwrap());
        assert!(weekly_headers(&h).is_none());
        h.insert("x-codex-primary-window-minutes", "10080".parse().unwrap());
        h.insert("x-codex-primary-used-percent", "100".parse().unwrap());
        assert_eq!(weekly_headers(&h).unwrap().left, 0);
    }

    fn attempt() -> Attempt {
        Attempt {
            verifier: "verifier".into(),
            state: "st".into(),
            nonce: "nn".into(),
            redirect: "http://127.0.0.1:1455/auth/callback".into(),
        }
    }

    fn query(url: &str) -> std::collections::HashMap<String, String> {
        reqwest::Url::parse(url)
            .unwrap()
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect()
    }

    #[test]
    fn the_first_sign_in_registers_and_later_ones_reuse_the_client_id() {
        let mut saved = Saved {
            host_id: "urn:uuid:x".into(),
            ..Default::default()
        };
        let first = query(&authorize_url(&saved, &attempt()));
        assert_eq!(first["client_id"], "dynamic_agent_client");
        assert_eq!(first["agent_name_hint"], "MAGE");
        assert_eq!(first["ext_agent_host_id"], "urn:uuid:x");
        assert_eq!(first["redirect_uri"], "http://127.0.0.1:1455/auth/callback");
        assert_eq!(first["resource"], "https://api.openai.com/v1");
        assert!(first["scope"].contains("chatgpt.tokens.use.direct"));
        assert_eq!(first["code_challenge_method"], "S256");
        // base64url(sha256("verifier")), unpadded.
        assert_eq!(
            first["code_challenge"],
            "iMnq5o6zALKXGivsnlom_0F5_WYda32GHkxlV7mq7hQ"
        );
        saved.client_id = Some("oaiapp_1".into());
        let later = query(&authorize_url(&saved, &attempt()));
        assert_eq!(later["client_id"], "oaiapp_1");
        assert!(!later.contains_key("agent_name_hint"));
    }

    #[test]
    fn the_callback_must_match_this_sign_in() {
        let ok = read_callback(
            "http://127.0.0.1:1455/auth/callback?code=c1&state=st&client_id=oaiapp_1&scope=x",
            &attempt(),
        )
        .unwrap();
        assert_eq!(
            ok,
            Callback {
                code: "c1".into(),
                client_id: Some("oaiapp_1".into())
            }
        );
        assert!(
            read_callback(
                "http://127.0.0.1:1/auth/callback?code=c1&state=other",
                &attempt()
            )
            .is_err()
        );
        let denied = read_callback(
            "http://127.0.0.1:1/auth/callback?error=access_denied&state=st",
            &attempt(),
        );
        assert!(denied.unwrap_err().to_string().contains("cancelled"));
    }

    #[test]
    fn tokens_need_plan_usage_and_the_nonce() {
        let id_token = format!(
            "h.{}.s",
            base64url(
                json!({"nonce": "nn", "email": "a@b.c"})
                    .to_string()
                    .as_bytes()
            )
        );
        let answer = json!({
            "access_token": "at", "refresh_token": "rt", "id_token": id_token,
            "expires_in": 3600, "scope": "openid email chatgpt.tokens.use.direct",
        });
        let tokens = tokens_from(&answer, Some("nn")).unwrap();
        assert_eq!(tokens.email.as_deref(), Some("a@b.c"));
        assert!(tokens_from(&answer, Some("other")).is_err());
        let no_plan = json!({"access_token": "at", "scope": "openid email"});
        assert!(tokens_from(&no_plan, None).is_err());
    }

    #[test]
    fn plan_errors_say_what_to_do() {
        assert!(
            explain("subscription_sharing_usage_limit_exceeded")
                .unwrap()
                .contains(MANAGE_USAGE)
        );
        assert_eq!(explain("rate_limit_exceeded"), None);
    }
}
