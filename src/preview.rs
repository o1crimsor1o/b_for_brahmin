//! Previews of archive entries, as the original F76Manager offers: textures (DDS) are decoded to RGBA here so both frontends only
//! draw pixels, and audio is handed to an external player (`mpv`, `ffplay` or, for WAV, `pw-play`/`paplay`/`aplay`) because the
//! game's xWMA sound needs a WMA decoder. Meshes (`.nif`) are read and drawn by [`crate::mesh`], animations (`.hkx`) by [`crate::anim`].

use crate::tr;
use crate::{ba2, launch::find_program};
use anyhow::{Context, Result};
use std::{ffi::OsStr, fs, path::{Path, PathBuf}, process::{Child, Command, Stdio}, time::{SystemTime, UNIX_EPOCH}};

/// What a preview of an entry would show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Texture image preview.
    Texture,
    /// Audio playback.
    Audio,
    /// Rendered 3D mesh.
    Mesh,
    /// Skeletal animation.
    Animation,
    /// Unsupported preview type.
    None,
}

const AUDIO_EXTENSIONS: [&str; 7] = ["wav", "xwm", "fuz", "ogg", "mp3", "flac", "opus"];
/// Textures are decoded at the first mip level no larger than this on either side, which keeps big textures quick.
pub const MAX_PREVIEW_SIDE: u32 = 2048;

fn extension(name: &str) -> String { Path::new(&name.replace('\\', "/")).extension().map(|ext| ext.to_string_lossy().to_ascii_lowercase()).unwrap_or_default() }
/// Choose the preview kind based on the entry extension.
pub fn kind_of(name: &str) -> Kind {
    let ext = extension(name);
    if ext == "dds" { Kind::Texture } else if ext == "nif" { Kind::Mesh } else if ext == "hkx" { Kind::Animation } else if AUDIO_EXTENSIONS.contains(&ext.as_str()) { Kind::Audio } else { Kind::None }
}

/// A decoded image: `rgba` holds `width * height` pixels, four bytes each, not premultiplied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Four bytes per pixel in RGBA order.
    pub rgba: Vec<u8>,
    /// The texture's format, size and mip count, for a caption.
    pub description: String,
}

/// What to show of an image: its colors as if opaque, or its alpha channel in gray.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum View {
    /// Render the image's colors.
    #[default] Color,
    /// Render the image's alpha channel.
    Alpha,
}
impl View {
    /// Switch between color and alpha rendering.
    pub fn toggled(self) -> Self { match self { Self::Color => Self::Alpha, Self::Alpha => Self::Color } }
    /// Return the caption for the selected channel view.
    pub fn label(self) -> &'static str { match self { Self::Color => "color", Self::Alpha => "alpha" } }
}

impl Image {
    /// The pixel at `x`, `y` as opaque RGB in the chosen view.
    pub fn rgb(&self, x: u32, y: u32, view: View) -> [u8; 3] {
        let at = ((y.min(self.height - 1) * self.width + x.min(self.width - 1)) * 4) as usize;
        let pixel = &self.rgba[at..at + 4];
        match view { View::Color => [pixel[0], pixel[1], pixel[2]], View::Alpha => [pixel[3]; 3] }
    }
    /// The image in the chosen view as opaque RGBA, for a frontend that uploads it as a texture.
    pub fn view_rgba(&self, view: View) -> Vec<u8> {
        self.rgba.as_chunks::<4>().0.iter().flat_map(|pixel| match view { View::Color => [pixel[0], pixel[1], pixel[2], 255], View::Alpha => [pixel[3], pixel[3], pixel[3], 255] }).collect()
    }
    /// Averaged colors of a `columns` x `rows` grid laid over the image, keeping its aspect ratio (`cell_aspect` is a grid cell's
    /// height over its width). Returns the grid size used and the colors row by row.
    pub fn grid(&self, columns: u32, rows: u32, cell_aspect: f32, view: View) -> (u32, u32, Vec<[u8; 3]>) {
        if columns == 0 || rows == 0 { return (0, 0, Vec::new()); }
        let fit = (columns as f32 / self.width as f32).min(rows as f32 * cell_aspect / self.height as f32);
        let (cols, rws) = (((self.width as f32 * fit).round() as u32).clamp(1, columns), ((self.height as f32 * fit / cell_aspect).round() as u32).clamp(1, rows));
        let mut out = Vec::with_capacity((cols * rws) as usize);
        for row in 0..rws {
            let (y0, y1) = (row * self.height / rws, ((row + 1) * self.height / rws).max(row * self.height / rws + 1));
            for col in 0..cols {
                let (x0, x1) = (col * self.width / cols, ((col + 1) * self.width / cols).max(col * self.width / cols + 1));
                // sample at most 4x4 points per cell: plenty for a terminal and cheap for a 2048 texture
                let (step_x, step_y) = (((x1 - x0) / 4).max(1), ((y1 - y0) / 4).max(1));
                let (mut sum, mut count) = ([0u32; 3], 0u32);
                for y in (y0..y1.min(self.height)).step_by(step_y as usize) { for x in (x0..x1.min(self.width)).step_by(step_x as usize) {
                    let pixel = self.rgb(x, y, view); for channel in 0..3 { sum[channel] += u32::from(pixel[channel]); } count += 1;
                } }
                let count = count.max(1);
                out.push([(sum[0] / count) as u8, (sum[1] / count) as u8, (sum[2] / count) as u8]);
            }
        }
        (cols, rws, out)
    }
}

/// Decode the texture entry `name` of `archive` (a texture or general BA2).
pub fn texture(archive: &Path, name: &str) -> Result<Image> {
    anyhow::ensure!(kind_of(name) == Kind::Texture, "{name} is not a texture");
    decode_dds(&ba2::read_entry(archive, name)?).with_context(|| format!("decoding {name}"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Format { Bc1, Bc2, Bc3, Bc4, Bc5, Bc6 { signed: bool }, Bc7, Rgba8, Bgra8, Bgrx8, Bgr8, R8, Rg8 }
impl Format {
    fn from_dxgi(code: u32) -> Option<Self> {
        Some(match code {
            70..=72 => Self::Bc1, 73..=75 => Self::Bc2, 76..=78 => Self::Bc3, 79..=81 => Self::Bc4, 82..=84 => Self::Bc5,
            94 | 95 => Self::Bc6 { signed: false }, 96 => Self::Bc6 { signed: true }, 97..=99 => Self::Bc7,
            27..=32 => Self::Rgba8, 87 | 90 | 91 => Self::Bgra8, 88 | 92 | 93 => Self::Bgrx8, 60..=64 => Self::R8, 48..=52 => Self::Rg8,
            _ => return None,
        })
    }
    fn name(self) -> &'static str {
        match self { Self::Bc1 => "BC1", Self::Bc2 => "BC2", Self::Bc3 => "BC3", Self::Bc4 => "BC4", Self::Bc5 => "BC5", Self::Bc6 { .. } => "BC6H", Self::Bc7 => "BC7",
            Self::Rgba8 => "RGBA8", Self::Bgra8 => "BGRA8", Self::Bgrx8 => "BGRX8", Self::Bgr8 => "BGR8", Self::R8 => "R8", Self::Rg8 => "RG8" }
    }
    /// Bytes of one mip level of `width` x `height`.
    fn level_bytes(self, width: u32, height: u32) -> usize {
        let blocks = || (width.div_ceil(4).max(1) * height.div_ceil(4).max(1)) as usize;
        let pixels = (width.max(1) * height.max(1)) as usize;
        match self {
            Self::Bc1 | Self::Bc4 => blocks() * 8, Self::Bc2 | Self::Bc3 | Self::Bc5 | Self::Bc6 { .. } | Self::Bc7 => blocks() * 16,
            Self::Rgba8 | Self::Bgra8 | Self::Bgrx8 => pixels * 4, Self::Bgr8 => pixels * 3, Self::Rg8 => pixels * 2, Self::R8 => pixels,
        }
    }
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32> { Ok(u32::from_le_bytes(bytes.get(at..at + 4).context(tr!("the DDS header is cut short"))?.try_into()?)) }

/// Decode a DDS file to RGBA at its first mip level that fits [`MAX_PREVIEW_SIDE`]. Cubemaps and arrays show their first face.
pub fn decode_dds(bytes: &[u8]) -> Result<Image> {
    anyhow::ensure!(bytes.get(..4) == Some(b"DDS "), "{}", tr!("not a DDS file"));
    anyhow::ensure!(u32_at(bytes, 4)? == 124, "{}", tr!("unsupported DDS header size"));
    let (height, width) = (u32_at(bytes, 12)?, u32_at(bytes, 16)?);
    anyhow::ensure!(width > 0 && height > 0 && width <= 16384 && height <= 16384, "unsupported texture size {width}x{height}");
    let mips = u32_at(bytes, 28)?.max(1);
    let (pf_flags, fourcc, bit_count, red_mask) = (u32_at(bytes, 80)?, bytes.get(84..88).context(tr!("the DDS header is cut short"))?, u32_at(bytes, 88)?, u32_at(bytes, 92)?);
    let mut data_at = 128;
    let format = if pf_flags & 0x4 != 0 {
        match fourcc {
            b"DX10" => { data_at = 148; let code = u32_at(bytes, 128)?; Format::from_dxgi(code).with_context(|| format!("DXGI format {code} cannot be previewed"))? }
            b"DXT1" => Format::Bc1, b"DXT2" | b"DXT3" => Format::Bc2, b"DXT4" | b"DXT5" => Format::Bc3,
            b"ATI1" | b"BC4U" | b"BC4S" => Format::Bc4, b"ATI2" | b"BC5U" | b"BC5S" => Format::Bc5,
            other => anyhow::bail!("texture compression {} cannot be previewed", String::from_utf8_lossy(other)),
        }
    } else {
        match (bit_count, red_mask) {
            (32, 0x0000_00ff) => Format::Rgba8, (32, 0x00ff_0000) if pf_flags & 0x1 != 0 => Format::Bgra8, (32, 0x00ff_0000) => Format::Bgrx8,
            (24, 0x00ff_0000) => Format::Bgr8, (8, _) => Format::R8, (16, 0x0000_00ff) => Format::Rg8,
            _ => anyhow::bail!("uncompressed {bit_count}-bit layout cannot be previewed"),
        }
    };
    let (mut w, mut h, mut offset, mut level) = (width, height, data_at, 0);
    while (w > MAX_PREVIEW_SIDE || h > MAX_PREVIEW_SIDE) && level + 1 < mips { offset += format.level_bytes(w, h); w = (w / 2).max(1); h = (h / 2).max(1); level += 1; }
    let data = bytes.get(offset..offset + format.level_bytes(w, h)).context(tr!("the texture data is cut short"))?;
    let rgba = decode_level(format, data, w, h)?;
    let mut description = format!("{} {width}x{height}, {mips} mip{}", format.name(), if mips == 1 { "" } else { "s" });
    if level > 0 { description += &format!(", shown at {w}x{h}"); }
    Ok(Image { width: w, height: h, rgba, description })
}

/// A whole-image block decoder of `texture2ddecoder`.
type BlockDecoder = fn(&[u8], usize, usize, &mut [u32]) -> Result<(), &'static str>;

fn decode_level(format: Format, data: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    let (w, h) = (width as usize, height as usize);
    let block = |decode: BlockDecoder| -> Result<Vec<u8>> {
        // the block decoders want whole 4x4 blocks; decode padded and crop
        let (pw, ph) = (w.div_ceil(4) * 4, h.div_ceil(4) * 4);
        let mut pixels = vec![0u32; pw * ph];
        decode(data, pw, ph, &mut pixels).map_err(|error| anyhow::anyhow!("{error}"))?;
        // texture2ddecoder packs a pixel as 0xAARRGGBB
        Ok((0..h).flat_map(|y| pixels[y * pw..y * pw + w].to_vec()).flat_map(|pixel| { let [b, g, r, a] = pixel.to_le_bytes(); [r, g, b, a] }).collect())
    };
    let bytes_per = |n: usize| data.chunks_exact(n).take(w * h);
    Ok(match format {
        Format::Bc1 => block(texture2ddecoder::decode_bc1a)?, Format::Bc2 => block(texture2ddecoder::decode_bc2)?, Format::Bc3 => block(texture2ddecoder::decode_bc3)?,
        Format::Bc4 => block(texture2ddecoder::decode_bc4)?, Format::Bc5 => block(texture2ddecoder::decode_bc5)?, Format::Bc7 => block(texture2ddecoder::decode_bc7)?,
        Format::Bc6 { signed: false } => block(texture2ddecoder::decode_bc6_unsigned)?, Format::Bc6 { signed: true } => block(texture2ddecoder::decode_bc6_signed)?,
        Format::Rgba8 => bytes_per(4).flat_map(|p| [p[0], p[1], p[2], p[3]]).collect(), Format::Bgra8 => bytes_per(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect(),
        Format::Bgrx8 => bytes_per(4).flat_map(|p| [p[2], p[1], p[0], 255]).collect(), Format::Bgr8 => bytes_per(3).flat_map(|p| [p[2], p[1], p[0], 255]).collect(),
        Format::R8 => bytes_per(1).flat_map(|p| [p[0], p[0], p[0], 255]).collect(), Format::Rg8 => bytes_per(2).flat_map(|p| [p[0], p[1], 0, 255]).collect(),
    })
}

/// The playable sound in an audio entry: a `.fuz` voice file is lip-sync data followed by xWMA, so its sound is cut out.
pub fn audio_payload(name: &str, bytes: Vec<u8>) -> Result<(String, Vec<u8>)> {
    let ext = extension(name);
    if ext != "fuz" { return Ok((ext, bytes)); }
    anyhow::ensure!(bytes.get(..4) == Some(b"FUZE"), "{name} is not a FUZ voice file");
    let lip = u32_at(&bytes, 8)? as usize;
    let sound = bytes.get(12 + lip..).filter(|sound| !sound.is_empty()).context(tr!("the FUZ file holds no sound"))?;
    Ok(("xwm".into(), sound.to_vec()))
}

/// A program that plays a sound file given as its last argument.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Player {
    /// Executable to start for sound playback.
    pub program: PathBuf,
    /// Arguments to pass before the temporary audio path.
    pub args: Vec<String>,
}

/// The first player on `path_var` that handles `ext`. xWMA needs FFmpeg's decoder, so only `mpv` and `ffplay` take it.
pub fn find_player(ext: &str, path_var: &OsStr) -> Result<Player> {
    let general: [(&str, &[&str]); 2] = [("mpv", &["--no-video", "--really-quiet", "--no-terminal"]), ("ffplay", &["-nodisp", "-autoexit", "-loglevel", "quiet"])];
    let wav_only: [(&str, &[&str]); 3] = [("pw-play", &[]), ("paplay", &[]), ("aplay", &["-q"])];
    let candidates = general.iter().chain(if ext == "wav" { wav_only.iter() } else { [].iter() });
    for (name, args) in candidates {
        if let Some(program) = find_program(name, path_var) { return Ok(Player { program, args: args.iter().map(|arg| arg.to_string()).collect() }); }
    }
    anyhow::bail!("no audio player was found for .{ext}: install mpv or ffmpeg (ffplay){}", if ext == "wav" { ", or PipeWire's pw-play" } else { "" })
}

/// One sound playing at a time. Playing another, [`AudioPlayer::stop`] or dropping it stops the current one and deletes its file.
#[derive(Default)]
pub struct AudioPlayer { playing: Option<(Child, PathBuf, String)> }
impl AudioPlayer {
    /// Play the audio entry `name` of `archive`, writing it to a temporary file in `temp_dir`.
    pub fn play(&mut self, archive: &Path, name: &str, temp_dir: &Path) -> Result<String> {
        anyhow::ensure!(kind_of(name) == Kind::Audio, "{name} is not a sound file");
        let (ext, sound) = audio_payload(name, ba2::read_entry(archive, name)?)?;
        let player = find_player(&ext, &std::env::var_os("PATH").unwrap_or_default())?;
        self.play_with(&player, name, &ext, &sound, temp_dir)
    }
    /// Write the audio to a temporary file and start the supplied player.
    pub fn play_with(&mut self, player: &Player, name: &str, ext: &str, sound: &[u8], temp_dir: &Path) -> Result<String> {
        self.stop();
        fs::create_dir_all(temp_dir)?;
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default();
        let file = temp_dir.join(format!(".b-for-brahmin-sound-{nonce}.{ext}"));
        fs::write(&file, sound)?;
        // the player must not read or draw on the terminal the TUI owns
        match Command::new(&player.program).args(&player.args).arg(&file).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
            Ok(child) => { self.playing = Some((child, file, name.to_string())); }
            Err(error) => { let _ = fs::remove_file(&file); return Err(error).with_context(|| format!("starting {}", player.program.display())); }
        }
        Ok(format!("Playing {name} with {}", player.program.file_name().unwrap_or_default().to_string_lossy()))
    }
    /// The entry still playing, if any. A sound that has finished is cleaned up here.
    pub fn now_playing(&mut self) -> Option<&str> {
        if let Some((child, _, _)) = &mut self.playing { if !matches!(child.try_wait(), Ok(None)) { self.stop(); } }
        self.playing.as_ref().map(|(_, _, name)| name.as_str())
    }
    /// Stop the active player and remove its temporary audio file.
    pub fn stop(&mut self) {
        if let Some((mut child, file, _)) = self.playing.take() { let _ = child.kill(); let _ = child.wait(); let _ = fs::remove_file(file); }
    }
}
impl Drop for AudioPlayer { fn drop(&mut self) { self.stop(); } }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dds_cut_short_inside_its_header_is_refused_not_a_crash() {
        let mut bytes = b"DDS ".to_vec();
        bytes.extend(124u32.to_le_bytes());
        bytes.resize(86, 0);
        bytes[12..16].copy_from_slice(&4u32.to_le_bytes());
        bytes[16..20].copy_from_slice(&4u32.to_le_bytes());
        for length in 0..=bytes.len() { assert!(decode_dds(&bytes[..length]).is_err(), "{length} bytes"); }
    }
    use crate::test_util::TempDir;

    /// A legacy-header DDS with the given FourCC (or none, for uncompressed 32-bit BGRA) and payload.
    fn dds(width: u32, height: u32, mips: u32, fourcc: Option<&[u8; 4]>, payload: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0u8; 128];
        bytes[..4].copy_from_slice(b"DDS ");
        for (at, value) in [(4, 124), (12, height), (16, width), (28, mips), (76, 32)] { bytes[at..at + 4].copy_from_slice(&value.to_le_bytes()); }
        match fourcc {
            Some(code) => { bytes[80..84].copy_from_slice(&4u32.to_le_bytes()); bytes[84..88].copy_from_slice(code); }
            None => for (at, value) in [(80, 0x41u32), (88, 32), (92, 0x00ff_0000), (96, 0xff00), (100, 0xff), (104, 0xff00_0000)] { bytes[at..at + 4].copy_from_slice(&value.to_le_bytes()); },
        }
        bytes.extend_from_slice(payload);
        bytes
    }

    #[test]
    fn kinds_follow_the_extension() {
        assert_eq!(kind_of("Textures\\Rock_d.DDS"), Kind::Texture);
        for name in ["sound/fx/a.xwm", "Sound/Voice/b.FUZ", "c.wav"] { assert_eq!(kind_of(name), Kind::Audio, "{name}"); }
        assert_eq!(kind_of("meshes/rock.nif"), Kind::Mesh);
        assert_eq!(kind_of("scripts/a.pex"), Kind::None);
    }

    #[test]
    fn uncompressed_bgra_decodes_to_rgba() {
        let image = decode_dds(&dds(2, 1, 1, None, &[0, 0, 255, 255, 255, 0, 0, 128])).unwrap();
        assert_eq!((image.width, image.height), (2, 1));
        assert_eq!(image.rgba, [255, 0, 0, 255, 0, 0, 255, 128]);
        assert_eq!(image.view_rgba(View::Alpha), [255, 255, 255, 255, 128, 128, 128, 255]);
        assert!(image.description.starts_with("BGRA8 2x1, 1 mip"), "{}", image.description);
    }

    #[test]
    fn bc1_decodes_and_a_small_mip_is_picked_for_big_textures() {
        // one BC1 block: both endpoints pure red (RGB565 0xF800), every index 0
        let red_block = [0x00, 0xF8, 0x00, 0xF8, 0, 0, 0, 0];
        let image = decode_dds(&dds(4, 4, 1, Some(b"DXT1"), &red_block)).unwrap();
        assert!(image.rgba.chunks(4).all(|pixel| pixel == [255, 0, 0, 255]), "{:?}", &image.rgba[..8]);
        // 4096x8 with two mips: the 4096-wide level is skipped, the 2048x4 one is decoded
        let level0 = vec![0u8; Format::Bc1.level_bytes(4096, 8)];
        let level1 = red_block.repeat(Format::Bc1.level_bytes(2048, 4) / 8);
        let image = decode_dds(&dds(4096, 8, 2, Some(b"DXT1"), &[level0, level1].concat())).unwrap();
        assert_eq!((image.width, image.height), (2048, 4));
        assert!(image.description.ends_with("shown at 2048x4"), "{}", image.description);
        assert_eq!(image.rgb(100, 2, View::Color), [255, 0, 0]);
    }

    #[test]
    fn a_texture_inside_a_dx10_archive_is_decoded() {
        let dir = TempDir::new("preview-dx10");
        let red_block = [0x00, 0xF8, 0x00, 0xF8, 0, 0, 0, 0];
        dir.write("src/Textures/Red_d.dds", &dds(8, 4, 1, Some(b"DXT1"), &red_block.repeat(2)));
        let archive = dir.path().join("Pack - Textures.ba2");
        ba2::pack(&dir.path().join("src"), None, Some(&archive)).unwrap();
        let (kind, names) = ba2::list(&archive).unwrap();
        assert_eq!(kind, "DX10");
        let image = texture(&archive, &names[0]).unwrap();
        assert_eq!((image.width, image.height), (8, 4));
        assert_eq!(image.rgb(7, 3, View::Color), [255, 0, 0]);
    }

    #[test]
    fn broken_or_unknown_textures_are_refused() {
        assert!(decode_dds(b"nope").is_err());
        assert!(decode_dds(&dds(4, 4, 1, Some(b"DXT1"), &[0; 4])).unwrap_err().to_string().contains("cut short"));
        assert!(decode_dds(&dds(4, 4, 1, Some(b"ETC2"), &[0; 8])).unwrap_err().to_string().contains("cannot be previewed"));
    }

    #[test]
    fn the_grid_keeps_the_aspect_ratio_and_averages() {
        let image = Image { width: 4, height: 2, rgba: [[0, 0, 0, 255], [0, 0, 0, 255], [200, 0, 0, 255], [200, 0, 0, 255]].repeat(2).concat(), description: String::new() };
        let (cols, rows, cells) = image.grid(40, 40, 1.0, View::Color);
        assert_eq!((cols, rows), (40, 20));
        assert_eq!(cells[0], [0, 0, 0]);
        assert_eq!(cells[39], [200, 0, 0]);
        let (cols, rows, cells) = image.grid(2, 10, 1.0, View::Color);
        assert_eq!((cols, rows, cells), (2, 1, vec![[0, 0, 0], [200, 0, 0]]));
    }

    #[test]
    fn fuz_files_give_their_xwma_sound_and_other_audio_passes_through() {
        let fuz = [b"FUZE".as_slice(), &1u32.to_le_bytes(), &3u32.to_le_bytes(), b"lip", b"RIFFxwma"].concat();
        assert_eq!(audio_payload("v.fuz", fuz).unwrap(), ("xwm".into(), b"RIFFxwma".to_vec()));
        assert_eq!(audio_payload("a.WAV", b"RIFF".to_vec()).unwrap(), ("wav".into(), b"RIFF".to_vec()));
        assert!(audio_payload("v.fuz", b"FUZE\x01\0\0\0\x03\0\0\0lip".to_vec()).is_err(), "no sound after the lip data");
    }

    #[test]
    fn players_are_found_on_path_and_wav_has_more_choices() {
        let dir = TempDir::new("preview-players");
        let bin = dir.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        let make = |name: &str| { let path = bin.join(name); fs::write(&path, "#!/bin/sh\n").unwrap(); fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap(); };
        make("pw-play");
        assert!(find_player("xwm", bin.as_os_str()).unwrap_err().to_string().contains("install mpv or ffmpeg"));
        assert_eq!(find_player("wav", bin.as_os_str()).unwrap().program, bin.join("pw-play"));
        make("ffplay");
        assert_eq!(find_player("xwm", bin.as_os_str()).unwrap().program, bin.join("ffplay"));
    }

    #[test]
    fn playing_hands_the_sound_to_the_player_and_stopping_cleans_up() {
        let dir = TempDir::new("preview-play");
        let out = dir.path().join("heard");
        // the "player" copies the file it was given, then waits to be stopped
        let player = Player { program: "/bin/sh".into(), args: vec!["-c".into(), format!("cp \"$0\" '{}'; sleep 30", out.display())] };
        let mut audio = AudioPlayer::default();
        let message = audio.play_with(&player, "sound/a.xwm", "xwm", b"xwma-bytes", dir.path()).unwrap();
        assert_eq!(message, "Playing sound/a.xwm with sh");
        for _ in 0..100 { if out.exists() && fs::read(&out).map(|bytes| bytes.len()).unwrap_or(0) == 10 { break; } std::thread::sleep(std::time::Duration::from_millis(20)); }
        assert_eq!(fs::read(&out).unwrap(), b"xwma-bytes");
        assert_eq!(audio.now_playing(), Some("sound/a.xwm"));
        audio.stop();
        assert_eq!(audio.now_playing(), None);
        assert!(fs::read_dir(dir.path()).unwrap().flatten().all(|item| !item.file_name().to_string_lossy().starts_with(".b-for-brahmin-sound")), "the temporary sound is deleted");
    }
}
