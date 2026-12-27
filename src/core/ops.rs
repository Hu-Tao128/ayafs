use crate::core::format_iso_timestamp;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ClipboardOp {
    Copy,
    Cut,
}

pub fn trash_base_dir() -> PathBuf {
    if let Ok(xdg) = env::var("XDG_DATA_HOME") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg).join("Trash");
        }
    }
    let home = env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(home).join(".local/share/Trash")
}

pub fn is_in_trash(path: &Path) -> bool {
    let files_dir = trash_base_dir().join("files");
    path.starts_with(&files_dir)
}

pub fn unique_dest_path(dir: &Path, file_name: &str, tag: &str) -> PathBuf {
    let initial = dir.join(file_name);
    if !initial.exists() {
        return initial;
    }

    let path_obj = Path::new(file_name);
    let stem = path_obj
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(file_name);
    let ext = path_obj
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{}", e))
        .unwrap_or_default();

    for i in 1..10_000 {
        let candidate_name = if tag.is_empty() {
            format!("{}_{}{}", stem, i, ext)
        } else {
            format!("{}_{}_{}{}", stem, tag, i, ext)
        };
        let candidate = dir.join(candidate_name);
        if !candidate.exists() {
            return candidate;
        }
    }

    dir.join(format!("{}_nuevo{}", stem, ext))
}

fn remove_path(target: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(target)
        .map_err(|e| format!("No se pudo leer metadatos: {}", e))?;
    if meta.is_dir() && !meta.file_type().is_symlink() {
        fs::remove_dir_all(target).map_err(|e| format!("Error limpiando carpeta origen: {}", e))
    } else {
        fs::remove_file(target).map_err(|e| format!("Error limpiando archivo origen: {}", e))
    }
}

pub fn copy_item(src: &Path, dest_dir: &Path) -> Result<PathBuf, String> {
    let file_name = src
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Nombre de origen invalido".to_string())?;

    if src.is_dir() && dest_dir.starts_with(src) {
        return Err("No puedes copiar una carpeta dentro de si misma".to_string());
    }

    let dest = unique_dest_path(dest_dir, file_name, "copia");
    let out = Command::new("cp")
        .arg("-a")
        .arg(src)
        .arg(&dest)
        .output()
        .map_err(|e| format!("Error ejecutando cp: {}", e))?;

    if out.status.success() {
        Ok(dest)
    } else {
        Err(format!("Error al copiar: {}", String::from_utf8_lossy(&out.stderr).trim()))
    }
}

pub fn move_item(src: &Path, dest_dir: &Path) -> Result<PathBuf, String> {
    let file_name = src
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Nombre de origen invalido".to_string())?;

    if src.parent() == Some(dest_dir) {
        return Err("El elemento ya esta en esta carpeta".to_string());
    }
    if src.is_dir() && dest_dir.starts_with(src) {
        return Err("No puedes mover una carpeta dentro de si misma".to_string());
    }

    let dest = unique_dest_path(dest_dir, file_name, "");

    // Intento rapido en la misma particion
    if fs::rename(src, &dest).is_ok() {
        return Ok(dest);
    }

    // Respaldo entre particiones distintas (ej. ext4 <-> ntfs)
    let out = Command::new("cp")
        .arg("-a")
        .arg(src)
        .arg(&dest)
        .output()
        .map_err(|e| format!("Error ejecutando cp: {}", e))?;

    if !out.status.success() {
        return Err(format!("Error al mover: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }

    remove_path(src)?;
    Ok(dest)
}

pub fn rename_item(src: &Path, new_name: &str) -> Result<PathBuf, String> {
    let trimmed = new_name.trim();
    if trimmed.is_empty() || trimmed.contains('/') {
        return Err("Nombre nuevo invalido".to_string());
    }
    let parent = src
        .parent()
        .ok_or_else(|| "No se encontro directorio padre".to_string())?;
    let dest = parent.join(trimmed);
    if dest.exists() {
        return Err("Ya existe un archivo o carpeta con ese nombre".to_string());
    }
    fs::rename(src, &dest).map_err(|e| format!("Error al renombrar: {}", e))?;
    Ok(dest)
}

pub fn move_to_trash(src: &Path) -> Result<PathBuf, String> {
    let trash_root = trash_base_dir();
    let files_dir = trash_root.join("files");
    let info_dir = trash_root.join("info");

    fs::create_dir_all(&files_dir)
        .map_err(|e| format!("No se pudo preparar Trash/files: {}", e))?;
    fs::create_dir_all(&info_dir)
        .map_err(|e| format!("No se pudo preparar Trash/info: {}", e))?;

    let orig_name = src
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Nombre de archivo invalido".to_string())?;

    let dest_file = unique_dest_path(&files_dir, orig_name, "");
    let final_name = dest_file
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Nombre destino invalido".to_string())?;

    let abs_src = fs::canonicalize(src).unwrap_or_else(|_| src.to_path_buf());
    let encoded_path = abs_src.to_string_lossy().replace(' ', "%20");

    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let deletion_date = format_iso_timestamp(now_secs);

    let info_content = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        encoded_path, deletion_date
    );
    let info_file = info_dir.join(format!("{}.trashinfo", final_name));
    fs::write(&info_file, info_content)
        .map_err(|e| format!("No se pudo escribir .trashinfo: {}", e))?;

    if fs::rename(src, &dest_file).is_err() {
        let out = Command::new("cp")
            .arg("-a")
            .arg(src)
            .arg(&dest_file)
            .output()
            .map_err(|e| format!("Error copiando a papelera: {}", e))?;

        if !out.status.success() {
            let _ = fs::remove_file(&info_file);
            return Err(format!(
                "No se pudo mover a papelera: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        remove_path(src)?;
    }

    Ok(dest_file)
}

pub fn restore_from_trash(trashed_file: &Path) -> Result<PathBuf, String> {
    let trash_root = trash_base_dir();
    let file_name = trashed_file
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Elemento invalido en papelera".to_string())?;

    let info_file = trash_root.join("info").join(format!("{}.trashinfo", file_name));
    let info_text = fs::read_to_string(&info_file)
        .map_err(|_| "No se encontro informacion de origen (.trashinfo)".to_string())?;

    let orig_path_str = info_text
        .lines()
        .find_map(|l| l.strip_prefix("Path="))
        .ok_or_else(|| "Archivo .trashinfo corrupto".to_string())?
        .replace("%20", " ");

    let orig_path = PathBuf::from(orig_path_str);
    let parent = orig_path
        .parent()
        .ok_or_else(|| "Ruta de restauracion invalida".to_string())?;
    fs::create_dir_all(parent)
        .map_err(|e| format!("No se pudo recrear carpeta destino: {}", e))?;

    let target_name = orig_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(file_name);
    let dest = unique_dest_path(parent, target_name, "restaurado");

    if fs::rename(trashed_file, &dest).is_err() {
        let out = Command::new("cp")
            .arg("-a")
            .arg(trashed_file)
            .arg(&dest)
            .output()
            .map_err(|e| format!("Error restaurando: {}", e))?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        remove_path(trashed_file)?;
    }

    let _ = fs::remove_file(&info_file);
    Ok(dest)
}

pub fn delete_permanently(target: &Path) -> Result<(), String> {
    let trash_root = trash_base_dir();
    if let Some(name) = target.file_name().and_then(|n| n.to_str()) {
        let info_file = trash_root.join("info").join(format!("{}.trashinfo", name));
        let _ = fs::remove_file(info_file);
    }
    remove_path(target)
}
