//! Render the default pose of a self-contained GLB. Never resolve file or
//! network references. All mesh decoding and rasterization runs off the UI thread.

use anyhow::{Context, Result, ensure};
use glam::{Mat4, Vec2, Vec3};
use std::{io::Read, path::Path};

pub const WIDTH: usize = 420;
pub const HEIGHT: usize = 320;
const MAX_FILE: u64 = 96 * 1024 * 1024;

#[derive(Clone, Copy)]
struct Vertex {
    point: Vec3,
    normal: Vec3,
    color: Vec3,
    uv: Vec2,
}

struct Surface {
    vertices: Vec<Vertex>,
    indices: Vec<u32>,
    texture: Option<usize>,
}

#[derive(Default)]
pub(super) struct Model {
    surfaces: Vec<Surface>,
    textures: Vec<Option<image::RgbImage>>,
}

fn texture(
    source: gltf::image::Source<'_>,
    blob: &[u8],
    budget: &mut u64,
) -> Option<image::RgbImage> {
    let gltf::image::Source::View { view, .. } = source else {
        return None;
    };
    let bytes = blob.get(view.offset()..view.offset().checked_add(view.length())?)?;
    let (w, h) = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()?;
    if w == 0 || h == 0 {
        return None;
    }
    *budget = budget.checked_sub(w as u64 * h as u64)?;
    let image = image::load_from_memory(bytes).ok()?;
    Some(if w.max(h) > 2048 {
        image.thumbnail(2048, 2048).to_rgb8()
    } else {
        image.into_rgb8()
    })
}

impl Model {
    pub fn load(path: &Path) -> Result<Self> {
        let file = std::fs::File::open(path)?;
        ensure!(file.metadata()?.is_file(), "Expected a model file.");
        let mut bytes = Vec::new();
        file.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_FILE,
            "Model exceeds the 96 MiB preview limit."
        );
        Self::parse(&bytes)
    }

    fn parse(bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.starts_with(b"glTF"), "Expected a binary glTF model.");
        let gltf = super::meshopt::parse(bytes, MAX_FILE as usize).context("Invalid GLB model.")?;
        let blob = gltf
            .blob
            .as_deref()
            .context("Missing embedded model data.")?;
        ensure!(
            gltf.buffers().all(
                |b| matches!(b.source(), gltf::buffer::Source::Bin) && b.length() <= blob.len()
            ),
            "External buffers are not supported."
        );
        ensure!(
            gltf.accessors()
                .all(|a| a.count() <= 4_500_000 && a.count() > 0),
            "Unsupported accessor size."
        );
        let mut model = Self::default();
        let mut pixels = 32_000_000;
        model.textures = gltf
            .images()
            .take(64)
            .map(|img| texture(img.source(), blob, &mut pixels))
            .collect();
        let scene = gltf
            .default_scene()
            .or_else(|| gltf.scenes().next())
            .context("Missing model scene.")?;
        let mut stack: Vec<_> = scene.nodes().map(|n| (n, Mat4::IDENTITY)).collect();
        let mut seen = std::collections::HashSet::new();
        let mut low = Vec3::splat(f32::INFINITY);
        let mut high = -low;
        let mut remaining = 1_500_000usize;
        let mut indices_left = 4_500_000usize;
        while let Some((node, parent)) = stack.pop() {
            ensure!(
                seen.insert(node.index()) && seen.len() <= 10000,
                "Unsupported node hierarchy."
            );
            let world = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
            stack.extend(node.children().map(|child| (child, world)));
            let Some(mesh) = node.mesh() else { continue };
            let normals = world.inverse().transpose();
            for prim in mesh
                .primitives()
                .filter(|p| p.mode() == gltf::mesh::Mode::Triangles)
            {
                let reader = prim.reader(|_| Some(blob));
                let positions = reader
                    .read_positions()
                    .context("Export an uncompressed GLB to preview geometry.")?;
                remaining = remaining
                    .checked_sub(positions.len())
                    .context("Model exceeds the vertex limit.")?;
                let mat = prim.material().pbr_metallic_roughness();
                let base = Vec3::from_slice(&mat.base_color_factor());
                let map = mat.base_color_texture();
                let texture = map.as_ref().map(|t| t.texture().source().index());
                let mut uv = reader
                    .read_tex_coords(map.map_or(0, |t| t.tex_coord()))
                    .map(|u| u.into_f32());
                // Studio packs normals into signed normalized bytes. gltf's
                // read_normals assumes three f32s regardless of component type.
                let normal = prim.get(&gltf::Semantic::Normals);
                let mut packed = normal
                    .clone()
                    .filter(|a| a.data_type() == gltf::accessor::DataType::I8 && a.normalized())
                    .and_then(|a| gltf::accessor::Iter::<[i8; 3]>::new(a, |_| Some(blob)));
                let mut normal = normal
                    .filter(|a| a.data_type() == gltf::accessor::DataType::F32)
                    .and_then(|_| reader.read_normals());
                let mut color = reader.read_colors(0).map(|c| c.into_rgb_f32());
                let mut vertices = Vec::with_capacity(positions.len());
                for pos in positions {
                    let point = world.transform_point3(pos.into());
                    ensure!(point.is_finite(), "Invalid vertex.");
                    low = low.min(point);
                    high = high.max(point);
                    vertices.push(Vertex {
                        point,
                        normal: normal
                            .as_mut()
                            .and_then(Iterator::next)
                            .or_else(|| {
                                packed.as_mut()?.next().map(|n| n.map(|x| x as f32 / 127.0))
                            })
                            .map_or(Vec3::ZERO, |n| {
                                normals.transform_vector3(n.into()).normalize_or_zero()
                            }),
                        color: base
                            * color
                                .as_mut()
                                .and_then(Iterator::next)
                                .map_or(Vec3::ONE, Vec3::from),
                        uv: uv
                            .as_mut()
                            .and_then(Iterator::next)
                            .map_or(Vec2::ZERO, Vec2::from),
                    });
                }
                let indices: Vec<u32> = if let Some(indices) = reader.read_indices() {
                    indices.into_u32().collect()
                } else {
                    (0..vertices.len() as u32).collect()
                };
                indices_left = indices_left
                    .checked_sub(indices.len())
                    .context("Model exceeds the triangle limit.")?;
                ensure!(
                    indices.iter().all(|&i| (i as usize) < vertices.len()),
                    "Invalid model indices."
                );
                model.surfaces.push(Surface {
                    vertices,
                    indices,
                    texture,
                });
            }
        }
        let extent = (high - low).length();
        ensure!(
            extent.is_finite()
                && extent > 0.
                && model.surfaces.iter().any(|s| s.indices.len() >= 3),
            "No triangles to display. Try an uncompressed GLB."
        );
        let center = low + (high - low) * 0.5;
        for vertex in model.surfaces.iter_mut().flat_map(|s| &mut s.vertices) {
            vertex.point = (vertex.point - center) / extent;
        }
        Ok(model)
    }

    pub fn render(&self, camera: super::Camera) -> image::RgbaImage {
        let mut frame = image::RgbaImage::new(WIDTH as u32, HEIGHT as u32);
        let mut depth = vec![f32::NEG_INFINITY; WIDTH * HEIGHT];
        let rotation =
            glam::Quat::from_rotation_x(camera.pitch) * glam::Quat::from_rotation_y(camera.yaw);
        let scale = HEIGHT as f32 * camera.zoom;
        let light = Vec3::new(-0.45, 0.75, 0.55).normalize();
        let mut work = 80_000_000usize;
        for surface in &self.surfaces {
            let texture = surface.texture.and_then(|i| self.textures.get(i)?.as_ref());
            let verts: Vec<_> = surface
                .vertices
                .iter()
                .map(|v| {
                    let p = rotation * v.point;
                    Vertex {
                        point: Vec3::new(
                            p.x * scale + WIDTH as f32 * 0.5,
                            HEIGHT as f32 * 0.5 - p.y * scale,
                            p.z * scale,
                        ),
                        normal: rotation * v.normal,
                        ..*v
                    }
                })
                .collect();
            for face in surface.indices.as_chunks::<3>().0 {
                let [a, b, c] = face.map(|i| verts[i as usize]);
                let u = b.point - a.point;
                let v = c.point - a.point;
                let area = u.truncate().perp_dot(v.truncate());
                if area.abs() < 1e-5 {
                    continue;
                }
                let lo = a.point.min(b.point).min(c.point).floor().max(Vec3::ZERO);
                let hi = a.point.max(b.point).max(c.point).ceil().min(Vec3::new(
                    WIDTH as f32,
                    HEIGHT as f32,
                    0.,
                ));
                let (x0, x1, y0, y1) = (lo.x as usize, hi.x as usize, lo.y as usize, hi.y as usize);
                let Some(left) = work.checked_sub(x1.saturating_sub(x0) * y1.saturating_sub(y0))
                else {
                    return frame;
                };
                work = left;
                let flat = u.cross(v) * Vec3::new(1., -1., 1.);
                for y in y0..y1 {
                    for x in x0..x1 {
                        let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5) - a.point.truncate();
                        let wb = p.perp_dot(v.truncate()) / area;
                        let wc = u.truncate().perp_dot(p) / area;
                        let wa = 1. - wb - wc;
                        if wa.min(wb).min(wc) < -1e-5 {
                            continue;
                        }
                        let z = a.point.z + wb * u.z + wc * v.z;
                        let old = &mut depth[y * WIDTH + x];
                        if z <= *old {
                            continue;
                        }
                        *old = z;
                        let normal = a.normal * wa + b.normal * wb + c.normal * wc;
                        let mut normal = if normal.length_squared() > 0.01 {
                            normal
                        } else {
                            flat
                        }
                        .normalize_or_zero();
                        if normal.z < 0. {
                            normal = -normal;
                        }
                        let mut rgb = a.color * wa + b.color * wb + c.color * wc;
                        if let Some(tex) = texture {
                            let uv = a.uv * wa + b.uv * wb + c.uv * wc;
                            let sample =
                                |v: f32, n: u32| ((v.rem_euclid(1.) * n as f32) as u32).min(n - 1);
                            let pixel = tex
                                .get_pixel(sample(uv.x, tex.width()), sample(uv.y, tex.height()));
                            rgb *= Vec3::from_array(pixel.0.map(|c| c as f32 / 255.));
                        }
                        let [r, g, b] = (rgb * (0.42 + 0.58 * normal.dot(light).max(0.)) * 255.)
                            .to_array()
                            .map(|c| c as u8);
                        // GPUI's image atlas uses BGRA.
                        frame.put_pixel(x as u32, y as u32, image::Rgba([b, g, r, 255]));
                    }
                }
            }
        }
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::model_preview::Camera;

    #[test]
    #[ignore = "set MAGE_TEST_GLB to a local Tripo export"]
    fn studio_export() {
        let model = Model::load(Path::new(&std::env::var("MAGE_TEST_GLB").unwrap())).unwrap();
        assert!(model.textures.iter().any(Option::is_some));
        assert!(
            model
                .render(Camera::default())
                .pixels()
                .filter(|p| p[3] > 0)
                .count()
                > 100
        );
    }

    #[test]
    fn orbit_and_zoom_change_a_textured_models_projection() {
        let bytes = include_bytes!("../../../tests/data/gem.glb");
        let model = Model::parse(bytes).unwrap();
        assert!(model.textures[0].is_some());
        let camera = Camera::default();
        let original = model.render(camera);
        let count = |img: &image::RgbaImage| img.pixels().filter(|p| p[3] != 0).count();
        assert!(count(&original) > 5000);
        let turned = model.render(Camera {
            yaw: 0.9,
            pitch: -0.7,
            ..camera
        });
        assert!(original != turned);
        assert!(
            count(&model.render(Camera {
                zoom: 0.5,
                ..camera
            })) < count(&original) / 2
        );
        assert!(Model::parse(&bytes[..40]).is_err());
        assert!(Model::parse(b"not a model").is_err());
    }
}
