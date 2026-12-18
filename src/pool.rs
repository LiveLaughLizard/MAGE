//! A pool of servers that run the same model (`[pool]` in the config). With the pool
//! on, each new subagent starts on whichever server running its model has the least
//! work, and stays there, so the prompt cache that server keeps for it stays warm. The
//! main conversation's server counts as busy, so agents go elsewhere first.
//!
//! Members are `provider/model` references. Without a list, the pool is every local
//! server whose model another local server also runs: two vLLM nodes serving the same
//! model, for example, and only servers whose model has the same name stand in for each
//! other. Servers ticked by hand all stand in for each other, whatever their models are
//! called, since ticking them says they're the same.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// `[pool]` in the config.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Spread agents across the pool (default off).
    pub enabled: Option<bool>,
    /// The servers, as `provider/model`; empty means the automatic choice.
    pub members: Vec<String>,
}

impl Settings {
    pub fn on(&self) -> bool {
        self.enabled.unwrap_or(false)
    }

    /// Whether the members were chosen by hand.
    pub fn chosen(&self) -> bool {
        !self.members.is_empty()
    }
}

/// A server the pool could use: a `provider/model` reference, whether it runs on this
/// network (a local provider) and whether it answered.
pub struct Candidate {
    pub model_ref: String,
    pub local: bool,
    pub available: bool,
}

/// The model part of a `provider/model` reference.
fn model_of(model_ref: &str) -> &str {
    model_ref.split_once('/').map_or(model_ref, |(_, m)| m)
}

/// The automatic pool: the available local servers whose model at least one other
/// available local server runs.
pub fn automatic(candidates: &[Candidate]) -> Vec<String> {
    let usable: Vec<&Candidate> = candidates
        .iter()
        .filter(|c| c.local && c.available)
        .collect();
    usable
        .iter()
        .filter(|c| {
            usable
                .iter()
                .filter(|o| model_of(&o.model_ref) == model_of(&c.model_ref))
                .count()
                > 1
        })
        .map(|c| c.model_ref.clone())
        .collect()
}

/// The members to use: those chosen by hand that are available, or the automatic ones.
pub fn members(settings: &Settings, candidates: &[Candidate]) -> Vec<String> {
    if !settings.on() {
        return Vec::new();
    }
    if settings.chosen() {
        settings
            .members
            .iter()
            .filter(|m| candidates.iter().any(|c| &c.model_ref == *m && c.available))
            .cloned()
            .collect()
    } else {
        automatic(candidates)
    }
}

type Loads = Arc<Mutex<HashMap<String, usize>>>;

/// The server part of a `provider/model` reference: one server may serve a model under
/// several names, and its agents count once whichever name they use.
fn server_of(model_ref: &str) -> &str {
    model_ref.split_once('/').map_or(model_ref, |(s, _)| s)
}

/// How many agents of this mage work on `server` (a provider) now.
pub fn agents_on(server: &str) -> usize {
    shared_loads()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(server)
        .copied()
        .unwrap_or(0)
}

/// The agents working on each server, shared by every tab of this mage.
fn shared_loads() -> Loads {
    static LOADS: OnceLock<Loads> = OnceLock::new();
    LOADS.get_or_init(Loads::default).clone()
}

/// The pool a turn's agents are placed in.
#[derive(Clone, Default)]
pub struct Pool {
    members: Vec<String>,
    /// The main conversation's model: its server counts as one more agent.
    home: Option<String>,
    /// Chosen by hand: every member stands in for every other.
    by_hand: bool,
    loads: Loads,
}

/// An agent's place on a server; the server has one agent fewer once it's dropped.
pub struct Lease {
    server: String,
    loads: Loads,
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut loads = self.loads.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = loads.get_mut(&self.server) {
            *n = n.saturating_sub(1);
        }
    }
}

impl Pool {
    pub fn new(members: Vec<String>, home: Option<String>, by_hand: bool) -> Pool {
        Pool::with_loads(members, home, by_hand, shared_loads())
    }

    fn with_loads(members: Vec<String>, home: Option<String>, by_hand: bool, loads: Loads) -> Pool {
        Pool {
            members,
            home,
            by_hand,
            loads,
        }
    }

    /// How busy each server in the pool is, in the order first listed: its agents, and
    /// one more for the main conversation's.
    pub fn loads(&self) -> Vec<(String, usize)> {
        let loads = self.loads.lock().unwrap_or_else(|e| e.into_inner());
        let home = self.home.as_deref().map(server_of);
        let mut servers: Vec<(String, usize)> = Vec::new();
        for member in &self.members {
            let server = server_of(member);
            if !servers.iter().any(|(s, _)| s == server) {
                let load =
                    loads.get(server).copied().unwrap_or(0) + usize::from(home == Some(server));
                servers.push((server.to_owned(), load));
            }
        }
        servers
    }

    /// Where an agent that asked for `wanted` should run. Outside the pool, it runs where
    /// it asked, with no lease. In it, it goes to the least busy server with a member
    /// that can stand in (any, when chosen by hand; one whose model has the same name,
    /// when automatic); on a tie, the server it asked for, then the first listed. On that
    /// server it uses the name it asked for if the server has it.
    pub fn place(&self, wanted: &str) -> (String, Option<Lease>) {
        if !self.members.iter().any(|m| m == wanted) {
            return (wanted.to_owned(), None);
        }
        let (asked, model) = (server_of(wanted), model_of(wanted));
        let stand_ins: Vec<&String> = self
            .members
            .iter()
            .filter(|m| self.by_hand || model_of(m) == model)
            .collect();
        let server = self
            .loads()
            .into_iter()
            .filter(|(s, _)| stand_ins.iter().any(|m| server_of(m) == s))
            .min_by_key(|(s, load)| (*load, s != asked))
            .map(|(s, _)| s)
            .unwrap_or_else(|| asked.to_owned());
        let on_server = |m: &&&String| server_of(m) == server;
        let pick = stand_ins
            .iter()
            .filter(on_server)
            .find(|m| model_of(m) == model)
            .or_else(|| stand_ins.iter().find(on_server))
            .map(|m| m.to_string())
            .unwrap_or_else(|| wanted.to_owned());
        *self
            .loads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(server.clone())
            .or_default() += 1;
        let lease = Lease {
            server,
            loads: self.loads.clone(),
        };
        (pick, Some(lease))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(model_ref: &str) -> Candidate {
        Candidate {
            model_ref: model_ref.into(),
            local: true,
            available: true,
        }
    }

    fn pool(members: &[&str], home: Option<&str>) -> Pool {
        Pool::with_loads(
            members.iter().map(|m| m.to_string()).collect(),
            home.map(str::to_owned),
            false,
            Loads::default(),
        )
    }

    #[test]
    fn servers_ticked_by_hand_stand_in_for_each_other_whatever_their_names() {
        let members = ["a/qwen4", "b/qwen4-35b", "c/Qwen4-35B-A3B-IQ3_XXS"];
        let by_hand = Pool::with_loads(
            members.iter().map(|m| m.to_string()).collect(),
            Some("a/qwen4".into()),
            true,
            Loads::default(),
        );
        let (first, _a) = by_hand.place("a/qwen4");
        let (second, _b) = by_hand.place("a/qwen4");
        assert_eq!([first, second], ["b/qwen4-35b", "c/Qwen4-35B-A3B-IQ3_XXS"]);
        // Found automatically, different names are different models.
        let automatic = pool(&members, Some("a/qwen4"));
        assert_eq!(automatic.place("a/qwen4").0, "a/qwen4");
    }

    #[test]
    fn the_automatic_pool_is_local_servers_that_share_a_model() {
        let mut hosted = server("openai/qwen38-27b");
        hosted.local = false;
        let mut down = server("qwen-c/qwen38-27b");
        down.available = false;
        let candidates = [
            server("qwen-a/qwen38-27b"),
            server("qwen-b/qwen38-27b"),
            server("small/qwen3-4b"),
            hosted,
            down,
        ];
        assert_eq!(
            automatic(&candidates),
            ["qwen-a/qwen38-27b", "qwen-b/qwen38-27b"]
        );
    }

    #[test]
    fn the_config_reads_the_pool() {
        let config: crate::config::Config = toml::from_str(
            "[pool]\nenabled = true\nmembers = [\"qwen-a/qwen38-27b\", \"qwen-b/qwen38-27b\"]\n",
        )
        .unwrap();
        assert!(config.pool.on() && config.pool.chosen());
        let config: crate::config::Config = toml::from_str("[pool]\nenabled = true\n").unwrap();
        assert!(config.pool.on() && !config.pool.chosen());
        let config: crate::config::Config = toml::from_str("").unwrap();
        assert!(!config.pool.on());
    }

    #[test]
    fn members_are_off_automatic_or_the_chosen_ones_that_answer() {
        let candidates = [
            server("qwen-a/qwen38-27b"),
            server("qwen-b/qwen38-27b"),
            server("qwen-c/qwen38-27b"),
        ];
        let mut settings = Settings::default();
        assert!(members(&settings, &candidates).is_empty());
        settings.enabled = Some(true);
        assert_eq!(members(&settings, &candidates).len(), 3);
        settings.members = vec!["qwen-a/qwen38-27b".into(), "gone/qwen38-27b".into()];
        assert_eq!(members(&settings, &candidates), ["qwen-a/qwen38-27b"]);
    }

    #[test]
    fn agents_go_to_the_least_busy_server_and_the_main_conversation_counts() {
        let p = pool(
            &["qwen-a/qwen38-27b", "qwen-b/qwen38-27b"],
            Some("qwen-b/qwen38-27b"),
        );
        // The main conversation is on B, so the first agent goes to A even though it
        // asked for B. Then both carry one: the second stays on B, which it asked for.
        let (first, _a) = p.place("qwen-b/qwen38-27b");
        assert_eq!(first, "qwen-a/qwen38-27b");
        let (second, _b) = p.place("qwen-b/qwen38-27b");
        assert_eq!(second, "qwen-b/qwen38-27b");
        // A carries one, B two: the third goes to A.
        let (third, _c) = p.place("qwen-b/qwen38-27b");
        assert_eq!(third, "qwen-a/qwen38-27b");
        // Two each: the fourth stays on A, which it asked for; then B is less busy.
        let (fourth, _d) = p.place("qwen-a/qwen38-27b");
        assert_eq!(fourth, "qwen-a/qwen38-27b");
        let (fifth, _e) = p.place("qwen-a/qwen38-27b");
        assert_eq!(fifth, "qwen-b/qwen38-27b");
        assert_eq!(
            p.loads(),
            [("qwen-a".to_owned(), 3), ("qwen-b".to_owned(), 3)]
        );
    }

    #[test]
    fn a_server_with_two_names_for_its_model_counts_its_agents_once() {
        // Each node serves the model as qwen4-35b and under an old name.
        let p = pool(
            &[
                "qwen-a/qwen4-35b",
                "qwen-a/qwen38-27b",
                "qwen-b/qwen4-35b",
                "qwen-b/qwen38-27b",
            ],
            None,
        );
        let (first, _a) = p.place("qwen-a/qwen4-35b");
        assert_eq!(first, "qwen-a/qwen4-35b");
        // A has an agent under the other name; the old name goes to B, as itself.
        let (second, _b) = p.place("qwen-a/qwen38-27b");
        assert_eq!(second, "qwen-b/qwen38-27b");
        assert_eq!(
            p.loads(),
            [("qwen-a".to_owned(), 1), ("qwen-b".to_owned(), 1)]
        );
    }

    #[test]
    fn a_finished_agent_frees_its_place() {
        let p = pool(&["qwen-a/qwen38-27b", "qwen-b/qwen38-27b"], None);
        let (first, lease) = p.place("qwen-a/qwen38-27b");
        assert_eq!(first, "qwen-a/qwen38-27b");
        assert_eq!(p.place("qwen-a/qwen38-27b").0, "qwen-b/qwen38-27b");
        drop(lease);
        // The second agent's lease was dropped with its line, so both are free again.
        assert_eq!(p.place("qwen-b/qwen38-27b").0, "qwen-b/qwen38-27b");
    }

    #[test]
    fn models_outside_the_pool_or_of_another_kind_stay_where_they_asked() {
        let p = pool(
            &["qwen-a/qwen38-27b", "qwen-b/qwen38-27b", "small/qwen3-4b"],
            Some("qwen-a/qwen38-27b"),
        );
        let (outside, lease) = p.place("anthropic/claude-sonnet-5-5");
        assert_eq!(outside, "anthropic/claude-sonnet-5-5");
        assert!(lease.is_none());
        // The small model is alone in its kind, so it runs where it asked.
        assert_eq!(p.place("small/qwen3-4b").0, "small/qwen3-4b");
    }
}
