use crate::core::ops::unique_dest_path;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Copy, Debug)]
pub enum ArchiveFormat {
    Zip,
    TarGz,
}

pub fn is_supported_archive(path: &Path) -> bool {
    let lower = path.to_string_lossy().to_lowercase();
    lower.ends_with(".zip")
        || lower.ends_with(".tar.gz")
        || lower.ends_with(".tgz")
        || lower.ends_with(".tar.xz")
        || lower.ends_with(".tar")
}

pub fn compress_item(
    target: &Path,
    parent_dir: &Path,
    format: ArchiveFormat,
) -> Result<PathBuf, String> {
    let item_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Nombre de elemento invalido".to_string())?;

    let (raw_archive_name, is_zip) = match format {
        ArchiveFormat::Zip => (format!("{}.zip", item_name), true),
        ArchiveFormat::TarGz => (format!("{}.tar.gz", item_name), false),
    };

    let dest_archive = unique_dest_path(parent_dir, &raw_archive_name, "");

    let output = if is_zip {
        Command::new("zip")
            .args(["-r", "-q"])
            .arg(&dest_archive)
            .arg(item_name)
            .current_dir(parent_dir)
            .output()
            .map_err(|e| format!("Error ejecutando zip (instala el paquete zip): {}", e))?
    } else {
        Command::new("tar")
            .arg("-czf")
            .arg(&dest_archive)
            .arg("-C")
            .arg(parent_dir)
            .arg(item_name)
            .output()
            .map_err(|e| format!("Error ejecutando tar: {}", e))?
    };

    if output.status.success() {
        Ok(dest_archive)
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(format!("Error al comprimir: {}", stderr.trim()))
    }
}

pub fn extract_archive(archive_path: &Path, parent_dir: &Path) -> Result<PathBuf, String> {
    let file_name = archive_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Nombre de archivo invalido".to_string())?;

    let lower = file_name.to_lowercase();

    let folder_name = if lower.ends_with(".tar.gz") || lower.ends_with(".tar.xz") {
        &file_name[..file_name.len() - 7]
    } else if let Some(stem) = archive_path.file_stem().and_then(|s| s.to_str()) {
        stem
    } else {
        "extraido"
    };

    let dest_dir = parent_dir.join(folder_name);
    fs::create_dir_all(&dest_dir)
        .map_err(|e| format!("No se pudo crear carpeta destino: {}", e))?;

    let output = if lower.ends_with(".zip") {
        Command::new("unzip")
            .args(["-o", "-q"])
            .arg(archive_path)
            .arg("-d")
            .arg(&dest_dir)
            .output()
            .map_err(|e| format!("Error ejecutando unzip: {}", e))?
    } else if lower.ends_with(".tar.gz")
        || lower.ends_with(".tgz")
        || lower.ends_with(".tar.xz")
        || lower.ends_with(".tar")
    {
        Command::new("tar")
            .arg("-xf")
            .arg(archive_path)
            .arg("-C")
            .arg(&dest_dir)
            .output()
            .map_err(|e| format!("Error ejecutando tar: {}", e))?
    } else {
        return Err("Formato comprimido no soportado".to_string());
    };

    let is_zip_ok = lower.ends_with(".zip") && output.status.code() == Some(1);
    if output.status.success() || is_zip_ok {
        Ok(dest_dir)
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(format!("Error al extraer: {}", stderr.trim()))
    }
}
