use crate::platform;

pub const LIMIT: usize = 16 << 20;

pub fn parts(relative: &str) -> Option<Vec<&str>> {
    let pieces: Vec<&str> = relative.split('/').collect();
    if pieces.is_empty()
        || pieces.iter().any(|piece| {
            piece.is_empty() || *piece == "." || *piece == ".." || piece.contains('\0')
        })
    {
        return None;
    }
    Some(pieces)
}

#[cfg(unix)]
pub fn read_from(root: std::os::fd::RawFd, relative: &str) -> Result<String, String> {
    platform::read_entry_from(root, relative)
}

#[cfg(unix)]
pub fn read_open(fd: std::os::fd::RawFd, relative: &str) -> Result<String, String> {
    platform::read_entry_open(fd, relative)
}

pub fn read(relative: &str) -> Result<String, String> {
    platform::read_entry(relative)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("ardia-host-entry-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("dist")).unwrap();
        dir
    }

    #[test]
    fn refuses_paths_that_leave_the_folder() {
        for bad in ["", "/abs", "a//b", "./a", "../a", "a/..", "a/./b", "dist/"] {
            assert!(parts(bad).is_none(), "{bad}");
        }
        assert_eq!(parts("dist/index.js").unwrap(), vec!["dist", "index.js"]);
    }

    #[cfg(unix)]
    #[test]
    fn reads_a_file_and_refuses_links_and_folders() {
        use std::ffi::CString;
        use std::os::unix::fs::symlink;
        let dir = scratch("read");
        fs::write(dir.join("dist/index.js"), "ok()").unwrap();
        fs::write(dir.join("outside.js"), "no()").unwrap();
        symlink(dir.join("outside.js"), dir.join("dist/link.js")).unwrap();
        symlink(dir.join("dist"), dir.join("linked")).unwrap();
        fs::write(dir.join("dist/bad.js"), [0xffu8, 0xfe]).unwrap();
        let path = CString::new(dir.to_str().unwrap()).unwrap();
        let fd = unsafe {
            libc::open(
                path.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        };
        assert_eq!(read_from(fd, "dist/index.js").unwrap(), "ok()");
        assert_eq!(
            read_from(fd, "dist/link.js").unwrap_err(),
            "dist/link.js wasn't found, or is a link"
        );
        assert_eq!(
            read_from(fd, "linked/index.js").unwrap_err(),
            "linked/index.js isn't inside the plugin's folder"
        );
        assert_eq!(read_from(fd, "dist").unwrap_err(), "dist isn't a file");
        assert_eq!(
            read_from(fd, "dist/bad.js").unwrap_err(),
            "dist/bad.js isn't UTF-8 text"
        );
        assert_eq!(
            read_from(fd, "missing.js").unwrap_err(),
            "missing.js wasn't found, or is a link"
        );
        unsafe { libc::close(fd) };
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn refuses_an_entry_over_16_mb() {
        use std::ffi::CString;
        let dir = scratch("big");
        fs::write(dir.join("dist/big.js"), vec![b' '; LIMIT + 1]).unwrap();
        let path = CString::new(dir.to_str().unwrap()).unwrap();
        let fd = unsafe {
            libc::open(
                path.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        };
        assert_eq!(
            read_from(fd, "dist/big.js").unwrap_err(),
            "dist/big.js is over 16 MB"
        );
        unsafe { libc::close(fd) };
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn windows_entry_reads_valid_files_and_refuses_bad_names_and_big_files() {
        let dir = scratch("win-read");
        fs::write(dir.join("dist/index.js"), "ok()").unwrap();
        fs::write(dir.join("dist/bad.js"), [0xffu8, 0xfe]).unwrap();
        fs::write(dir.join("dist/big.js"), vec![b' '; LIMIT + 1]).unwrap();
        assert_eq!(
            platform::read_entry_from_dir(&dir, "dist/index.js").unwrap(),
            "ok()"
        );
        assert_eq!(
            platform::read_entry_from_dir(&dir, "dist/bad.js").unwrap_err(),
            "dist/bad.js isn't UTF-8 text"
        );
        assert_eq!(
            platform::read_entry_from_dir(&dir, "dist/big.js").unwrap_err(),
            "dist/big.js is over 16 MB"
        );
        assert_eq!(
            platform::read_entry_from_dir(&dir, "dist").unwrap_err(),
            "dist isn't a file"
        );
        assert_eq!(
            platform::read_entry_from_dir(&dir, "dist/index.js:ads").unwrap_err(),
            "dist/index.js:ads wasn't found, or is a link"
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
