//! The texture upscaler's files fetched into its folder beside the game: ONNX Runtime with
//! DirectML (out of its Python wheel, which holds both DLLs), the upscaler's model and the
//! relief's. Each download comes from a pinned address and must have its pinned SHA-256; each
//! file put in place must have its own, and the DLLs a valid Authenticode signature of
//! Microsoft's. The files already in place are checked against their digests too: one that
//! differs counts as missing.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use sha2::{Digest, Sha256};
use texture_upscale::names::{DEFAULT_MODEL, DEFAULT_RELIEF, DIR, DIRECTML, MODELS, RUNTIME};

/// A file in place: in the upscaler's folder or its models', its name, its SHA-256, whether it
/// is a DLL signed by Microsoft.
struct Installed {
    model: bool,
    name: &'static str,
    sha256: &'static str,
    signed: bool,
}

/// What comes from where: the download's address, size and SHA-256, and the files it gives
/// (the download itself, or entries of the zip it is).
struct Item {
    what: &'static str,
    url: &'static str,
    sha256: &'static str,
    size: u64,
    /// Each file: the zip entry it is in (`None`: the download is the file), and the file.
    files: &'static [(Option<&'static str>, Installed)],
}

const ITEMS: [Item; 3] = [
    Item {
        what: "ONNX Runtime 1.24.4 with DirectML",
        url: "https://files.pythonhosted.org/packages/88/ea/33814eb0ec96775eda4c1d30b0d86e91d7d2cd0d84c66d3915aef0e06fa3/onnxruntime_directml-1.24.4-cp312-cp312-win_amd64.whl",
        sha256: "f2ecb68b7b7b259d2ef3112ae760149f9b5a1e7c0fbb73d539da6250a648a614",
        size: 25_111_930,
        files: &[
            (Some("onnxruntime/capi/onnxruntime.dll"), Installed { model: false, name: RUNTIME, sha256: "302c69f9779d63ef4ab90316e59444c4acbaca7fe3455020d79d10bcfcb00715", signed: true }),
            (Some("onnxruntime/capi/DirectML.dll"), Installed { model: false, name: DIRECTML, sha256: "b73972115320e906a49602f2027a3266622881b0d325ba685e0f165a9482a8d7", signed: true }),
        ],
    },
    Item {
        what: "the upscaler (4x-UltraSharpV2 Lite)",
        url: "https://huggingface.co/yuvraj108c/ComfyUI-Upscaler-Onnx/resolve/4b81f911b425479a7209b0a89c9493abfd661892/4x-UltraSharpV2_Lite.onnx",
        sha256: "bb8960986aabf060b7da4c769b33b7b23fa092c8a579b3127827571866ad62c3",
        size: 35_312_910,
        files: &[(None, Installed { model: true, name: DEFAULT_MODEL, sha256: "bb8960986aabf060b7da4c769b33b7b23fa092c8a579b3127827571866ad62c3", signed: false })],
    },
    Item {
        what: "the relief (DeepBump)",
        url: "https://raw.githubusercontent.com/HugoTini/DeepBump/fad19ba87daed12b1d0410a57e74f3d79e82f78d/deepbump256.onnx",
        sha256: "3a2ababc5fa652b19040a0f3d639b71826368e52ad805cf70ffb0e7c96a54d67",
        size: 26_706_979,
        files: &[(None, Installed { model: true, name: DEFAULT_RELIEF, sha256: "3a2ababc5fa652b19040a0f3d639b71826368e52ad805cf70ffb0e7c96a54d67", signed: false })],
    },
];

/// Where a file goes below `game_dir`: the runtime in the upscaler's folder, models in its
/// `models`.
fn target(game_dir: &Path, file: &Installed) -> PathBuf {
    let dir = game_dir.join(DIR);
    if file.model { dir.join(MODELS).join(file.name) } else { dir.join(file.name) }
}

/// Whether every file of `item` is in place with its digest.
fn in_place(game_dir: &Path, item: &Item) -> bool {
    item.files.iter().all(|(_, f)| sha256_of(&target(game_dir, f)).is_ok_and(|d| d == f.sha256))
}

/// What of the upscaler's files is missing beside the game in `game_dir`, or not as it should
/// be: each download's name and size in megabytes.
pub fn missing(game_dir: &Path) -> Vec<(&'static str, u64)> {
    ITEMS.iter().filter(|i| !in_place(game_dir, i)).map(|i| (i.what, i.size.div_ceil(1_000_000))).collect()
}

/// How the download goes, for the window.
#[derive(Debug, Default)]
pub struct Progress {
    pub what: &'static str,
    pub done: u64,
    pub total: u64,
    /// Set once it ends.
    pub finished: Option<Result<(), String>>,
}

pub type Shared = Arc<Mutex<Progress>>;

pub fn lock(p: &Shared) -> MutexGuard<'_, Progress> {
    p.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The missing files fetched on a thread of their own; `repaint` is called as it goes.
pub fn start(game_dir: PathBuf, repaint: impl Fn() + Send + 'static) -> Shared {
    let progress: Shared = Arc::default();
    let shared = Arc::clone(&progress);
    let spawned = std::thread::Builder::new().name("download".into()).spawn(move || {
        let result = ITEMS.iter().filter(|i| !in_place(&game_dir, i)).try_for_each(|i| fetch(&game_dir, i, &shared, &repaint));
        lock(&shared).finished = Some(result);
        repaint();
    });
    if let Err(e) = spawned {
        lock(&progress).finished = Some(Err(e.to_string()));
    }
    progress
}

/// `item` downloaded beside its place and checked, its files taken out and checked, then put
/// in place.
fn fetch(game_dir: &Path, item: &Item, progress: &Shared, repaint: &impl Fn()) -> Result<(), String> {
    {
        let mut p = lock(progress);
        (p.what, p.done, p.total) = (item.what, 0, item.size);
    }
    let failed = |e: String| format!("{}: {e}", item.what);
    let dir = game_dir.join(DIR);
    fs::create_dir_all(dir.join(MODELS)).map_err(|e| failed(e.to_string()))?;
    let download = dir.join(format!(".{}.part", item.sha256));
    let result = (|| {
        let digest = save(item, &download, progress, repaint)?;
        if digest != item.sha256 {
            return Err(format!("the download is not the file it should be (SHA-256 {digest})"));
        }
        let mut parts = Vec::new();
        let checked = item.files.iter().try_for_each(|(entry, file)| {
            let to = target(game_dir, file);
            let part = to.with_extension("part");
            parts.push(part.clone());
            take_out(&download, *entry, &part).map_err(|e| e.to_string())?;
            check(&part, file)?;
            Ok::<_, String>(())
        });
        let placed = checked.and_then(|()| item.files.iter().zip(&parts).try_for_each(|((_, file), part)| fs::rename(part, target(game_dir, file)).map_err(|e| e.to_string())));
        for part in parts.iter().filter(|p| p.exists()) {
            let _ = fs::remove_file(part);
        }
        placed
    })();
    let _ = fs::remove_file(&download);
    result.map_err(failed)
}

/// The download streamed into `to`; its SHA-256.
fn save(item: &Item, to: &Path, progress: &Shared, repaint: &impl Fn()) -> Result<String, String> {
    let mut response = ureq::get(item.url).call().map_err(|e| e.to_string())?;
    // Never more than it should be.
    let mut reader = response.body_mut().as_reader().take(item.size + 1);
    let mut file = File::create(to).map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        lock(progress).done += n as u64;
        repaint();
    }
    Ok(hex(&hash.finalize()))
}

/// A file out of the download: the zip entry `entry`, or the download itself.
fn take_out(download: &Path, entry: Option<&str>, to: &Path) -> io::Result<()> {
    let Some(entry) = entry else {
        return fs::copy(download, to).map(|_| ());
    };
    let mut zip = zip::ZipArchive::new(File::open(download)?).map_err(io::Error::other)?;
    let mut entry = zip.by_name(entry).map_err(io::Error::other)?;
    io::copy(&mut entry, &mut File::create(to)?).map(|_| ())
}

/// A file taken out is the one it should be: its digest, and a DLL's signature.
fn check(path: &Path, file: &Installed) -> Result<(), String> {
    let digest = sha256_of(path).map_err(|e| e.to_string())?;
    if digest != file.sha256 {
        return Err(format!("{} is not the file it should be (SHA-256 {digest})", file.name));
    }
    if file.signed {
        signed_by_microsoft(path).map_err(|e| format!("{}: {e}", file.name))?;
    }
    Ok(())
}

/// Windows' own check of a file's Authenticode signature (`Get-AuthenticodeSignature`): valid,
/// and signed by Microsoft.
fn signed_by_microsoft(path: &Path) -> Result<(), String> {
    let script = "param($p) $s = Get-AuthenticodeSignature -LiteralPath $p; \"$($s.Status)|$($s.SignerCertificate.Subject)\"";
    let out = Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", &format!("& {{ {script} }} '{}'", path.display().to_string().replace('\'', "''"))]).output().map_err(|e| format!("cannot check the signature: {e}"))?;
    let answer = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    match answer.split_once('|') {
        Some(("Valid", subject)) if subject.contains("O=Microsoft Corporation") => Ok(()),
        _ => Err(format!("no valid signature of Microsoft's ({answer})")),
    }
}

fn sha256_of(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    io::copy(&mut file, &mut hash)?;
    Ok(hex(&hash.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
