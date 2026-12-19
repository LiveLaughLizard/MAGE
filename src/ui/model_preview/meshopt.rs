//! Expand Studio's compressed buffer views in memory. Keep the original GLB
//! intact for downloads and never resolve an external buffer.
use anyhow::{Context, Result, bail, ensure};
use meshoptimizer as codec;
use serde_json::{Value, json};

const EXT: &str = "EXT_meshopt_compression";

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct View {
    buffer: usize,
    #[serde(default)]
    byte_offset: usize,
    byte_length: usize,
    byte_stride: usize,
    count: usize,
    mode: String,
    filter: Option<String>,
}

impl View {
    fn decode(&self, blob: &[u8], out: &mut [u8]) -> Result<()> {
        let (count, stride) = (self.count, self.byte_stride);
        ensure!(
            self.buffer == 0 && count > 0 && count.checked_mul(stride) == Some(out.len()),
            "Invalid meshopt layout"
        );
        let src = blob
            .get(self.byte_offset..)
            .and_then(|s| s.get(..self.byte_length))
            .context("Invalid meshopt range")?;
        match self.mode.as_str() {
            "ATTRIBUTES" if (4..=256).contains(&stride) && stride.is_multiple_of(4) => {
                codec::decode_vertex_buffer(out, count, stride, src, src.len())?;
                match self.filter.as_deref().unwrap_or("NONE") {
                    "NONE" => (),
                    "EXPONENTIAL" => codec::decode_filter_exp(out, count, stride)?,
                    "OCTAHEDRAL" => codec::decode_filter_oct(out, count, stride)?,
                    "QUATERNION" => codec::decode_filter_quat(out, count, stride)?,
                    _ => bail!("Unsupported meshopt filter"),
                }
            }
            "TRIANGLES" | "INDICES" if matches!(stride, 2 | 4) && count <= 4_500_000 => {
                let mut indices = vec![0u32; count];
                if self.mode == "TRIANGLES" {
                    codec::decode_index_buffer(&mut indices, count, src, src.len())?;
                } else {
                    codec::decode_index_sequence(&mut indices, count, src, src.len())?;
                }
                for (chunk, index) in out.chunks_exact_mut(stride).zip(indices) {
                    ensure!(stride == 4 || index <= u16::MAX as u32, "Index overflow");
                    chunk.copy_from_slice(&index.to_le_bytes()[..stride]);
                }
            }
            _ => bail!("Invalid meshopt mode or stride"),
        }
        Ok(())
    }
}

pub(super) fn parse(bytes: &[u8], limit: usize) -> Result<gltf::Gltf> {
    let glb = gltf::binary::Glb::from_slice(bytes)?;
    if !glb.json.windows(EXT.len()).any(|s| s == EXT.as_bytes()) {
        return Ok(gltf::Gltf::from_slice(bytes)?);
    }
    let mut root: Value = serde_json::from_slice(&glb.json)?;
    let mut blob = glb.bin.context("Missing model data")?.into_owned();
    let original = blob.len();
    let buffers = root["buffers"].as_array().context("Missing buffers")?;
    ensure!(
        !buffers.is_empty() && buffers.iter().all(|b| b.get("uri").is_none()),
        "External buffers are not supported"
    );
    for view in root["bufferViews"]
        .as_array_mut()
        .context("Missing views")?
    {
        let Some(ext) = view["extensions"].get(EXT) else {
            ensure!(view["buffer"] == 0, "Missing meshopt data");
            continue;
        };
        let compressed: View = serde_json::from_value(ext.clone())?;
        let len = view["byteLength"].as_u64().context("Missing view length")?;
        let start = blob.len().next_multiple_of(4);
        ensure!(
            len > 0 && len <= limit.saturating_sub(start) as u64,
            "Decoded model exceeds preview limit"
        );
        blob.resize(start + len as usize, 0);
        let (input, out) = blob.split_at_mut(start);
        compressed.decode(&input[..original], out)?;
        view["buffer"] = json!(0);
        view["byteOffset"] = json!(start);
        view["extensions"].as_object_mut().unwrap().remove(EXT);
    }
    root["buffers"] = json!([{"byteLength":blob.len()}]);
    for key in ["extensionsRequired", "extensionsUsed"] {
        if let Some(list) = root[key].as_array_mut() {
            list.retain(|e| e != EXT && e != "KHR_mesh_quantization");
        }
    }
    Ok(gltf::Gltf {
        document: gltf::Document::from_json(serde_json::from_value(root)?)?,
        blob: Some(blob),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_vertices_and_rejects_invalid_ranges() {
        let data = [1, 2, 3, 4, 5, 6, 7, 8];
        let mut bytes = [0; 512];
        let len = bytes.len();
        let size = codec::encode_vertex_buffer(&mut bytes, len, &data, 2, 4).unwrap();
        let mut view = View {
            buffer: 0,
            byte_offset: 0,
            byte_length: size,
            byte_stride: 4,
            count: 2,
            mode: "ATTRIBUTES".into(),
            filter: None,
        };
        let mut out = [0; 8];
        view.decode(&bytes, &mut out).unwrap();
        assert_eq!(out, data);
        view.byte_offset = usize::MAX;
        assert!(view.decode(&bytes, &mut out).is_err());
        view.count = usize::MAX;
        assert!(view.decode(&bytes, &mut out).is_err());
    }
}
