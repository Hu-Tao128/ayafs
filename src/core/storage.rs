use std::path::PathBuf;
use std::process::Command;

#[derive(Clone, Debug)]
pub struct BlockDevice {
    pub name: String,
    pub dev_path: String,
    pub label: String,
    pub fstype: String,
    pub size: String,
    pub mountpoint: Option<PathBuf>,
}

fn parse_lsblk_line(line: &str) -> Option<BlockDevice> {
    let mut name = String::new();
    let mut dev_type = String::new();
    let mut label = String::new();
    let mut fstype = String::new();
    let mut size = String::new();
    let mut mountpoint = String::new();

    let mut rest = line.trim();
    while !rest.is_empty() {
        let eq_idx = rest.find('=')?;
        let key = &rest[..eq_idx];
        let after_eq = &rest[eq_idx + 1..];
        if !after_eq.starts_with('"') {
            break;
        }
        let val_start = &after_eq[1..];
        let end_quote = val_start.find('"')?;
        let val = val_start[..end_quote].replace("\\x20", " ");

        match key {
            "NAME" => name = val,
            "TYPE" => dev_type = val,
            "LABEL" => label = val,
            "FSTYPE" => fstype = val,
            "SIZE" => size = val,
            "MOUNTPOINT" => mountpoint = val,
            _ => {}
        }

        rest = val_start[end_quote + 1..].trim_start();
    }

    if name.is_empty() || fstype.is_empty() || fstype == "swap" {
        return None;
    }
    if dev_type != "part" && dev_type != "disk" {
        return None;
    }

    Some(BlockDevice {
        dev_path: format!("/dev/{}", name),
        name,
        label,
        fstype,
        size,
        mountpoint: if mountpoint.is_empty() {
            None
        } else {
            Some(PathBuf::from(mountpoint))
        },
    })
}

pub fn list_partitions() -> Result<Vec<BlockDevice>, String> {
    let output = Command::new("lsblk")
        .args(["-P", "-n", "-o", "NAME,TYPE,LABEL,FSTYPE,SIZE,MOUNTPOINT"])
        .output()
        .map_err(|e| format!("No se pudo ejecutar lsblk: {}", e))?;

    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(stdout.lines().filter_map(parse_lsblk_line).collect())
}

pub fn mount_device(dev_path: &str) -> Result<PathBuf, String> {
    // 1. Intentar vía udisks2 (maneja ext4, btrfs y ntfs-3g/ntfs3 con permisos de usuario)
    let udisks = Command::new("udisksctl")
        .args(["mount", "-b", dev_path, "--no-user-interaction"])
        .output();

    let mut last_err = String::new();

    if let Ok(out) = udisks {
        if out.status.success() {
            return find_mountpoint(dev_path);
        }
        last_err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    }

    // 2. Respaldo con pmount (muy común en antiX sin sesión polkit activa)
    if let Ok(out) = Command::new("pmount").arg(dev_path).output() {
        if out.status.success() {
            return find_mountpoint(dev_path);
        }
        if last_err.is_empty() {
            last_err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        }
    }

    // 3. Respaldo con mount estándar (si la partición está definida con opción 'user' en /etc/fstab)
    if let Ok(out) = Command::new("mount").arg(dev_path).output() {
        if out.status.success() {
            return find_mountpoint(dev_path);
        }
    }

    Err(if last_err.is_empty() {
        format!("No se pudo montar {}. Verifica permisos o /etc/fstab.", dev_path)
    } else {
        last_err
    })
}

pub fn unmount_device(dev_path: &str) -> Result<(), String> {
    if let Ok(out) = Command::new("udisksctl")
        .args(["unmount", "-b", dev_path, "--no-user-interaction"])
        .output()
    {
        if out.status.success() {
            return Ok(());
        }
    }

    if let Ok(out) = Command::new("pumount").arg(dev_path).output() {
        if out.status.success() {
            return Ok(());
        }
    }

    let out = Command::new("umount")
        .arg(dev_path)
        .output()
        .map_err(|e| format!("Error ejecutando umount: {}", e))?;

    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

fn find_mountpoint(dev_path: &str) -> Result<PathBuf, String> {
    let devs = list_partitions()?;
    devs.into_iter()
        .find(|d| d.dev_path == dev_path)
        .and_then(|d| d.mountpoint)
        .ok_or_else(|| format!("Montado, pero no se detectó punto de montaje para {}", dev_path))
}
