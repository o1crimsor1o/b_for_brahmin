//! Mesh previews: reading the geometry of a Fallout 76 / Fallout 4 NIF (`BSTriShape` and its kin, with node transforms) and drawing
//! it with a small software renderer into a [`preview::Image`], so both frontends show a mesh the way they show a texture. A NIF
//! without geometry (a skeleton) is drawn as its bones. Ported from the original F76Manager's `NifMeshReader` (MIT); textures and
//! skinning are left out.

use crate::{ba2, preview::Image};
use std::path::Path;
use anyhow::{Context, Result};

/// More vertices than this are not previewed.
pub const MAX_VERTICES: usize = 500_000;
const GEOMETRY: [&str; 4] = ["BSTriShape", "BSSubIndexTriShape", "BSMeshLODTriShape", "BSDynamicTriShape"];
const NODES: [&str; 3] = ["NiNode", "BSFadeNode", "BSLeafAnimNode"];

/// What a NIF holds that can be drawn: triangles in world space, or the bones of a skeleton (a position and a parent).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mesh {
    pub positions: Vec<[f32; 3]>,
    pub triangles: Vec<[u32; 3]>,
    pub bones: Vec<([f32; 3], Option<usize>)>,
    /// Shape count, vertices and triangles (or bones), for a caption.
    pub description: String,
    /// The center and radius to frame instead of the points' own, so an animation's frames are all framed alike.
    pub fixed_bounds: Option<([f32; 3], f32)>,
}

/// How the mesh is looked at: turned by `yaw` around the up axis, tilted by `pitch`, and magnified by `zoom`. Angles in degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera { pub yaw: f32, pub pitch: f32, pub zoom: f32 }
impl Default for Camera { fn default() -> Self { Self { yaw: 30.0, pitch: 20.0, zoom: 1.0 } } }
impl Camera {
    pub fn turned(self, yaw: f32, pitch: f32) -> Self { Self { yaw: (self.yaw + yaw).rem_euclid(360.0), pitch: (self.pitch + pitch).clamp(-89.0, 89.0), zoom: self.zoom } }
    pub fn zoomed(self, factor: f32) -> Self { Self { zoom: (self.zoom * factor).clamp(0.2, 20.0), ..self } }
}

/// A bounds-checked little-endian reader over a NIF.
struct Cursor<'a> { data: &'a [u8], at: usize }
impl<'a> Cursor<'a> {
    fn bytes(&mut self, count: usize) -> Result<&'a [u8]> {
        let slice = self.data.get(self.at..self.at.checked_add(count).context("the NIF is cut short")?).context("the NIF is cut short")?;
        self.at += count;
        Ok(slice)
    }
    fn u8(&mut self) -> Result<u8> { Ok(self.bytes(1)?[0]) }
    fn u16(&mut self) -> Result<u16> { Ok(u16::from_le_bytes(self.bytes(2)?.try_into()?)) }
    fn u32(&mut self) -> Result<u32> { Ok(u32::from_le_bytes(self.bytes(4)?.try_into()?)) }
    fn i32(&mut self) -> Result<i32> { Ok(self.u32()? as i32) }
    fn u64(&mut self) -> Result<u64> { Ok(u64::from_le_bytes(self.bytes(8)?.try_into()?)) }
    fn f32(&mut self) -> Result<f32> { Ok(f32::from_le_bytes(self.bytes(4)?.try_into()?)) }
    fn half(&mut self) -> Result<f32> { Ok(half_to_f32(self.u16()?)) }
    fn sized_string(&mut self) -> Result<String> { let length = self.u32()? as usize; Ok(String::from_utf8_lossy(self.bytes(length)?).into_owned()) }
    fn export_string(&mut self) -> Result<()> { let length = self.u8()? as usize; self.bytes(length).map(|_| ()) }
}

fn half_to_f32(half: u16) -> f32 {
    let (sign, exponent, mantissa) = (half >> 15, i32::from((half >> 10) & 0x1f), f32::from(half & 0x3ff));
    let value = match exponent { 0 => mantissa / 1024.0 * 2f32.powi(-14), 31 => if mantissa == 0.0 { f32::INFINITY } else { f32::NAN }, _ => (1.0 + mantissa / 1024.0) * 2f32.powi(exponent - 15) };
    if sign == 0 { value } else { -value }
}

/// A node's or shape's transform: `world = rotation * (local * scale) + translation`, applied from the block up to the root.
#[derive(Clone, Debug)]
struct Transform { translation: [f32; 3], rotation: [f32; 9], scale: f32, children: Vec<usize>, is_node: bool }
impl Transform {
    fn apply(&self, point: [f32; 3]) -> [f32; 3] {
        let [x, y, z] = point.map(|value| value * self.scale);
        let r = &self.rotation;
        [r[0] * x + r[1] * y + r[2] * z + self.translation[0], r[3] * x + r[4] * y + r[5] * z + self.translation[1], r[6] * x + r[7] * y + r[8] * z + self.translation[2]]
    }
}

/// The NiAVObject fields every node and shape starts with.
fn read_av_object(cursor: &mut Cursor) -> Result<Transform> {
    cursor.i32()?; // name
    let extra = cursor.u32()? as usize;
    anyhow::ensure!(extra <= 10_000, "implausible extra data count");
    cursor.bytes(extra * 4)?;
    cursor.i32()?; // controller
    cursor.u32()?; // flags
    let translation = [cursor.f32()?, cursor.f32()?, cursor.f32()?];
    let mut rotation = [0.0; 9];
    for value in &mut rotation { *value = cursor.f32()?; }
    let scale = cursor.f32()?;
    cursor.i32()?; // collision object
    Ok(Transform { translation, rotation, scale, children: Vec::new(), is_node: false })
}

struct Shape { block: usize, positions: Vec<[f32; 3]>, triangles: Vec<[u32; 3]> }

/// A shape's own transform, its vertex positions and its triangles.
type ShapeParts = (Transform, Vec<[f32; 3]>, Vec<[u32; 3]>);

fn read_shape(cursor: &mut Cursor, bs_version: u32, dynamic: bool) -> Result<ShapeParts> {
    let transform = read_av_object(cursor)?;
    cursor.bytes(16)?; // bounding sphere
    if bs_version >= 155 { cursor.bytes(24)?; } // bounding box
    cursor.i32()?; cursor.i32()?; cursor.i32()?; // skin, shader, alpha
    let desc = cursor.u64()?;
    let triangle_count = cursor.u32()? as usize;
    let vertex_count = usize::from(cursor.u16()?);
    cursor.u32()?; // data size
    anyhow::ensure!(vertex_count > 0 && triangle_count <= 5_000_000, "the shape is empty or implausibly large");
    let stride = ((desc & 0xf) * 4) as usize;
    anyhow::ensure!((6..=128).contains(&stride), "unsupported vertex layout");
    let full_precision = (desc >> 44) & 0x400 != 0;
    anyhow::ensure!(if full_precision { stride >= 12 } else { stride >= 6 }, "unsupported vertex layout");
    let mut positions = Vec::with_capacity(vertex_count);
    for _ in 0..vertex_count {
        let vertex = cursor.bytes(stride)?;
        let mut inner = Cursor { data: vertex, at: 0 };
        positions.push(if full_precision { [inner.f32()?, inner.f32()?, inner.f32()?] } else { [inner.half()?, inner.half()?, inner.half()?] });
    }
    let mut triangles = Vec::with_capacity(triangle_count);
    for _ in 0..triangle_count {
        let triangle = [u32::from(cursor.u16()?), u32::from(cursor.u16()?), u32::from(cursor.u16()?)];
        anyhow::ensure!(triangle.iter().all(|index| (*index as usize) < vertex_count), "a triangle points past the vertices");
        triangles.push(triangle);
    }
    if dynamic && cursor.u32().unwrap_or(0) > 0 {
        // BSDynamicTriShape keeps full-precision positions (x, y, z, w) after the triangles
        if let Ok(data) = cursor.bytes(vertex_count * 16) {
            positions = data.as_chunks::<16>().0.iter().map(|chunk| [0, 4, 8].map(|at| f32::from_le_bytes([chunk[at], chunk[at + 1], chunk[at + 2], chunk[at + 3]]))).collect();
        }
    }
    Ok((transform, positions, triangles))
}

/// Read the mesh entry `name` of `archive`.
pub fn from_archive(archive: &Path, name: &str) -> Result<Mesh> { read_nif(&ba2::read_entry(archive, name)?).with_context(|| format!("reading {name}")) }

/// Read the drawable content of a NIF file.
pub fn read_nif(bytes: &[u8]) -> Result<Mesh> {
    let mut cursor = Cursor { data: bytes, at: 0 };
    let line_end = bytes.iter().take(64).position(|byte| *byte == b'\n').context("not a NIF file")?;
    anyhow::ensure!(bytes.starts_with(b"Gamebryo File Format"), "not a NIF file");
    cursor.at = line_end + 1;
    cursor.u32()?; // version
    anyhow::ensure!(cursor.u8()? == 1, "big-endian NIF files are not supported");
    cursor.u32()?; // user version
    let block_count = cursor.u32()? as usize;
    let bs_version = cursor.u32()?;
    anyhow::ensure!((1..=200_000).contains(&block_count), "implausible block count");
    cursor.export_string()?;
    if bs_version > 130 { cursor.u32()?; }
    if bs_version < 131 { cursor.export_string()?; }
    cursor.export_string()?;
    if bs_version >= 103 { cursor.export_string()?; }
    let type_count = usize::from(cursor.u16()?);
    let types = (0..type_count).map(|_| cursor.sized_string()).collect::<Result<Vec<_>>>()?;
    let type_index = (0..block_count).map(|_| cursor.u16().map(|index| usize::from(index & 0x7fff))).collect::<Result<Vec<_>>>()?;
    let sizes = (0..block_count).map(|_| cursor.u32().map(|size| size as usize)).collect::<Result<Vec<_>>>()?;
    let string_count = cursor.u32()? as usize;
    anyhow::ensure!(string_count <= 1_000_000, "implausible string count");
    cursor.u32()?;
    for _ in 0..string_count { cursor.sized_string()?; }
    let group_count = cursor.u32()? as usize;
    cursor.bytes(group_count.checked_mul(4).context("implausible group count")?)?;

    let mut transforms: Vec<Option<Transform>> = vec![None; block_count];
    let mut shapes = Vec::new();
    let mut skipped = 0;
    let mut offset = cursor.at;
    for block in 0..block_count {
        let end = offset.checked_add(sizes[block]).filter(|end| *end <= bytes.len()).context("a block runs past the end of the NIF")?;
        let kind = types.get(type_index[block]).map(String::as_str).unwrap_or_default();
        let mut reader = Cursor { data: &bytes[..end], at: offset };
        if NODES.contains(&kind) {
            if let Ok(mut node) = read_av_object(&mut reader) {
                let count = reader.u32().unwrap_or(0) as usize;
                node.children = (0..count.min(100_000)).map_while(|_| reader.i32().ok()).filter_map(|child| usize::try_from(child).ok()).collect();
                node.is_node = true;
                transforms[block] = Some(node);
            }
        } else if GEOMETRY.contains(&kind) {
            match read_shape(&mut reader, bs_version, kind == "BSDynamicTriShape") {
                Ok((transform, positions, triangles)) => { transforms[block] = Some(transform); shapes.push(Shape { block, positions, triangles }); }
                Err(_) => skipped += 1,
            }
        }
        offset = end;
    }
    let mut parent = vec![None; block_count];
    for (block, transform) in transforms.iter().enumerate() {
        for child in transform.iter().flat_map(|transform| &transform.children) { if *child < block_count && parent[*child].is_none() { parent[*child] = Some(block); } }
    }
    let to_world = |block: usize, mut point: [f32; 3]| {
        let mut current = Some(block);
        for _ in 0..64 {
            let Some(at) = current else { break };
            if let Some(transform) = &transforms[at] { point = transform.apply(point); }
            current = parent[at];
        }
        point
    };

    let mut mesh = Mesh::default();
    for shape in &shapes {
        anyhow::ensure!(mesh.positions.len() + shape.positions.len() <= MAX_VERTICES, "the mesh has more than {MAX_VERTICES} vertices, too many to preview");
        let base = mesh.positions.len() as u32;
        mesh.positions.extend(shape.positions.iter().map(|point| to_world(shape.block, *point)));
        mesh.triangles.extend(shape.triangles.iter().map(|triangle| triangle.map(|index| index + base)));
    }
    let skipped_note = if skipped > 0 { format!(", {skipped} shape{} not read", if skipped == 1 { "" } else { "s" }) } else { String::new() };
    if !shapes.is_empty() {
        mesh.description = format!("{} shape{}, {} vertices, {} triangles{skipped_note}", shapes.len(), if shapes.len() == 1 { "" } else { "s" }, mesh.positions.len(), mesh.triangles.len());
        return Ok(mesh);
    }
    let nodes: Vec<usize> = (0..block_count).filter(|block| transforms[*block].as_ref().is_some_and(|transform| transform.is_node)).collect();
    anyhow::ensure!(!nodes.is_empty(), "the NIF has no shapes this preview can draw{skipped_note}");
    mesh.bones = nodes.iter().map(|block| (to_world(*block, [0.0; 3]), parent[*block].and_then(|up| nodes.iter().position(|node| *node == up)))).collect();
    mesh.description = format!("skeleton, {} bones{skipped_note}", mesh.bones.len());
    Ok(mesh)
}

impl Mesh {
    fn points(&self) -> impl Iterator<Item = &[f32; 3]> { self.positions.iter().chain(self.bones.iter().map(|(point, _)| point)) }

    /// Draw the mesh into a `width` x `height` image: lit triangles with a depth buffer, or bones as lines, over a dark background.
    pub fn render(&self, camera: Camera, width: u32, height: u32) -> Image {
        let (width, height) = (width.max(1), height.max(1));
        let mut rgba = [28u8, 30, 34, 255].repeat((width * height) as usize);
        let mut depth = vec![f32::INFINITY; (width * height) as usize];
        let (center, radius) = self.fixed_bounds.unwrap_or_else(|| {
            let (mut low, mut high) = ([f32::MAX; 3], [f32::MIN; 3]);
            for point in self.points() { for axis in 0..3 { low[axis] = low[axis].min(point[axis]); high[axis] = high[axis].max(point[axis]); } }
            let center = [0, 1, 2].map(|axis| (low[axis] + high[axis]) / 2.0);
            (center, self.points().map(|point| (0..3).map(|axis| (point[axis] - center[axis]).powi(2)).sum::<f32>().sqrt()).fold(0.0f32, f32::max).max(1e-3))
        });
        let scale = 0.48 * width.min(height) as f32 / radius * camera.zoom;
        let (yaw, pitch) = (camera.yaw.to_radians(), camera.pitch.to_radians());
        // the game is Z-up: turn around Z, then tilt around the screen's X axis; depth grows away from the viewer
        let view = |point: &[f32; 3]| {
            let [x, y, z] = [0, 1, 2].map(|axis| point[axis] - center[axis]);
            let (x, y) = (x * yaw.cos() - y * yaw.sin(), x * yaw.sin() + y * yaw.cos());
            let (y, z) = (y * pitch.cos() + z * pitch.sin(), -y * pitch.sin() + z * pitch.cos());
            [width as f32 / 2.0 + x * scale, height as f32 / 2.0 - z * scale, y]
        };
        let projected: Vec<[f32; 3]> = self.positions.iter().map(view).collect();
        let light = { let length = (0.4f32 * 0.4 + 0.8 * 0.8 + 0.45 * 0.45).sqrt(); [-0.4 / length, -0.8 / length, 0.45 / length] };
        for triangle in &self.triangles {
            let [a, b, c] = triangle.map(|index| projected[index as usize]);
            // the normal in view space (x right, y away, z up) for two-sided Lambert shading
            let [ax, ay, az] = triangle.map(|index| self.positions[index as usize]).map(|point| { let v = view(&point); [v[0], v[2], -v[1]] });
            let (u, v) = ([ay[0] - ax[0], ay[1] - ax[1], ay[2] - ax[2]], [az[0] - ax[0], az[1] - ax[1], az[2] - ax[2]]);
            let normal = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
            let length = (normal[0].powi(2) + normal[1].powi(2) + normal[2].powi(2)).sqrt();
            if length == 0.0 || !length.is_finite() { continue; }
            let shade = 0.25 + 0.75 * ((normal[0] * light[0] + normal[1] * light[1] + normal[2] * light[2]) / length).abs();
            let color = [(200.0 * shade) as u8, (205.0 * shade) as u8, (215.0 * shade) as u8, 255];
            let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            if area.abs() < 1e-6 { continue; }
            let (x0, x1) = (a[0].min(b[0]).min(c[0]).floor().max(0.0) as u32, a[0].max(b[0]).max(c[0]).ceil().min(width as f32 - 1.0).max(0.0) as u32);
            let (y0, y1) = (a[1].min(b[1]).min(c[1]).floor().max(0.0) as u32, a[1].max(b[1]).max(c[1]).ceil().min(height as f32 - 1.0).max(0.0) as u32);
            for py in y0..=y1 { for px in x0..=x1 {
                let (sx, sy) = (px as f32 + 0.5, py as f32 + 0.5);
                let w0 = ((b[0] - sx) * (c[1] - sy) - (b[1] - sy) * (c[0] - sx)) / area;
                let w1 = ((c[0] - sx) * (a[1] - sy) - (c[1] - sy) * (a[0] - sx)) / area;
                let w2 = 1.0 - w0 - w1;
                if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 { continue; }
                let z = w0 * a[2] + w1 * b[2] + w2 * c[2];
                let at = (py * width + px) as usize;
                if z < depth[at] { depth[at] = z; rgba[at * 4..at * 4 + 4].copy_from_slice(&color); }
            } }
        }
        let mut plot = |x: f32, y: f32, color: [u8; 4]| { if x >= 0.0 && y >= 0.0 && (x as u32) < width && (y as u32) < height { let at = ((y as u32) * width + x as u32) as usize * 4; rgba[at..at + 4].copy_from_slice(&color); } };
        for (point, parent) in &self.bones {
            let from = view(point);
            if let Some(parent) = parent.and_then(|parent| self.bones.get(parent)) {
                let to = view(&parent.0);
                let steps = ((to[0] - from[0]).abs().max((to[1] - from[1]).abs()).ceil() as usize).clamp(1, 4096);
                for step in 0..=steps { let t = step as f32 / steps as f32; plot(from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t, [120, 200, 255, 255]); }
            }
            for (dx, dy) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)] { plot(from[0] + dx, from[1] + dy, [255, 210, 90, 255]); }
        }
        Image { width, height, rgba, description: self.description.clone() }
    }
}

#[doc(hidden)]
/// A small FO76-style NIF, for tests here and in the frontends: a root NiNode moved up by `lift` whose child is a BSTriShape with full-precision `positions`.
pub fn sample_nif(positions: &[[f32; 3]], triangles: &[[u16; 3]], lift: f32) -> Vec<u8> {
    let av = |out: &mut Vec<u8>, translation: [f32; 3]| {
        out.extend(0i32.to_le_bytes()); out.extend(0u32.to_le_bytes()); out.extend((-1i32).to_le_bytes()); out.extend(14u32.to_le_bytes());
        for value in translation { out.extend(value.to_le_bytes()); }
        for value in [1.0f32, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0] { out.extend(value.to_le_bytes()); }
        out.extend((-1i32).to_le_bytes());
    };
    let mut node = Vec::new();
    av(&mut node, [0.0, 0.0, lift]);
    node.extend(1u32.to_le_bytes()); node.extend(1i32.to_le_bytes());
    let mut shape = Vec::new();
    av(&mut shape, [0.0; 3]);
    shape.extend([0u8; 16 + 24]);
    for reference in [-1i32, -1, -1] { shape.extend(reference.to_le_bytes()); }
    let desc: u64 = 4 | (0x400u64 << 44); // 16-byte stride, full precision
    shape.extend(desc.to_le_bytes());
    shape.extend((triangles.len() as u32).to_le_bytes()); shape.extend((positions.len() as u16).to_le_bytes()); shape.extend(0u32.to_le_bytes());
    for point in positions { for value in point { shape.extend(value.to_le_bytes()); } shape.extend(0u32.to_le_bytes()); }
    for triangle in triangles { for index in triangle { shape.extend(index.to_le_bytes()); } }
    let mut out = b"Gamebryo File Format, Version 20.2.0.7\n".to_vec();
    out.extend(0x1402_0007u32.to_le_bytes()); out.push(1); out.extend(12u32.to_le_bytes()); out.extend(2u32.to_le_bytes()); out.extend(155u32.to_le_bytes());
    out.push(0); out.extend(0u32.to_le_bytes()); out.push(0); out.push(0);
    out.extend(2u16.to_le_bytes());
    for name in ["NiNode", "BSTriShape"] { out.extend((name.len() as u32).to_le_bytes()); out.extend(name.as_bytes()); }
    out.extend(0u16.to_le_bytes()); out.extend(1u16.to_le_bytes());
    out.extend((node.len() as u32).to_le_bytes()); out.extend((shape.len() as u32).to_le_bytes());
    out.extend(0u32.to_le_bytes()); out.extend(0u32.to_le_bytes()); out.extend(0u32.to_le_bytes());
    out.extend(node); out.extend(shape);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::sample_nif as nif;

    #[test]
    fn a_shape_is_read_and_moved_by_its_parent_node() {
        let mesh = read_nif(&nif(&[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 0.0, 10.0]], &[[0, 1, 2]], 5.0)).unwrap();
        assert_eq!(mesh.positions, vec![[0.0, 0.0, 5.0], [10.0, 0.0, 5.0], [0.0, 0.0, 15.0]]);
        assert_eq!(mesh.triangles, vec![[0, 1, 2]]);
        assert_eq!(mesh.description, "1 shape, 3 vertices, 1 triangles");
    }

    #[test]
    fn rendering_fills_the_triangle_and_leaves_the_background() {
        let mesh = read_nif(&nif(&[[-10.0, 0.0, -10.0], [10.0, 0.0, -10.0], [-10.0, 0.0, 10.0], [10.0, 0.0, 10.0]], &[[0, 1, 2], [1, 3, 2]], 0.0)).unwrap();
        let image = mesh.render(Camera { yaw: 0.0, pitch: 0.0, zoom: 1.0 }, 40, 40);
        let lit = |x: u32, y: u32| image.rgba[((y * 40 + x) * 4) as usize] > 40;
        assert!(lit(20, 20), "the middle of the square is drawn");
        assert!(!lit(1, 1), "the corner is background: the square is fitted inside the image");
        let edge_on = mesh.render(Camera { yaw: 90.0, pitch: 0.0, zoom: 1.0 }, 40, 40);
        assert!(edge_on.rgba.chunks(4).filter(|pixel| pixel[0] > 40).count() < 100, "turned 90 degrees the flat square is seen edge-on");
    }

    #[test]
    fn broken_files_are_refused() {
        assert!(read_nif(b"not a nif at all").is_err());
        let mut cut = nif(&[[0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]], &[[0, 1, 2]], 0.0);
        cut.truncate(cut.len() - 10);
        assert!(read_nif(&cut).is_err());
        let skeleton = read_nif(&nif(&[[0.0; 3]], &[[0, 0, 5]], 0.0)).unwrap();
        assert_eq!(skeleton.description, "skeleton, 1 bones, 1 shape not read", "a bad shape is skipped and the node is drawn as a bone");
    }

    #[test]
    fn camera_turns_wrap_and_tilt_and_zoom_stay_in_range() {
        let camera = Camera::default().turned(350.0, 200.0).zoomed(100.0);
        assert_eq!((camera.yaw, camera.pitch, camera.zoom), (20.0, 89.0, 20.0));
        assert_eq!(half_to_f32(0x3c00), 1.0);
        assert_eq!(half_to_f32(0xc000), -2.0);
    }
}
