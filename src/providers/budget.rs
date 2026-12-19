//! Reserve cold input under a SQLite write lock before sending. Each retry gets
//! its own row, so a crash or missing usage never silently refunds an attempt.

use rusqlite::{Connection, TransactionBehavior, params};
use std::sync::{Arc, OnceLock};

#[derive(Clone, Debug)]
pub struct InputBudget {
    limits: [u64; 3],
    turn: String,
    session: Arc<OnceLock<String>>,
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
    pub fn new(config: &crate::config::Config) -> Self {
        Self {
            limits: [
                config.chatgpt_turn_budget.unwrap_or(50_000),
                config.chatgpt_session_budget.unwrap_or(250_000),
                config.chatgpt_daily_budget.unwrap_or(500_000),
            ],
            turn: uuid::Uuid::new_v4().to_string(),
            session: Default::default(),
            events: None,
        }
    }

    pub fn bind(&self, session: &str) {
        self.session.get_or_init(|| session.to_owned());
    }

    pub fn report_to(&mut self, events: &crate::agent::Events) {
        self.events = Some(events.downgrade());
    }

    pub fn reserve(&self, estimate: u64, diagnostic: &str) -> anyhow::Result<i64> {
        let id = self
            .reserve_at(
                &mut crate::usage::get().db(),
                estimate,
                diagnostic,
                chrono::Utc::now().timestamp(),
            )
            .map_err(|error| BudgetExceeded(error.to_string()))?;
        if estimate >= 12_000
            && let Some(events) = self.events.as_ref().and_then(|tx| tx.upgrade())
        {
            let _ = events.send(crate::agent::AgentEvent::Notice(format!(
                "Sending a ChatGPT request estimated at {estimate} input tokens before cache reuse."
            )));
        }
        Ok(id)
    }

    fn reserve_at(
        &self,
        db: &mut Connection,
        estimate: u64,
        diagnostic: &str,
        now: i64,
    ) -> anyhow::Result<i64> {
        let session = self
            .session
            .get()
            .ok_or_else(|| anyhow::anyhow!("Missing ChatGPT budget session."))?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let day = now.div_euclid(86400);
        for ((scope, sql), limit) in [
            (
                "turn",
                "SELECT COALESCE(SUM(input),0) FROM plan_requests WHERE turn=?1",
            ),
            (
                "session",
                "SELECT COALESCE(SUM(input),0) FROM plan_requests WHERE session=?1",
            ),
            (
                "daily",
                "SELECT COALESCE(SUM(input),0) FROM plan_requests WHERE day=?1",
            ),
        ]
        .into_iter()
        .zip(self.limits)
        {
            if limit == 0 {
                continue;
            }
            let key: &dyn rusqlite::ToSql = match scope {
                "turn" => &self.turn,
                "session" => session,
                _ => &day,
            };
            let used = tx.query_row(sql, [key], |r| r.get::<_, i64>(0))? as u64;
            if estimate > limit.saturating_sub(used) {
                anyhow::bail!(
                    "Stopped before another ChatGPT request. The {scope} budget has used or reserved {used} of {limit} uncached input tokens. The next request could use about {estimate}. Check /usage or adjust chatgpt_{scope}_budget."
                );
            }
        }
        let estimate = i64::try_from(estimate)?;
        tx.execute("INSERT INTO plan_requests(turn,session,day,input,estimate,diagnostic) VALUES(?,?,?,?,?,?)",
            params![self.turn,session,day,estimate,estimate,diagnostic])?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }
}

pub fn settle(db: &Connection, id: i64, usage: super::Usage) -> rusqlite::Result<()> {
    if usage.context() > 0 {
        db.execute(
            "UPDATE plan_requests SET input=?, cached=? WHERE id=? AND cached IS NULL",
            params![
                usage.input_tokens as i64,
                usage.cache_read_tokens as i64,
                id
            ],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separate_connections_share_reservations_and_only_refund_cached_input() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let a = crate::usage::UsageLog::open_at(&dir).unwrap();
        let b = crate::usage::UsageLog::open_at(&dir).unwrap();
        let budget = |session: &str| {
            let mut budget = InputBudget::new(&Default::default());
            budget.limits = [100, 120, 150];
            budget.bind(session);
            budget
        };
        let parent = budget("one");
        let child = parent.clone();
        let id = child.reserve_at(&mut a.db(), 80, "initial", 0).unwrap();
        assert!(parent.reserve_at(&mut b.db(), 21, "", 0).is_err());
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
        let id = parent.reserve_at(&mut b.db(), 90, "", 0).unwrap();
        settle(&b.db(), id, Default::default()).unwrap();
        assert!(child.reserve_at(&mut a.db(), 1, "", 0).is_err());
        assert!(budget("one").reserve_at(&mut a.db(), 21, "", 0).is_err());
        assert!(budget("two").reserve_at(&mut b.db(), 51, "", 0).is_err());
        assert!(budget("two").reserve_at(&mut b.db(), 51, "", 86400).is_ok());
        assert!(
            budget("one")
                .reserve_at(&mut b.db(), 21, "", 86400)
                .is_err()
        );
        drop((a, b));
        let _ = std::fs::remove_file(dir);
    }
}
