//! Model families: the rules that depend on which model is on the other end rather
//! than which API carries the request (prompts, sampling, schema and id quirks).
//!
//! A family is read from the model id, lowercased, after any `vendor/` prefix (so
//! `openrouter/moonshotai/kimi-k2` and `kimi-k2` are both Kimi).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Claude,
    /// GPT-5 and later, Codex, and the o-series: reasoning models trained on
    /// `apply_patch`, which reject sampling parameters.
    OpenAiReasoning,
    /// Older GPT models (gpt-4.x, 4o) and the open-weight gpt-oss.
    Gpt,
    Gemini,
    /// Google's open-weight models.
    Gemma,
    Glm,
    Kimi,
    Qwen,
    DeepSeek,
    MiniMax,
    Mistral,
    Grok,
    Llama,
    /// Xiaomi MiMo.
    Mimo,
    Other,
}

/// The model id without vendor prefixes, lowercased.
pub fn short_id(model: &str) -> String {
    model
        .rsplit('/')
        .next()
        .unwrap_or(model)
        .to_ascii_lowercase()
}

// Match the generation and size, not a specific checkpoint or quantization.
// A provider may omit A3B, insert a variant like Coder, or use a tag like :35b.
fn qwen4_35b_id(id: &str) -> bool {
    static QWEN4_35B: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r"(?:^|[^a-z0-9])qwen[-_ .]*4(?:\.0)?(?:[-_ .:]+[a-z][a-z0-9]*)*[-_ .:]*35b(?:a3b)?(?:$|[^a-z0-9])",
        )
        .unwrap()
    });
    // Keep these aliases exact: Amazon Nova is unrelated.
    matches!(id, "nova" | "nova-code") || (id.contains("qwen") && QWEN4_35B.is_match(id))
}

pub fn is_qwen4_35b(model: &str) -> bool {
    qwen4_35b_id(&short_id(model))
}

pub fn of(model: &str) -> Family {
    let id = short_id(model);
    let has = |s: &str| id.contains(s);
    if qwen4_35b_id(&id) {
        Family::Qwen
    } else if has("claude") || has("opus") || has("sonnet") || has("haiku") {
        Family::Claude
    } else if has("gpt-oss") || has("gpt-4") || has("gpt-3") {
        Family::Gpt
    } else if has("gpt-5")
        || has("gpt-6")
        || has("codex")
        || id.starts_with("o1")
        || id.starts_with("o3")
        || id.starts_with("o4")
    {
        Family::OpenAiReasoning
    } else if has("gpt") {
        Family::Gpt
    } else if has("gemma") {
        Family::Gemma
    } else if has("gemini") {
        Family::Gemini
    } else if has("glm") {
        Family::Glm
    } else if has("kimi") || has("moonshot") {
        Family::Kimi
    } else if has("qwen") || has("qwq") {
        Family::Qwen
    } else if has("deepseek") {
        Family::DeepSeek
    } else if has("minimax") {
        Family::MiniMax
    } else if has("mistral")
        || has("devstral")
        || has("codestral")
        || has("magistral")
        || has("pixtral")
        || has("mixtral")
        || has("ministral")
    {
        Family::Mistral
    } else if has("grok") {
        Family::Grok
    } else if has("llama") {
        Family::Llama
    } else if has("mimo") {
        Family::Mimo
    } else {
        Family::Other
    }
}

/// How long a response stream may go quiet before mage gives up on it. Reasoning
/// models can think for minutes before the first visible token.
pub fn stream_idle(model: &str) -> std::time::Duration {
    let id = short_id(model);
    let has = |s: &str| id.contains(s);
    let seconds = if qwen4_35b_id(&id)
        || has("deepseek-r1")
        || has("deepseek-v4")
        || has("fable")
        || has("mythos")
        || has("gpt-5.6")
        || has("gpt-6")
        || id.starts_with("o1")
        || id.starts_with("o3")
        || has("gemini-4")
        || has("thinking")
    {
        600
    } else if matches!(
        of(model),
        Family::OpenAiReasoning | Family::Grok | Family::MiniMax | Family::Qwen | Family::Kimi
    ) || has("opus")
    {
        300
    } else {
        240
    };
    std::time::Duration::from_secs(seconds)
}

/// Whether the model takes temperature and top_p at all. Claude from Opus 4.7 on and
/// OpenAI's reasoning models (gpt-5, the o-series) refuse them.
pub fn takes_sampling(model: &str) -> bool {
    let id = short_id(model);
    match of(model) {
        Family::Claude => {
            const OLDER: [&str; 9] = [
                "claude-3",
                "-4-0",
                "-4-1",
                "-4-5",
                "-4-6",
                "opus-4@",
                "sonnet-4@",
                "opus-4-2",
                "sonnet-4-2",
            ];
            OLDER.iter().any(|m| id.contains(m))
        }
        Family::OpenAiReasoning => id.contains("-chat"),
        _ => true,
    }
}

/// Temperature and nucleus sampling for a request. `None` leaves the provider's default.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sampling {
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    /// Top-k sampling (only where the user sets it; APIs differ on whether they take it).
    pub top_k: Option<u32>,
}

impl Sampling {
    /// What the model's makers recommend for agentic coding, where they say. Claude
    /// and OpenAI's reasoning models get nothing: newer ones reject the parameters.
    pub fn recommended(model: &str) -> Sampling {
        let id = short_id(model);
        let set = |temperature: f64, top_p: Option<f64>| Sampling {
            temperature: Some(temperature),
            top_p,
            top_k: None,
        };
        match of(model) {
            Family::Qwen if qwen4_35b_id(&id) => Self::qwen4(true),
            Family::Qwen => set(0.55, Some(1.0)),
            Family::Gemini => set(1.0, Some(0.95)),
            // Kimi's thinking models want 1.0; the instruct ones 0.6.
            Family::Kimi
                if id.contains("thinking") || id.contains("k2.5") || id.contains("k2p5") =>
            {
                set(1.0, None)
            }
            Family::Kimi => set(0.6, None),
            Family::MiniMax => set(1.0, Some(0.95)),
            Family::Glm => set(1.0, None),
            _ => Sampling::default(),
        }
    }

    /// `self`'s settings, with the unset ones taken from `base`.
    pub fn or(self, base: Sampling) -> Sampling {
        Sampling {
            temperature: self.temperature.or(base.temperature),
            top_p: self.top_p.or(base.top_p),
            top_k: self.top_k.or(base.top_k),
        }
    }

    /// Nothing, for a model that refuses sampling parameters (see [`takes_sampling`]).
    pub fn for_model(self, model: &str) -> Sampling {
        if takes_sampling(model) {
            self
        } else {
            if self != Sampling::default() {
                tracing::info!(
                    model,
                    "not sending sampling settings: this model refuses them"
                );
            }
            Sampling::default()
        }
    }

    /// The Qwen4-35B-A3B model card specifies separate sampling for thinking off.
    pub fn qwen4(thinking: bool) -> Sampling {
        Sampling {
            temperature: Some(if thinking { 1.0 } else { 0.7 }),
            top_p: Some(if thinking { 0.95 } else { 0.8 }),
            top_k: Some(20),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn families_from_ids() {
        for (id, family) in [
            ("anthropic/claude-opus-5-5", Family::Claude),
            ("openai/gpt-5.4", Family::OpenAiReasoning),
            ("gpt-5-codex", Family::OpenAiReasoning),
            ("o4-mini", Family::OpenAiReasoning),
            ("openai/gpt-oss-120b", Family::Gpt),
            ("gpt-4.1", Family::Gpt),
            ("google/gemini-3-pro", Family::Gemini),
            ("gemma-3-27b", Family::Gemma),
            ("zai/glm-5.4", Family::Glm),
            ("openrouter/moonshotai/kimi-k2", Family::Kimi),
            ("qwen3-coder-plus", Family::Qwen),
            ("deepseek-v4", Family::DeepSeek),
            ("MiniMax-M2", Family::MiniMax),
            ("devstral-medium", Family::Mistral),
            ("x-ai/grok-4", Family::Grok),
            ("llama-4-maverick", Family::Llama),
            ("mimo-v2", Family::Mimo),
            ("mock", Family::Other),
        ] {
            assert_eq!(of(id), family, "{id}");
        }
    }

    #[test]
    fn qwen4_35b_profile_follows_the_checkpoint_not_the_alias() {
        for model in [
            "Nova",
            "gpu/NOVA-code",
            "node-a/qwen4-35b",
            "Qwen/Qwen4-35B-A3B",
            "server/Qwen/Qwen4-35B-A3B-INT8",
            "ollama/qwen4:35b-instruct-q4_K_M",
            "local/Qwen4-Coder-35B",
            "Qwen 4 35B",
            "Qwen-4-35B-A3B",
            "Qwen4_35B_A3B.Q4_K_M.gguf",
            "custom/team-Qwen4-35B-A3B-IQ3_XXS",
            "qwen435ba3b",
        ] {
            assert!(is_qwen4_35b(model), "{model}");
            assert_eq!(of(model), Family::Qwen);
            assert_eq!(Sampling::recommended(model), Sampling::qwen4(true));
            assert_eq!(stream_idle(model), stream_idle("Nova"));
        }
        for other in [
            "amazon.nova-pro-v1:0",
            "nova-lite",
            "qwen3-coder",
            "qwen3.6-35b-a3b",
            "qwen4-32b",
            "qwen4-135b",
            "qwen4.5-35b",
            "qwen4-35billion",
            "qwen4-35b/other",
            "Nova/other",
        ] {
            assert!(!is_qwen4_35b(other), "{other}");
        }
    }

    #[test]
    fn sampling_recommendations_and_overrides() {
        assert_eq!(
            Sampling::recommended("claude-sonnet-5-5"),
            Sampling::default()
        );
        assert_eq!(Sampling::recommended("gpt-5.4"), Sampling::default());
        assert_eq!(Sampling::recommended("qwen3-coder").temperature, Some(0.55));
        assert_eq!(
            Sampling::recommended("kimi-k2-thinking").temperature,
            Some(1.0)
        );
        assert_eq!(
            Sampling::recommended("kimi-k2-instruct").temperature,
            Some(0.6)
        );
        let mine = Sampling {
            temperature: Some(0.2),
            ..Default::default()
        };
        assert_eq!(
            mine.or(Sampling::recommended("qwen3")),
            Sampling {
                temperature: Some(0.2),
                top_p: Some(1.0),
                top_k: None,
            }
        );
        // Models that refuse sampling never get it, even when set.
        assert_eq!(mine.for_model("claude-opus-5-5"), Sampling::default());
        assert_eq!(mine.for_model("claude-sonnet-4-6"), mine);
        assert_eq!(mine.for_model("gpt-5.4"), Sampling::default());
        assert_eq!(mine.for_model("glm-5.4"), mine);
    }
}
