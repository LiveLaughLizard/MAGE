//! Reserve cold input under a SQLite write lock before sending. Each retry gets
//! its own row, so a crash or missing usage never silently refunds an attempt.

use super::{ChatRequest, Part, TurnRouting};
use rusqlite::{Connection, TransactionBehavior, params};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, OnceLock};

#[derive(Clone, Debug, Default)]
pub struct Policy {
    provider: String,
    // Only explicit limits block a send. None selects the hosted warning threshold.
    limits: [Option<u64>; 3],
    pub uncached_compact_at: u64,
}

impl Policy {
    pub fn new(id: &str, config: &crate::config::ProviderConfig) -> Self {
        let local = config.auth.as_deref() != Some("chatgpt")
            && config.local.unwrap_or_else(|| {
                config
                    .base_url
                    .as_deref()
                    .and_then(|s| reqwest::Url::parse(s).ok())
                    .is_some_and(|url| {
                        url.host_str().is_some_and(|host| {
                            host == "localhost"
                                || host
                                    .trim_matches(['[', ']'])
                                    .parse::<std::net::IpAddr>()
                                    .is_ok_and(|ip| ip.is_loopback())
                        })
                    })
            });
        Self {
            provider: id.into(),
            limits: [
                config.turn_budget,
                config.session_budget,
                config.daily_budget,
            ]
            .map(|limit| limit.or(local.then_some(0))),
            uncached_compact_at: config.uncached_compact_at.unwrap_or(96_000),
        }
    }
}

#[derive(Clone, Debug)]
pub struct InputBudget {
    turn: String,
    session: Arc<OnceLock<String>>,
    warned: Arc<std::sync::Mutex<std::collections::BTreeSet<(String, &'static str)>>>,
    events: Option<tokio::sync::mpsc::WeakUnboundedSender<crate::agent::AgentEvent>>,
}

#[derive(Debug)]
pub struct BudgetExceeded(String);

impl std::fmt::Display for BudgetExceeded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for BudgetExceeded {}

impl InputBudget {
    pub fn new() -> Self {
        Self {
            turn: uuid::Uuid::new_v4().to_string(),
            session: Default::default(),
            events: None,
            warned: Default::default(),
        }
    }

    pub fn bind(&self, session: &str) {
        self.session.get_or_init(|| session.to_owned());
    }

    pub fn report_to(&mut self, events: &crate::agent::Events) {
        self.events = Some(events.downgrade());
    }

    fn reserve(&self, policy: &Policy, estimate: u64, diagnostic: &str) -> anyhow::Result<i64> {
        let id = self
            .reserve_at(
                &mut crate::usage::get().db(),
                policy,
                estimate,
                diagnostic,
                chrono::Utc::now().timestamp(),
            )
            .map_err(|error| BudgetExceeded(error.to_string()))?;
        if estimate >= 12_000
            && let Some(events) = self.events.as_ref().and_then(|tx| tx.upgrade())
        {
            let _ = events.send(crate::agent::AgentEvent::Notice(format!(
                "Sending a request to {} estimated at {estimate} input tokens before cache reuse.",
                policy.provider
            )));
        }
        Ok(id)
    }

    fn reserve_at(
        &self,
        db: &mut Connection,
        policy: &Policy,
        estimate: u64,
        diagnostic: &str,
        now: i64,
    ) -> anyhow::Result<i64> {
        let session = self
            .session
            .get()
            .ok_or_else(|| anyhow::anyhow!("Missing input budget session."))?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let day = now.div_euclid(86400);
        let mut warnings = Vec::new();
        for ((scope, threshold, sql), configured) in [
            (
                "turn",
                50_000,
                "SELECT COALESCE(SUM(input),0) FROM plan_requests WHERE turn=?1 AND provider=?2",
            ),
            (
                "session",
                250_000,
                "SELECT COALESCE(SUM(input),0) FROM plan_requests WHERE session=?1 AND provider=?2",
            ),
            (
                "daily",
                500_000,
                "SELECT COALESCE(SUM(input),0) FROM plan_requests WHERE day=?1 AND provider=?2",
            ),
        ]
        .into_iter()
        .zip(policy.limits)
        {
            let limit = configured.unwrap_or(threshold);
            if limit == 0 {
                continue;
            }
            let key: &dyn rusqlite::ToSql = match scope {
                "turn" => &self.turn,
                "session" => session,
                _ => &day,
            };
            let used =
                tx.query_row(sql, params![key, policy.provider], |r| r.get::<_, i64>(0))? as u64;
            if estimate > limit.saturating_sub(used) {
                if configured.is_none() {
                    warnings.push((scope, limit, used));
                    continue;
                }
                let provider = &policy.provider;
                let setting = if provider == "chatgpt" {
                    format!("chatgpt_{scope}_budget or [provider.chatgpt] {scope}_budget")
                } else {
                    format!("[provider.{provider}] {scope}_budget")
                };
                anyhow::bail!(
                    "Stopped before another {provider} request. The {scope} budget has used or reserved {used} of {limit} uncached input tokens. The next request could use about {estimate}. Check /usage or adjust {setting}."
                );
            }
        }
        let estimate = i64::try_from(estimate)?;
        tx.execute("INSERT INTO plan_requests(provider,turn,session,day,input,estimate,diagnostic) VALUES(?,?,?,?,?,?,?)",
            params![policy.provider,self.turn,session,day,estimate,estimate,diagnostic])?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        if !warnings.is_empty()
            && let Some(events) = self.events.as_ref().and_then(|tx| tx.upgrade())
        {
            let mut warned = self.warned.lock().unwrap_or_else(|e| e.into_inner());
            for (scope, limit, used) in warnings {
                if warned.insert((policy.provider.clone(), scope)) {
                    let _ = events.send(crate::agent::AgentEvent::Notice(format!(
                        "{} may exceed the {scope} warning threshold of {limit} input tokens. Used or reserved so far: {used}. Continuing because cache reuse is unknown. See /usage.",
                        policy.provider
                    )));
                }
            }
        }
        Ok(id)
    }
}

pub fn settle(db: &Connection, id: i64, usage: super::Usage) -> rusqlite::Result<()> {
    if usage.context() > 0 {
        db.execute(
            "UPDATE plan_requests SET input=?, cached=? WHERE id=? AND cached IS NULL",
            params![
                usage.input_tokens.saturating_add(usage.cache_write_tokens) as i64,
                usage.cache_read_tokens as i64,
                id
            ],
        )?;
    }
    Ok(())
}

/// Compare the serialized fields that matter for prefix reuse. Only fingerprints
/// live in memory. The usage log records the category and position of a change.
#[derive(Default)]
struct Prefix {
    settings: u64,
    tools: u64,
    items: Vec<u64>,
}

impl Prefix {
    fn from_body(body: &Value) -> Self {
        use std::hash::{DefaultHasher, Hash, Hasher};
        fn fingerprint(value: &Value) -> u64 {
            let mut h = DefaultHasher::new();
            value.hash(&mut h);
            h.finish()
        }
        Self {
            settings: fingerprint(&json!([
                body["model"],
                body["reasoning"],
                body["prompt_cache_key"],
                body["system"],
                body["thinking"],
                body["reasoning_effort"],
                body["text"]
            ])),
            tools: fingerprint(&body["tools"]),
            items: body
                .get("input")
                .unwrap_or(&body["messages"])
                .as_array()
                .into_iter()
                .flatten()
                .map(fingerprint)
                .collect(),
        }
    }

    fn compare(&self, next: &Self) -> String {
        if self.settings != next.settings {
            return "Model, routing or settings changed".into();
        }
        if self.tools != next.tools {
            return "Tool definitions changed".into();
        }
        match self.items.iter().zip(&next.items).position(|(a, b)| a != b) {
            Some(0) => "Instructions changed".into(),
            Some(i) => format!("First change at input item {}", i + 1),
            None if self.items.len() > next.items.len() => "Input shortened".into(),
            None => format!("Prefix unchanged ({} items)", self.items.len()),
        }
    }
}

fn diagnose(route: &str, body: &Value) -> String {
    use std::sync::{Mutex, OnceLock};
    static LAST: OnceLock<Mutex<BTreeMap<String, Prefix>>> = OnceLock::new();
    let next = Prefix::from_body(body);
    let mut last = LAST
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if last.len() >= 128 && !last.contains_key(route) {
        last.pop_first();
    }
    let note = last.get(route).map_or_else(
        || "First request in this process".into(),
        |prior| prior.compare(&next),
    );
    last.insert(route.to_owned(), next);
    note
}

pub(super) struct Meter<'a> {
    policy: &'a Policy,
    budget: Option<&'a InputBudget>,
    estimate: u64,
    diagnostic: String,
    reservation: AtomicI64,
}

impl<'a> Meter<'a> {
    pub fn prepare(
        policy: &'a Policy,
        request: &ChatRequest<'a>,
        body: &Value,
        routing: Option<&TurnRouting<'_>>,
    ) -> anyhow::Result<(bytes::Bytes, Self)> {
        let encoded = bytes::Bytes::from(serde_json::to_vec(body)?);
        let diagnostic = routing.map_or_else(
            || "Auxiliary request".into(),
            |route| diagnose(&format!("{}:{}", policy.provider, route.session_id), body),
        );
        // Include instructions and schemas, but estimate images separately from their base64 data.
        let mut bytes = encoded.len();
        let mut estimate = 0;
        for part in request.messages.iter().flat_map(|m| &m.parts) {
            if let Part::Image { data, .. } = part {
                bytes = bytes.saturating_sub(data.len());
                estimate += 1600;
            }
        }
        estimate += (bytes as u64).div_ceil(3);
        Ok((
            encoded,
            Self {
                policy,
                budget: request.budget,
                estimate,
                diagnostic,
                reservation: AtomicI64::new(0),
            },
        ))
    }

    pub fn reserve(&self) -> anyhow::Result<()> {
        if let Some(budget) = self.budget {
            let id = budget.reserve(self.policy, self.estimate, &self.diagnostic)?;
            self.reservation.store(id, Ordering::Relaxed);
        }
        Ok(())
    }

    pub fn finish(self, usage: super::Usage) {
        if self.budget.is_some()
            && let Err(error) = settle(
                &crate::usage::get().db(),
                self.reservation.into_inner(),
                usage,
            )
        {
            tracing::warn!("Could not settle the input reservation. {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn diagnoses_prefix_changes_without_recording_content() {
        let mut body = json!({"model":"gpt","tools":["read"],"input":["instructions","secret"]});
        let initial = Prefix::from_body(&body);
        body["input"].as_array_mut().unwrap().push(json!("next"));
        assert!(
            initial
                .compare(&Prefix::from_body(&body))
                .contains("unchanged")
        );
        body["input"][1] = json!("changed");
        assert_eq!(
            initial.compare(&Prefix::from_body(&body)),
            "First change at input item 2"
        );
        body["tools"] = json!([]);
        assert_eq!(
            initial.compare(&Prefix::from_body(&body)),
            "Tool definitions changed"
        );
    }

    #[test]
    fn local_limits_are_opt_in() {
        let mut config = crate::config::ProviderConfig::default();
        assert_eq!(Policy::new("remote", &config).limits, [None; 3]);
        for url in ["http://localhost", "http://127.0.0.2", "http://[::1]"] {
            config.base_url = Some(url.into());
            assert_eq!(Policy::new("mock", &config).limits, [Some(0); 3]);
        }
        config.turn_budget = Some(42);
        assert_eq!(
            Policy::new("mock", &config).limits,
            [Some(42), Some(0), Some(0)]
        );
        config.local = Some(false);
        assert_eq!(Policy::new("proxy", &config).limits, [Some(42), None, None]);
    }

    #[test]
    fn defaults_warn_once_and_explicit_limits_still_stop_the_same_request() {
        let log = crate::usage::UsageLog::open_at(std::path::Path::new(":memory:")).unwrap();
        let mut db = log.db();
        let (events, mut notices) = tokio::sync::mpsc::unbounded_channel();
        let mut budget = InputBudget::new();
        budget.bind("one");
        budget.report_to(&events);
        let policy = Policy::new("chatgpt", &Default::default());
        let id = budget.reserve_at(&mut db, &policy, 14_687, "", 0).unwrap();
        settle(
            &db,
            id,
            super::super::Usage {
                input_tokens: 14_687,
                ..Default::default()
            },
        )
        .unwrap();
        let strict = Policy {
            limits: [Some(50_000), None, None],
            ..policy.clone()
        };
        assert!(budget.reserve_at(&mut db, &strict, 74_261, "", 0).is_err());
        assert!(notices.try_recv().is_err());
        for _ in 0..2 {
            let id = budget.reserve_at(&mut db, &policy, 74_261, "", 0).unwrap();
            settle(
                &db,
                id,
                super::super::Usage {
                    input_tokens: 100,
                    cache_read_tokens: 74_161,
                    ..Default::default()
                },
            )
            .unwrap();
        }
        assert!(
            matches!(notices.try_recv().unwrap(),crate::agent::AgentEvent::Notice(t) if t.contains("turn warning"))
        );
        assert!(notices.try_recv().is_err());
        assert_eq!(
            db.query_row("SELECT sum(input) FROM plan_requests", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            14_887
        );
        budget.reserve_at(&mut db, &policy, 510_000, "", 0).unwrap();
        assert_eq!(std::iter::from_fn(|| notices.try_recv().ok()).count(), 2);
    }

    #[test]
    fn separate_connections_share_reservations_and_only_refund_cached_input() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let a = crate::usage::UsageLog::open_at(&dir).unwrap();
        let b = crate::usage::UsageLog::open_at(&dir).unwrap();
        let policy = Policy {
            provider: "chatgpt".into(),
            limits: [Some(100), Some(120), Some(150)],
            ..Default::default()
        };
        let budget = |session: &str| {
            let budget = InputBudget::new();
            budget.bind(session);
            budget
        };
        let parent = budget("one");
        let child = parent.clone();
        let id = child
            .reserve_at(&mut a.db(), &policy, 80, "initial", 0)
            .unwrap();
        assert!(parent.reserve_at(&mut b.db(), &policy, 21, "", 0).is_err());
        settle(
            &a.db(),
            id,
            super::super::Usage {
                input_tokens: 10,
                cache_read_tokens: 70,
                ..Default::default()
            },
        )
        .unwrap();
        let id = parent.reserve_at(&mut b.db(), &policy, 90, "", 0).unwrap();
        settle(&b.db(), id, Default::default()).unwrap();
        assert!(child.reserve_at(&mut a.db(), &policy, 1, "", 0).is_err());
        assert!(
            budget("one")
                .reserve_at(&mut a.db(), &policy, 21, "", 0)
                .is_err()
        );
        assert!(
            budget("two")
                .reserve_at(&mut b.db(), &policy, 51, "", 0)
                .is_err()
        );
        assert!(
            budget("two")
                .reserve_at(&mut b.db(), &policy, 51, "", 86400)
                .is_ok()
        );
        assert!(
            budget("one")
                .reserve_at(&mut b.db(), &policy, 21, "", 86400)
                .is_err()
        );
        let other = Policy {
            provider: "other".into(),
            ..policy.clone()
        };
        let id = parent.reserve_at(&mut a.db(), &other, 100, "", 0).unwrap();
        settle(
            &a.db(),
            id,
            super::super::Usage {
                cache_write_tokens: 100,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(child.reserve_at(&mut b.db(), &other, 1, "", 0).is_err());
        drop((a, b));
        let _ = std::fs::remove_file(dir);
    }
}
