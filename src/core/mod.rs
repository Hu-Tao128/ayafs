pub mod archive;
pub mod ops;
pub mod preview;
pub mod storage;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::UNIX_EPOCH;

#[derive(Clone, Debug)]
pub struct FileEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub file_type: String,
    pub modified: String,
}

pub fn is_image_file(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_lowercase())
            .as_deref(),
        Some("png") | Some("jpg") | Some("jpeg") | Some("gif") | Some("bmp") | Some("svg")
    )
}

pub fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;

    if bytes < 1024 {
        format!("{} B", bytes)
    } else if b < MB {
        format!("{:.1} KB", b / KB)
    } else if b < GB {
        format!("{:.1} MB", b / MB)
    } else {
        format!("{:.2} GB", b / GB)
    }
}

fn detect_file_type(path: &Path, is_dir: bool) -> String {
    if is_dir {
        return "Carpeta".to_string();
    }
    let lower = path.to_string_lossy().to_lowercase();
    if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        return "Archivo TAR.GZ".to_string();
    }
    if lower.ends_with(".tar.xz") {
        return "Archivo TAR.XZ".to_string();
    }
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_lowercase())
        .as_deref()
    {
        Some("zip") => "Archivo ZIP".to_string(),
        Some("tar") => "Archivo TAR".to_string(),
        Some("iso") => "Imagen ISO".to_string(),
        Some("pdf") => "Documento PDF".to_string(),
        Some("md") | Some("txt") | Some("log") => "Texto / Doc".to_string(),
        Some("png") | Some("jpg") | Some("jpeg") | Some("gif") | Some("bmp") | Some("svg")
        | Some("webp") => "Imagen".to_string(),
        Some("rs") | Some("py") | Some("sh") | Some("toml") | Some("c") | Some("cpp") => {
            "Codigo".to_string()
        }
        Some(ext) => format!("Archivo {}", ext.to_uppercase()),
        None => "Archivo".to_string(),
    }
}

fn civil_from_days(secs: u64) -> (i64, u64, u64, u64, u64, u64) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };

    (year, m, d, hour, min, sec)
}

pub fn format_timestamp(secs: u64) -> String {
    let (year, m, d, hour, min, _) = civil_from_days(secs);
    format!("{:04}-{:02}-{:02} {:02}:{:02}", year, m, d, hour, min)
}

pub fn format_iso_timestamp(secs: u64) -> String {
    let (year, m, d, hour, min, sec) = civil_from_days(secs);
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", year, m, d, hour, min, sec)
}

pub fn list_directory(path: &Path, show_hidden: bool) -> Result<Vec<FileEntry>, std::io::Error> {
    let mut entries = Vec::new();

    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !show_hidden && name.starts_with('.') {
            continue;
        }

        let metadata = entry.metadata()?;
        let is_dir = metadata.is_dir();
        let entry_path = entry.path();

        let modified = metadata
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| format_timestamp(d.as_secs()))
            .unwrap_or_else(|| "--".to_string());

        entries.push(FileEntry {
            name,
            file_type: detect_file_type(&entry_path, is_dir),
            path: entry_path,
            is_dir,
            size: metadata.len(),
            modified,
        });
    }

    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    Ok(entries)
}

pub fn get_places() -> Vec<(String, PathBuf)> {
    let home = env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/"));
    let trash_files = home.join(".local/share/Trash/files");
    let _ = fs::create_dir_all(&trash_files);

    let candidates = [
        ("Carpeta personal", home.clone()),
        ("Escritorio", home.join("Escritorio")),
        ("Documentos", home.join("Documentos")),
        ("Descargas", home.join("Descargas")),
        ("Musica", home.join("Música")),
        ("Imagenes", home.join("Imágenes")),
        ("Papelera", trash_files),
    ];

    candidates
        .into_iter()
        .filter(|(_, p)| p.exists())
        .map(|(label, p)| (label.to_string(), p))
        .collect()
}

pub fn create_directory(parent: &Path, name: &str) -> Result<PathBuf, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.contains('/') {
        return Err("Nombre de carpeta invalido".to_string());
    }
    let target = parent.join(trimmed);
    fs::create_dir(&target).map_err(|e| format!("No se pudo crear carpeta: {}", e))?;
    Ok(target)
}

/// Devuelve al sistema el heap libre que glibc retiene tras liberar buffers grandes.
#[cfg(target_env = "gnu")]
pub fn trim_heap() {
    extern "C" {
        fn malloc_trim(pad: usize) -> i32;
    }
    unsafe {
        let _ = malloc_trim(0);
    }
}

#[cfg(not(target_env = "gnu"))]
pub fn trim_heap() {}

#[cfg(target_os = "linux")]
fn get_free_space_linux(path: &Path) -> Option<u64> {
    use std::ffi::CString;
    use std::os::raw::{c_char, c_int};
    use std::os::unix::ffi::OsStrExt;

    #[repr(C)]
    struct StatVfs {
        f_bsize: u64,
        f_frsize: u64,
        f_blocks: u64,
        f_bfree: u64,
        f_bavail: u64,
        f_files: u64,
        f_ffree: u64,
        f_favail: u64,
        f_fsid: u64,
        f_flag: u64,
        f_namemax: u64,
        __f_spare: [i32; 6],
    }

    extern "C" {
        fn statvfs(path: *const c_char, buf: *mut StatVfs) -> c_int;
    }

    let cpath = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut buf = std::mem::MaybeUninit::<StatVfs>::zeroed();
    let rc = unsafe { statvfs(cpath.as_ptr(), buf.as_mut_ptr()) };
    if rc != 0 {
        return None;
    }
    let buf = unsafe { buf.assume_init() };
    Some(buf.f_bavail.saturating_mul(buf.f_frsize))
}

pub fn get_free_space(path: &Path) -> String {
    #[cfg(target_os = "linux")]
    if let Some(bytes) = get_free_space_linux(path) {
        return format_size(bytes);
    }

    let Ok(out) = Command::new("df")
        .args(["-B1", "--output=avail"])
        .arg(path)
        .output()
    else {
        return "--".to_string();
    };

    if !out.status.success() {
        return "--".to_string();
    }

    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .nth(1)
        .and_then(|line| line.trim().parse::<u64>().ok())
        .map(format_size)
        .unwrap_or_else(|| "--".to_string())
}

pub fn open_with_system(path: &Path) {
    let _ = Command::new("xdg-open").arg(path).spawn();
}
