//! The game's FFmpeg 4.3 (`libavutil-56`, `libavcodec-58`, which Panorama plays its videos
//! with), loaded at run time to decode VP8 and VP9 frames.
#![allow(unsafe_code)]

use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::null_mut;

use libloading::Library;

/// A WebM video track's codec, as FFmpeg numbers it (`AV_CODEC_ID_VP8`, `AV_CODEC_ID_VP9`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Codec {
    Vp8 = 139,
    Vp9 = 167,
}
/// `AVERROR(EAGAIN)` and `AVERROR_EOF` (`FFERRTAG('E','O','F',' ')`).
const EAGAIN: i32 = -11;
const EOF: i32 = -0x2046_4F45;
/// `AV_PIX_FMT_YUV420P`.
const YUV420P: i32 = 0;
/// FFmpeg 4.3's `AVPacket`: `data` and `size` after `buf`, `pts` and `dts`.
const PACKET_DATA: usize = 24;
/// FFmpeg 4.3's `AVFrame`: `data[8]`, `linesize[8]`, `extended_data`, `width`, `height`,
/// `nb_samples`, `format`.
const FRAME_LINESIZE: usize = 64;
const FRAME_WIDTH: usize = 104;
const FRAME_HEIGHT: usize = 108;
const FRAME_FORMAT: usize = 116;

type FindDecoderFn = unsafe extern "C" fn(i32) -> *const c_void;
type AllocContextFn = unsafe extern "C" fn(*const c_void) -> *mut c_void;
type OpenFn = unsafe extern "C" fn(*mut c_void, *const c_void, *mut c_void) -> i32;
type FreeContextFn = unsafe extern "C" fn(*mut *mut c_void);
type PacketAllocFn = unsafe extern "C" fn() -> *mut c_void;
type NewPacketFn = unsafe extern "C" fn(*mut c_void, i32) -> i32;
type FreeFn = unsafe extern "C" fn(*mut *mut c_void);
type SendFn = unsafe extern "C" fn(*mut c_void, *const c_void) -> i32;
type ReceiveFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32;
type FrameAllocFn = unsafe extern "C" fn() -> *mut c_void;
type LogLevelFn = unsafe extern "C" fn(i32);
type OptSetIntFn = unsafe extern "C" fn(*mut c_void, *const std::ffi::c_char, i64, i32) -> i32;

/// `AV_LOG_QUIET`: FFmpeg prints nothing.
const LOG_QUIET: i32 = -8;

/// Copies a function pointer out of the library.
///
/// SAFETY: `T` must be the exact C signature of the exported symbol, and the pointer must not
/// outlive `lib` (every copy lives in the same `Decoder` as the library).
unsafe fn symbol<T: Copy>(lib: &Library, name: &[u8]) -> Result<T, String> {
    // SAFETY: forwarded from the caller.
    unsafe { lib.get::<T>(name) }.map(|s| *s).map_err(|e| format!("{}: {e}", String::from_utf8_lossy(&name[..name.len() - 1])))
}

/// A decoded frame's size and its Y, U and V planes with their strides, borrowed from FFmpeg
/// until the next frame.
pub(super) struct Frame<'a> {
    pub width: usize,
    pub height: usize,
    pub planes: [(&'a [u8], usize); 3],
}

/// An open decoder.
pub(super) struct Decoder {
    context: *mut c_void,
    frame: *mut c_void,
    free_context: FreeContextFn,
    packet_alloc: PacketAllocFn,
    new_packet: NewPacketFn,
    packet_free: FreeFn,
    send: SendFn,
    receive: ReceiveFn,
    frame_free: FreeFn,
    /// Keep the function pointers above valid; dropped last (`avcodec` before `avutil`).
    _codec: Library,
    _util: Library,
}

impl Decoder {
    /// Loads `libs` (`avutil`, then `avcodec`, which needs it) and opens `kind`'s decoder, on
    /// as many threads as FFmpeg picks for the machine (a 3840 × 2160 VP9 frame is more than
    /// one thread decodes in a frame's time).
    pub(super) fn open(libs: &[PathBuf; 2], kind: Codec) -> Result<Decoder, String> {
        // SAFETY: loading FFmpeg runs only its own initializers.
        let util = unsafe { Library::new(&libs[0]) }.map_err(|e| format!("{}: {e}", libs[0].display()))?;
        // SAFETY: as above; its avutil is the one loaded just now.
        let codec = unsafe { Library::new(&libs[1]) }.map_err(|e| format!("{}: {e}", libs[1].display()))?;
        // SAFETY: the signatures are FFmpeg 4.3's (avcodec 58, avutil 56), the library's own.
        unsafe {
            let find: FindDecoderFn = symbol(&codec, b"avcodec_find_decoder\0")?;
            let alloc: AllocContextFn = symbol(&codec, b"avcodec_alloc_context3\0")?;
            let open: OpenFn = symbol(&codec, b"avcodec_open2\0")?;
            let free_context: FreeContextFn = symbol(&codec, b"avcodec_free_context\0")?;
            let frame_alloc: FrameAllocFn = symbol(&util, b"av_frame_alloc\0")?;
            let frame_free: FreeFn = symbol(&util, b"av_frame_free\0")?;
            let log_level: LogLevelFn = symbol(&util, b"av_log_set_level\0")?;
            log_level(LOG_QUIET);
            let set_int: OptSetIntFn = symbol(&util, b"av_opt_set_int\0")?;
            let decoder = find(kind as i32);
            if decoder.is_null() {
                return Err(format!("no {kind:?} decoder"));
            }
            let mut context = alloc(decoder);
            if context.is_null() {
                return Err("avcodec_alloc_context3 failed".to_owned());
            }
            // `threads` 0: FFmpeg's own count (refused by a build without threads: one then).
            set_int(context, c"threads".as_ptr(), 0, 0);
            let status = open(context, decoder, null_mut());
            if status < 0 {
                free_context(&mut context);
                return Err(format!("avcodec_open2: {status}"));
            }
            let mut frame = frame_alloc();
            if frame.is_null() {
                free_context(&mut context);
                frame_free(&mut frame);
                return Err("av_frame_alloc failed".to_owned());
            }
            Ok(Decoder {
                context,
                frame,
                free_context,
                packet_alloc: symbol(&codec, b"av_packet_alloc\0")?,
                new_packet: symbol(&codec, b"av_new_packet\0")?,
                packet_free: symbol(&codec, b"av_packet_free\0")?,
                send: symbol(&codec, b"avcodec_send_packet\0")?,
                receive: symbol(&codec, b"avcodec_receive_frame\0")?,
                frame_free,
                _codec: codec,
                _util: util,
            })
        }
    }

    /// Sends `packet` (`None`: the end) and hands each frame it gives to `take`.
    pub(super) fn decode(&self, packet: Option<&[u8]>, take: &mut dyn FnMut(Frame)) -> Result<(), String> {
        // SAFETY: the packet is FFmpeg's own, sized by `av_new_packet` before the copy into its
        // data (at `PACKET_DATA` in 4.3's layout) and freed after the send; the frame's planes
        // are read within its width and height (halved for U and V) at its strides, while the
        // frame is FFmpeg's, before the next receive.
        unsafe {
            let status = match packet {
                Some(bytes) => {
                    let mut pkt = (self.packet_alloc)();
                    if pkt.is_null() {
                        return Err("av_packet_alloc failed".to_owned());
                    }
                    let size = i32::try_from(bytes.len()).map_err(|e| e.to_string())?;
                    if (self.new_packet)(pkt, size) < 0 {
                        (self.packet_free)(&mut pkt);
                        return Err("av_new_packet failed".to_owned());
                    }
                    let data = *(pkt.cast::<u8>().add(PACKET_DATA).cast::<*mut u8>());
                    std::ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len());
                    let s = (self.send)(self.context, pkt);
                    (self.packet_free)(&mut pkt);
                    s
                }
                None => (self.send)(self.context, std::ptr::null()),
            };
            if status < 0 && status != EOF {
                return Err(format!("avcodec_send_packet: {status}"));
            }
            loop {
                let r = (self.receive)(self.context, self.frame);
                if r == EAGAIN || r == EOF {
                    return Ok(());
                }
                if r < 0 {
                    return Err(format!("avcodec_receive_frame: {r}"));
                }
                let base = self.frame.cast::<u8>();
                let int = |at: usize| *(base.add(at).cast::<i32>());
                if int(FRAME_FORMAT) != YUV420P {
                    return Err(format!("pixel format {}", int(FRAME_FORMAT)));
                }
                let (w, h) = (usize::try_from(int(FRAME_WIDTH)).unwrap_or(0), usize::try_from(int(FRAME_HEIGHT)).unwrap_or(0));
                let plane = |k: usize, rows: usize| {
                    let data = *(base.cast::<*const u8>().add(k));
                    let stride = usize::try_from(int(FRAME_LINESIZE + 4 * k)).unwrap_or(0);
                    (if data.is_null() || stride == 0 { &[][..] } else { std::slice::from_raw_parts(data, stride * rows) }, stride)
                };
                let planes = [plane(0, h), plane(1, h.div_ceil(2)), plane(2, h.div_ceil(2))];
                if w == 0 || h == 0 || planes.iter().any(|(p, _)| p.is_empty()) {
                    continue;
                }
                take(Frame { width: w, height: h, planes });
            }
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: both were made by FFmpeg in `open` and are freed once here.
        unsafe {
            (self.frame_free)(&mut self.frame);
            (self.free_context)(&mut self.context);
        }
    }
}
