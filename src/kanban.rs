//! Crack's side of autokan (crates/autokan): where its data lives, and the client the
//! window's kanban views use. The client speaks autokan's JSON API either to a shared
//! server (`kanban_server` in the config, signed in with a token) or, by default, to
//! this machine's own boards: autokan running inside crack, signed in as the break
//! glass account, with requests handed to its router in process.

use serde::de::DeserializeOwned;
use serde_json::Value;

/// Autokan's settings: its `AUTOKAN_*` variables, with the data in crack's data
/// directory (`kanban/`) unless `AUTOKAN_DATA_DIR` says otherwise.
pub fn config() -> autokan::Config {
    let mut cfg = autokan::Config::from_env();
    if std::env::var_os("AUTOKAN_DATA_DIR").is_none() {
        cfg.data_dir = crate::config::data_dir().join("kanban");
    }
    cfg
}

#[derive(Clone)]
pub struct Client {
    kind: Kind,
    /// Where uploads and links point: the server's address, or empty for local.
    pub base: String,
}

#[derive(Clone)]
enum Kind {
    Local {
        app: axum::Router,
        token: String,
    },
    Remote {
        http: reqwest::Client,
        token: String,
    },
}

/// The local boards' client, started once per process.
pub async fn local() -> anyhow::Result<Client> {
    static LOCAL: tokio::sync::OnceCell<Client> = tokio::sync::OnceCell::const_new();
    LOCAL
        .get_or_try_init(|| async {
            let state = autokan::start(config()).await?;
            let app = autokan::router(state.clone());
            // One session, kept across runs (a new one only when it has ended).
            let mut client = Client {
                kind: Kind::Local {
                    app: app.clone(),
                    token: String::new(),
                },
                base: String::new(),
            };
            if let Some(token) = crate::store::get().kv("kanban:local-token") {
                client.kind = Kind::Local {
                    app: app.clone(),
                    token,
                };
                if client.get::<Value>("/api/v1/me").await.is_ok() {
                    return Ok(client);
                }
            }
            let token = autokan::api::local_session(&state).await?;
            crate::store::get().set_kv("kanban:local-token", token.clone());
            client.kind = Kind::Local { app, token };
            Ok(client)
        })
        .await
        .cloned()
}

/// A client for a shared server, with a token from signing in.
pub fn remote(base: &str, token: &str) -> anyhow::Result<Client> {
    Ok(Client {
        kind: Kind::Remote {
            http: crate::workspace::http_client()?,
            token: token.to_owned(),
        },
        base: base.trim_end_matches('/').to_owned(),
    })
}

/// The client the window uses: the configured server's (when signed in to it), else
/// the local boards'.
pub async fn connect(server: Option<&str>) -> anyhow::Result<Client> {
    match server.filter(|s| !s.trim().is_empty()) {
        Some(server) => {
            let token = crate::store::get()
                .kv(&token_key(server))
                .ok_or_else(|| anyhow::anyhow!("sign in to {server} first"))?;
            remote(server, &token)
        }
        None => local().await,
    }
}

fn token_key(server: &str) -> String {
    format!("kanban:token:{}", server.trim_end_matches('/'))
}

/// Keeps the token for `server` (after signing in).
pub fn save_token(server: &str, token: &str) {
    crate::store::get().set_kv(&token_key(server), token.to_owned());
    crate::store::get().flush();
}

impl Client {
    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> anyhow::Result<T> {
        self.call("GET", path, None).await
    }

    pub async fn send<T: DeserializeOwned>(
        &self,
        method: &str,
        path: &str,
        body: Value,
    ) -> anyhow::Result<T> {
        self.call(method, path, Some(body)).await
    }

    /// For calls whose answer doesn't matter beyond success.
    pub async fn act(&self, method: &str, path: &str, body: Value) -> anyhow::Result<()> {
        self.call::<Value>(method, path, Some(body))
            .await
            .map(|_| ())
    }

    async fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> anyhow::Result<T> {
        let (status, bytes) = match &self.kind {
            Kind::Local { app, token } => {
                use tower::ServiceExt;
                let mut request = axum::http::Request::builder()
                    .method(method)
                    .uri(path)
                    .header("authorization", format!("Bearer {token}"));
                if body.is_some() {
                    request = request.header("content-type", "application/json");
                }
                let body = body
                    .map(|b| axum::body::Body::from(b.to_string()))
                    .unwrap_or_else(axum::body::Body::empty);
                let response = app.clone().oneshot(request.body(body)?).await?;
                let status = response.status().as_u16();
                (
                    status,
                    axum::body::to_bytes(response.into_body(), 64 << 20)
                        .await?
                        .to_vec(),
                )
            }
            Kind::Remote { http, token } => {
                let method = reqwest::Method::from_bytes(method.as_bytes())?;
                let mut request = http
                    .request(method, format!("{}{path}", self.base))
                    .bearer_auth(token);
                if let Some(body) = body {
                    request = request.json(&body);
                }
                let response = request
                    .timeout(std::time::Duration::from_secs(60))
                    .send()
                    .await?;
                let status = response.status().as_u16();
                (status, response.bytes().await?.to_vec())
            }
        };
        if !(200..300).contains(&status) {
            let text = String::from_utf8_lossy(&bytes).trim().to_owned();
            anyhow::bail!(match status {
                401 => "Signed out of the kanban: sign in again".to_owned(),
                403 =>
                    if text.is_empty() {
                        "You don't have permission to do that".to_owned()
                    } else {
                        text
                    },
                _ if text.is_empty() => format!("the kanban answered {status}"),
                _ => text,
            });
        }
        Ok(serde_json::from_slice(&bytes)?)
    }
}

/// Signs in to a shared server with a password (`password` for the break glass
/// account, `ldap` for the directory); keeps the token.
pub async fn sign_in(
    server: &str,
    method: &str,
    username: &str,
    password: &str,
) -> anyhow::Result<()> {
    let http = crate::workspace::http_client()?;
    let response = http
        .post(format!("{}/api/v1/login", server.trim_end_matches('/')))
        .json(&serde_json::json!({"method": method, "username": username, "password": password}))
        .send()
        .await?;
    let status = response.status();
    let text = response.text().await?;
    anyhow::ensure!(
        status.is_success(),
        "{}",
        if text.trim().is_empty() {
            format!("sign-in failed ({status})")
        } else {
            text
        }
    );
    let token: Value = serde_json::from_str(&text)?;
    save_token(server, token["token"].as_str().unwrap_or_default());
    Ok(())
}

/// Single sign-on through the browser: opens the server's sign-in page and waits (up to
/// ten minutes) for it to hand a token to a localhost callback; keeps the token.
pub async fn sign_in_browser(server: &str, open: impl FnOnce(String)) -> anyhow::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let state = uuid::Uuid::new_v4().simple().to_string();
    open(format!(
        "{}/api/v1/auth/native?port={port}&state={state}",
        server.trim_end_matches('/')
    ));
    let wait = async {
        loop {
            let (mut socket, _) = listener.accept().await?;
            let mut buffer = vec![0u8; 8192];
            let n = socket.read(&mut buffer).await?;
            let request = String::from_utf8_lossy(&buffer[..n]).to_string();
            let target = request
                .split_whitespace()
                .nth(1)
                .unwrap_or_default()
                .to_owned();
            let url = reqwest::Url::parse(&format!("http://127.0.0.1{target}"))?;
            let query: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
            let answer = |text: &str| {
                format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html; charset=utf-8\r\nconnection: close\r\n\r\n<!doctype html><title>crack</title><p style=\"font-family:sans-serif\">{text}</p>"
                )
            };
            if url.path() == "/callback"
                && query.get("state") == Some(&state)
                && let Some(token) = query.get("token").filter(|t| !t.is_empty())
            {
                socket
                    .write_all(answer("crack is signed in. You can close this tab.").as_bytes())
                    .await?;
                return anyhow::Ok(token.clone());
            }
            socket
                .write_all(answer("This isn't the sign-in crack is waiting for.").as_bytes())
                .await?;
        }
    };
    let token = tokio::time::timeout(std::time::Duration::from_secs(600), wait)
        .await
        .map_err(|_| anyhow::anyhow!("signing in took longer than ten minutes"))??;
    save_token(server, &token);
    Ok(())
}
