use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub fn files(root: &Path) -> io::Result<Vec<PathBuf>> {
    let dcim = root.join("DCIM");
    if !dcim.try_exists()? || dcim.is_symlink() {
        return Ok(Vec::new());
    }
    let mut folders = vec![dcim];
    let mut files = Vec::new();
    while let Some(folder) = folders.pop() {
        collect(&folder, &mut folders, &mut files)?;
    }
    files.sort_unstable_by(|a, b| b.file_name().cmp(&a.file_name()).then(a.cmp(b)));
    Ok(files)
}

fn collect(folder: &Path, folders: &mut Vec<PathBuf>, files: &mut Vec<PathBuf>) -> io::Result<()> {
    for item in fs::read_dir(folder)? {
        let item = item?;
        let kind = item.file_type()?;
        if kind.is_dir() {
            folders.push(item.path());
        } else if kind.is_file() && media(&item.path()) {
            files.push(item.path());
        }
    }
    Ok(())
}

fn media(path: &Path) -> bool {
    let extension = path.extension().unwrap_or_default().to_string_lossy();
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "jpg" | "jpeg" | "mp4" | "mov" | "avi"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_only_regular_media_under_dcim() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("DCIM/MOVIE");
        std::fs::create_dir_all(&folder).unwrap();
        let video = folder.join("a.MP4");
        std::fs::write(&video, []).unwrap();
        std::fs::write(folder.join("partial.tmp"), []).unwrap();
        std::fs::write(root.path().join("other.jpg"), []).unwrap();
        std::os::unix::fs::symlink(&video, folder.join("link.mp4")).unwrap();
        assert_eq!(files(root.path()).unwrap(), [video]);
    }
}
