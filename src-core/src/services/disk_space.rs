use serde::Serialize;
use std::path::Path;

#[derive(Debug, Clone, Serialize)]
pub struct SpaceCheck {
    pub path: String,
    pub free: Option<u64>,
    pub needed: u64,
    pub enough: bool,
}

#[derive(Debug, Serialize)]
pub struct DiskSpace {
    pub free: u64,
    pub total: u64,
    #[serde(rename = "freeGB")]
    pub free_gb: f64,
    pub drive: String,
    pub path: String,
}

#[cfg(target_os = "windows")]
fn capacity(path: &Path) -> Option<(u64, u64)> {
    use windows::core::HSTRING;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide = HSTRING::from(path.join("").as_os_str());
    let mut available: u64 = 0;
    let mut total = 0;
    unsafe { GetDiskFreeSpaceExW(&wide, Some(&mut available), Some(&mut total), None) }.ok()?;
    Some((available, total))
}

#[cfg(unix)]
fn capacity(path: &Path) -> Option<(u64, u64)> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) } != 0 {
        return None;
    }
    let block = stat.f_frsize as u64;
    Some((
        (stat.f_bavail as u64).saturating_mul(block),
        (stat.f_blocks as u64).saturating_mul(block),
    ))
}

#[cfg(not(any(target_os = "windows", unix)))]
fn capacity(_path: &Path) -> Option<(u64, u64)> {
    None
}

fn capacity_at(path: &Path) -> Option<(u64, u64)> {
    if path.as_os_str().as_encoded_bytes().contains(&0) {
        return None;
    }
    capacity(path.ancestors().find(|p| p.is_dir())?)
}

fn drive_label(path: &Path) -> String {
    #[cfg(windows)]
    if let Some(std::path::Component::Prefix(prefix)) = path.components().next() {
        use std::path::Prefix;
        return match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => format!("{}:", letter as char),
            _ => prefix.as_os_str().to_string_lossy().into_owned(),
        };
    }
    path.to_string_lossy().into_owned()
}

pub fn info(path: &Path) -> Option<DiskSpace> {
    let (free, total) = capacity_at(path)?;
    Some(DiskSpace {
        free,
        total,
        free_gb: (free as f64 / 1_073_741_824.0 * 100.0).round() / 100.0,
        drive: drive_label(path),
        path: path.to_string_lossy().into_owned(),
    })
}

pub fn free_bytes(path: &Path) -> Option<u64> {
    capacity_at(path).map(|(free, _)| free)
}

pub fn check(path: &Path, needed: u64) -> SpaceCheck {
    let free = free_bytes(path);
    SpaceCheck {
        path: path.to_string_lossy().to_string(),
        free,
        needed,
        enough: free.is_none_or(|f| f >= needed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_folders_use_the_nearest_existing_parent() {
        let missing = std::env::temp_dir().join("smd-space-test/does/not/exist");
        assert!(free_bytes(&missing).is_some() || cfg!(not(any(target_os = "windows", unix))));
    }

    #[test]
    fn info_preserves_the_requested_path_and_gui_fields() {
        let path = std::env::temp_dir().join("smd-space-test/missing");
        let space = info(&path).unwrap();
        assert!(space.total > 0 && space.free <= space.total);
        let json = serde_json::to_value(&space).unwrap();
        assert_eq!(json["path"], path.to_string_lossy().as_ref());
        assert_eq!(json["drive"], drive_label(&path));
        assert_eq!(json["free"], space.free);
        assert_eq!(json["total"], space.total);
        assert_eq!(
            json["freeGB"],
            (space.free as f64 * 100.0 / 2f64.powi(30)).round() / 100.0
        );
    }

    #[test]
    fn invalid_paths_do_not_report_parent_capacity() {
        assert!(info(Path::new("")).is_none());
        assert!(info(&std::env::temp_dir().join("bad\0path")).is_none());
    }

    #[cfg(windows)]
    #[test]
    fn windows_drive_labels_preserve_shares() {
        assert_eq!(drive_label(Path::new(r"D:\Games")), "D:");
        assert_eq!(drive_label(Path::new(r"\\?\D:\Games")), "D:");
        assert_eq!(drive_label(Path::new(r"\\nas\games\steam")), r"\\nas\games");
    }

    #[test]
    fn reports_when_space_is_short() {
        let dir = std::env::temp_dir();
        assert!(check(&dir, 0).enough);
        if let Some(free) = free_bytes(&dir) {
            assert!(!check(&dir, free.saturating_add(1 << 40)).enough);
        }
    }
}
