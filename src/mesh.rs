//! Mesh previews: reading the geometry of a Fallout 76 / Fallout 4 NIF (`BSTriShape` and its kin, with node transforms) and drawing
//! it with a small software renderer into a [`preview::Image`], so both frontends show a mesh the way they show a texture. A NIF
//! without geometry (a skeleton) is drawn as its bones. Each shape's diffuse texture is found through its material (`.bgsm`/`.bgem`) or
//! texture set and looked up in the mesh's archive, its `- Textures.ba2` sibling, the rest of the library and the game's `Data`, then
//! drawn on the triangles by their UVs. Ported from the original F76Manager's `NifMeshReader` (MIT); skinning is left out.

use crate::{ba2, preview::{self, Image}, tr};
use std::{collections::HashMap, path::{Path, PathBuf}, sync::Arc};
use anyhow::{Context, Result};

/// More vertices than this are not previewed.
pub const MAX_VERTICES: usize = 500_000;
const GEOMETRY: [&str; 4] = ["BSTriShape", "BSSubIndexTriShape", "BSMeshLODTriShape", "BSDynamicTriShape"];
const NODES: [&str; 3] = ["NiNode", "BSFadeNode", "BSLeafAnimNode"];

/// What a NIF holds that can be drawn: triangles in world space, or the bones of a skeleton (a position and a parent).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mesh {
    /// Vertex positions used for rendering.
    pub positions: Vec<[f32; 3]>,
    /// Triangle indices into the vertex array.
    pub triangles: Vec<[u32; 3]>,
    /// Bone positions and optional parent indices.
    pub bones: Vec<([f32; 3], Option<usize>)>,
    /// The node name of each of `bones` (a skeleton NIF's bone names) and its world transform (rows of x, y, z, translation).
    pub bone_names: Vec<String>,
    /// Bone world transforms as three-row affine matrices.
    pub bone_world: Vec<[[f32; 4]; 3]>,
    /// Shape count, vertices and triangles (or bones), for a caption.
    pub description: String,
    /// The center and radius to frame instead of the points' own, so an animation's frames are all framed alike.
    pub fixed_bounds: Option<([f32; 3], f32)>,
    /// Texture coordinates for every position (zero where a shape has none).
    pub uvs: Vec<[f32; 2]>,
    /// The shape each triangle belongs to, and per shape where its texture may be found and the texture once loaded.
    pub triangle_shape: Vec<u32>,
    /// Texture references for each shape.
    pub shape_textures: Vec<TextureRef>,
    /// Decoded images cached for each shape.
    pub textures: Vec<Option<Arc<Image>>>,
    /// Skinning, when any shape is weighted to bones (a body, armor): used to pose it with an animation.
    pub skin: Option<Skin>,
}

/// How each vertex follows the bones. Arrays run parallel to [`Mesh::positions`]; vertices of unskinned shapes have no weight.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Skin {
    /// Bone names, as each shape's skin instance lists them (a bone used by two shapes is listed for each, because each shape's skin
    /// data is in that shape's own space), the shape each entry belongs to, and each bone's ancestors in the NIF's node tree (nearest
    /// first), for helper bones a skeleton does not have.
    pub bones: Vec<String>,
    /// Shape index associated with each skin bone.
    pub bone_shape: Vec<u32>,
    /// Ancestor names used when matching a bone to a skeleton.
    pub ancestors: Vec<Vec<String>>,
    /// Each bone's skin transform from the NIF's `BSSkin::BoneData` (mesh space to bone space, rows of x, y, z, translation): the
    /// inverse of the bone's rest pose the body was skinned in.
    pub to_bone: Vec<Option<[[f32; 4]; 3]>>,
    /// Up to four bones per vertex (indices into `bones`) and their weights.
    pub joints: Vec<[u16; 4]>,
    /// Blend weights for the vertex's bone influences.
    pub weights: Vec<[f32; 4]>,
    /// Vertex positions as stored, before the node transforms: the bind pose the bones move.
    pub rest: Vec<[f32; 3]>,
    /// Whether each shape is skinned (an animation draws only those).
    pub skinned_shape: Vec<bool>,
}

/// What a shape's shader names: a material file and texture paths, the likely diffuse texture first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextureRef {
    /// Optional game material path.
    pub material: Option<String>,
    /// Texture paths recorded by the shape.
    pub textures: Vec<String>,
}

/// How the mesh is looked at: turned by `yaw` around the up axis, tilted by `pitch`, and magnified by `zoom`. Angles in degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    /// Horizontal rotation in degrees.
    pub yaw: f32,
    /// Vertical rotation in degrees.
    pub pitch: f32,
    /// Magnification factor.
    pub zoom: f32,
}
impl Default for Camera { fn default() -> Self { Self { yaw: 30.0, pitch: 20.0, zoom: 1.0 } } }
impl Camera {
    /// Adjust the view angles, wrapping yaw and limiting pitch.
    pub fn turned(self, yaw: f32, pitch: f32) -> Self { Self { yaw: (self.yaw + yaw).rem_euclid(360.0), pitch: (self.pitch + pitch).clamp(-89.0, 89.0), zoom: self.zoom } }
    /// Multiply zoom by the requested factor and clamp it to the supported range.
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

/// A shape as read: its own transform, vertex positions and UVs, triangles, and the block of its shader.
struct Shape { block: usize, transform: Transform, positions: Vec<[f32; 3]>, uvs: Vec<[f32; 2]>, triangles: Vec<[u32; 3]>, shader: i32, skin: i32, joints: Vec<[u8; 4]>, weights: Vec<[f32; 4]> }

fn read_shape(cursor: &mut Cursor, bs_version: u32, dynamic: bool) -> Result<Shape> {
    let transform = read_av_object(cursor)?;
    cursor.bytes(16)?; // bounding sphere
    if bs_version >= 155 { cursor.bytes(24)?; } // bounding box
    let skin = cursor.i32()?; let shader = cursor.i32()?; cursor.i32()?; // skin, shader, alpha
    let desc = cursor.u64()?;
    let triangle_count = cursor.u32()? as usize;
    let vertex_count = usize::from(cursor.u16()?);
    cursor.u32()?; // data size
    anyhow::ensure!(vertex_count > 0 && triangle_count <= 5_000_000, "the shape is empty or implausibly large");
    let stride = ((desc & 0xf) * 4) as usize;
    anyhow::ensure!((6..=128).contains(&stride), "unsupported vertex layout");
    let full_precision = (desc >> 44) & 0x400 != 0;
    anyhow::ensure!(if full_precision { stride >= 12 } else { stride >= 6 }, "unsupported vertex layout");
    let uv_at = (((desc >> 8) & 0xf) * 4) as usize;
    let has_uv = (desc >> 44) & 0x2 != 0 && uv_at + 4 <= stride;
    let skin_at = (((desc >> 28) & 0xf) * 4) as usize;
    let has_skin = (desc >> 44) & 0x40 != 0 && skin_at + 12 <= stride;
    let (mut positions, mut uvs) = (Vec::with_capacity(vertex_count), Vec::with_capacity(vertex_count));
    let (mut joints, mut weights) = (Vec::new(), Vec::new());
    for _ in 0..vertex_count {
        let vertex = cursor.bytes(stride)?;
        let mut inner = Cursor { data: vertex, at: 0 };
        positions.push(if full_precision { [inner.f32()?, inner.f32()?, inner.f32()?] } else { [inner.half()?, inner.half()?, inner.half()?] });
        uvs.push(if has_uv { let mut at = Cursor { data: vertex, at: uv_at }; [at.half()?, at.half()?] } else { [0.0; 2] });
        if has_skin {
            // four half-float weights, then the four bones they belong to (indices into the shape's skin instance)
            let mut at = Cursor { data: vertex, at: skin_at };
            weights.push([at.half()?, at.half()?, at.half()?, at.half()?]);
            joints.push([at.u8()?, at.u8()?, at.u8()?, at.u8()?]);
        }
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
    Ok(Shape { block: 0, transform, positions, uvs, triangles, shader, skin, joints, weights })
}

/// Length-prefixed (u32) printable strings inside a block, as material and texture paths are stored.
fn scan_strings(data: &[u8]) -> Vec<String> {
    let mut found = Vec::new();
    let mut at = 0;
    while at + 4 < data.len() {
        let length = u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]) as usize;
        if (2..=512).contains(&length) && at + 4 + length <= data.len() {
            let text = &data[at + 4..at + 4 + length];
            let text = text.strip_suffix(&[0]).unwrap_or(text);
            if !text.is_empty() && text.iter().all(|byte| (32..=126).contains(byte)) {
                found.push(String::from_utf8_lossy(text).replace('\\', "/"));
                at += 4 + length;
                continue;
            }
        }
        at += 1;
    }
    found
}
fn ends_with(path: &str, extension: &str) -> bool { path.to_ascii_lowercase().ends_with(extension) }
fn is_material(path: &str) -> bool { ends_with(path, ".bgsm") || ends_with(path, ".bgem") }
/// `.dds` paths with the diffuse (`_d`) ones first.
fn textures_diffuse_first(strings: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut textures: Vec<String> = Vec::new();
    for text in strings { if ends_with(&text, ".dds") && !textures.iter().any(|known| known.eq_ignore_ascii_case(&text)) { textures.push(text); } }
    textures.sort_by_key(|path| !path.to_ascii_lowercase().trim_end_matches(".dds").ends_with("_d"));
    textures
}

/// Read the mesh entry `name` of `archive`, with its textures looked up next to it and in `game_data`.
pub fn from_archive(archive: &Path, name: &str, game_data: Option<&Path>) -> Result<Mesh> {
    let mut mesh = read_nif(&ba2::read_entry(archive, name)?).with_context(|| format!("reading {name}"))?;
    mesh.load_textures(&Sources { archive: Some(archive), game_data });
    Ok(mesh)
}

/// Where a mesh's textures and materials are looked for.
pub struct Sources<'a> {
    /// Archive containing the source mesh and possibly its resources.
    pub archive: Option<&'a Path>,
    /// Game Data directory used for resource lookup.
    pub game_data: Option<&'a Path>,
}

/// A texture or material path the way archives store it: lower case, forward slashes, under `textures/` or `materials/`.
pub fn asset_key(path: &str) -> String {
    let mut key = path.replace('\\', "/").trim().trim_start_matches('/').trim_start_matches("./").to_lowercase();
    if let Some(cut) = ["materials/", "textures/"].iter().filter_map(|root| key.find(root)).min() { key = key[cut..].to_string(); }
    if key.ends_with(".dds") && !key.starts_with("textures/") { key = format!("textures/{key}"); }
    if (key.ends_with(".bgsm") || key.ends_with(".bgem")) && !key.starts_with("materials/") { key = format!("materials/{key}"); }
    key
}

/// The archives to search, in order: the mesh's own, its `- Textures.ba2` sibling, the others in its folder, then the game's.
fn search_archives(sources: &Sources) -> Vec<PathBuf> {
    let mut archives: Vec<PathBuf> = Vec::new();
    let ba2s_in = |dir: &Path| { let mut found: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path()).filter(|path| path.is_file() && crate::is_ba2_file(path)).collect(); found.sort(); found };
    if let Some(archive) = sources.archive {
        archives.push(archive.to_path_buf());
        if let (Some(dir), Some(stem)) = (archive.parent(), archive.file_stem().map(|stem| stem.to_string_lossy().into_owned())) {
            let base = stem.strip_suffix(" - Main").unwrap_or(&stem);
            archives.push(dir.join(format!("{base} - Textures.ba2")));
            archives.extend(ba2s_in(dir));
        }
    }
    if let Some(data) = sources.game_data { archives.extend(ba2s_in(data)); }
    let mut seen = std::collections::HashSet::new();
    archives.retain(|path| path.is_file() && seen.insert(path.clone()));
    archives
}

/// The bytes of the texture or material at `path`, from the first place that has it.
fn find_asset(path: &str, sources: &Sources, archives: &[PathBuf]) -> Option<Vec<u8>> {
    let key = asset_key(path);
    if key.is_empty() { return None; }
    if let Some(data) = sources.game_data { if let Ok(bytes) = std::fs::read(data.join(&key)) { return Some(bytes); } }
    archives.iter().find(|archive| ba2::index(archive).is_ok_and(|index| index.contains(&key))).and_then(|archive| ba2::read_entry(archive, &key).ok())
}

/// The diffuse texture a material names, following its template material when it names none (at most three deep).
fn material_diffuse(material: &str, sources: &Sources, archives: &[PathBuf], depth: usize) -> Option<String> {
    let bytes = find_asset(material, sources, archives)?;
    if !(bytes.starts_with(b"BGSM") || bytes.starts_with(b"BGEM")) { return None; }
    let strings = scan_strings(bytes.get(8..)?);
    let textures = textures_diffuse_first(strings.iter().cloned());
    if let Some(texture) = textures.into_iter().next() { return Some(texture); }
    let template = strings.into_iter().find(|text| is_material(text))?;
    if depth < 3 { material_diffuse(&template, sources, archives, depth + 1) } else { None }
}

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
    let strings = (0..string_count).map(|_| cursor.sized_string()).collect::<Result<Vec<_>>>()?;
    let group_count = cursor.u32()? as usize;
    cursor.bytes(group_count.checked_mul(4).context("implausible group count")?)?;

    let mut transforms: Vec<Option<Transform>> = vec![None; block_count];
    let mut shapes = Vec::new();
    let mut skipped = 0;
    let mut offset = cursor.at;
    let mut block_ranges = Vec::with_capacity(block_count);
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
                Ok(shape) => { transforms[block] = Some(shape.transform.clone()); shapes.push(Shape { block, ..shape }); }
                Err(_) => skipped += 1,
            }
        }
        block_ranges.push(offset..end);
        offset = end;
    }
    let kind_of = |block: usize| types.get(type_index[block]).map(String::as_str).unwrap_or_default();
    // a shape's texture: the shader's name (a material or a .dds), then paths stored in the shader and in its texture set
    let texture_ref = |shader: i32| -> TextureRef {
        let Some(shader) = usize::try_from(shader).ok().filter(|shader| *shader < block_count && kind_of(*shader).contains("ShaderProperty")) else { return TextureRef::default() };
        let data = &bytes[block_ranges[shader].clone()];
        let name = data.get(..4).and_then(|raw| usize::try_from(i32::from_le_bytes(raw.try_into().ok()?)).ok()).and_then(|index| strings.get(index)).map(|name| name.replace('\\', "/")).unwrap_or_default();
        let mut candidates = Vec::new();
        if ends_with(&name, ".dds") { candidates.push(name.clone()); }
        candidates.extend(scan_strings(data));
        for reference in data.as_chunks::<4>().0.iter().filter_map(|raw| usize::try_from(i32::from_le_bytes(*raw)).ok()).chain([shader + 1]) {
            if reference < block_count && kind_of(reference) == "BSShaderTextureSet" { candidates.extend(scan_strings(&bytes[block_ranges[reference].clone()])); }
        }
        TextureRef { material: is_material(&name).then_some(name), textures: textures_diffuse_first(candidates) }
    };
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

    // a skinned shape's bones: BSSkin::Instance lists node blocks, whose names are the bone names
    let block_name = |block: usize| -> String { bytes.get(block_ranges[block].start..block_ranges[block].start + 4).and_then(|raw| usize::try_from(i32::from_le_bytes(raw.try_into().ok()?)).ok()).and_then(|index| strings.get(index)).cloned().unwrap_or_default() };
    let ancestors_of = |block: usize| -> Vec<String> { let mut chain = Vec::new(); let mut at = parent[block]; while let Some(up) = at { if chain.len() > 64 { break; } chain.push(block_name(up)); at = parent[up]; } chain };
    // BSSkin::BoneData: per bone a bounding sphere (4 floats), then rotation (9), translation (3) and scale (1)
    let bone_data = |data: i32| -> Vec<Option<[[f32; 4]; 3]>> {
        let Some(data) = usize::try_from(data).ok().filter(|data| *data < block_count && kind_of(*data) == "BSSkin::BoneData") else { return Vec::new() };
        let mut reader = Cursor { data: &bytes[..block_ranges[data].end], at: block_ranges[data].start };
        let count = reader.u32().unwrap_or(0) as usize;
        (0..count.min(4096)).map_while(|_| {
            let values: Vec<f32> = (0..17).map_while(|_| reader.f32().ok()).collect();
            (values.len() == 17).then(|| { let (r, t, scale) = (&values[4..13], &values[13..16], values[16]); [[r[0] * scale, r[1] * scale, r[2] * scale, t[0]], [r[3] * scale, r[4] * scale, r[5] * scale, t[1]], [r[6] * scale, r[7] * scale, r[8] * scale, t[2]]] })
        }).map(Some).collect()
    };
    // (name, ancestors, skin transform) for each bone of a skin instance
    type SkinBone = (String, Vec<String>, Option<[[f32; 4]; 3]>);
    let skin_bones = |skin: i32| -> Option<Vec<SkinBone>> {
        let skin = usize::try_from(skin).ok().filter(|skin| *skin < block_count && kind_of(*skin) == "BSSkin::Instance")?;
        let mut reader = Cursor { data: &bytes[..block_ranges[skin].end], at: block_ranges[skin].start };
        reader.i32().ok()?; // skeleton root
        let transforms = bone_data(reader.i32().ok()?);
        let count = reader.u32().ok()? as usize;
        (count <= 4096).then(|| (0..count).map(|at| {
            let (name, ancestors) = reader.i32().ok().and_then(|bone| usize::try_from(bone).ok()).filter(|bone| *bone < block_count).map(|bone| (block_name(bone), ancestors_of(bone))).unwrap_or_default();
            (name, ancestors, transforms.get(at).copied().flatten())
        }).collect())
    };
    let mut skin = Skin::default();
    let mut any_skin = false;
    let mut mesh = Mesh::default();
    for (index, shape) in shapes.iter().enumerate() {
        let bones = if shape.joints.len() == shape.positions.len() { skin_bones(shape.skin) } else { None };
        skin.skinned_shape.push(bones.is_some());
        match bones {
            Some(names) => {
                any_skin = true;
                let local: Vec<u16> = names.iter().map(|(name, ancestors, to_bone)| { skin.bones.push(name.clone()); skin.bone_shape.push(index as u32); skin.ancestors.push(ancestors.clone()); skin.to_bone.push(*to_bone); (skin.bones.len() - 1) as u16 }).collect();
                skin.joints.extend(shape.joints.iter().map(|joint| joint.map(|bone| local.get(usize::from(bone)).copied().unwrap_or(0))));
                skin.weights.extend(shape.weights.iter().zip(&shape.joints).map(|(weight, joint)| { let mut w = *weight; for k in 0..4 { if usize::from(joint[k]) >= local.len() { w[k] = 0.0; } } w }));
                skin.rest.extend(&shape.positions);
            }
            None => {
                skin.joints.extend(std::iter::repeat_n([0; 4], shape.positions.len()));
                skin.weights.extend(std::iter::repeat_n([0.0; 4], shape.positions.len()));
                skin.rest.extend(shape.positions.iter().map(|point| to_world(shape.block, *point)));
            }
        }
        anyhow::ensure!(mesh.positions.len() + shape.positions.len() <= MAX_VERTICES, "the mesh has more than {MAX_VERTICES} vertices, too many to preview");
        let base = mesh.positions.len() as u32;
        mesh.positions.extend(shape.positions.iter().map(|point| to_world(shape.block, *point)));
        mesh.uvs.extend(&shape.uvs);
        mesh.triangles.extend(shape.triangles.iter().map(|triangle| triangle.map(|index| index + base)));
        mesh.triangle_shape.extend(std::iter::repeat_n(index as u32, shape.triangles.len()));
        mesh.shape_textures.push(texture_ref(shape.shader));
    }
    mesh.textures = vec![None; shapes.len()];
    if any_skin { mesh.skin = Some(skin); }
    let skipped_note = if skipped > 0 { tr!(", {skipped} shape(s) not read", skipped) } else { String::new() };
    if !shapes.is_empty() {
        mesh.description = tr!("{shapes} shape(s), {vertices} vertices, {triangles} triangles{skipped}", shapes = shapes.len(), vertices = mesh.positions.len(), triangles = mesh.triangles.len(), skipped = skipped_note);
        return Ok(mesh);
    }
    let nodes: Vec<usize> = (0..block_count).filter(|block| transforms[*block].as_ref().is_some_and(|transform| transform.is_node)).collect();
    anyhow::ensure!(!nodes.is_empty(), "{}", tr!("the NIF has no shapes this preview can draw{skipped}", skipped = skipped_note));
    mesh.bones = nodes.iter().map(|block| (to_world(*block, [0.0; 3]), parent[*block].and_then(|up| nodes.iter().position(|node| *node == up)))).collect();
    mesh.bone_names = nodes.iter().map(|block| block_name(*block)).collect();
    mesh.bone_world = nodes.iter().map(|block| {
        let origin = to_world(*block, [0.0; 3]);
        let axes = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|axis| { let p = to_world(*block, axis); [p[0] - origin[0], p[1] - origin[1], p[2] - origin[2]] });
        [0, 1, 2].map(|row| [axes[0][row], axes[1][row], axes[2][row], origin[row]])
    }).collect();
    mesh.description = tr!("skeleton, {bones} bones{skipped}", bones = mesh.bones.len(), skipped = skipped_note);
    Ok(mesh)
}

impl Mesh {
    /// Find and decode each shape's diffuse texture (see [`Sources`]) and note in the description how many were found.
    /// Add another mesh's shapes (with their textures and skinning) to this one, such as a head to a body.
    pub fn append(&mut self, other: Mesh) {
        let (vertices, shapes) = (self.positions.len() as u32, self.shape_textures.len() as u32);
        let shape_count = |mesh: &Mesh| mesh.shape_textures.len();
        // a mesh without skin data gets empty weights, so the arrays stay parallel
        let blank = |mesh: &Mesh| Skin { joints: vec![[0; 4]; mesh.positions.len()], weights: vec![[0.0; 4]; mesh.positions.len()], rest: mesh.positions.clone(), skinned_shape: vec![false; shape_count(mesh)], ..Skin::default() };
        if self.skin.is_none() && other.skin.is_some() { self.skin = Some(blank(self)); }
        if let Some(skin) = &mut self.skin {
            let theirs = other.skin.clone().unwrap_or_else(|| blank(&other));
            let entries = skin.bones.len() as u16;
            skin.bones.extend(theirs.bones);
            skin.bone_shape.extend(theirs.bone_shape.iter().map(|shape| shape + shapes));
            skin.ancestors.extend(theirs.ancestors);
            skin.to_bone.extend(theirs.to_bone);
            skin.joints.extend(theirs.joints.iter().map(|joints| joints.map(|joint| joint + entries)));
            skin.weights.extend(theirs.weights);
            skin.rest.extend(theirs.rest);
            skin.skinned_shape.extend(theirs.skinned_shape);
        }
        self.positions.extend(other.positions);
        self.uvs.extend(other.uvs);
        self.triangles.extend(other.triangles.iter().map(|triangle| triangle.map(|index| index + vertices)));
        self.triangle_shape.extend(other.triangle_shape.iter().map(|shape| shape + shapes));
        self.shape_textures.extend(other.shape_textures);
        self.textures.extend(other.textures);
    }
    /// Resolve and load the shape textures from the available sources.
    pub fn load_textures(&mut self, sources: &Sources) {
        if self.shape_textures.iter().all(|reference| reference.material.is_none() && reference.textures.is_empty()) { return; }
        let archives = search_archives(sources);
        let mut decoded: HashMap<String, Option<Arc<Image>>> = HashMap::new();
        for (shape, reference) in self.shape_textures.iter().enumerate() {
            let from_material = reference.material.as_deref().and_then(|material| material_diffuse(material, sources, &archives, 0));
            let image = from_material.iter().chain(&reference.textures).find_map(|path| {
                decoded.entry(asset_key(path)).or_insert_with(|| find_asset(path, sources, &archives).and_then(|bytes| preview::decode_dds(&bytes).ok()).map(Arc::new)).clone()
            });
            self.textures[shape] = image;
        }
        let (found, total) = (self.textures.iter().filter(|texture| texture.is_some()).count(), self.textures.len());
        self.description += &tr!(", textured {found} of {total} shape(s)", found, total);
    }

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
        for (index, triangle) in self.triangles.iter().enumerate() {
            let [a, b, c] = triangle.map(|index| projected[index as usize]);
            // the normal in view space (x right, y away, z up) for two-sided Lambert shading
            let [ax, ay, az] = triangle.map(|index| self.positions[index as usize]).map(|point| { let v = view(&point); [v[0], v[2], -v[1]] });
            let (u, v) = ([ay[0] - ax[0], ay[1] - ax[1], ay[2] - ax[2]], [az[0] - ax[0], az[1] - ax[1], az[2] - ax[2]]);
            let normal = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
            let length = (normal[0].powi(2) + normal[1].powi(2) + normal[2].powi(2)).sqrt();
            if length == 0.0 || !length.is_finite() { continue; }
            let shade = 0.25 + 0.75 * ((normal[0] * light[0] + normal[1] * light[1] + normal[2] * light[2]) / length).abs();
            let color = [(200.0 * shade) as u8, (205.0 * shade) as u8, (215.0 * shade) as u8, 255];
            let texture = self.triangle_shape.get(index).and_then(|shape| self.textures.get(*shape as usize)).and_then(Option::as_ref);
            let uv = triangle.map(|vertex| self.uvs.get(vertex as usize).copied().unwrap_or_default());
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
                if z < depth[at] {
                    depth[at] = z;
                    let pixel = match texture {
                        // orthographic, so screen-space barycentrics interpolate the UVs exactly; the texture repeats outside 0..1
                        Some(image) => {
                            let (u, v) = (w0 * uv[0][0] + w1 * uv[1][0] + w2 * uv[2][0], w0 * uv[0][1] + w1 * uv[1][1] + w2 * uv[2][1]);
                            let texel = image.rgb((u.rem_euclid(1.0) * image.width as f32) as u32, (v.rem_euclid(1.0) * image.height as f32) as u32, preview::View::Color);
                            [(f32::from(texel[0]) * shade) as u8, (f32::from(texel[1]) * shade) as u8, (f32::from(texel[2]) * shade) as u8, 255]
                        }
                        None => color,
                    };
                    rgba[at * 4..at * 4 + 4].copy_from_slice(&pixel);
                }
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
    #[test]
    fn appending_a_mesh_keeps_its_triangles_textures_and_skin_bones_its_own() {
        let skinned = |bone: &str, x: f32| Mesh { positions: vec![[x, 0.0, 0.0]; 3], uvs: vec![[0.0; 2]; 3], triangles: vec![[0, 1, 2]], triangle_shape: vec![0], shape_textures: vec![TextureRef::default()], textures: vec![None],
            skin: Some(Skin { bones: vec!["root".into(), bone.into()], bone_shape: vec![0, 0], ancestors: vec![Vec::new(); 2], to_bone: vec![None; 2], joints: vec![[1, 0, 0, 0]; 3], weights: vec![[1.0, 0.0, 0.0, 0.0]; 3], rest: vec![[x, 0.0, 0.0]; 3], skinned_shape: vec![true] }), ..Mesh::default() };
        let mut body = skinned("Spine", 0.0);
        body.append(skinned("HEAD", 9.0));
        assert_eq!(body.triangles, vec![[0, 1, 2], [3, 4, 5]]);
        assert_eq!((body.triangle_shape.clone(), body.shape_textures.len(), body.textures.len(), body.uvs.len()), (vec![0, 1], 2, 2, 6));
        let skin = body.skin.unwrap();
        assert_eq!(skin.bones, vec!["root", "Spine", "root", "HEAD"]);
        assert_eq!(skin.bone_shape, vec![0, 0, 1, 1], "the head's bones belong to its own shape");
        assert_eq!(skin.joints[3], [3, 2, 2, 2], "and its vertices point at them");
        assert_eq!((skin.rest.len(), skin.weights.len(), skin.skinned_shape.len()), (6, 6, 2));
    }

    use super::*;
    use super::sample_nif as nif;

    #[test]
    fn a_shape_is_read_and_moved_by_its_parent_node() {
        let mesh = read_nif(&nif(&[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 0.0, 10.0]], &[[0, 1, 2]], 5.0)).unwrap();
        assert_eq!(mesh.positions, vec![[0.0, 0.0, 5.0], [10.0, 0.0, 5.0], [0.0, 0.0, 15.0]]);
        assert_eq!(mesh.triangles, vec![[0, 1, 2]]);
        assert_eq!(mesh.description, "1 shape(s), 3 vertices, 1 triangles");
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
        assert_eq!(skeleton.description, "skeleton, 1 bones, 1 shape(s) not read", "a bad shape is skipped and the node is drawn as a bone");
    }

    #[test]
    fn asset_paths_and_diffuse_preference() {
        assert_eq!(asset_key("Data\\Textures\\Rock_D.DDS"), "textures/rock_d.dds");
        assert_eq!(asset_key("rock.bgsm"), "materials/rock.bgsm");
        assert_eq!(textures_diffuse_first(["a_n.dds".to_string(), "b.nif".into(), "a_d.dds".into(), "A_N.dds".into()]), vec!["a_d.dds".to_string(), "a_n.dds".into()]);
        let mut block = 10u32.to_le_bytes().to_vec(); block.extend(b"x\\y_d.dds\0"); block.extend([1, 2]);
        assert_eq!(scan_strings(&block), vec!["x/y_d.dds".to_string()]);
    }

    #[test]
    fn a_material_in_the_main_archive_finds_its_texture_in_the_textures_archive_and_the_mesh_is_drawn_with_it() {
        let dir = crate::test_util::TempDir::new("mesh-textures");
        // a 4x4 BC1 texture of pure red, as the game stores diffuse maps
        let mut dds = vec![0u8; 128];
        dds[..4].copy_from_slice(b"DDS ");
        for (at, value) in [(4, 124u32), (12, 4), (16, 4), (28, 1), (76, 32), (80, 4)] { dds[at..at + 4].copy_from_slice(&value.to_le_bytes()); }
        dds[84..88].copy_from_slice(b"DXT1");
        dds.extend([0x00, 0xF8, 0x00, 0xF8, 0, 0, 0, 0]);
        dir.write("tex/Textures/Rocks/rock_d.dds", &dds);
        let mut material = b"BGSM".to_vec(); material.extend(2u32.to_le_bytes());
        for path in ["Rocks\\rock_d.dds", "Rocks\\rock_n.dds"] { material.extend((path.len() as u32 + 1).to_le_bytes()); material.extend(path.as_bytes()); material.push(0); }
        dir.write("main/Materials/Rocks/rock.bgsm", &material);
        let library = dir.path().join("lib");
        std::fs::create_dir_all(&library).unwrap();
        ba2::pack(&dir.path().join("tex"), None, Some(&library.join("Pack - Textures.ba2"))).unwrap();
        ba2::pack(&dir.path().join("main"), Some(&library.join("Pack - Main.ba2")), None).unwrap();
        let mut mesh = read_nif(&nif(&[[-10.0, 0.0, -10.0], [10.0, 0.0, -10.0], [-10.0, 0.0, 10.0]], &[[0, 1, 2]], 0.0)).unwrap();
        mesh.shape_textures[0] = TextureRef { material: Some("Rocks\\rock.bgsm".into()), textures: Vec::new() };
        mesh.uvs = vec![[0.1, 0.1], [0.9, 0.1], [0.1, 0.9]];
        mesh.load_textures(&Sources { archive: Some(&library.join("Pack - Main.ba2")), game_data: None });
        assert!(mesh.textures[0].is_some(), "found through the material and the sibling archive");
        assert!(mesh.description.ends_with("textured 1 of 1 shape(s)"), "{}", mesh.description);
        let image = mesh.render(Camera { yaw: 0.0, pitch: 0.0, zoom: 1.0 }, 40, 40);
        let reddest = image.rgba.chunks(4).map(|pixel| i32::from(pixel[0]) - i32::from(pixel[1])).max().unwrap();
        assert!(reddest > 100, "the triangle shows the red texture");
    }

    #[test]
    fn camera_turns_wrap_and_tilt_and_zoom_stay_in_range() {
        let camera = Camera::default().turned(350.0, 200.0).zoomed(100.0);
        assert_eq!((camera.yaw, camera.pitch, camera.zoom), (20.0, 89.0, 20.0));
        assert_eq!(half_to_f32(0x3c00), 1.0);
        assert_eq!(half_to_f32(0xc000), -2.0);
    }
}
