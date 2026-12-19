//! Save inline MCP images and binary glTF resources for the transcript. Only
//! the official studio transports may supply remote asset URLs to fetch.

use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::Url;
use serde_json::Value;
use std::time::Duration;

const MAX_BYTES: usize = 96 * 1024 * 1024;
const MAX_FILES: usize = 6;

#[derive(Default)]
pub struct Saved {
    pub files: Vec<String>,
    pub failed: bool,
}

fn asset_url(server: &str, text: &str, key: &str) -> Option<Url> {
    let domains: &[&str] = match server.trim_end_matches('/') {
        "https://mcp.meshy.ai/mcp" => &["meshy.ai"],
        "https://mcp.meshy.cn/mcp" => &["meshy.cn"],
        "https://msapi.tripo3d.ai/mcp" => &["tripo3d.ai", "tripo3d.com"],
        _ => return None,
    };
    let url = Url::parse(text).ok()?;
    let host = url.domain()?;
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || !domains
            .iter()
            .any(|d| host == *d || host.strip_suffix(d).is_some_and(|p| p.ends_with('.')))
    {
        return None;
    }
    let path = url.path().to_ascii_lowercase();
    let file = [".glb", ".png", ".webp", ".jpg", ".jpeg"]
        .iter()
        .any(|ext| path.ends_with(ext));
    (file
        || matches!(
            key,
            "glb"
                | "download_url"
                | "downloadUrl"
                | "image_url"
                | "imageUrl"
                | "thumbnail_url"
                | "preview_url"
                | "uri"
        ))
    .then_some(url)
}

fn urls(server: &str, key: &str, value: &Value, out: &mut Vec<Url>) {
    if out.len() >= 32 {
        return;
    }
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                if !matches!(k.as_str(), "data" | "blob" | "texture_urls") {
                    urls(server, k, v, out);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                urls(server, key, item, out);
            }
        }
        Value::String(text) if text.contains("https://") => {
            if key == "text"
                && let Ok(json @ (Value::Object(_) | Value::Array(_))) =
                    serde_json::from_str::<Value>(text)
            {
                urls(server, "", &json, out);
                return;
            }
            for (start, _) in text.match_indices("https://").take(64) {
                let candidate = text[start..]
                    .split([' ', '\n', '\r', '\t', '"', '<', '>', '`', ')', ']'])
                    .next()
                    .unwrap_or_default()
                    .trim_end_matches([',', '.']);
                if let Some(url) = asset_url(server, candidate, key)
                    && !out.contains(&url)
                {
                    out.push(url);
                    if out.len() == 32 {
                        break;
                    }
                }
            }
        }
        _ => {}
    }
}

async fn download(client: &reqwest::Client, url: Url, remaining: usize) -> Result<Vec<u8>> {
    let mut response = client.get(url).send().await?.error_for_status()?;
    ensure!(response.status().is_success(), "Unexpected redirect.");
    ensure!(
        response.content_length().unwrap_or(0) <= remaining as u64,
        "Asset too large."
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(bytes.len() + chunk.len() <= remaining, "Asset too large.");
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn save(bytes: &[u8]) -> Result<String> {
    let ext = if bytes.starts_with(b"glTF") {
        ensure!(
            bytes.len() >= 20
                && bytes[4..8] == 2u32.to_le_bytes()
                && bytes[8..12] == (bytes.len() as u32).to_le_bytes(),
            "Invalid GLB header."
        );
        "glb"
    } else {
        let format = image::guess_format(bytes)?;
        let ext = match format {
            image::ImageFormat::Png => "png",
            image::ImageFormat::Jpeg => "jpg",
            image::ImageFormat::WebP => "webp",
            _ => anyhow::bail!("Unsupported image format."),
        };
        let reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
        let (w, h) = reader.into_dimensions()?;
        ensure!(
            u64::from(w) * u64::from(h) <= 32_000_000,
            "Image too large."
        );
        ext
    };
    let dir = crate::config::data_dir().join("generated");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{}.{}", uuid::Uuid::new_v4(), ext));
    let mut options = std::fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    use std::io::Write;
    options.open(&path)?.write_all(bytes)?;
    Ok(path.display().to_string())
}

impl Saved {
    async fn add(&mut self, bytes: Result<Vec<u8>>, remaining: &mut usize) {
        let Ok(bytes) = bytes else {
            self.failed = true;
            return;
        };
        if bytes.len() > *remaining {
            self.failed = true;
            return;
        }
        *remaining -= bytes.len();
        match tokio::task::spawn_blocking(move || save(&bytes)).await {
            Ok(Ok(file)) => self.files.push(file),
            _ => self.failed = true,
        }
    }
}

pub async fn collect(server: Option<&str>, result: &Value) -> Saved {
    let mut saved = Saved::default();
    let mut remaining = MAX_BYTES;
    let mut attempts = 0;
    for item in result["content"].as_array().into_iter().flatten() {
        let (data, mime) = match item["type"].as_str() {
            Some("image") => (&item["data"], &item["mimeType"]),
            Some("resource") => (&item["resource"]["blob"], &item["resource"]["mimeType"]),
            _ => continue,
        };
        if let Some(data) = data.as_str()
            && matches!(
                mime.as_str(),
                Some("model/gltf-binary" | "image/png" | "image/jpeg" | "image/webp")
            )
        {
            if data.len() > remaining.div_ceil(3) * 4 {
                saved.failed = true;
                continue;
            }
            saved
                .add(STANDARD.decode(data).map_err(Into::into), &mut remaining)
                .await;
            attempts += 1;
            if attempts == MAX_FILES {
                return saved;
            }
        }
    }
    let Some(server) = server.filter(|_| cfg!(feature = "cloud")) else {
        return saved;
    };
    let mut links = Vec::new();
    urls(server, "", &result["structuredContent"], &mut links);
    urls(server, "", &result["content"], &mut links);
    if links.is_empty() {
        return saved;
    }
    links.sort_by_key(|u| !u.path().to_ascii_lowercase().ends_with(".glb"));
    // Never forward the MCP authorization headers or follow an unchecked redirect.
    let client = crate::network::configure(reqwest::Client::builder())
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(45))
        .build();
    if let Ok(client) = client {
        for url in links.into_iter().take(MAX_FILES - attempts) {
            saved
                .add(download(&client, url, remaining).await, &mut remaining)
                .await;
        }
    } else {
        saved.failed = true;
    }
    saved
}

/// Attachment handles resolve only to user images selected for this turn.
/// Never put the encoded image into tool arguments, logs or approval prompts.
async fn upload_bytes(session: &str, source: &str, images: &[String]) -> Result<Vec<u8>> {
    use anyhow::Context;
    if let Some(index) = source.strip_prefix("attachment:") {
        let data = index
            .parse::<usize>()
            .ok()
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| images.get(i))
            .context("No such reference image. Ask the user to attach it again.")?;
        return Ok(STANDARD.decode(data)?);
    }
    ensure!(
        images.is_empty(),
        "Use attachment:1 for the supplied reference. Do not substitute a generated image."
    );
    let path = std::path::Path::new(source);
    let dir = crate::config::data_dir().join("generated").join(session);
    ensure!(
        path.parent() == Some(dir.as_path())
            && path
                .file_name()
                .is_some_and(|s| s.to_string_lossy().starts_with("image-")),
        "Use attachment:1 for the supplied image or a path from generate_image in this session. Do not search the filesystem."
    );
    let meta = tokio::fs::symlink_metadata(path).await?;
    ensure!(
        meta.is_file() && (1..=20 * 1024 * 1024).contains(&meta.len()),
        "Expected a regular image up to 20 MiB."
    );
    Ok(tokio::fs::read(path).await?)
}

/// Keep the signed grant and required headers out of messages and hooks.
pub async fn upload_concept(
    ctx: &crate::tools::ToolContext,
    name: &str,
    input: &Value,
    images: &[String],
) -> anyhow::Result<String> {
    use anyhow::Context;
    let source = input["image_path"]
        .as_str()
        .context("Pass attachment:1 or an image_path from generate_image.")?;
    let bytes = upload_bytes(&ctx.session_id, source, images).await?;
    ensure!(
        (1..=20 * 1024 * 1024).contains(&bytes.len()),
        "Expected an image up to 20 MiB."
    );
    let mime = match image::guess_format(&bytes)? {
        image::ImageFormat::Png => "image/png",
        image::ImageFormat::Jpeg => "image/jpeg",
        image::ImageFormat::WebP => "image/webp",
        _ => anyhow::bail!("Tripo expects PNG, JPEG or WebP."),
    };
    let (result, server) = ctx
        .mcp
        .call_raw(
            name,
            serde_json::json!({"size_bytes":bytes.len(),"content_type":mime}),
        )
        .await?;
    ensure!(
        server.as_deref() == Some(TRIPO) && result["isError"] != true,
        "Tripo did not issue an image upload grant."
    );
    let parsed;
    let grant = if result["structuredContent"]["upload_grant"].is_object() {
        &result["structuredContent"]["upload_grant"]
    } else {
        parsed = serde_json::from_str::<Value>(&crate::mcp::render_content(&result))?;
        &parsed["upload_grant"]
    };
    let url = grant["upload_url"]
        .as_str()
        .and_then(upload_url)
        .context("Unexpected Tripo upload host.")?;
    let key = grant["object_key"]
        .as_str()
        .filter(|s| !s.is_empty())
        .context("Missing Tripo image key.")?;
    let client = crate::network::configure(reqwest::Client::builder())
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(90))
        .build()?;
    let mut request = client.put(url);
    let headers = grant["required_headers"]
        .as_object()
        .context("Missing Tripo upload headers.")?;
    for (header, value) in headers {
        request = request.header(
            header,
            value.as_str().context("Invalid Tripo upload header.")?,
        );
    }
    if !headers
        .keys()
        .any(|h| h.eq_ignore_ascii_case("content-type"))
    {
        request = request.header("Content-Type", mime);
    }
    let response = request
        .body(bytes)
        .send()
        .await
        .map_err(|e| e.without_url())?;
    ensure!(
        response.status().is_success(),
        "Tripo upload failed ({}). Keep the existing image.",
        response.status()
    );
    Ok(serde_json::json!({"object_key":key,"next":"Pass object_key as image_key to tripo_image_to_model."}).to_string())
}

pub const TRIPO: &str = "https://msapi.tripo3d.ai/mcp";
fn upload_url(raw: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    (url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.domain() == Some("tripo-data.s3.us-west-2.amazonaws.com"))
    .then_some(url)
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn tripo_handles_select_only_supplied_images() {
        let images = [STANDARD.encode(b"first"), STANDARD.encode(b"second")];
        assert_eq!(
            upload_bytes("test", "attachment:2", &images).await.unwrap(),
            b"second"
        );
        for source in [
            "attachment:0",
            "attachment:3",
            "attachment:../1",
            "/tmp/unknown.png",
        ] {
            assert!(upload_bytes("test", source, &images).await.is_err());
        }
        assert!(upload_bytes("test", "attachment:1", &[]).await.is_err());
    }

    #[test]
    fn grants_require_the_tripo_bucket() {
        assert!(
            upload_url("https://tripo-data.s3.us-west-2.amazonaws.com/input.png?sig=test")
                .is_some()
        );
        for url in [
            "http://tripo-data.s3.us-west-2.amazonaws.com/input.png",
            "https://tripo-data.s3.us-west-2.amazonaws.com.evil.test/a",
            "https://another.s3.us-west-2.amazonaws.com/file",
        ] {
            assert!(upload_url(url).is_none());
        }
    }

    #[test]
    fn only_match_media_from_the_corresponding_studio() {
        let meshy = "https://mcp.meshy.ai/mcp";
        let tripo = "https://msapi.tripo3d.ai/mcp";
        let link = "https://assets.meshy.ai/model.glb?sig=abc&expires=1";
        let mut links = Vec::new();
        urls(
            meshy,
            "",
            &json!({"model_urls":{"glb":link},"text":format!("[model]({link})")}),
            &mut links,
        );
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].as_str(), link);
        assert!(asset_url(tripo, link, "glb").is_none());
        assert!(asset_url(tripo, "https://cdn.tripo3d.ai/test.webp", "").is_some());
        for bad in [
            "https://notmeshy.ai/a.glb",
            "https://meshy.ai.example.org/a.glb",
            "http://meshy.ai/a.glb",
            "https://127.0.0.1/a.glb",
            "https://meshy.ai@localhost/a.glb",
        ] {
            assert!(asset_url(meshy, bad, "glb").is_none());
        }
        assert!(asset_url("https://elsewhere.test/mcp", link, "glb").is_none());
    }
}
