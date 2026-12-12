//! Animation previews: reading a Havok animation (`.hkx`) as Fallout 76 stores it (a `TAG0` tagfile holding a spline-compressed
//! clip), posing its skeleton frame by frame, and drawing each frame as bones through [`crate::mesh`]. An animation usually has no
//! skeleton of its own; then the actor's `characterassets/skeleton.hkx` is looked up in the same archive, in the game's `Data`
//! folder and in the game's animation archives. Ported from the original F76Manager's `HkxAnimationReader` (MIT). Old binary
//! packfiles and uncompressed clips are not read.

use crate::{ba2, mesh::{self, Camera, Mesh}, preview::Image, tr};
use anyhow::{Context, Result};
use std::{collections::HashMap, path::{Path, PathBuf}, sync::{Arc, Mutex, OnceLock}};

/// Longer clips are cut to this many seconds.
pub const MAX_SECONDS: f32 = 60.0;

// ---- the TAG0 tagfile object model

#[derive(Clone, Debug, Default)]
struct TagType { name: String, parent: Option<usize>, flags: u32, sub_type: u32, pointer: Option<usize>, byte_size: usize, members: Vec<(String, usize, usize)> }
#[derive(Clone, Copy, Debug)]
struct Item { kind: Option<usize>, offset: usize, count: usize }

/// A value as read: classes, arrays and pointers stay references into the data and are read when asked for.
#[derive(Clone, Debug)]
enum Value { Null, Int(i64), Float(f32), Text(String), Pointer(usize), Class(usize, usize), Array(usize), Tuple(Vec<Value>) }

/// `budget` is how many more values may be read: counts come from the file, so a crafted one must not make reading endless.
struct Doc<'a> { data: &'a [u8], types: Vec<TagType>, items: Vec<Item>, budget: std::cell::Cell<usize> }

mod sub { pub const STRING: u32 = 3; pub const INT: u32 = 4; pub const FLOAT: u32 = 5; pub const POINTER: u32 = 6; pub const CLASS: u32 = 7; pub const ARRAY: u32 = 8; pub const TUPLE: u32 = 0x28; pub const BOOL: u32 = 2; }

/// The most values one document may yield; real animations and skeletons need far fewer.
const MAX_VALUES: usize = 20_000_000;
/// The most poses (frames × tracks) a clip may decompress to, about 160 MB: a 1000-bone clip of a minute at 30 fps needs 1.8M.
const MAX_POSES: usize = 4_000_000;
fn poses_fit(frames: usize, tracks: usize) -> bool { frames.checked_mul(tracks).is_some_and(|poses| poses <= MAX_POSES) }
struct Reader<'a> { data: &'a [u8], at: usize }
impl Reader<'_> {
    fn byte(&mut self) -> Result<u32> { let value = *self.data.get(self.at).context("the tagfile is cut short")?; self.at += 1; Ok(u32::from(value)) }
    fn packed(&mut self) -> Result<u32> {
        if self.data.get(self.at..self.at + 5) == Some(&[0xe8, 0x7f, 0xff, 0xff, 0xff]) { self.at += 5; return Ok(u32::MAX); }
        let first = self.byte()?;
        Ok(if first & 0x80 == 0 { first }
        else if first & 0x40 == 0 { ((first << 8) | self.byte()?) & 0x3fff }
        else if first & 0x20 == 0 { ((first << 16) | (self.byte()? << 8) | self.byte()?) & 0x1f_ffff }
        else { ((first << 24) | (self.byte()? << 16) | (self.byte()? << 8) | self.byte()?) & 0x1fff_ffff })
    }
    fn u32_le(&mut self) -> Result<u32> { let bytes = self.data.get(self.at..self.at + 4).context("the tagfile is cut short")?; self.at += 4; Ok(u32::from_le_bytes(bytes.try_into()?)) }
    /// Open a section: returns its signature, where its payload starts and where it ends, and moves into the payload.
    fn section(&mut self, expected: &[&str]) -> Result<(String, usize, usize)> {
        let header = self.data.get(self.at..self.at + 8).context("the tagfile is cut short")?;
        let size = (u32::from_be_bytes(header[..4].try_into()?) & 0x3fff_ffff) as usize;
        let signature = String::from_utf8_lossy(&header[4..8]).into_owned();
        anyhow::ensure!(expected.contains(&signature.as_str()), "expected a {} section, found {signature}", expected.join("/"));
        let (start, end) = (self.at + 8, self.at + size);
        anyhow::ensure!(end <= self.data.len() && end >= start, "a tagfile section runs past the end");
        self.at = start;
        Ok((signature, start, end))
    }
}
fn null_strings(bytes: &[u8]) -> Vec<String> {
    let mut strings: Vec<String> = bytes.split(|byte| *byte == 0).map(|part| String::from_utf8_lossy(part).into_owned()).collect();
    if bytes.last() == Some(&0) { strings.pop(); }
    strings
}

impl<'a> Doc<'a> {
    fn parse(data: &'a [u8]) -> Result<Self> {
        let mut reader = Reader { data, at: 0 };
        let (signature, _, _) = reader.section(&["TAG0", "TCM0"])?;
        anyhow::ensure!(signature == "TAG0", "not a TAG0 object file");
        let (_, start, end) = reader.section(&["SDKV"])?;
        let version = String::from_utf8_lossy(&data[start..end.min(start + 8)]).into_owned();
        anyhow::ensure!(["20150100", "20160100", "20160200"].contains(&version.as_str()), "Havok version {version} is not supported");
        reader.at = end;
        let (_, data_start, data_end) = reader.section(&["DATA"])?;
        reader.at = data_end;
        let (signature, _, types_end) = reader.section(&["TYPE", "TCRF"])?;
        anyhow::ensure!(signature == "TYPE", "the tagfile needs an external type compendium");
        let (_, _, end) = reader.section(&["TPTR"])?; reader.at = end;
        let (_, start, end) = reader.section(&["TSTR"])?;
        let type_strings = null_strings(&data[start..end]); reader.at = end;
        let (_, _, end) = reader.section(&["TNAM", "TNA1"])?;
        let type_count = reader.packed()? as usize;
        anyhow::ensure!(type_count <= 100_000, "implausible type count");
        let mut types = vec![TagType::default(); type_count.max(1)];
        let name = |strings: &[String], index: u32| strings.get(index as usize).cloned().context("a name index is out of range");
        for kind in types.iter_mut().skip(1) {
            kind.name = name(&type_strings, reader.packed()?)?;
            for _ in 0..reader.packed()? { reader.packed()?; reader.packed()?; } // templates
        }
        reader.at = end;
        let (_, start, end) = reader.section(&["FSTR"])?;
        let field_strings = null_strings(&data[start..end]); reader.at = end;
        let (_, _, body_end) = reader.section(&["TBOD", "TBDY"])?;
        let index = |value: u32| -> Result<Option<usize>> { let value = value as usize; anyhow::ensure!(value < type_count.max(1), "a type index is out of range"); Ok((value != 0).then_some(value)) };
        while reader.at < body_end {
            let Some(at) = index(reader.packed()?)? else { continue };
            let parent = index(reader.packed()?)?;
            let flags = reader.packed()?;
            let kind = &mut types[at];
            kind.parent = parent; kind.flags = flags;
            if flags & 0x1 != 0 { kind.sub_type = reader.packed()?; }
            if flags & 0x2 != 0 && kind.sub_type & 0xf >= 6 { kind.pointer = index(reader.packed()?)?; }
            if flags & 0x4 != 0 { reader.packed()?; }
            if flags & 0x8 != 0 { kind.byte_size = reader.packed()? as usize; reader.packed()?; }
            if flags & 0x10 != 0 { reader.packed()?; }
            if flags & 0x20 != 0 {
                for _ in 0..reader.packed()? {
                    let member = name(&field_strings, reader.packed()?)?;
                    reader.packed()?;
                    let offset = reader.packed()? as usize;
                    let member_type = index(reader.packed()?)?.unwrap_or(0);
                    types[at].members.push((member, offset, member_type));
                }
            }
            if flags & 0x40 != 0 { for _ in 0..reader.packed()? { reader.packed()?; reader.packed()?; } }
            anyhow::ensure!(flags & 0x80 == 0, "unsupported type flag");
        }
        reader.at = types_end;
        reader.section(&["INDX"])?;
        let (_, _, items_end) = reader.section(&["ITEM"])?;
        let mut items = Vec::new();
        while reader.at + 12 <= items_end {
            let flag = reader.u32_le()?;
            let kind = index(flag & 0xff_ffff)?;
            let offset = data_start + reader.u32_le()? as usize;
            let count = reader.u32_le()? as usize;
            anyhow::ensure!(offset <= data_end, "an item points past the data");
            items.push(Item { kind, offset, count });
        }
        Ok(Self { data, types, items, budget: std::cell::Cell::new(MAX_VALUES) })
    }
    fn super_type(&self, mut kind: usize) -> usize {
        for _ in 0..64 { match self.types[kind].parent { Some(parent) if self.types[kind].flags & 0x1 == 0 => kind = parent, _ => break } }
        kind
    }
    fn number(&self, flags: u32, offset: usize) -> i64 {
        let bytes = |count: usize| self.data.get(offset..offset + count);
        let signed = flags & 0x200 != 0;
        if flags & 0x2000 != 0 { bytes(1).map_or(0, |b| if signed { i64::from(b[0] as i8) } else { i64::from(b[0]) }) }
        else if flags & 0x4000 != 0 { bytes(2).map_or(0, |b| { let v = [b[0], b[1]]; if signed { i64::from(i16::from_le_bytes(v)) } else { i64::from(u16::from_le_bytes(v)) } }) }
        else if flags & 0x8000 != 0 { bytes(4).map_or(0, |b| { let v = [b[0], b[1], b[2], b[3]]; if signed { i64::from(i32::from_le_bytes(v)) } else { i64::from(u32::from_le_bytes(v)) } }) }
        else if flags & 0x10000 != 0 { bytes(8).map_or(0, |b| i64::from_le_bytes(b.try_into().unwrap_or_default())) }
        else { 0 }
    }
    fn item_index(&self, offset: usize) -> Option<usize> {
        let index = u32::from_le_bytes(self.data.get(offset..offset + 4)?.try_into().ok()?) as usize;
        (index != 0 && index < self.items.len()).then_some(index)
    }
    fn read(&self, kind: usize, offset: usize, depth: usize) -> Value {
        if depth > 32 || self.budget.get() == 0 { return Value::Null; }
        self.budget.set(self.budget.get() - 1);
        let base = self.super_type(kind);
        let sub_type = self.types[base].sub_type;
        match sub_type & 0xff {
            sub::BOOL | sub::INT => Value::Int(self.number(sub_type, offset)),
            sub::FLOAT => self.data.get(offset..offset + 4).map_or(Value::Null, |b| Value::Float(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))),
            sub::STRING => Value::Text(self.item_index(offset).map(|item| self.elements(item, depth).iter().filter_map(|value| if let Value::Int(c) = value { Some(*c as u8 as char) } else { None }).filter(|c| *c != '\0').collect()).unwrap_or_default()),
            sub::POINTER => self.item_index(offset).map_or(Value::Null, Value::Pointer),
            sub::CLASS => Value::Class(kind, offset),
            sub::ARRAY => self.item_index(offset).map_or(Value::Tuple(Vec::new()), Value::Array),
            sub::TUPLE => {
                let Some(element) = self.types[base].pointer.filter(|element| self.super_type(*element) != base) else { return Value::Null };
                let size = self.types[self.super_type(element)].byte_size;
                // no more elements than the data after `offset` can hold
                let fits = self.data.len().saturating_sub(offset).checked_div(size).unwrap_or(0);
                Value::Tuple((0..((sub_type >> 8) as usize).min(fits)).map(|at| self.read(element, offset + at * size, depth + 1)).collect())
            }
            _ => Value::Null,
        }
    }
    fn elements(&self, item: usize, depth: usize) -> Vec<Value> {
        let Some(&Item { kind: Some(kind), offset, count }) = self.items.get(item) else { return Vec::new() };
        let stride = self.types[self.super_type(kind)].byte_size.max(1);
        (0..count.min(5_000_000)).map(|at| self.read(kind, offset + at * stride, depth + 1)).collect()
    }
    /// Follow pointers to the object they point at.
    fn resolve(&self, mut value: Value) -> Value {
        for _ in 0..16 { match value { Value::Pointer(item) => value = self.elements(item, 0).into_iter().next().unwrap_or(Value::Null), other => return other } }
        Value::Null
    }
    fn type_name(&self, value: &Value) -> &str { if let Value::Class(kind, _) = value { &self.types[*kind].name } else { "" } }
    fn field(&self, value: &Value, name: &str) -> Value {
        let Value::Class(kind, offset) = value else { return Value::Null };
        let mut chain = Vec::new();
        let mut at = Some(self.super_type(*kind));
        while let Some(kind) = at { chain.push(kind); at = self.types[kind].parent; if chain.len() > 64 { break; } }
        for kind in chain {
            if let Some((_, member_offset, member_type)) = self.types[kind].members.iter().find(|(member, _, _)| member == name) {
                return if *member_type == 0 { Value::Null } else { self.resolve(self.read(*member_type, offset + member_offset, 0)) };
            }
        }
        Value::Null
    }
    fn list(&self, value: &Value) -> Vec<Value> { match value { Value::Array(item) => self.elements(*item, 0).into_iter().map(|value| self.resolve(value)).collect(), Value::Tuple(values) => values.clone(), _ => Vec::new() } }
    fn int(&self, value: &Value) -> i64 { match value { Value::Int(number) => *number, Value::Float(number) => *number as i64, _ => 0 } }
    fn float(&self, value: &Value) -> f32 { match value { Value::Float(number) => *number, Value::Int(number) => *number as f32, _ => 0.0 } }
    fn floats(&self, value: &Value) -> Vec<f32> { self.list(value).iter().map(|value| self.float(value)).collect() }
    /// The `hkaAnimationContainer` among the root's named variants.
    fn container(&self) -> Option<Value> {
        let root = self.resolve(self.elements(1, 0).into_iter().next()?);
        self.list(&self.field(&root, "namedVariants")).into_iter().find_map(|variant| {
            let inner = self.field(&variant, "variant");
            let class_name = if let Value::Text(name) = self.field(&variant, "className") { name } else { String::new() };
            (self.type_name(&inner) == "hkaAnimationContainer" || class_name == "hkaAnimationContainer").then_some(inner)
        })
    }
}

// ---- skeletons, clips and posing

/// Translation, rotation (x, y, z, w) and scale of a bone, relative to its parent.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pose { t: [f32; 3], r: [f32; 4], s: [f32; 3] }
impl Default for Pose { fn default() -> Self { Self { t: [0.0; 3], r: [0.0, 0.0, 0.0, 1.0], s: [1.0; 3] } } }

/// Bone names, parent indices, and the reference pose used to pose a clip.
#[derive(Clone, Debug, Default)]
pub struct Skeleton { names: Vec<String>, parents: Vec<Option<usize>>, reference: Vec<Pose> }

struct Clip { duration: f32, tracks: usize, frames: usize, blocks: usize, frames_per_block: usize, mask_size: usize, block_offsets: Vec<usize>, data: Vec<u8>, track_to_bone: Vec<i64>, track_names: Vec<String> }

fn read_skeleton(doc: &Doc, container: &Value) -> Option<Skeleton> {
    let skeleton = doc.list(&doc.field(container, "skeletons")).into_iter().next()?;
    let names: Vec<String> = doc.list(&doc.field(&skeleton, "bones")).iter().map(|bone| if let Value::Text(name) = doc.field(bone, "name") { name } else { String::new() }).collect();
    if names.is_empty() { return None; }
    let mut parents: Vec<Option<usize>> = doc.list(&doc.field(&skeleton, "parentIndices")).iter().map(|value| usize::try_from(doc.int(value)).ok()).collect();
    let mut reference: Vec<Pose> = doc.list(&doc.field(&skeleton, "referencePose")).iter().map(|pose| {
        let (t, r, s) = (doc.floats(&doc.field(pose, "translation")), doc.floats(&doc.field(pose, "rotation")), doc.floats(&doc.field(pose, "scale")));
        let mut out = Pose::default();
        if t.len() >= 3 { out.t = [t[0], t[1], t[2]]; }
        if r.len() >= 4 { out.r = [r[0], r[1], r[2], r[3]]; }
        if s.len() >= 3 { out.s = [s[0], s[1], s[2]]; }
        out
    }).collect();
    parents.resize(names.len(), None);
    reference.resize(names.len(), Pose::default());
    Some(Skeleton { names, parents, reference })
}

fn read_clip(doc: &Doc, container: &Value) -> Option<Clip> {
    let animation = doc.list(&doc.field(container, "animations")).into_iter().find(|animation| doc.type_name(animation) == "hkaSplineCompressedAnimation")?;
    let number = |name: &str| doc.int(&doc.field(&animation, name)).max(0) as usize;
    let tracks = number("numberOfTransformTracks");
    let mut clip = Clip {
        duration: doc.float(&doc.field(&animation, "duration")), tracks, frames: number("numFrames"), blocks: number("numBlocks"),
        frames_per_block: number("maxFramesPerBlock"), mask_size: number("maskAndQuantizationSize"),
        block_offsets: doc.list(&doc.field(&animation, "blockOffsets")).iter().map(|value| doc.int(value).max(0) as usize).collect(),
        data: doc.list(&doc.field(&animation, "data")).iter().map(|value| doc.int(value) as u8).collect(),
        track_to_bone: Vec::new(), track_names: Vec::new(),
    };
    if clip.frames_per_block == 0 { clip.frames_per_block = 256; }
    if clip.mask_size == 0 { clip.mask_size = (4 * tracks).div_ceil(4) * 4; }
    if tracks == 0 || clip.frames == 0 || clip.blocks == 0 || clip.block_offsets.is_empty() || clip.data.is_empty() { return None; }
    if let Some(binding) = doc.list(&doc.field(container, "bindings")).into_iter().next() {
        clip.track_to_bone = doc.list(&doc.field(&binding, "transformTrackToBoneIndices")).iter().map(|value| doc.int(value)).collect();
    }
    clip.track_names = doc.list(&doc.field(&animation, "annotationTracks")).iter().map(|track| if let Value::Text(name) = doc.field(track, "trackName") { name } else { String::new() }).collect();
    Some(clip)
}

fn align(offset: usize, to: usize) -> usize { offset.div_ceil(to) * to }
fn f32_at(data: &[u8], at: usize) -> f32 { data.get(at..at + 4).map_or(0.0, |b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])) }
fn u16_at(data: &[u8], at: usize) -> u16 { data.get(at..at + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]])) }
fn normalize(q: [f32; 4]) -> [f32; 4] { let m = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt(); if m < 1e-10 { [0.0, 0.0, 0.0, 1.0] } else { q.map(|c| c / m) } }

/// Read one compressed quaternion: 32-, 40- and 48-bit packings and full floats.
fn read_quat(format: u32, data: &[u8], at: &mut usize) -> [f32; 4] {
    let byte = |offset: usize| u64::from(data.get(offset).copied().unwrap_or(0));
    let place = |shift: u64, w: f32, v: [f32; 3]| match shift { 0 => [w, v[0], v[1], v[2]], 1 => [v[0], w, v[1], v[2]], 2 => [v[0], v[1], w, v[2]], _ => [v[0], v[1], v[2], w] };
    match format {
        0 => {
            let value = (0..4).fold(0u64, |acc, i| acc | byte(*at + i) << (8 * i)) as u32; *at += 4;
            let r_mask = (1u32 << 10) - 1;
            let r = ((value >> 18) & r_mask) as f32 / r_mask as f32;
            let r = 1.0 - r * r;
            let phi_theta = (value & 0x3ffff) as f32;
            let phi = phi_theta.sqrt().floor();
            let theta = if phi > 0.0 { std::f32::consts::FRAC_PI_4 * (phi_theta - phi * phi) / phi } else { 0.0 };
            let phi = std::f32::consts::FRAC_PI_2 / 511.0 * phi;
            let magnitude = (1.0 - r * r).max(0.0).sqrt();
            let mut q = [phi.sin() * theta.cos() * magnitude, phi.sin() * theta.sin() * magnitude, phi.cos() * magnitude, r];
            for (i, sign) in [0x1000_0000u32, 0x2000_0000, 0x4000_0000, 0x8000_0000].iter().enumerate() { if value & sign != 0 { q[i] = -q[i]; } }
            normalize(q)
        }
        2 => {
            let (x, y, z) = (u16_at(data, *at), u16_at(data, *at + 2), u16_at(data, *at + 4)); *at += 6;
            let (mask, half) = ((1 << 15) - 1, ((1 << 15) - 1) >> 1);
            let shift = u64::from(((y >> 14) & 2) | ((x >> 15) & 1));
            let v = [x, y, z].map(|raw| (i32::from(raw & mask) - half) as f32 * 0.000_043_161);
            let mut w = (1.0 - (v[0] * v[0] + v[1] * v[1] + v[2] * v[2])).max(0.0).sqrt();
            if z >> 15 != 0 { w = -w; }
            normalize(place(shift, w, v))
        }
        5 => { let q = [0, 4, 8, 12].map(|o| f32_at(data, *at + o)); *at += 16; normalize(q) }
        _ => {
            let raw = (0..5).fold(0u64, |acc, i| acc | byte(*at + i) << (8 * i)); *at += 5;
            let v = [0, 12, 24].map(|shift| (((raw >> shift) & 0xfff) as f32 - 2049.0) * 0.000_345_436);
            let mut w = (1.0 - (v[0] * v[0] + v[1] * v[1] + v[2] * v[2])).max(0.0).sqrt();
            if (raw >> 38) & 1 != 0 { w = -w; }
            normalize(place((raw >> 36) & 3, w, v))
        }
    }
}
fn quat_align(format: u32) -> usize { match format { 1 => 1, 2 => 2, _ => 4 } }

fn knot_span(degree: usize, value: f32, points: usize, knots: &[f32]) -> usize {
    if points == 0 { return 0; }
    if value >= knots.get(points).copied().unwrap_or(f32::MAX) { return points - 1; }
    let (mut low, mut high) = (degree, points);
    let mut mid = (low + high) / 2;
    for _ in 0..100 {
        let (here, next) = (knots.get(mid).copied().unwrap_or(0.0), knots.get(mid + 1).copied().unwrap_or(f32::MAX));
        if value < here { high = mid; } else if value >= next { low = mid; } else { break; }
        mid = (low + high) / 2;
    }
    mid
}
fn basis(span: usize, degree: usize, t: f32, knots: &[f32]) -> Vec<f32> {
    let knot = |index: usize| knots.get(index).copied().unwrap_or(0.0);
    let mut n = vec![0.0; degree + 1];
    n[0] = 1.0;
    for i in 1..=degree {
        for j in (0..i).rev() {
            let (hi, lo) = (knot(span + i - j), knot(span.wrapping_sub(j)));
            let a = if span >= j && hi - lo >= 1e-10 { (t - lo) / (hi - lo) } else { 0.0 };
            let tmp = n[j] * a;
            if j + 1 < n.len() { n[j + 1] += n[j] - tmp; }
            n[j] = tmp;
        }
    }
    n
}
/// Evaluate a B-spline of `N`-component control points at `t`.
fn spline<const N: usize>(degree: usize, t: f32, knots: &[f32], points: &[[f32; N]]) -> [f32; N] {
    if points.len() == 1 { return points[0]; }
    let span = knot_span(degree, t, points.len(), knots);
    let weights = basis(span, degree, t, knots);
    let mut out = [0.0; N];
    for (i, weight) in weights.iter().enumerate() {
        if let Some(point) = span.checked_sub(i).and_then(|index| points.get(index)) { for d in 0..N { out[d] += point[d] * weight; } }
    }
    out
}

/// One block's samples of a translation or scale: `fallback` on axes that are not stored.
fn read_vec3_block(data: &[u8], at: &mut usize, flags: u32, quantized16: bool, frames: usize, fallback: f32) -> (Vec<[f32; 3]>, bool) {
    let kind = |axis: u32| if (flags >> (axis + 4)) & 1 != 0 { 2 } else if (flags >> axis) & 1 != 0 { 1 } else { 0 };
    let mut authored = false;
    if (0..3).any(|axis| kind(axis) == 2) {
        let items = usize::from(u16_at(data, *at));
        let degree = usize::from(data.get(*at + 2).copied().unwrap_or(0));
        *at += 3;
        let knots: Vec<f32> = (0..items + degree + 2).map(|k| f32::from(data.get(*at + k).copied().unwrap_or(0))).collect();
        *at = align(*at + knots.len(), 4);
        let mut ranges = [(0u8, fallback, fallback); 3];
        for axis in 0..3 {
            match kind(axis) {
                2 => { authored = true; ranges[axis as usize] = (2, f32_at(data, *at), f32_at(data, *at + 4)); *at += 8; }
                1 => { authored = true; let value = f32_at(data, *at); ranges[axis as usize] = (1, value, value); *at += 4; }
                _ => {}
            }
        }
        let mut points = vec![[fallback; 3]; items + 1];
        for point in &mut points { for axis in 0..3 {
            let (kind, low, high) = ranges[axis];
            if kind != 2 { point[axis] = low; continue; }
            point[axis] = if quantized16 { let v = low + (high - low) * f32::from(u16_at(data, *at)) / 65535.0; *at += 2; v } else { let v = low + (high - low) * f32::from(data.get(*at).copied().unwrap_or(0)) / 255.0; *at += 1; v };
        } }
        *at = align(*at, 4);
        ((0..frames).map(|frame| spline(degree, frame as f32, &knots, &points)).collect(), authored)
    } else {
        let mut value = [fallback; 3];
        for axis in 0..3 { if kind(axis) == 1 { authored = true; value[axis as usize] = f32_at(data, *at); *at += 4; } }
        *at = align(*at, 4);
        (vec![value; frames], authored)
    }
}
fn read_rotation_block(data: &[u8], at: &mut usize, flags: u32, format: u32, frames: usize) -> (Vec<[f32; 4]>, bool) {
    let alignment = quat_align(format);
    let out = if (flags >> 4) & 0xf != 0 {
        let items = usize::from(u16_at(data, *at));
        let degree = usize::from(data.get(*at + 2).copied().unwrap_or(0));
        *at += 3;
        let knots: Vec<f32> = (0..items + degree + 2).map(|k| f32::from(data.get(*at + k).copied().unwrap_or(0))).collect();
        *at = align(*at + knots.len(), alignment);
        let mut points: Vec<[f32; 4]> = Vec::with_capacity(items + 1);
        for _ in 0..=items {
            let mut q = read_quat(format, data, at);
            // keep neighbouring control points in the same hemisphere so the spline does not take the long way round
            if let Some(previous) = points.last() { if previous[0] * q[0] + previous[1] * q[1] + previous[2] * q[2] + previous[3] * q[3] < 0.0 { q = q.map(|c| -c); } }
            points.push(q);
        }
        ((0..frames).map(|frame| normalize(spline(degree, frame as f32, &knots, &points))).collect(), true)
    } else if flags & 0xf != 0 {
        *at = align(*at, alignment);
        (vec![read_quat(format, data, at); frames], true)
    } else { (vec![[0.0, 0.0, 0.0, 1.0]; frames], false) };
    *at = align(*at, 4);
    out
}

/// Every frame's pose of every track, and which parts of each track the clip sets.
fn decompress(clip: &Clip) -> (Vec<Vec<Pose>>, Vec<[bool; 3]>) {
    let mut frames = vec![vec![Pose::default(); clip.tracks]; clip.frames];
    let mut authored = vec![[false; 3]; clip.tracks];
    for block in 0..clip.blocks {
        let Some(&start) = clip.block_offsets.get(block) else { break };
        let first = block * (clip.frames_per_block - 1);
        if first >= clip.frames || start >= clip.data.len() { continue; }
        let count = clip.frames_per_block.min(clip.frames - first);
        let masks: Vec<[u8; 4]> = (0..clip.tracks).map(|track| { let at = start + track * 4; clip.data.get(at..at + 4).map_or([0; 4], |b| [b[0], b[1], b[2], b[3]]) }).collect();
        let mut at = start + clip.mask_size;
        for (track, mask) in masks.iter().enumerate() {
            let (position, rotation, scale) = (u32::from(mask[1]), u32::from(mask[2]), u32::from(mask[3]));
            let (positions, has_t) = read_vec3_block(&clip.data, &mut at, position, mask[0] & 0x3 != 0, count, 0.0);
            let (rotations, has_r) = read_rotation_block(&clip.data, &mut at, rotation, u32::from((mask[0] >> 2) & 0xf), count);
            let (scales, has_s) = read_vec3_block(&clip.data, &mut at, scale, (mask[0] >> 6) & 0x3 != 0, count, 1.0);
            authored[track] = [authored[track][0] || has_t, authored[track][1] || has_r, authored[track][2] || has_s];
            for local in 0..count {
                if let Some(frame) = frames.get_mut(first + local) { frame[track] = Pose { t: positions[local], r: rotations[local], s: scales[local] }; }
            }
        }
    }
    (frames, authored)
}

fn mul_quat(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    normalize([a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1], a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0], a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3], a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2]])
}
fn rotate(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let [qx, qy, qz, qw] = q;
    let (ix, iy, iz, iw) = (qw * v[0] + qy * v[2] - qz * v[1], qw * v[1] + qz * v[0] - qx * v[2], qw * v[2] + qx * v[1] - qy * v[0], -qx * v[0] - qy * v[1] - qz * v[2]);
    [ix * qw + iw * -qx + iy * -qz - iz * -qy, iy * qw + iw * -qy + iz * -qx - ix * -qz, iz * qw + iw * -qz + ix * -qy - iy * -qx]
}
/// World positions of every bone for one frame's local poses.
#[cfg(test)]
fn world_positions(skeleton: &Skeleton, locals: &[Pose]) -> Vec<[f32; 3]> { world_poses(skeleton, locals).into_iter().map(|pose| pose.t).collect() }
/// World transforms of every bone for one frame's local poses.
fn world_poses(skeleton: &Skeleton, locals: &[Pose]) -> Vec<Pose> {
    let mut world: Vec<Pose> = Vec::with_capacity(locals.len());
    for (bone, local) in locals.iter().enumerate() {
        let pose = match skeleton.parents[bone].filter(|parent| *parent < bone) {
            Some(parent) => { let up = world[parent]; let scaled = [local.t[0] * up.s[0], local.t[1] * up.s[1], local.t[2] * up.s[2]]; let moved = rotate(up.r, scaled);
                Pose { t: [up.t[0] + moved[0], up.t[1] + moved[1], up.t[2] + moved[2]], r: mul_quat(up.r, local.r), s: [up.s[0] * local.s[0], up.s[1] * local.s[1], up.s[2] * local.s[2]] } }
            None => *local,
        };
        world.push(pose);
    }
    world
}

/// A 3x4 affine matrix, rows of (x, y, z, translation).
type Affine = [[f32; 4]; 3];
fn affine(pose: &Pose) -> Affine {
    let axes = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|axis| rotate(pose.r, axis));
    let mut out = [[0.0; 4]; 3];
    for row in 0..3 { for column in 0..3 { out[row][column] = axes[column][row] * pose.s[column]; } out[row][3] = pose.t[row]; }
    out
}
fn compose(a: &Affine, b: &Affine) -> Affine {
    let mut out = [[0.0; 4]; 3];
    for row in 0..3 { for column in 0..4 {
        out[row][column] = (0..3).map(|k| a[row][k] * b[k][column]).sum::<f32>() + if column == 3 { a[row][3] } else { 0.0 };
    } }
    out
}
fn invert(m: &Affine) -> Affine {
    let [a, b, c] = [m[0][0], m[0][1], m[0][2]]; let [d, e, f] = [m[1][0], m[1][1], m[1][2]]; let [g, h, i] = [m[2][0], m[2][1], m[2][2]];
    let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    if det.abs() < 1e-12 { return [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]]; }
    let r = [[(e * i - f * h) / det, (c * h - b * i) / det, (b * f - c * e) / det], [(f * g - d * i) / det, (a * i - c * g) / det, (c * d - a * f) / det], [(d * h - e * g) / det, (b * g - a * h) / det, (a * e - b * d) / det]];
    let t = [m[0][3], m[1][3], m[2][3]];
    let mut out = [[0.0; 4]; 3];
    for row in 0..3 { for column in 0..3 { out[row][column] = r[row][column]; } out[row][3] = -(0..3).map(|k| r[row][k] * t[k]).sum::<f32>(); }
    out
}
fn apply(m: &Affine, p: [f32; 3]) -> [f32; 3] { [0, 1, 2].map(|row| m[row][0] * p[0] + m[row][1] * p[1] + m[row][2] * p[2] + m[row][3]) }

// ---- the public part

/// A posed skeleton over time: bone positions for every frame.
#[derive(Clone, Debug)]
pub struct Animation {
    parents: Vec<Option<usize>>,
    frames: Vec<Vec<[f32; 3]>>,
    /// Playback duration in seconds.
    pub duration: f32,
    /// Caption identifying the animation and its source.
    pub description: String,
    bounds: ([f32; 3], f32),
    /// Bone world transforms per frame and the inverse of each bone's rest (reference) transform, for posing a body.
    world: Vec<Vec<Pose>>, inverse_rest: Vec<Affine>, names: Vec<String>,
    /// The actor's body; each of its skin bones is mapped to the skeleton bone it follows, with the constant part of its skin matrix
    /// (see [`attach_body`]).
    body: Option<(Mesh, Vec<Option<usize>>, Vec<Affine>)>,
}

impl Animation {
    /// Number of poses available for playback.
    pub fn frame_count(&self) -> usize { self.frames.len() }
    /// The frame to show `seconds` into playback, looping.
    pub fn frame_at(&self, seconds: f32) -> usize {
        if self.frames.len() <= 1 || self.duration <= 0.0 { return 0; }
        ((seconds.rem_euclid(self.duration) / self.duration) * (self.frames.len() - 1) as f32).round() as usize
    }
    /// Whether a body mesh is posed (otherwise the bones are drawn).
    pub fn has_body(&self) -> bool { self.body.is_some() }
    /// The body posed at `frame`: each vertex moved by its bones' change from the rest pose, weighted. Unskinned shapes are left out.
    fn posed_body(&self, frame: usize) -> Option<Mesh> {
        let (body, map, fixed) = self.body.as_ref()?;
        let skin = body.skin.as_ref()?;
        let world = &self.world[frame.min(self.world.len() - 1)];
        let matrices: Vec<Option<Affine>> = map.iter().zip(fixed).map(|(bone, fixed)| bone.map(|bone| compose(&affine(&world[bone]), fixed))).collect();
        let positions: Vec<[f32; 3]> = skin.rest.iter().enumerate().map(|(vertex, rest)| {
            let (mut sum, mut total) = ([0.0f32; 3], 0.0f32);
            for k in 0..4 {
                let weight = skin.weights[vertex][k];
                let Some(Some(matrix)) = matrices.get(usize::from(skin.joints[vertex][k])) else { continue };
                if weight <= 0.0 { continue; }
                let moved = apply(matrix, *rest);
                for axis in 0..3 { sum[axis] += moved[axis] * weight; }
                total += weight;
            }
            if total > 0.0 { sum.map(|value| value / total) } else { *rest }
        }).collect();
        let keep: Vec<usize> = (0..body.triangles.len()).filter(|triangle| body.triangle_shape.get(*triangle).and_then(|shape| skin.skinned_shape.get(*shape as usize)).copied().unwrap_or(false)).collect();
        Some(Mesh { positions, triangles: keep.iter().map(|at| body.triangles[*at]).collect(), triangle_shape: keep.iter().map(|at| body.triangle_shape[*at]).collect(), uvs: body.uvs.clone(), textures: body.textures.clone(), fixed_bounds: Some(self.bounds), ..Mesh::default() })
    }
    /// Draw frame `frame`: the posed body when there is one, otherwise the bones. Every frame is framed the same way, so the actor moves
    /// instead of the view.
    pub fn render(&self, frame: usize, camera: Camera, width: u32, height: u32) -> Image {
        if let Some(body) = self.posed_body(frame) { return body.render(camera, width, height); }
        let positions = &self.frames[frame.min(self.frames.len() - 1)];
        let mesh = Mesh { bones: positions.iter().zip(&self.parents).map(|(point, parent)| (*point, *parent)).collect(), description: self.description.clone(), fixed_bounds: Some(self.bounds), ..Mesh::default() };
        mesh.render(camera, width, height)
    }
}

/// What an HKX holds when it is not something to play.
fn not_an_animation(bytes: &[u8]) -> Option<&'static str> {
    let has = |text: &str| bytes.windows(text.len()).any(|window| window == text.as_bytes());
    if has("hkaSplineCompressedAnimation") || has("hkaInterleavedUncompressedAnimation") { return None; }
    if has("hkbBehaviorGraph") { Some("a behavior graph") } else if has("hkbCharacterData") || has("hkbCharacterStringData") { Some("a character setup") } else if has("hkbProjectData") || has("hkbProjectStringData") { Some("behavior project data") } else { None }
}
fn is_tagfile(bytes: &[u8]) -> bool { bytes.starts_with(b"TAG0") || bytes.get(4..8) == Some(b"TAG0") }

/// The skeleton stored in a skeleton HKX.
pub fn read_skeleton_file(bytes: &[u8]) -> Result<Skeleton> {
    anyhow::ensure!(is_tagfile(bytes), "only Havok tagfiles (as Fallout 76 ships them) are read");
    let doc = Doc::parse(bytes)?;
    doc.container().and_then(|container| read_skeleton(&doc, &container)).context("no skeleton in this file")
}

/// Where to look for a skeleton the animation does not carry: the archive it came from and the game's `Data` folder.
pub struct Sources<'a> {
    /// Archive to search for the actor's skeleton or body.
    pub archive: Option<&'a Path>,
    /// Game Data directory to search for additional actor files.
    pub game_data: Option<&'a Path>,
}

/// `meshes/actors/<name>/` from an entry path, which is where the actor's skeleton lives.
fn actor_root(name: &str) -> Option<String> {
    let lower = name.replace('\\', "/").to_lowercase();
    let at = lower.find("meshes/actors/")? + "meshes/actors/".len();
    let slash = lower[at..].find('/')? + at;
    Some(lower[..=slash].to_string())
}
fn find_skeleton(name: &str, sources: &Sources) -> Option<(Arc<Skeleton>, String)> {
    /// Skeletons already looked up, by entry path and game folder; `None` remembers a miss.
    type Cache = Mutex<HashMap<(String, Option<PathBuf>), Option<Arc<Skeleton>>>>;
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let root = actor_root(name)?;
    // the actor's own skeleton; first-person clips use the first-person one; human-based actors (Scorched and others) the human one
    let mut candidates: Vec<String> = ["characterassets/skeleton.hkx", "characterassets/skeleton_female.hkx", "character assets/skeleton.hkx"].iter().map(|tail| format!("{root}{tail}")).collect();
    if name.replace('\\', "/").to_lowercase().contains("/_1stperson/") { candidates.insert(0, "meshes/actors/character/_1stperson/characterassets/skeleton.hkx".into()); }
    candidates.push("meshes/actors/character/characterassets/skeleton.hkx".into());
    candidates.dedup();
    for candidate in candidates {
        let key = (candidate.clone(), sources.game_data.map(Path::to_path_buf));
        if let Some(cached) = CACHE.get_or_init(Default::default).lock().ok().and_then(|cache| cache.get(&key).cloned()) {
            if let Some(skeleton) = cached { return Some((skeleton, candidate)); }
            continue;
        }
        let mut archives: Vec<PathBuf> = sources.archive.map(Path::to_path_buf).into_iter().collect();
        let mut loose = None;
        if let Some(data) = sources.game_data {
            loose = Some(data.join(&candidate));
            let mut game: Vec<PathBuf> = std::fs::read_dir(data).into_iter().flatten().flatten().map(|entry| entry.path())
                .filter(|path| path.file_name().map(|name| name.to_string_lossy().to_lowercase()).is_some_and(|name| name.ends_with(".ba2") && name.contains("animations"))).collect();
            game.sort();
            archives.extend(game);
        }
        let found = loose.filter(|path| path.is_file()).and_then(|path| std::fs::read(path).ok()).and_then(|bytes| read_skeleton_file(&bytes).ok())
            .or_else(|| archives.iter().find_map(|archive| ba2::read_entry(archive, &candidate).ok().and_then(|bytes| read_skeleton_file(&bytes).ok())))
            .map(Arc::new);
        if let Ok(mut cache) = CACHE.get_or_init(Default::default).lock() { cache.insert(key, found.clone()); }
        if let Some(skeleton) = found { return Some((skeleton, candidate)); }
    }
    None
}

/// Read an HKX: an animation is posed on its own skeleton or the actor's; a skeleton file is shown in its rest pose.
pub fn read_hkx(bytes: &[u8], name: &str, sources: &Sources) -> Result<Animation> {
    if let Some(what) = not_an_animation(bytes) { anyhow::bail!("{name} is {what}, not an animation"); }
    anyhow::ensure!(is_tagfile(bytes), "{name} is an older Havok packfile; only tagfiles (as Fallout 76 ships them) are read");
    let doc = Doc::parse(bytes).with_context(|| format!("reading {name}"))?;
    let container = doc.container().context("the file has no animation container")?;
    let own = read_skeleton(&doc, &container);
    let Some(clip) = read_clip(&doc, &container) else {
        let kinds: Vec<String> = doc.list(&doc.field(&container, "animations")).iter().map(|animation| doc.type_name(animation).to_string()).collect();
        if let Some(kind) = kinds.iter().find(|kind| !kind.is_empty()) { anyhow::bail!("{name} is stored as {kind}; only spline-compressed animations can be previewed"); }
        let skeleton = own.context("the file has neither an animation nor a skeleton")?;
        return Ok(build(&skeleton, vec![skeleton.reference.clone()], 0.0, tr!("skeleton, {bones} bones, rest pose", bones = skeleton.names.len())));
    };
    anyhow::ensure!(poses_fit(clip.frames, clip.tracks), "{name} declares {} frames of {} tracks, too many to preview", clip.frames, clip.tracks);
    let (skeleton, from) = match own {
        Some(skeleton) => (Arc::new(skeleton), tr!("its own skeleton").to_string()),
        None => find_skeleton(name, sources).context("the animation has no skeleton and none was found for its actor (meshes/actors/<name>/characterassets/skeleton.hkx in this archive or the game's)")?,
    };
    let (tracks, authored) = decompress(&clip);
    // map tracks to bones: the binding's indices, else annotation names, else in order
    let map: Vec<Option<usize>> = (0..clip.tracks).map(|track| {
        if !clip.track_to_bone.is_empty() { clip.track_to_bone.get(track).and_then(|bone| usize::try_from(*bone).ok()).filter(|bone| *bone < skeleton.names.len()) }
        else if !clip.track_names.is_empty() { clip.track_names.get(track).and_then(|wanted| skeleton.names.iter().position(|name| !wanted.is_empty() && name.eq_ignore_ascii_case(wanted))) }
        else { (track < skeleton.names.len()).then_some(track) }
    }).collect();
    let mut duration = clip.duration;
    let mut kept = tracks.len();
    if duration > MAX_SECONDS && kept > 1 { kept = ((MAX_SECONDS / (duration / (kept - 1) as f32)).floor() as usize + 1).clamp(2, kept); duration = MAX_SECONDS; }
    let poses: Vec<Vec<Pose>> = tracks.into_iter().take(kept).map(|frame| {
        let mut locals = skeleton.reference.clone();
        for (track, pose) in frame.iter().enumerate() {
            let Some(bone) = map[track] else { continue };
            let [t, r, s] = authored[track];
            if t { locals[bone].t = pose.t; }
            if r { locals[bone].r = pose.r; }
            if s { locals[bone].s = pose.s; }
        }
        locals
    }).collect();
    let description = tr!("{seconds} s, {frames} frames, {bones} bones from {from}", seconds = format!("{duration:.1}"), frames = poses.len(), bones = skeleton.names.len(), from);
    Ok(build(&skeleton, poses, duration, description))
}

fn build(skeleton: &Skeleton, poses: Vec<Vec<Pose>>, duration: f32, description: String) -> Animation {
    let world: Vec<Vec<Pose>> = poses.iter().map(|locals| world_poses(skeleton, locals)).collect();
    let frames: Vec<Vec<[f32; 3]>> = world.iter().map(|frame| frame.iter().map(|pose| pose.t).collect()).collect();
    let inverse_rest = world_poses(skeleton, &skeleton.reference).iter().map(|pose| invert(&affine(pose))).collect();
    let (mut low, mut high) = ([f32::MAX; 3], [f32::MIN; 3]);
    for point in frames.iter().flatten() { for axis in 0..3 { low[axis] = low[axis].min(point[axis]); high[axis] = high[axis].max(point[axis]); } }
    let center = [0, 1, 2].map(|axis| if low[axis] <= high[axis] { (low[axis] + high[axis]) / 2.0 } else { 0.0 });
    let radius = frames.iter().flatten().map(|point| (0..3).map(|axis| (point[axis] - center[axis]).powi(2)).sum::<f32>().sqrt()).fold(0.0f32, f32::max).max(1e-3);
    Animation { parents: skeleton.parents.iter().enumerate().map(|(bone, parent)| parent.filter(|parent| *parent < bone)).collect(), frames, duration, description, bounds: (center, radius), world, inverse_rest, names: skeleton.names.clone(), body: None }
}

/// How likely a NIF under the actor's folder is to be its body (after the original F76Manager's ranking).
fn body_rank(path: &str, actor: &str) -> i32 {
    let lower = path.to_lowercase();
    let name = Path::new(&lower).file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
    let mut rank = ["body", "skin", "naked", "base"].iter().filter(|hint| name.contains(*hint)).count() as i32 * 100;
    if name == actor { rank += 80; }
    if lower.contains("/characterassets/") { rank += 20; }
    for (word, penalty) in [("replace", 40), ("armour", 30), ("armor", 30), ("helmet", 30), ("hair", 30), ("fx", 50), ("particle", 50)] { if name.contains(word) { rank -= penalty; } }
    if name.contains("head") && !name.contains("body") { rank -= 20; }
    if name.starts_with("1stperson") { rank -= 10; }
    rank
}

/// The actor's body mesh for a skeleton: the best-ranked NIF under `meshes/actors/<actor>/` whose skin bones are mostly the skeleton's
/// (at least 8 and 40%), from the animation's archive and its neighbours, the game's loose `Data` and the game's mesh archives.
/// A NIF of the actor: its path and where it is (an archive, or loose under the game's `Data`).
type ActorNif = (String, Option<PathBuf>);
fn read_actor_nif((path, archive): &ActorNif, sources: &Sources) -> Option<Mesh> {
    let bytes = match archive { Some(archive) => ba2::read_entry(archive, path).ok()?, None => std::fs::read(sources.game_data?.join(path)).ok()? };
    let mut mesh = mesh::read_nif(&bytes).ok()?;
    mesh.load_textures(&mesh::Sources { archive: archive.as_deref(), game_data: sources.game_data });
    Some(mesh)
}
/// Whether a skinned mesh's bones are mostly the skeleton's: each name counted once, a `_skin` helper matched by its base bone.
fn skin_matches(mesh: &Mesh, skeleton: &std::collections::HashSet<String>, at_least: usize) -> bool {
    let Some(skin) = &mesh.skin else { return false };
    let unique: std::collections::HashSet<String> = skin.bones.iter().map(|bone| bone.to_lowercase()).collect();
    let matched = unique.iter().filter(|bone| skeleton.contains(*bone) || bone.strip_suffix("_skin").is_some_and(|base| skeleton.contains(base))).count();
    matched >= at_least && matched as f32 >= 0.4 * unique.len() as f32
}

/// The actor's body mesh and its path, with the actor's NIFs (for [`find_head`]).
fn find_body(name: &str, names: &[String], sources: &Sources) -> Option<(Mesh, String, Vec<ActorNif>)> {
    let root = actor_root(name)?;
    let actor = root.trim_end_matches('/').rsplit('/').next().unwrap_or_default().to_string();
    let wanted = |path: &str| { let lower = path.replace('\\', "/").to_lowercase(); lower.starts_with(&root) && lower.ends_with(".nif") && !lower.contains("/animations/") && !lower.ends_with("skeleton.nif") && !lower.contains("skeleton_female") };
    let mut archives: Vec<PathBuf> = Vec::new();
    let ba2s_in = |dir: &Path, only_meshes: bool| { let mut found: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path()).filter(|path| crate::is_ba2_file(path) && (!only_meshes || path.file_name().is_some_and(|name| name.to_string_lossy().to_lowercase().contains("meshes")))).collect(); found.sort(); found };
    if let Some(archive) = sources.archive { archives.push(archive.to_path_buf()); if let Some(dir) = archive.parent() { archives.extend(ba2s_in(dir, false)); } }
    if let Some(data) = sources.game_data { archives.extend(ba2s_in(data, true)); }
    let mut seen = std::collections::HashSet::new();
    archives.retain(|path| seen.insert(path.clone()));
    // (rank, path, where it is: an archive or loose under game_data)
    let mut candidates: Vec<(i32, String, Option<PathBuf>)> = Vec::new();
    for archive in &archives {
        let Ok(index) = ba2::index(archive) else { continue };
        if !index.is_general() { continue; }
        candidates.extend(index.names().iter().filter(|path| wanted(path)).map(|path| (body_rank(&path.replace('\\', "/"), &actor), path.clone(), Some(archive.clone()))));
    }
    if let Some(data) = sources.game_data {
        candidates.extend(walkdir::WalkDir::new(data.join(&root)).into_iter().flatten().filter(|entry| entry.file_type().is_file()).filter_map(|entry| entry.path().strip_prefix(data).ok().map(|relative| relative.to_string_lossy().replace('\\', "/"))).filter(|path| wanted(path)).map(|path| (body_rank(&path, &actor), path, None)));
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.len().cmp(&b.1.len())).then(a.1.cmp(&b.1)));
    let skeleton: std::collections::HashSet<String> = names.iter().map(|name| name.to_lowercase()).collect();
    let nifs: Vec<ActorNif> = candidates.into_iter().map(|(_, path, archive)| (path, archive)).collect();
    let (body, path) = nifs.iter().take(8).find_map(|nif| { let body = read_actor_nif(nif, sources)?; skin_matches(&body, &skeleton, 8).then(|| (body, nif.0.clone())) })?;
    Some((body, path, nifs))
}

/// How likely a NIF is the head that goes with `body` (higher is better); `None` for one that is not a plain head: a replacement,
/// gib, helmet, rear part or face-bones variant, or one of another gender or age than the body.
fn head_rank(path: &str, body: &str) -> Option<i32> {
    let file = |path: &str| path.rsplit('/').next().unwrap_or_default().trim_end_matches(".nif").to_lowercase();
    let (name, body_name) = (file(path), file(body));
    if !name.contains("head") || ["replace", "gib", "facebones", "rear", "helmet", "hair", "bloody", "mannequin"].iter().any(|word| name.contains(word) || path.to_lowercase().contains(&format!("/{word}"))) { return None; }
    if name.contains("female") != body_name.contains("female") || name.contains("child") != body_name.contains("child") { return None; }
    let folder = |path: &str| path.rsplit_once('/').map(|(dir, _)| dir.to_lowercase()).unwrap_or_default();
    let mut rank = 0;
    if name == body_name.replace("body", "head") { rank += 200; }
    if folder(path) == folder(body) { rank += 50; }
    if name.ends_with('1') || name.ends_with("01") { rank += 10; }
    Some(rank)
}
/// The head that goes with the body, if the actor has one whose skin follows the skeleton (heads are separate NIFs in the game).
fn find_head(body: &str, nifs: &[ActorNif], names: &[String], sources: &Sources) -> Option<(Mesh, String)> {
    let skeleton: std::collections::HashSet<String> = names.iter().map(|name| name.to_lowercase()).collect();
    let mut heads: Vec<(i32, &ActorNif)> = nifs.iter().filter_map(|nif| Some((head_rank(&nif.0.replace('\\', "/"), body)?, nif))).collect();
    heads.sort_by(|a, b| b.0.cmp(&a.0).then(a.1 .0.len().cmp(&b.1 .0.len())).then(a.1 .0.cmp(&b.1 .0)));
    heads.into_iter().take(4).find_map(|(_, nif)| { let head = read_actor_nif(nif, sources)?; skin_matches(&head, &skeleton, 1).then(|| (head, nif.0.clone())) })
}

/// The actor's `skeleton.nif`: each node's parent (by name, lower case), giving the full tree including the `_skin` helper bones that
/// the HKX skeleton and the body's own flat node list leave out, and each node's world transform in the rest pose bodies are skinned
/// in (which can differ from the HKX skeleton's reference pose).
#[derive(Default)]
struct NifSkeleton { parents: HashMap<String, String>, rest: HashMap<String, Affine> }
fn nif_skeleton(name: &str, sources: &Sources) -> NifSkeleton {
    let Some(root) = actor_root(name) else { return NifSkeleton::default() };
    let mut archives: Vec<PathBuf> = sources.archive.map(Path::to_path_buf).into_iter().collect();
    if let Some(data) = sources.game_data { let mut game: Vec<PathBuf> = std::fs::read_dir(data).into_iter().flatten().flatten().map(|entry| entry.path()).filter(|path| path.file_name().is_some_and(|name| name.to_string_lossy().to_lowercase().contains("meshes")) && crate::is_ba2_file(path)).collect(); game.sort(); archives.extend(game); }
    for candidate in [format!("{root}characterassets/skeleton.nif"), "meshes/actors/character/characterassets/skeleton.nif".to_string()] {
        let bytes = sources.game_data.and_then(|data| std::fs::read(data.join(&candidate)).ok())
            .or_else(|| archives.iter().find(|archive| ba2::index(archive).is_ok_and(|index| index.contains(&candidate))).and_then(|archive| ba2::read_entry(archive, &candidate).ok()));
        let Some(skeleton) = bytes.and_then(|bytes| mesh::read_nif(&bytes).ok()) else { continue };
        let parents: HashMap<String, String> = skeleton.bones.iter().enumerate().filter_map(|(at, (_, up))| Some((skeleton.bone_names.get(at)?.to_lowercase(), skeleton.bone_names.get((*up)?)?.to_lowercase()))).collect();
        let rest = skeleton.bone_names.iter().zip(&skeleton.bone_world).map(|(name, world)| (name.to_lowercase(), *world)).collect();
        if !parents.is_empty() { return NifSkeleton { parents, rest }; }
    }
    NifSkeleton::default()
}

/// Pose `body` with this animation: map its skin bones to skeleton bones by name and frame the posed body.
fn attach_body(animation: &mut Animation, body: Mesh, nif: &NifSkeleton) {
    let nif_parents = &nif.parents;
    let Some(skin) = body.skin.as_ref() else { return };
    // helper bones such as `Neck_skin` ride on the skeleton bone of the same name without the suffix
    let find = |wanted: &str| animation.names.iter().position(|name| name.eq_ignore_ascii_case(wanted));
    // and helper bones with no such bone follow their nearest ancestor in the body's node tree that the skeleton has
    let by_name = |bone: &str| find(bone).or_else(|| bone.to_lowercase().strip_suffix("_skin").and_then(&find));
    // ... found through the body's node tree, or else through the actor's skeleton.nif
    let through_nif = |bone: &str| { let mut at = bone.to_lowercase(); for _ in 0..64 { at = nif_parents.get(&at)?.clone(); if let Some(found) = by_name(&at) { return Some(found); } } None };
    let map: Vec<Option<usize>> = skin.bones.iter().enumerate().map(|(at, bone)| by_name(bone).or_else(|| skin.ancestors.get(at).and_then(|chain| chain.iter().find_map(|up| by_name(up)))).or_else(|| through_nif(bone))).collect();
    // Skin bone b of a shape follows skeleton bone s. Its vertices are in the shape's own space; S maps that space to the model, and
    // is found from any bone of the shape whose model rest pose is known (skeleton.nif, else the HKX reference): S = rest * to_bone.
    // Then b's skin matrix is pose_s(frame) * rest_s^-1 * S, where rest_s is s's rest pose as the body was skinned (S * to_bone_s^-1
    // when the shape has s itself, else skeleton.nif or the HKX reference). For b = s this is exactly pose_s(frame) * to_bone_s.
    let model_rest = |name: &str| -> Option<Affine> {
        nif.rest.get(&name.to_lowercase()).copied().or_else(|| animation.names.iter().position(|known| known.eq_ignore_ascii_case(name)).map(|bone| invert(&animation.inverse_rest[bone])))
    };
    let identity: Affine = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
    let shapes = skin.bone_shape.iter().copied().max().map_or(0, |last| last as usize + 1);
    let shape_to_model: Vec<Affine> = (0..shapes).map(|shape| {
        (0..skin.bones.len()).filter(|at| skin.bone_shape[*at] as usize == shape)
            .find_map(|at| Some(compose(&model_rest(&skin.bones[at])?, &skin.to_bone[at]?))).unwrap_or(identity)
    }).collect();
    let fixed: Vec<Affine> = (0..skin.bones.len()).map(|entry| {
        let Some(s) = map[entry] else { return identity };
        let shape = skin.bone_shape[entry] as usize;
        let s_name = &animation.names[s];
        let own = (0..skin.bones.len()).find(|at| skin.bone_shape[*at] as usize == shape && skin.bones[*at].eq_ignore_ascii_case(s_name)).and_then(|at| skin.to_bone[at]);
        if let (true, Some(to_bone)) = (skin.bones[entry].eq_ignore_ascii_case(s_name), skin.to_bone[entry]) { return to_bone; }
        let rest_s = match own { Some(to_bone) => compose(&shape_to_model[shape], &invert(&to_bone)), None => model_rest(s_name).unwrap_or_else(|| invert(&animation.inverse_rest[s])) };
        compose(&invert(&rest_s), &shape_to_model[shape])
    }).collect();
    animation.body = Some((body, map, fixed));
    // frame the body as posed in the first frame, with room to move
    if let Some(posed) = animation.posed_body(0) {
        let (mut low, mut high) = ([f32::MAX; 3], [f32::MIN; 3]);
        for point in &posed.positions { for axis in 0..3 { low[axis] = low[axis].min(point[axis]); high[axis] = high[axis].max(point[axis]); } }
        if low[0] <= high[0] {
            let center = [0, 1, 2].map(|axis| (low[axis] + high[axis]) / 2.0);
            let radius = posed.positions.iter().map(|point| (0..3).map(|axis| (point[axis] - center[axis]).powi(2)).sum::<f32>().sqrt()).fold(0.0f32, f32::max);
            animation.bounds = (center, (radius * 1.15).max(animation.bounds.1).max(1e-3));
        }
    }
}

/// Read the HKX entry `name` of `archive`, and pose the actor's body with it when a matching body mesh is found.
pub fn from_archive(archive: &Path, name: &str, game_data: Option<&Path>) -> Result<Animation> {
    let sources = Sources { archive: Some(archive), game_data };
    let mut animation = read_hkx(&ba2::read_entry(archive, name)?, name, &sources)?;
    if let Some((mut body, mut path, nifs)) = find_body(name, &animation.names, &sources) {
        if let Some((head, head_path)) = find_head(&path, &nifs, &animation.names, &sources) {
            body.append(head);
            path = format!("{path} + {}", head_path.rsplit('/').next().unwrap_or(&head_path));
        }
        attach_body(&mut animation, body, &nif_skeleton(name, &sources));
        animation.description += &tr!(", posed on {path}", path);
    }
    Ok(animation)
}

/// A two-bone skeleton (`root` at z = 10 and `arm` 5 along x from it) as a minimal TAG0 tagfile, for tests here and in the frontends.
#[doc(hidden)]
pub fn sample_skeleton_tagfile() -> Vec<u8> {
    fn section(signature: &str, payload: &[u8]) -> Vec<u8> { let mut out = ((payload.len() + 8) as u32).to_be_bytes().to_vec(); out.extend(signature.as_bytes()); out.extend(payload); out }
    // (name, flags, sub type, pointer, byte size, members as (field, offset, type))
    type Member = (&'static str, u32, u32);
    type Kind = (&'static str, u32, u32, u32, u32, &'static [Member]);
    let types: [Kind; 19] = [
        ("hkInt8", 0x9, 0x4 | 0x2000, 0, 1, &[]), ("hkInt16", 0x9, 0x4 | 0x4000 | 0x200, 0, 2, &[]), ("hkInt32", 0x9, 0x4 | 0x8000 | 0x200, 0, 4, &[]), ("float", 0x9, 0x5, 0, 4, &[]),
        ("hkStringPtr", 0x9, 0x3, 0, 4, &[]), ("hkVector4", 0xb, 0x28 | (4 << 8), 4, 16, &[]),
        ("hkQsTransform", 0x29, 0x7, 0, 48, &[("translation", 0, 6), ("rotation", 16, 6), ("scale", 32, 6)]), ("hkaBone", 0x29, 0x7, 0, 4, &[("name", 0, 5)]),
        ("hkArray<hkaBone>", 0x9, 0x8, 0, 4, &[]), ("hkArray<hkInt16>", 0x9, 0x8, 0, 4, &[]), ("hkArray<hkQsTransform>", 0x9, 0x8, 0, 4, &[]),
        ("hkaSkeleton", 0x29, 0x7, 0, 12, &[("bones", 0, 9), ("parentIndices", 4, 10), ("referencePose", 8, 11)]),
        ("hkRefPtr<hkaSkeleton>", 0xb, 0x6, 12, 4, &[]), ("hkArray<hkRefPtr<hkaSkeleton>>", 0x9, 0x8, 0, 4, &[]),
        ("hkaAnimationContainer", 0x29, 0x7, 0, 4, &[("skeletons", 0, 14)]), ("hkRefVariant", 0xb, 0x6, 15, 4, &[]),
        ("hkRootLevelContainer::NamedVariant", 0x29, 0x7, 0, 8, &[("className", 0, 5), ("variant", 4, 16)]), ("hkArray<NamedVariant>", 0x9, 0x8, 0, 4, &[]),
        ("hkRootLevelContainer", 0x29, 0x7, 0, 4, &[("namedVariants", 0, 18)]),
    ];
    let mut type_strings = Vec::new(); let mut field_strings: Vec<&str> = Vec::new();
    let mut names = Vec::new(); let mut body = Vec::new();
    names.push(types.len() as u8 + 1);
    for (at, (name, flags, sub_type, pointer, size, members)) in types.iter().enumerate() {
        names.extend([at as u8, 0]); type_strings.extend(name.as_bytes()); type_strings.push(0);
        body.extend([at as u8 + 1, 0, *flags as u8]);
        let packed = |value: u32| if value < 0x80 { vec![value as u8] } else if value < 0x4000 { vec![0x80 | (value >> 8) as u8, value as u8] } else { vec![0xc0 | (value >> 16) as u8, (value >> 8) as u8, value as u8] };
        body.extend(packed(*sub_type));
        if flags & 0x2 != 0 { body.push(*pointer as u8); }
        body.extend([*size as u8, 4]);
        if flags & 0x20 != 0 {
            body.push(members.len() as u8);
            for (field, offset, kind) in members.iter() {
                let index = field_strings.iter().position(|known| known == field).unwrap_or_else(|| { field_strings.push(field); field_strings.len() - 1 });
                body.extend([index as u8, 0, *offset as u8, *kind as u8]);
            }
        }
    }
    let field_bytes: Vec<u8> = field_strings.iter().flat_map(|field| field.bytes().chain([0])).collect();
    // the objects, laid out one after another in DATA; each item is (type, offset, count)
    let mut data = Vec::new(); let mut items: Vec<(u32, u32, u32)> = vec![(0, 0, 0)];
    let mut item = |data: &mut Vec<u8>, kind: u32, count: u32, bytes: &[u8]| { items.push((kind, data.len() as u32, count)); data.extend(bytes); items.len() as u32 - 1 };
    let index = |value: u32| value.to_le_bytes();
    let text = |value: &str| value.bytes().chain([0]).collect::<Vec<u8>>();
    let pose = |t: [f32; 3]| [t[0], t[1], t[2], 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 0.0].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
    let root = item(&mut data, 19, 1, &index(2));
    let variants = item(&mut data, 17, 1, &[index(3), index(4)].concat());
    let class_name = item(&mut data, 1, 22, &text("hkaAnimationContainer"));
    let container = item(&mut data, 15, 1, &index(5));
    let skeletons = item(&mut data, 13, 1, &index(6));
    let skeleton = item(&mut data, 12, 1, &[index(7), index(10), index(11)].concat());
    let bones = item(&mut data, 8, 2, &[index(8), index(9)].concat());
    let root_name = item(&mut data, 1, 5, &text("root"));
    let arm_name = item(&mut data, 1, 4, &text("arm"));
    let parents = item(&mut data, 2, 2, &[(-1i16).to_le_bytes(), 0i16.to_le_bytes()].concat());
    let reference = item(&mut data, 7, 2, &[pose([0.0, 0.0, 10.0]), pose([5.0, 0.0, 0.0])].concat());
    assert_eq!([root, variants, class_name, container, skeletons, skeleton, bones, root_name, arm_name, parents, reference], [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
    let item_bytes: Vec<u8> = items.iter().flat_map(|(kind, offset, count)| [kind.to_le_bytes(), offset.to_le_bytes(), count.to_le_bytes()].concat()).collect();
    let type_section = [section("TPTR", &[]), section("TSTR", &type_strings), section("TNAM", &names), section("FSTR", &field_bytes), section("TBOD", &body), section("THSH", &[0]), section("TPAD", &[])].concat();
    section("TAG0", &[section("SDKV", b"20160100"), section("DATA", &data), section("TYPE", &type_section), section("INDX", &[section("ITEM", &item_bytes), section("PTCH", &[])].concat())].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_integers_and_sections_are_read() {
        let mut reader = Reader { data: &[0x05, 0x81, 0x02, 0xc0, 0x01, 0x02, 0xe8, 0x7f, 0xff, 0xff, 0xff], at: 0 };
        assert_eq!([reader.packed().unwrap(), reader.packed().unwrap(), reader.packed().unwrap(), reader.packed().unwrap()], [5, 0x102, 0x102, u32::MAX]);
        let mut sections = Reader { data: &[0x40, 0, 0, 12, b'T', b'A', b'G', b'0', 1, 2, 3, 4], at: 0 };
        assert_eq!(sections.section(&["TAG0"]).unwrap(), ("TAG0".to_string(), 8, 12), "the top two bits of the size are flags");
        assert!(Reader { data: b"\0\0\0\x08NOPE", at: 0 }.section(&["TAG0"]).is_err());
    }

    #[test]
    fn quaternions_unpack_to_unit_length() {
        for (format, bytes) in [(0u32, vec![0x12, 0x34, 0x56, 0x78]), (1, vec![1, 2, 3, 4, 5]), (2, vec![0x11, 0x22, 0x33, 0x44, 0x55, 0x66]), (5, [0.0f32, 0.0, 0.0, 2.0].iter().flat_map(|v| v.to_le_bytes()).collect())] {
            let mut at = 0;
            let q = read_quat(format, &bytes, &mut at);
            assert_eq!(at, bytes.len(), "format {format} reads its whole packing");
            assert!(((q.iter().map(|c| c * c).sum::<f32>()) - 1.0).abs() < 1e-4, "format {format}: {q:?}");
        }
    }

    #[test]
    fn a_spline_through_constant_points_stays_constant_and_a_linear_one_interpolates() {
        let knots = [0.0, 0.0, 10.0, 10.0];
        assert_eq!(spline(1, 5.0, &knots, &[[2.0], [2.0]]), [2.0]);
        let middle = spline(1, 5.0, &knots, &[[0.0], [10.0]]);
        assert!((middle[0] - 5.0).abs() < 1e-4, "{middle:?}");
    }

    #[test]
    fn bones_follow_their_parents() {
        let skeleton = Skeleton { names: vec!["root".into(), "arm".into()], parents: vec![None, Some(0)], reference: vec![Pose { t: [0.0, 0.0, 10.0], ..Pose::default() }, Pose { t: [5.0, 0.0, 0.0], ..Pose::default() }] };
        assert_eq!(world_positions(&skeleton, &skeleton.reference), vec![[0.0, 0.0, 10.0], [5.0, 0.0, 10.0]]);
        // a quarter turn of the root around Z swings the arm from +X to +Y
        let half = std::f32::consts::FRAC_1_SQRT_2;
        let turned = vec![Pose { t: [0.0, 0.0, 10.0], r: [0.0, 0.0, half, half], ..Pose::default() }, skeleton.reference[1]];
        let world = world_positions(&skeleton, &turned);
        assert!((world[1][0]).abs() < 1e-4 && (world[1][1] - 5.0).abs() < 1e-4, "{world:?}");
        let animation = build(&skeleton, vec![skeleton.reference.clone(), turned], 1.0, String::new());
        assert_eq!((animation.frame_at(0.0), animation.frame_at(1.0), animation.frame_at(0.5)), (0, 0, 1), "playback loops over the duration");
    }

    #[test]
    fn a_skeleton_tagfile_is_parsed_and_shown_in_its_rest_pose() {
        let bytes = sample_skeleton_tagfile();
        let skeleton = read_skeleton_file(&bytes).unwrap();
        assert_eq!((skeleton.names.clone(), skeleton.parents.clone()), (vec!["root".to_string(), "arm".to_string()], vec![None, Some(0)]));
        let animation = read_hkx(&bytes, "skeleton.hkx", &Sources { archive: None, game_data: None }).unwrap();
        assert_eq!(animation.description, "skeleton, 2 bones, rest pose");
        assert_eq!(animation.frames, vec![vec![[0.0, 0.0, 10.0], [5.0, 0.0, 10.0]]]);
        assert!(animation.render(0, Camera::default(), 32, 32).rgba.chunks(4).any(|pixel| pixel == [120, 200, 255, 255]), "the bone is drawn");
    }

    #[test]
    fn a_skinned_body_follows_its_bones_through_the_skin_transforms() {
        let skeleton = Skeleton { names: vec!["root".into(), "arm".into()], parents: vec![None, Some(0)], reference: vec![Pose::default(), Pose { t: [5.0, 0.0, 0.0], ..Pose::default() }] };
        let half = std::f32::consts::FRAC_1_SQRT_2;
        let turned = vec![Pose { r: [0.0, 0.0, half, half], ..Pose::default() }, skeleton.reference[1]];
        let mut animation = build(&skeleton, vec![skeleton.reference.clone(), turned], 1.0, String::new());
        // one triangle around the arm, weighted fully to it, stored in a shape space shifted 100 down (as game bodies are)
        let positions = vec![[5.0, 0.0, -100.0], [6.0, 0.0, -100.0], [5.0, 1.0, -100.0]];
        let to_bone = |x: f32| Some([[1.0, 0.0, 0.0, -x], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 100.0]]);
        let skin = mesh::Skin { bones: vec!["root".into(), "Arm_skin".into()], bone_shape: vec![0, 0], ancestors: vec![Vec::new(), Vec::new()], to_bone: vec![to_bone(0.0), to_bone(5.0)],
            joints: vec![[1, 0, 0, 0]; 3], weights: vec![[1.0, 0.0, 0.0, 0.0]; 3], rest: positions.clone(), skinned_shape: vec![true] };
        let body = Mesh { positions, triangles: vec![[0, 1, 2]], triangle_shape: vec![0], uvs: vec![[0.0; 2]; 3], shape_textures: vec![Default::default()], textures: vec![None], skin: Some(skin), ..Mesh::default() };
        attach_body(&mut animation, body, &NifSkeleton::default());
        assert!(animation.has_body() && animation.body.as_ref().is_some_and(|(_, map, _)| map.iter().all(Option::is_some)), "Arm_skin rides on arm");
        let close = |a: [f32; 3], b: [f32; 3]| (0..3).all(|axis| (a[axis] - b[axis]).abs() < 1e-3);
        let rest = animation.posed_body(0).unwrap().positions;
        assert!(close(rest[0], [5.0, 0.0, 0.0]) && close(rest[1], [6.0, 0.0, 0.0]), "the rest frame puts the shape back in model space: {rest:?}");
        let posed = animation.posed_body(1).unwrap().positions;
        assert!(close(posed[0], [0.0, 5.0, 0.0]) && close(posed[2], [-1.0, 5.0, 0.0]), "a quarter turn of the root swings the arm's triangle: {posed:?}");
        assert!(animation.render(1, Camera { yaw: 0.0, pitch: 89.0, zoom: 0.3 }, 96, 96).rgba.chunks(4).any(|pixel| pixel[0] > 40), "the posed body is drawn");
    }

    #[test]
    fn the_head_that_goes_with_a_body_is_the_plain_one_of_the_same_kind() {
        let body = "meshes/actors/scorched/characterassets/basemalebodyscorched.nif";
        let best = |names: &[&str]| { let mut ranked: Vec<(i32, &str)> = names.iter().filter_map(|name| Some((head_rank(name, body)?, *name))).collect(); ranked.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.len().cmp(&b.1.len()))); ranked.first().map(|(_, name)| name.to_string()) };
        let dir = "meshes/actors/scorched/characterassets/";
        assert_eq!(best(&[&format!("{dir}scorchedheadreplace.nif"), &format!("{dir}basemaleheadscorched02.nif"), &format!("{dir}basemaleheadscorched.nif"), &format!("{dir}basefemaleheadscorched.nif")]), Some(format!("{dir}basemaleheadscorched.nif")));
        for not_a_head in ["gibattachhead.nif", "basemalehead_facebones.nif", "faceparts/maleheadrear.nif", "basefemalehead.nif", "childmalehead.nif", "basemalebody.nif"] { assert_eq!(head_rank(&format!("{dir}{not_a_head}"), body), None, "{not_a_head}"); }
        assert!(head_rank("meshes/actors/feralghoul/characterassets/feralghoulhead1.nif", "meshes/actors/feralghoul/characterassets/feralghoulbase.nif") > head_rank("meshes/actors/feralghoul/characterassets/feralghoulhead3.nif", "meshes/actors/feralghoul/characterassets/feralghoulbase.nif"));
    }

    #[test]
    fn clip_sizes_from_the_header_are_bounded_before_decompressing() {
        assert!(poses_fit(1800, 1000), "a minute of a 1000-bone clip at 30 fps");
        assert!(!poses_fit(10_000_000, 10_000));
        assert!(!poses_fit(usize::MAX, 2), "an overflowing product is refused");
    }

    #[test]
    fn behavior_files_and_packfiles_are_named_instead_of_read() {
        let sources = Sources { archive: None, game_data: None };
        assert!(read_hkx(b"....TAG0 hkbBehaviorGraph", "a.hkx", &sources).unwrap_err().to_string().contains("a behavior graph"));
        assert!(read_hkx(&[0x57, 0xe0, 0xe0, 0x57, 0x10, 0xc0, 0xc0, 0x10], "b.hkx", &sources).unwrap_err().to_string().contains("packfile"));
        assert_eq!(actor_root("Meshes\\Actors\\Scorched\\Animations\\idle.hkx").as_deref(), Some("meshes/actors/scorched/"));
        assert_eq!(actor_root("meshes/props/a.hkx"), None);
    }
}
