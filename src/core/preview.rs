use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static THUMB_SEQ: AtomicU64 = AtomicU64::new(0);

pub struct Thumbnail {
    pub path: PathBuf,
    pub orig_w: Option<u32>,
    pub orig_h: Option<u32>,
}

impl Thumbnail {
    pub fn remove(&self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn temp_output_path() -> PathBuf {
    let n = THUMB_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "ayadir-thumb-{}-{}-{}.png",
        std::process::id(),
        nanos,
        n
    ))
}

fn safe_path(path: &Path) -> OsString {
    // Evita que una ruta relativa que empiece por '-' se confunda con una opcion.
    if path.is_relative() {
        let mut p = OsString::from("./");
        p.push(path.as_os_str());
        p
    } else {
        path.as_os_str().to_os_string()
    }
}

fn input_spec(path: &Path) -> OsString {
    let mut spec = safe_path(path);
    let is_gif = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("gif"))
        .unwrap_or(false);
    if is_gif {
        // Solo el primer cuadro del GIF.
        spec.push("[0]");
    }
    spec
}

fn run_quiet(cmd: &mut Command) -> bool {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn output_ok(path: &Path) -> bool {
    fs::metadata(path).map(|m| m.len() > 0).unwrap_or(false)
}

fn imagemagick_thumbnail(tool: &str, src: &Path, out: &Path, max_w: u32, max_h: u32) -> bool {
    let geom = format!("{}x{}>", max_w, max_h);
    let hint = format!("{}x{}", max_w * 2, max_h * 2);
    let mut cmd = Command::new(tool);
    cmd.arg("-quiet")
        .arg("-define")
        .arg(format!("jpeg:size={}", hint))
        .arg(input_spec(src))
        .arg("-auto-orient")
        .arg("-thumbnail")
        .arg(&geom)
        .arg("-strip")
        .arg(out);
    run_quiet(&mut cmd) && output_ok(out)
}

fn ffmpeg_thumbnail(src: &Path, out: &Path, max_w: u32, max_h: u32) -> bool {
    let vf = format!(
        "scale=w='min({},iw)':h='min({},ih)':force_original_aspect_ratio=decrease",
        max_w, max_h
    );
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-v", "error", "-y", "-i"])
        .arg(safe_path(src))
        .args(["-frames:v", "1", "-vf"])
        .arg(&vf)
        .arg(out);
    run_quiet(&mut cmd) && output_ok(out)
}

fn image_dimensions(src: &Path) -> Option<(u32, u32)> {
    for use_magick in [false, true] {
        let mut cmd = Command::new(if use_magick { "magick" } else { "identify" });
        if use_magick {
            cmd.arg("identify");
        }
        cmd.args(["-ping", "-format", "%w %h"]).arg(input_spec(src));
        let output = match cmd.stdin(Stdio::null()).stderr(Stdio::null()).output() {
            Ok(o) => o,
            Err(_) => continue,
        };
        if !output.status.success() {
            continue;
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let mut parts = text.split_whitespace();
        let w = parts.next().and_then(|v| v.parse::<u32>().ok());
        let h = parts.next().and_then(|v| v.parse::<u32>().ok());
        if let (Some(w), Some(h)) = (w, h) {
            if w > 0 && h > 0 {
                return Some((w, h));
            }
        }
    }
    None
}

/// Genera una miniatura PNG temporal (<= max_w x max_h) con ImageMagick o ffmpeg,
/// para que el proceso de ayadir nunca decodifique la imagen a resolucion completa.
pub fn make_thumbnail(src: &Path, max_w: u32, max_h: u32) -> Option<Thumbnail> {
    if !src.is_file() {
        return None;
    }

    let out = temp_output_path();

    let used_tool = if imagemagick_thumbnail("magick", src, &out, max_w, max_h) {
        Some("magick")
    } else {
        let _ = fs::remove_file(&out);
        if imagemagick_thumbnail("convert", src, &out, max_w, max_h) {
            Some("convert")
        } else {
            let _ = fs::remove_file(&out);
            if ffmpeg_thumbnail(src, &out, max_w, max_h) {
                Some("ffmpeg")
            } else {
                let _ = fs::remove_file(&out);
                None
            }
        }
    };

    let tool = used_tool?;
    if !output_ok(&out) {
        let _ = fs::remove_file(&out);
        return None;
    }

    let dims = if tool == "ffmpeg" {
        None
    } else {
        image_dimensions(src)
    };
    let (orig_w, orig_h) = match dims {
        Some((w, h)) => (Some(w), Some(h)),
        None => (None, None),
    };

    Some(Thumbnail {
        path: out,
        orig_w,
        orig_h,
    })
}
