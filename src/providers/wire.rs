//! Tool call ids as each provider wants them. Ids come from whichever model made the
//! call, possibly another provider's (a session can switch models), and some servers
//! reuse them (`call_0` every turn). Before a request they're rewritten
//! deterministically, so the prompt cache keeps matching: the same history always
//! goes out the same way.

use super::{Message, Part};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdRule {
    /// Mistral: exactly nine letters and digits.
    Mistral,
    /// Anthropic: letters, digits, `_` and `-`.
    Anthropic,
    /// OpenAI: at most 40 characters.
    OpenAi,
}

impl IdRule {
    pub fn pick(anthropic_api: bool, model: &str) -> IdRule {
        if anthropic_api {
            IdRule::Anthropic
        } else if super::family::of(model) == super::family::Family::Mistral {
            IdRule::Mistral
        } else {
            IdRule::OpenAi
        }
    }

    fn apply(self, id: &str) -> String {
        match self {
            IdRule::Mistral => {
                if id.len() == 9 && id.chars().all(|c| c.is_ascii_alphanumeric()) {
                    id.to_owned()
                } else {
                    base62(hash(id), 9)
                }
            }
            IdRule::Anthropic => {
                let clean: String = id
                    .chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                            c
                        } else {
                            '_'
                        }
                    })
                    .collect();
                if clean.is_empty() {
                    format!("toolu_{}", base62(hash(id), 12))
                } else {
                    clean
                }
            }
            IdRule::OpenAi => {
                if id.len() <= 40 {
                    id.to_owned()
                } else {
                    let cut = crate::tools::floor_char(id, 30);
                    format!("{}_{}", &id[..cut], base62(hash(id), 9))
                }
            }
        }
    }
}

fn hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ b as u64).wrapping_mul(0x100000001b3)
    })
}

fn base62(mut n: u64, len: usize) -> String {
    const DIGITS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut out = String::with_capacity(len);
    for _ in 0..len {
        out.push(DIGITS[(n % 62) as usize] as char);
        n /= 62;
    }
    out
}

/// The history with its tool call ids made unique and acceptable to `rule`, or `None`
/// when they already are.
pub fn normalize(messages: &[Message], rule: IdRule) -> Option<Vec<Message>> {
    // How often each id has been used by a call so far, and what its latest call is
    // called on the wire (results answer the latest call with their id).
    let mut uses: HashMap<String, usize> = HashMap::new();
    let mut latest: HashMap<String, String> = HashMap::new();
    let mut changed = false;
    let mut out = messages.to_vec();
    for message in &mut out {
        for part in &mut message.parts {
            match part {
                Part::ToolUse { id, .. } => {
                    let n = uses.entry(id.clone()).or_insert(0);
                    let unique = if *n == 0 {
                        id.clone()
                    } else {
                        format!("{id}_d{n}")
                    };
                    *n += 1;
                    let wire = rule.apply(&unique);
                    latest.insert(id.clone(), wire.clone());
                    if wire != *id {
                        *id = wire;
                        changed = true;
                    }
                }
                Part::ToolResult { id, .. } => {
                    let wire = latest.get(id).cloned().unwrap_or_else(|| rule.apply(id));
                    if wire != *id {
                        *id = wire;
                        changed = true;
                    }
                }
                _ => {}
            }
        }
    }
    changed.then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::Role;
    use serde_json::json;

    fn call(id: &str) -> Message {
        Message {
            role: Role::Assistant,
            parts: vec![Part::ToolUse {
                id: id.into(),
                name: "bash".into(),
                input: json!({}),
            }],
        }
    }

    fn result(id: &str) -> Message {
        Message {
            role: Role::User,
            parts: vec![Part::ToolResult {
                id: id.into(),
                content: "ok".into(),
                is_error: false,
            }],
        }
    }

    fn ids(messages: &[Message]) -> Vec<String> {
        messages
            .iter()
            .flat_map(|m| &m.parts)
            .filter_map(|p| match p {
                Part::ToolUse { id, .. } | Part::ToolResult { id, .. } => Some(id.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn reused_ids_become_unique_and_results_follow_their_call() {
        let history = [
            call("call_0"),
            result("call_0"),
            call("call_0"),
            result("call_0"),
        ];
        let out = normalize(&history, IdRule::OpenAi).unwrap();
        assert_eq!(ids(&out), ["call_0", "call_0", "call_0_d1", "call_0_d1"]);
        // The same history always comes out the same.
        assert_eq!(
            ids(&normalize(&history, IdRule::OpenAi).unwrap()),
            ids(&out)
        );
    }

    #[test]
    fn each_provider_gets_its_shape() {
        let history = [call("toolu_01:abc.def"), result("toolu_01:abc.def")];
        let mistral = ids(&normalize(&history, IdRule::Mistral).unwrap());
        assert!(mistral[0].len() == 9 && mistral[0].chars().all(|c| c.is_ascii_alphanumeric()));
        assert_eq!(mistral[0], mistral[1]);
        let anthropic = ids(&normalize(&history, IdRule::Anthropic).unwrap());
        assert_eq!(anthropic[0], "toolu_01_abc_def");
        let long = "x".repeat(60);
        let openai = ids(&normalize(&[call(&long), result(&long)], IdRule::OpenAi).unwrap());
        assert!(openai[0].len() <= 40 && openai[0] == openai[1]);
        // Ids that already fit are left alone.
        assert!(normalize(&[call("AbC123xyz"), result("AbC123xyz")], IdRule::Mistral).is_none());
    }
}
