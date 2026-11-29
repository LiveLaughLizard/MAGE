//! Image generation: the `generate_image` tool. The picture is saved under crack's data
//! directory, shown in the transcript, and sent to the model so it can see what it
//! made.
//!
//! Backends, by where they're based: OpenAI, xAI, Google, fal and Replicate (USA);
//! Black Forest Labs (`intl`); MiniMax (`china`). `image_model = "<backend>/<model>"`
//! picks one; otherwise the first with a key set is used.

use base64::Engine as _;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A backend and the model it uses when none is named.
struct Backend {
    id: &'static str,
    default_model: &'static str,
    /// Key variables, after the provider config's own key (for those that are providers).
    env: &'static [&'static str],
}

const BACKENDS: &[Backend] = &[
    Backend {
        id: "openai",
        default_model: "gpt-image-1",
        env: &["OPENAI_API_KEY"],
    },
    Backend {
        id: "xai",
        default_model: "grok-2-image",
        env: &["XAI_API_KEY"],
    },
    Backend {
        id: "google",
        default_model: "imagen-4.0-generate-001",
        env: &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
    },
    Backend {
        id: "fal",
        default_model: "fal-ai/flux/dev",
        env: &["FAL_KEY", "FAL_API_KEY"],
    },
    Backend {
        id: "replicate",
        default_model: "black-forest-labs/flux-schnell",
        env: &["REPLICATE_API_TOKEN"],
    },
    #[cfg(feature = "intl")]
    Backend {
        id: "bfl",
        default_model: "flux-pro-1.1",
        env: &["BFL_API_KEY"],
    },
    #[cfg(feature = "china")]
    Backend {
        id: "minimax",
        default_model: "image-01",
        env: &["MINIMAX_API_KEY"],
    },
];

pub fn spec() -> crate::providers::ToolSpec {
    crate::providers::ToolSpec {
        name: "generate_image".into(),
        description: "Generate an image from a description (a logo, an icon, an illustration, a mockup, a \
            texture). The picture is saved to a file (its path comes back), shown to the user, and shown to \
            you. Describe it fully: subject, style, colors, composition, any text in it. It costs money, so \
            the user approves each one. To use it in the project, copy it there."
            .into(),
        schema: json!({"type": "object", "properties": {
            "prompt": {"type": "string"},
            "size": {"type": "string", "description": "WIDTHxHEIGHT, e.g. 1024x1024 (the default), 1536x1024, 1024x1536."},
            "count": {"type": "integer", "description": "How many to make, 1 to 4 (default 1)."}
        }, "required": ["prompt"]}),
    }
}

/// The backend, model and key to use: `image_model`, or the first backend with a key.
fn choose(config: &crate::config::Config) -> anyhow::Result<(&'static Backend, String, String)> {
    let key = |backend: &Backend| -> Option<String> {
        let provider = crate::providers::registry::provider_config(config, backend.id);
        provider
            .api_key
            .filter(|k| !k.trim().is_empty())
            .or_else(|| {
                provider
                    .api_key_env
                    .iter()
                    .find_map(|v| std::env::var(v).ok())
            })
            .or_else(|| backend.env.iter().find_map(|v| std::env::var(v).ok()))
            .filter(|k| !k.trim().is_empty())
    };
    if let Some(chosen) = config.image_model.as_deref().filter(|m| !m.is_empty()) {
        let (id, model) = chosen.split_once('/').unwrap_or((chosen, ""));
        let backend = BACKENDS.iter().find(|b| b.id == id).ok_or_else(|| {
            anyhow::anyhow!(
                "image_model {chosen:?}: no backend {id:?} in this build (there are: {})",
                BACKENDS.iter().map(|b| b.id).collect::<Vec<_>>().join(", ")
            )
        })?;
        let key = key(backend)
            .ok_or_else(|| anyhow::anyhow!("image_model {chosen:?}: set a key for {id}"))?;
        let model = if model.is_empty() {
            backend.default_model
        } else {
            model
        };
        return Ok((backend, model.to_owned(), key));
    }
    BACKENDS
        .iter()
        .find_map(|b| key(b).map(|k| (b, b.default_model.to_owned(), k)))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "no image service has a key: set one of {} (or image_model in the config)",
                BACKENDS
                    .iter()
                    .flat_map(|b| b.env.first())
                    .copied()
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
}

/// Generates the images; returns their files and who made them.
pub async fn generate(
    config: &crate::config::Config,
    http: &reqwest::Client,
    prompt: &str,
    size: &str,
    count: u32,
    out_dir: &Path,
) -> anyhow::Result<(Vec<PathBuf>, String)> {
    let (backend, model, key) = choose(config)?;
    let base = |default: &str| {
        crate::providers::registry::provider_config(config, backend.id)
            .base_url
            .unwrap_or_else(|| default.to_owned())
            .trim_end_matches('/')
            .to_owned()
    };
    let images: Vec<Vec<u8>> = match backend.id {
        "openai" | "xai" => {
            let url = format!(
                "{}/images/generations",
                base(if backend.id == "openai" {
                    "https://api.openai.com/v1"
                } else {
                    "https://api.x.ai/v1"
                })
            );
            let mut body = json!({"model": model, "prompt": prompt, "n": count});
            if backend.id == "openai" {
                body["size"] = json!(size);
            }
            if backend.id == "xai" || model.starts_with("dall-e") {
                body["response_format"] = json!("b64_json");
            }
            let reply = post(http.post(url).bearer_auth(&key).json(&body)).await?;
            from_list(http, &reply["data"]).await?
        }
        "google" => {
            let url =
                format!("https://generativelanguage.googleapis.com/v1beta/models/{model}:predict");
            let (w, h) = dimensions(size);
            let aspect = match (w, h) {
                (w, h) if w > h => "16:9",
                (w, h) if w < h => "9:16",
                _ => "1:1",
            };
            let body = json!({"instances": [{"prompt": prompt}], "parameters": {"sampleCount": count, "aspectRatio": aspect}});
            let reply = post(http.post(url).header("x-goog-api-key", &key).json(&body)).await?;
            reply["predictions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p["bytesBase64Encoded"].as_str())
                .map(decode)
                .collect::<anyhow::Result<_>>()?
        }
        "fal" => {
            let (w, h) = dimensions(size);
            let body = json!({"prompt": prompt, "num_images": count, "image_size": {"width": w, "height": h}});
            let reply = post(
                http.post(format!("https://fal.run/{model}"))
                    .header("authorization", format!("Key {key}"))
                    .json(&body),
            )
            .await?;
            from_list(http, &reply["images"]).await?
        }
        "replicate" => {
            let (w, h) = dimensions(size);
            let body = json!({"input": {"prompt": prompt, "num_outputs": count, "aspect_ratio": ratio(w, h)}});
            let mut reply = post(
                http.post(format!(
                    "https://api.replicate.com/v1/models/{model}/predictions"
                ))
                .bearer_auth(&key)
                .header("prefer", "wait")
                .json(&body),
            )
            .await?;
            // `Prefer: wait` usually answers finished; otherwise poll.
            for _ in 0..60 {
                match reply["status"].as_str() {
                    Some("succeeded") => break,
                    Some("failed" | "canceled") => anyhow::bail!("Replicate: {}", reply["error"]),
                    _ => {}
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
                let url = reply["urls"]["get"].as_str().unwrap_or_default().to_owned();
                reply = post(http.get(url).bearer_auth(&key)).await?;
            }
            let output = match &reply["output"] {
                Value::String(url) => vec![json!(url)],
                Value::Array(list) => list.clone(),
                _ => Vec::new(),
            };
            from_list(http, &Value::Array(output)).await?
        }
        #[cfg(feature = "intl")]
        "bfl" => {
            let (w, h) = dimensions(size);
            let mut images = Vec::new();
            for _ in 0..count {
                let started = post(
                    http.post(format!("https://api.bfl.ai/v1/{model}"))
                        .header("x-key", &key)
                        .json(&json!({"prompt": prompt, "width": w, "height": h})),
                )
                .await?;
                let poll = started["polling_url"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                let mut url = None;
                for _ in 0..120 {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    let status = post(http.get(&poll).header("x-key", &key)).await?;
                    match status["status"].as_str() {
                        Some("Ready") => {
                            url = status["result"]["sample"].as_str().map(str::to_owned);
                            break;
                        }
                        Some("Error" | "Failed" | "Content Moderated" | "Request Moderated") => {
                            anyhow::bail!("Black Forest Labs: {}", status["status"])
                        }
                        _ => {}
                    }
                }
                let url = url.ok_or_else(|| anyhow::anyhow!("Black Forest Labs took too long"))?;
                images.push(download(http, &url).await?);
            }
            images
        }
        #[cfg(feature = "china")]
        "minimax" => {
            let (w, h) = dimensions(size);
            let body = json!({"model": model, "prompt": prompt, "n": count, "aspect_ratio": ratio(w, h), "response_format": "base64"});
            let reply = post(
                http.post(format!(
                    "{}/image_generation",
                    base("https://api.minimax.io/v1")
                ))
                .bearer_auth(&key)
                .json(&body),
            )
            .await?;
            reply["data"]["image_base64"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(decode)
                .collect::<anyhow::Result<_>>()?
        }
        other => anyhow::bail!("no image backend {other}"),
    };
    if images.is_empty() {
        anyhow::bail!("{} returned no image", backend.id);
    }
    std::fs::create_dir_all(out_dir)?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let mut files = Vec::new();
    for (i, bytes) in images.iter().enumerate() {
        let extension = match image::guess_format(bytes) {
            Ok(image::ImageFormat::Jpeg) => "jpg",
            Ok(image::ImageFormat::WebP) => "webp",
            _ => "png",
        };
        let path = out_dir.join(format!("image-{stamp}-{}.{extension}", i + 1));
        std::fs::write(&path, bytes)?;
        files.push(path);
    }
    Ok((files, format!("{}/{model}", backend.id)))
}

/// Sends the request; the reply's JSON, or the service's error.
async fn post(request: reqwest::RequestBuilder) -> anyhow::Result<Value> {
    let response = request.timeout(Duration::from_secs(300)).send().await?;
    let status = response.status();
    let text = response.text().await?;
    if !status.is_success() {
        let message = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| {
                v["error"]["message"]
                    .as_str()
                    .or(v["error"].as_str())
                    .or(v["detail"].as_str())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| text.chars().take(300).collect());
        anyhow::bail!("HTTP {}: {message}", status.as_u16());
    }
    Ok(serde_json::from_str(&text)?)
}

/// Images given as base64 (`b64_json`) or by URL, in a list.
async fn from_list(http: &reqwest::Client, list: &Value) -> anyhow::Result<Vec<Vec<u8>>> {
    let mut images = Vec::new();
    for item in list.as_array().into_iter().flatten() {
        if let Some(data) = item["b64_json"].as_str() {
            images.push(decode(data)?);
        } else if let Some(url) = item["url"].as_str().or(item.as_str()) {
            images.push(download(http, url).await?);
        }
    }
    Ok(images)
}

fn decode(data: &str) -> anyhow::Result<Vec<u8>> {
    let data = data.split_once("base64,").map_or(data, |(_, d)| d);
    Ok(base64::engine::general_purpose::STANDARD.decode(data.trim())?)
}

async fn download(http: &reqwest::Client, url: &str) -> anyhow::Result<Vec<u8>> {
    if let Some(data) = url.strip_prefix("data:") {
        return decode(data);
    }
    let response = http
        .get(url)
        .timeout(Duration::from_secs(120))
        .send()
        .await?
        .error_for_status()?;
    Ok(response.bytes().await?.to_vec())
}

/// `1536x1024` as numbers (1024×1024 when it doesn't read).
fn dimensions(size: &str) -> (u32, u32) {
    size.split_once(['x', 'X', '×'])
        .and_then(|(w, h)| Some((w.trim().parse().ok()?, h.trim().parse().ok()?)))
        .filter(|(w, h): &(u32, u32)| (64..=4096).contains(w) && (64..=4096).contains(h))
        .unwrap_or((1024, 1024))
}

/// The nearest common aspect ratio.
fn ratio(w: u32, h: u32) -> &'static str {
    let r = w as f32 / h as f32;
    [
        ("1:1", 1.0),
        ("16:9", 16. / 9.),
        ("9:16", 9. / 16.),
        ("4:3", 4. / 3.),
        ("3:4", 3. / 4.),
        ("3:2", 1.5),
        ("2:3", 2. / 3.),
    ]
    .into_iter()
    .min_by(|a, b| (a.1 - r).abs().total_cmp(&(b.1 - r).abs()))
    .map(|(name, _)| name)
    .unwrap_or("1:1")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_ratios_read_as_written() {
        assert_eq!(dimensions("1536x1024"), (1536, 1024));
        assert_eq!(dimensions("800 × 600"), (800, 600));
        assert_eq!(dimensions("huge"), (1024, 1024));
        assert_eq!(dimensions("99999x1"), (1024, 1024));
        assert_eq!(ratio(1920, 1080), "16:9");
        assert_eq!(ratio(1024, 1536), "2:3");
        assert_eq!(ratio(1000, 1000), "1:1");
    }

    #[test]
    fn image_model_names_a_backend_with_a_key() {
        let mut config = crate::config::Config {
            image_model: Some("nope/x".into()),
            ..Default::default()
        };
        let error = choose(&config).err().unwrap().to_string();
        assert!(
            error.contains("no backend \"nope\"") && error.contains("openai"),
            "{error}"
        );
        config.image_model = Some("fal/fal-ai/flux/schnell".into());
        config.provider.insert(
            "fal".into(),
            crate::config::ProviderConfig {
                api_key: Some("k".into()),
                ..Default::default()
            },
        );
        let (backend, model, key) = choose(&config).unwrap();
        assert_eq!(
            (backend.id, model.as_str(), key.as_str()),
            ("fal", "fal-ai/flux/schnell", "k")
        );
    }
}
