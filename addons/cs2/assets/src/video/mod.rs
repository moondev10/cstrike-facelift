//! Panorama's videos (`panorama/videos/*.webm`, loose files of the game's content folder): the
//! WebM container read here, its VP8 or VP9 frames decoded by the game's own FFmpeg ([`ffi`])
//! into RGBA.

mod ffi;

/// A video's frames, straight RGBA, at their rate.
pub struct Video {
    pub width: u32,
    pub height: u32,
    /// Frames a second.
    pub fps: f32,
    pub frames: Vec<Vec<u8>>,
}

/// The EBML elements read (Matroska's IDs).
const SEGMENT: u32 = 0x1853_8067;
const TRACKS: u32 = 0x1654_AE6B;
const TRACK_ENTRY: u32 = 0xAE;
const TRACK_NUMBER: u32 = 0xD7;
const CODEC_ID: u32 = 0x86;
const VIDEO: u32 = 0xE0;
const PIXEL_HEIGHT: u32 = 0xBA;
const COLOUR: u32 = 0x55B0;
const MATRIX_COEFFICIENTS: u32 = 0x55B1;
const DEFAULT_DURATION: u32 = 0x23_E383;
const CLUSTER: u32 = 0x1F43_B675;
const CLUSTER_TIMECODE: u32 = 0xE7;
const SIMPLE_BLOCK: u32 = 0xA3;
const BLOCK_GROUP: u32 = 0xA0;
const BLOCK: u32 = 0xA1;
const INFO: u32 = 0x1549_A966;
const DURATION: u32 = 0x4489;
const TIMECODE_SCALE: u32 = 0x2A_D7B1;

/// An element's ID (its marker bits kept) and where it is.
fn id(b: &[u8], at: usize) -> Option<(u32, usize)> {
    let first = *b.get(at)?;
    let len = first.leading_zeros() as usize + 1;
    if len > 4 {
        return None;
    }
    Some((b.get(at..at + len)?.iter().fold(0u32, |v, &x| (v << 8) | u32::from(x)), len))
}

/// A size (its marker bits taken out; `None` for "unknown") and its length.
fn size(b: &[u8], at: usize) -> Option<(Option<u64>, usize)> {
    let first = *b.get(at)?;
    let len = first.leading_zeros() as usize + 1;
    if len > 8 {
        return None;
    }
    let mut v = u64::from(first) & ((1u64 << (8 - len)) - 1);
    for &x in b.get(at + 1..at + len)? {
        v = (v << 8) | u64::from(x);
    }
    let unknown = v == (1u64 << (7 * len)) - 1;
    Some(((!unknown).then_some(v), len))
}

/// The children of the element body `b`: each ID and body (an unknown size runs to the end).
fn children(b: &[u8]) -> Vec<(u32, &[u8])> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < b.len() {
        let Some((id, n)) = id(b, at) else { break };
        let Some((len, m)) = size(b, at + n) else { break };
        let start = at + n + m;
        let end = len.map_or(b.len(), |l| (start as u64 + l).min(b.len() as u64) as usize);
        out.push((id, &b[start.min(end)..end]));
        at = end;
    }
    out
}

fn uint(b: &[u8]) -> u64 {
    b.iter().fold(0, |v, &x| (v << 8) | u64::from(x))
}

fn float(b: &[u8]) -> Option<f64> {
    match b.len() {
        4 => Some(f64::from(f32::from_be_bytes(b.try_into().ok()?))),
        8 => Some(f64::from_be_bytes(b.try_into().ok()?)),
        _ => None,
    }
}

/// A WebM's video track: its codec, its frames' height and whether their colours are BT.709's
/// (the track's `MatrixCoefficients` 1; else BT.601's).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Track {
    codec: ffi::Codec,
    height: u32,
    bt709: bool,
}

/// A WebM's VP8 or VP9 track: what it is, its frames' bytes in order, and its rate.
fn demux(data: &[u8]) -> Result<(Track, Vec<&[u8]>, f32), String> {
    let segment = children(data).into_iter().find(|(id, _)| *id == SEGMENT).ok_or("no segment")?.1;
    let parts = children(segment);
    let entries: Vec<Vec<(u32, &[u8])>> = parts.iter().filter(|(id, _)| *id == TRACKS).flat_map(|(_, t)| children(t)).filter(|(id, _)| *id == TRACK_ENTRY).map(|(_, e)| children(e)).collect();
    let codec_of = |e: &Vec<(u32, &[u8])>| match e.iter().find(|(id, _)| *id == CODEC_ID)?.1 {
        b"V_VP8" => Some(ffi::Codec::Vp8),
        b"V_VP9" => Some(ffi::Codec::Vp9),
        _ => None,
    };
    let (track, codec) = entries.iter().find_map(|e| Some((e, codec_of(e)?))).ok_or("no VP8 or VP9 track")?;
    let video: Vec<(u32, &[u8])> = track.iter().filter(|(id, _)| *id == VIDEO).flat_map(|(_, v)| children(v)).collect();
    let height = video.iter().find(|(id, _)| *id == PIXEL_HEIGHT).map_or(0, |(_, v)| uint(v) as u32);
    let bt709 = video.iter().filter(|(id, _)| *id == COLOUR).flat_map(|(_, c)| children(c)).any(|(id, v)| id == MATRIX_COEFFICIENTS && uint(v) == 1);
    let number = track.iter().find(|(id, _)| *id == TRACK_NUMBER).map_or(1, |(_, v)| uint(v));
    let frame_ns = track.iter().find(|(id, _)| *id == DEFAULT_DURATION).map(|(_, v)| uint(v)).filter(|&ns| ns > 0);
    let mut frames = Vec::new();
    // The first and the last frame's time (the segment's ticks).
    let mut times: Option<(i64, i64)> = None;
    for (_, cluster) in parts.iter().filter(|(id, _)| *id == CLUSTER) {
        let inside = children(cluster);
        let cluster_time = inside.iter().find(|(id, _)| *id == CLUSTER_TIMECODE).map_or(0, |(_, v)| uint(v) as i64);
        for (id, body) in inside {
            let block = match id {
                SIMPLE_BLOCK => body,
                BLOCK_GROUP => match children(body).into_iter().find(|(id, _)| *id == BLOCK) {
                    Some((_, b)) => b,
                    None => continue,
                },
                _ => continue,
            };
            // The track's number (a size-coded integer), the time code, the flags, the frame
            // (no lacing in a video track).
            let Some((track_no, n)) = size(block, 0) else { continue };
            if track_no != Some(number) || block.len() < n + 3 || block[n + 2] & 0x06 != 0 {
                continue;
            }
            let time = cluster_time + i64::from(i16::from_be_bytes([block[n], block[n + 1]]));
            times = Some((times.map_or(time, |(first, _)| first), time));
            frames.push(&block[n + 3..]);
        }
    }
    // The rate: the track's frame duration; else its frames over the time from its first to
    // its last (its blocks' time codes); else over the segment's duration.
    let info: Vec<(u32, &[u8])> = parts.iter().filter(|(id, _)| *id == INFO).flat_map(|(_, i)| children(i)).collect();
    let scale = info.iter().find(|(id, _)| *id == TIMECODE_SCALE).map_or(1_000_000, |(_, v)| uint(v)) as f64;
    let fps = match (frame_ns, times) {
        (Some(ns), _) => 1e9 / ns as f32,
        (None, Some((first, last))) if last > first && frames.len() > 1 => ((frames.len() - 1) as f64 * 1e9 / ((last - first) as f64 * scale)) as f32,
        _ => {
            let duration = info.iter().find(|(id, _)| *id == DURATION).and_then(|(_, v)| float(v)).map(|d| d * scale / 1e9);
            duration.filter(|&d| d > 0.0).map_or(30.0, |d| (frames.len() as f64 / d) as f32)
        }
    };
    Ok((Track { codec, height, bt709 }, frames, fps))
}

/// Limited-range YUV 4:2:0 planes to RGBA (BT.709's matrix, or BT.601's), in 16.16 fixed
/// point. `halved`: at half the size each way, a pixel the mean of the four lumas over one
/// chroma sample (a 2160-line movie on a 1080-line screen).
fn rgba(width: usize, height: usize, (y, ys): (&[u8], usize), (u, us): (&[u8], usize), (v, vs): (&[u8], usize), bt709: bool, halved: bool) -> (usize, usize, Vec<u8>) {
    // 1.164 × 65536, then Cr to red, Cr and Cb to green, Cb to blue.
    const LUMA: i32 = 76_309;
    let [rv, gv, gu, bu] = if bt709 { [117_489, 34_925, 13_975, 138_438] } else { [104_597, 53_279, 25_675, 132_201] };
    let (w, h) = if halved { (width / 2, height / 2) } else { (width, height) };
    let mut out = vec![255u8; w * h * 4];
    for (row, line) in out.chunks_exact_mut(w * 4).enumerate() {
        let chroma = if halved { row } else { row / 2 };
        let (u, v) = (&u[chroma * us..], &v[chroma * vs..]);
        for (col, px) in line.chunks_exact_mut(4).enumerate() {
            let (l, c) = if halved {
                let (a, b) = (&y[2 * row * ys + 2 * col..], &y[(2 * row + 1) * ys + 2 * col..]);
                ((i32::from(a[0]) + i32::from(a[1]) + i32::from(b[0]) + i32::from(b[1]) + 2) / 4, col)
            } else {
                (i32::from(y[row * ys + col]), col / 2)
            };
            let (l, cb, cr) = ((l - 16) * LUMA + 32_768, i32::from(u[c]) - 128, i32::from(v[c]) - 128);
            px[0] = ((l + rv * cr) >> 16).clamp(0, 255) as u8;
            px[1] = ((l - gv * cr - gu * cb) >> 16).clamp(0, 255) as u8;
            px[2] = ((l + bu * cb) >> 16).clamp(0, 255) as u8;
        }
    }
    (w, h, out)
}

/// The video in `data` (a WebM with a VP8 or VP9 track), decoded with the game's FFmpeg.
pub fn decode_webm(data: &[u8]) -> Result<Video, String> {
    let (track, packets, fps) = demux(data)?;
    let libs = crate::install::video_libraries().ok_or("no FFmpeg in the game's install")?;
    let decoder = ffi::Decoder::open(&libs, track.codec)?;
    let mut video = Video { width: 0, height: 0, fps, frames: Vec::with_capacity(packets.len()) };
    let mut take = |f: ffi::Frame| {
        let (w, h) = (f.width, f.height);
        if video.frames.is_empty() {
            (video.width, video.height) = (w as u32, h as u32);
        }
        if (w as u32, h as u32) == (video.width, video.height) {
            video.frames.push(rgba(w, h, f.planes[0], f.planes[1], f.planes[2], track.bt709, false).2);
        }
    };
    for p in packets {
        decoder.decode(Some(p), &mut take)?;
    }
    decoder.decode(None, &mut take)?;
    if video.frames.is_empty() {
        return Err("no frames".to_owned());
    }
    Ok(video)
}

/// A video played frame by frame (a long one, which [`decode_webm`] would hold whole): the
/// WebM's packets decoded as they are asked for.
pub struct Player {
    data: Vec<u8>,
    /// Each packet's place in `data`.
    packets: Vec<std::ops::Range<usize>>,
    next: usize,
    decoder: ffi::Decoder,
    track: Track,
    /// The frames are given at half their size each way ([`Player::fit`]).
    halved: bool,
    /// Frames a second.
    pub fps: f32,
    /// What the last packets gave and was not taken yet.
    ready: std::collections::VecDeque<Picture>,
    flushed: bool,
}

/// A frame of a [`Player`]: straight RGBA.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Player {
    /// The video in `data` (a WebM with a VP8 or VP9 track), to be decoded with the game's
    /// FFmpeg.
    pub fn open(data: Vec<u8>) -> Result<Player, String> {
        let (track, packets, fps) = demux(&data)?;
        let base = data.as_ptr() as usize;
        let packets = packets.iter().map(|p| p.as_ptr() as usize - base..p.as_ptr() as usize - base + p.len()).collect();
        let libs = crate::install::video_libraries().ok_or("no FFmpeg in the game's install")?;
        Ok(Player { decoder: ffi::Decoder::open(&libs, track.codec)?, track, halved: false, data, packets, next: 0, fps, ready: Default::default(), flushed: false })
    }

    /// The frames for a box `height` pixels tall: at half their size while that is no smaller
    /// than the box (nothing is lost, and a quarter of the bytes go to the screen).
    pub fn fit(&mut self, height: u32) {
        self.halved = self.track.height / 2 >= height.max(1);
    }

    /// How many frames it has (its packets: one each).
    pub fn frames(&self) -> usize {
        self.packets.len()
    }

    /// The next frame; `None` after the last.
    pub fn picture(&mut self) -> Result<Option<Picture>, String> {
        while self.ready.is_empty() && !self.flushed {
            let ready = &mut self.ready;
            let (bt709, halved) = (self.track.bt709, self.halved);
            let mut take = |f: ffi::Frame| {
                let (width, height, rgba) = rgba(f.width, f.height, f.planes[0], f.planes[1], f.planes[2], bt709, halved);
                ready.push_back(Picture { width: width as u32, height: height as u32, rgba });
            };
            match self.packets.get(self.next) {
                Some(range) => self.decoder.decode(Some(&self.data[range.clone()]), &mut take)?,
                None => {
                    self.decoder.decode(None, &mut take)?;
                    self.flushed = true;
                }
            }
            self.next += 1;
        }
        Ok(self.ready.pop_front())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An element: its ID's bytes, a one-byte size, the body.
    fn el(id: &[u8], body: &[u8]) -> Vec<u8> {
        let mut v = id.to_vec();
        v.push(0x80 | body.len() as u8);
        v.extend_from_slice(body);
        v
    }

    #[test]
    fn the_vp8_track_s_blocks_come_out_in_order_at_the_track_s_rate() {
        let track = [el(&[0xD7], &[2]), el(&[0x86], b"V_VP8"), el(&[0x23, 0xE3, 0x83], &[0x01, 0xFC, 0xA0, 0x55])].concat();
        let other = [el(&[0xD7], &[1]), el(&[0x86], b"A_OPUS")].concat();
        let tracks = el(&[0x16, 0x54, 0xAE, 0x6B], &[el(&[0xAE], &other), el(&[0xAE], &track)].concat());
        // Track 2's frames (`0x82` codes 2), one in a block group; track 1's left out.
        let cluster = el(&[0x1F, 0x43, 0xB6, 0x75], &[el(&[0xA3], &[0x82, 0, 0, 0x80, 1, 2]), el(&[0xA3], &[0x81, 0, 0, 0x80, 9]), el(&[0xA0], &el(&[0xA1], &[0x82, 0, 1, 0, 3]))].concat());
        let mut segment = vec![0x18, 0x53, 0x80, 0x67, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
        segment.extend(tracks);
        segment.extend(cluster);
        let (track, frames, fps) = demux(&segment).unwrap();
        assert_eq!(track.codec, ffi::Codec::Vp8);
        assert_eq!(frames, [&[1u8, 2][..], &[3][..]]);
        assert!((fps - 30.0).abs() < 0.01, "{fps}");
    }
}
