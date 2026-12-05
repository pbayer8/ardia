use std::io;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use crate::sys;

type Identity = (u64, u64);

fn parent(fd: RawFd) -> io::Result<OwnedFd> {
    sys::openat(fd, Path::new(".."), libc::O_PATH | libc::O_DIRECTORY, 0)
}

fn place(fd: RawFd) -> io::Result<(Identity, u64)> {
    Ok((sys::identity(fd)?, sys::mount_id(fd)?))
}

pub fn ancestors(fd: RawFd) -> io::Result<Vec<Identity>> {
    let top = sys::open_dir(Path::new("/"))?;
    let top = place(top.as_raw_fd())?;
    let mut here = place(fd)?;
    let mut chain = vec![here.0];
    let mut current = parent(fd)?;
    loop {
        let next = place(current.as_raw_fd())?;
        if next == here {
            if here != top {
                return Err(sys::invalid(
                    "a folder isn't reachable from the root folder, so it can't be checked",
                ));
            }
            return Ok(chain);
        }
        chain.push(next.0);
        here = next;
        if chain.len() > 4096 {
            return Err(sys::invalid("a folder is nested too deeply"));
        }
        current = parent(current.as_raw_fd())?;
    }
}

pub fn contains(outer: RawFd, inner: RawFd) -> io::Result<bool> {
    let outer = sys::identity(outer)?;
    Ok(ancestors(inner)?.contains(&outer))
}

pub fn strictly_contains(outer: RawFd, inner: RawFd) -> io::Result<bool> {
    Ok(sys::identity(outer)? != sys::identity(inner)? && contains(outer, inner)?)
}

pub fn strictly_within_one_mount(outer: RawFd, inner: RawFd) -> io::Result<bool> {
    let top = place(outer)?;
    let mut here = place(inner)?;
    if here.0 == top.0 {
        return Ok(false);
    }
    let mut current: Option<OwnedFd> = None;
    for _ in 0..4096 {
        if here.1 != top.1 {
            return Ok(false);
        }
        let up = parent(current.as_ref().map_or(inner, |fd| fd.as_raw_fd()))?;
        let next = place(up.as_raw_fd())?;
        if next == top {
            return Ok(true);
        }
        if next == here {
            return Ok(false);
        }
        here = next;
        current = Some(up);
    }
    Err(sys::invalid("a folder is nested too deeply"))
}

fn source(fd: RawFd, entries: &[MountEntry]) -> io::Result<(Vec<u8>, PathBuf)> {
    let id = sys::mount_id(fd)?;
    let entry = entries
        .iter()
        .find(|entry| entry.id == id)
        .ok_or_else(|| sys::invalid("a folder's mount isn't in /proc/self/mountinfo"))?;
    let path = sys::fd_path(fd)?;
    let within = path
        .strip_prefix(&entry.point)
        .map_err(|_| sys::invalid("a folder isn't below its own mount point"))?;
    Ok((entry.device.clone(), entry.root.join(within)))
}

pub fn shares_source(outer: RawFd, inner: RawFd) -> io::Result<bool> {
    let entries = read_mountinfo()?;
    let (inner_device, inner_root) = source(inner, &entries)?;
    let outer_path = sys::fd_path(outer)?;
    let mut origins = vec![source(outer, &entries)?];
    origins.extend(
        entries
            .iter()
            .filter(|entry| entry.point.starts_with(&outer_path))
            .map(|entry| (entry.device.clone(), entry.root.clone())),
    );
    Ok(origins
        .iter()
        .any(|(device, root)| *device == inner_device && inner_root.starts_with(root)))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal(pub String);

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

pub struct Granted<'a> {
    pub plugin: RawFd,
    pub data: Option<RawFd>,
    pub program: Option<RawFd>,
    pub plugin_parents: &'a [OwnedFd],
    pub linked_plugins: &'a [OwnedFd],
    pub private_roots: &'a [OwnedFd],
    pub forbidden: &'a [OwnedFd],
}

fn io_refusal(error: io::Error) -> Refusal {
    Refusal(format!("a folder couldn't be checked: {error}"))
}

fn takes_in_private(granted: &Granted<'_>, fd: RawFd) -> Result<bool, Refusal> {
    for private in granted.private_roots {
        if contains(fd, private.as_raw_fd()).map_err(io_refusal)?
            || shares_source(fd, private.as_raw_fd()).map_err(io_refusal)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn inside_private(granted: &Granted<'_>, fd: RawFd) -> Result<bool, Refusal> {
    for private in granted.private_roots {
        if contains(private.as_raw_fd(), fd).map_err(io_refusal)?
            || shares_source(private.as_raw_fd(), fd).map_err(io_refusal)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn check(granted: &Granted<'_>) -> Result<ProgramPlacement, Refusal> {
    let root = sys::open_dir(Path::new("/")).map_err(io_refusal)?;
    let named: Vec<(&str, RawFd)> = [
        ("the plugin folder", Some(granted.plugin)),
        ("the plugin's data", granted.data),
        ("the program's folder", granted.program),
    ]
    .into_iter()
    .filter_map(|(name, fd)| fd.map(|fd| (name, fd)))
    .collect();
    for (name, fd) in &named {
        if contains(*fd, root.as_raw_fd()).map_err(io_refusal)? {
            return Err(Refusal(format!("{name} would take in the whole disk")));
        }
        for forbidden in granted.forbidden {
            if contains(*fd, forbidden.as_raw_fd()).map_err(io_refusal)? {
                let place = sys::fd_path(forbidden.as_raw_fd())
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                return Err(Refusal(format!("{name} would take in {place}")));
            }
        }
    }
    let mut inside_a_parent = false;
    for parent_fd in granted.plugin_parents {
        if strictly_within_one_mount(parent_fd.as_raw_fd(), granted.plugin).map_err(io_refusal)? {
            inside_a_parent = true;
        }
    }
    if takes_in_private(granted, granted.plugin)?
        || (!inside_a_parent && inside_private(granted, granted.plugin)?)
    {
        return Err(Refusal(
            "the plugin folder is inside Ardia's data or settings, outside its plugin folders"
                .into(),
        ));
    }
    let plugin_identity = sys::identity(granted.plugin).map_err(io_refusal)?;
    for linked in granted.linked_plugins {
        if sys::identity(linked.as_raw_fd()).map_err(io_refusal)? == plugin_identity {
            inside_a_parent = true;
        }
    }
    if !inside_a_parent {
        return Err(Refusal(
            "the plugin folder isn't inside the plugins folder or the built-in plugins".into(),
        ));
    }
    if let Some(data) = granted.data {
        if takes_in_private(granted, data)? {
            return Err(Refusal(
                "the plugin's data would take in Ardia's data or settings".into(),
            ));
        }
        if contains(data, granted.plugin).map_err(io_refusal)?
            || contains(granted.plugin, data).map_err(io_refusal)?
        {
            return Err(Refusal("the plugin folder and its data overlap".into()));
        }
    }
    let Some(program) = granted.program else {
        return Ok(ProgramPlacement::None);
    };
    if let Some(data) = granted.data {
        if contains(data, program).map_err(io_refusal)?
            || contains(program, data).map_err(io_refusal)?
        {
            return Err(Refusal(
                "the program's folder and the plugin's data overlap".into(),
            ));
        }
    }
    if strictly_contains(program, granted.plugin).map_err(io_refusal)? {
        return Err(Refusal(
            "the program's folder takes in the plugin folder".into(),
        ));
    }
    if contains(granted.plugin, program).map_err(io_refusal)? {
        return Ok(ProgramPlacement::InsidePluginFolder);
    }
    let usr = sys::open_dir(Path::new("/usr")).map_err(io_refusal)?;
    if contains(usr.as_raw_fd(), program).map_err(io_refusal)? {
        return Ok(ProgramPlacement::InsideUsr);
    }
    if takes_in_private(granted, program)? || inside_private(granted, program)? {
        return Err(Refusal(
            "the program's folder overlaps Ardia's data or settings".into(),
        ));
    }
    Ok(ProgramPlacement::Separate)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramPlacement {
    None,
    InsidePluginFolder,
    InsideUsr,
    Separate,
}

fn unescape_mount_path(bytes: &[u8]) -> PathBuf {
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'\\'
            && at + 3 < bytes.len()
            && bytes[at + 1..at + 4]
                .iter()
                .all(|b| (b'0'..=b'7').contains(b))
        {
            let value = (bytes[at + 1] - b'0') as u32 * 64
                + (bytes[at + 2] - b'0') as u32 * 8
                + (bytes[at + 3] - b'0') as u32;
            out.push(value as u8);
            at += 4;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    PathBuf::from(std::ffi::OsString::from_vec(out))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountEntry {
    pub id: u64,
    pub parent: u64,
    pub device: Vec<u8>,
    pub root: PathBuf,
    pub point: PathBuf,
    pub options: Vec<Vec<u8>>,
    pub tags: Vec<Vec<u8>>,
}

impl MountEntry {
    pub fn read_only(&self) -> bool {
        self.options.iter().any(|option| option == b"ro")
    }

    pub fn propagates(&self) -> bool {
        self.tags.iter().any(|tag| {
            tag.starts_with(b"shared:")
                || tag.starts_with(b"master:")
                || tag.starts_with(b"propagate_from:")
        })
    }
}

pub fn parse_mountinfo(data: &[u8]) -> io::Result<Vec<MountEntry>> {
    if !data.is_empty() && !data.ends_with(b"\n") {
        return Err(sys::invalid("the last mountinfo record isn't complete"));
    }
    let mut entries = Vec::new();
    for line in data.split(|b| *b == b'\n').filter(|line| !line.is_empty()) {
        let fields: Vec<&[u8]> = line.split(|b| *b == b' ').collect();
        let separator = fields
            .iter()
            .position(|field| *field == b"-")
            .ok_or_else(|| sys::invalid("a mountinfo line has no separator"))?;
        if separator < 6
            || fields.len() < separator + 4
            || fields[separator + 1..separator + 4]
                .iter()
                .any(|field| field.is_empty())
        {
            return Err(sys::invalid("a mountinfo line is too short"));
        }
        let decimal = |part: &[u8]| {
            !part.is_empty()
                && part.iter().all(u8::is_ascii_digit)
                && std::str::from_utf8(part)
                    .ok()
                    .and_then(|text| text.parse::<u32>().ok())
                    .is_some()
        };
        let device = fields[2];
        let valid_device = device
            .iter()
            .position(|b| *b == b':')
            .is_some_and(|at| decimal(&device[..at]) && decimal(&device[at + 1..]));
        if !valid_device {
            return Err(sys::invalid("a mountinfo device isn't major:minor"));
        }
        if !fields[3].starts_with(b"/") || !fields[4].starts_with(b"/") {
            return Err(sys::invalid(
                "a mountinfo root or mount point isn't absolute",
            ));
        }
        let number = |field: &[u8]| -> io::Result<u64> {
            std::str::from_utf8(field)
                .ok()
                .and_then(|text| text.parse().ok())
                .ok_or_else(|| sys::invalid("a mountinfo id isn't a number"))
        };
        entries.push(MountEntry {
            id: number(fields[0])?,
            parent: number(fields[1])?,
            device: fields[2].to_vec(),
            root: unescape_mount_path(fields[3]),
            point: unescape_mount_path(fields[4]),
            options: fields[5]
                .split(|b| *b == b',')
                .map(<[u8]>::to_vec)
                .collect(),
            tags: fields[6..separator]
                .iter()
                .map(|tag| tag.to_vec())
                .collect(),
        });
    }
    Ok(entries)
}

pub fn read_mountinfo() -> io::Result<Vec<MountEntry>> {
    parse_mountinfo(&std::fs::read("/proc/self/mountinfo")?)
}

pub fn mount_points() -> io::Result<Vec<PathBuf>> {
    Ok(read_mountinfo()?
        .into_iter()
        .map(|entry| entry.point)
        .collect())
}

pub fn mounts_beneath(root: &Path) -> io::Result<Vec<PathBuf>> {
    Ok(mount_points()?
        .into_iter()
        .filter(|point| point != root && point.starts_with(root))
        .collect())
}

pub fn refuse_nested_mounts(name: &str, fd: RawFd) -> Result<(), Refusal> {
    let root = sys::fd_path(fd).map_err(io_refusal)?;
    let nested = mounts_beneath(&root).map_err(io_refusal)?;
    match nested.first() {
        None => Ok(()),
        Some(point) => Err(Refusal(format!(
            "a filesystem is mounted inside {name} at {}",
            point.display()
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::ffi::OsStrExt;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("jail-roots-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn dir(path: &Path) -> OwnedFd {
        fs::create_dir_all(path).unwrap();
        sys::open_dir(path).unwrap()
    }

    #[test]
    fn mount_points_are_unescaped_and_matched_below_a_root() {
        assert_eq!(unescape_mount_path(b"/a\\040b"), PathBuf::from("/a b"));
        let entries = parse_mountinfo(
            b"22 1 0:21 / /run/ardia/plugin ro,nosuid master:7 - ext4 /dev/vda1 rw\n23 22 0:22 / /odd\\377name rw shared:3 propagate_from:2 - tmpfs t rw\n24 1 0:23 / /plain rw - tmpfs t rw\n",
        )
        .unwrap();
        assert_eq!(entries.len(), 3);
        assert!(entries[0].read_only() && entries[0].propagates());
        assert_eq!(entries[1].parent, 22);
        assert_eq!(entries[0].device, b"0:21".to_vec());
        assert_eq!(entries[0].root, PathBuf::from("/"));
        assert_eq!(entries[1].point.as_os_str().as_bytes(), b"/odd\xffname");
        assert!(!entries[2].read_only() && !entries[2].propagates());
        assert!(parse_mountinfo(b"bad line\n").is_err());
        for malformed in [
            &b"22 1 0:21 / /p rw - ext4\n"[..],
            b"22 1 0:21 / /p rw - ext4 /dev/vda1\n",
            b"22 1 021 / /p rw - ext4 /dev/vda1 rw\n",
            b"22 1 0:x / /p rw - ext4 /dev/vda1 rw\n",
            b"22 1 :21 / /p rw - ext4 /dev/vda1 rw\n",
            b"22 1 0: / /p rw - ext4 /dev/vda1 rw\n",
            b"22 1 0:21 relative /p rw - ext4 /dev/vda1 rw\n",
            b"22 1 0:21 / p rw - ext4 /dev/vda1 rw\n",
            b"22 1 0:21 / /p rw - ext4 /dev/vda1 \n",
            b"22 1 0:21 / /p rw - ext4  rw\n",
            b"22 1 4294967296:21 / /p rw - ext4 /dev/vda1 rw\n",
            b"22 1 0:4294967296 / /p rw - ext4 /dev/vda1 rw\n",
            b"22 1 0:21 / /p rw - ext4 /dev/vda1 rw",
            b"22 1 0:21 / /p rw - ext4 /dev/vda1 rw\n23 1 0:22 / /q rw - ext4 /dev/vda2 rw",
        ] {
            assert!(
                parse_mountinfo(malformed).is_err(),
                "{}",
                String::from_utf8_lossy(malformed)
            );
        }
        assert!(parse_mountinfo(b"22 1 0:21 / /p rw - ext4 /dev/vda1 rw\n").is_ok());
        assert!(parse_mountinfo(b"22 1 4294967295:4294967295 / /p rw - ext4 none rw\n").is_ok());
        assert!(parse_mountinfo(b"").unwrap().is_empty());
        assert!(mount_points().unwrap().contains(&PathBuf::from("/")));
        assert!(mounts_beneath(Path::new("/"))
            .unwrap()
            .iter()
            .any(|p| p == Path::new("/proc")));
        assert!(!mounts_beneath(Path::new("/proc"))
            .unwrap()
            .contains(&PathBuf::from("/proc")));
    }

    #[test]
    fn the_walk_up_reaches_the_root_folder() {
        let base = scratch("walk");
        let inner = dir(&base.join("a/b/c"));
        let root = sys::open_dir(Path::new("/")).unwrap();
        let chain = ancestors(inner.as_raw_fd()).unwrap();
        assert_eq!(
            chain.last(),
            Some(&sys::identity(root.as_raw_fd()).unwrap())
        );
        let proc_fd = sys::open_dir(Path::new("/proc")).unwrap();
        assert_ne!(
            sys::mount_id(proc_fd.as_raw_fd()).unwrap(),
            sys::mount_id(root.as_raw_fd()).unwrap()
        );
        fs::remove_dir_all(base).unwrap();
    }

    const BIND_INNER: &str = "ARDIA_JAIL_BIND_MOUNT_INNER";

    fn run_inside_a_namespace(inner: &str) {
        let unshare = Path::new("/usr/bin/unshare");
        let required = std::env::var_os("ARDIA_REQUIRE_PLUGIN_LAUNCHER").is_some();
        let usable = unshare.is_file()
            && std::process::Command::new(unshare)
                .args(["-rm", "true"])
                .status()
                .is_ok_and(|status| status.success());
        if !usable {
            assert!(
                !required,
                "this test needs unshare -rm, which this runner refused"
            );
            return;
        }
        let output = std::process::Command::new(unshare)
            .arg("-rm")
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", inner, "--nocapture"])
            .env(BIND_INNER, "1")
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success(), "{text}");
        assert!(text.contains("1 passed"), "{text}");
    }

    #[test]
    fn a_folder_bound_onto_its_own_child_cannot_end_the_walk_early() {
        run_inside_a_namespace(
            "roots::tests::inside_a_namespace_a_self_bound_folder_keeps_its_ancestors",
        );
    }

    #[test]
    fn a_private_subtree_bound_below_a_store_gets_no_exemption() {
        run_inside_a_namespace(
            "roots::tests::inside_a_namespace_a_private_subtree_bound_below_a_store_is_refused",
        );
    }

    #[test]
    fn a_private_subtree_bound_as_a_linked_folder_is_refused() {
        run_inside_a_namespace(
            "roots::tests::inside_a_namespace_a_private_subtree_bound_as_a_linked_folder_is_refused",
        );
    }

    struct BoundLayout {
        base: PathBuf,
        parents: Vec<OwnedFd>,
        private: Vec<OwnedFd>,
        forbidden: Vec<OwnedFd>,
        data: OwnedFd,
    }

    fn bound_layout(name: &str) -> BoundLayout {
        let base = scratch(name);
        let forbidden = vec![dir(&base.join("home"))];
        let private = vec![
            dir(&base.join("home/.config/ardia")),
            dir(&base.join("home/.local/share/ardia")),
        ];
        let parents = vec![dir(&base.join("home/.config/ardia/plugins"))];
        dir(&base.join("home/.local/share/ardia/Profiles/Default/secret"));
        let data = dir(&base.join("home/.local/share/ardia/PluginData/notes"));
        BoundLayout {
            base,
            parents,
            private,
            forbidden,
            data,
        }
    }

    fn bind(source: &Path, target: &Path) {
        let source = std::ffi::CString::new(source.as_os_str().as_bytes()).unwrap();
        let target = std::ffi::CString::new(target.as_os_str().as_bytes()).unwrap();
        let bound = unsafe {
            libc::mount(
                source.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                libc::MS_BIND,
                std::ptr::null(),
            )
        };
        assert_eq!(bound, 0, "{}", io::Error::last_os_error());
    }

    fn checked(
        layout: &BoundLayout,
        plugin: &OwnedFd,
        linked: &[OwnedFd],
    ) -> Result<ProgramPlacement, Refusal> {
        check(&Granted {
            plugin: plugin.as_raw_fd(),
            data: Some(layout.data.as_raw_fd()),
            program: None,
            plugin_parents: &layout.parents,
            linked_plugins: linked,
            private_roots: &layout.private,
            forbidden: &layout.forbidden,
        })
    }

    #[test]
    fn inside_a_namespace_a_private_subtree_bound_below_a_store_is_refused() {
        if std::env::var_os(BIND_INNER).is_none() {
            return;
        }
        let layout = bound_layout("bound-store");
        let ordinary = dir(&layout.base.join("home/.config/ardia/plugins/good"));
        assert_eq!(checked(&layout, &ordinary, &[]), Ok(ProgramPlacement::None));
        let evil = layout.base.join("home/.config/ardia/plugins/evil");
        fs::create_dir_all(&evil).unwrap();
        bind(
            &layout
                .base
                .join("home/.local/share/ardia/Profiles/Default/secret"),
            &evil,
        );
        let plugin = sys::open_dir(&evil).unwrap();
        let refused = checked(&layout, &plugin, &[]).unwrap_err();
        assert!(
            refused.0.contains("Ardia's data or settings"),
            "{}",
            refused.0
        );
    }

    #[test]
    fn inside_a_namespace_a_private_subtree_bound_as_a_linked_folder_is_refused() {
        if std::env::var_os(BIND_INNER).is_none() {
            return;
        }
        let layout = bound_layout("bound-link");
        let dotfiles = dir(&layout.base.join("dotfiles/ardia-plugins/notes"));
        let linked_dotfiles =
            vec![sys::open_dir(&layout.base.join("dotfiles/ardia-plugins/notes")).unwrap()];
        assert_eq!(
            checked(&layout, &dotfiles, &linked_dotfiles),
            Ok(ProgramPlacement::None)
        );
        let alias = layout.base.join("dotfiles/ardia-plugins/alias");
        fs::create_dir_all(&alias).unwrap();
        bind(
            &layout
                .base
                .join("home/.local/share/ardia/Profiles/Default/secret"),
            &alias,
        );
        let plugin = sys::open_dir(&alias).unwrap();
        let linked_alias = vec![sys::open_dir(&alias).unwrap()];
        let refused = checked(&layout, &plugin, &linked_alias).unwrap_err();
        assert!(
            refused.0.contains("Ardia's data or settings"),
            "{}",
            refused.0
        );
    }

    #[test]
    fn a_linked_folder_bound_from_a_filesystem_mounted_inside_ardias_data_is_refused() {
        run_inside_a_namespace(
            "roots::tests::inside_a_namespace_a_linked_folder_from_a_nested_mount_is_refused",
        );
    }

    #[test]
    fn inside_a_namespace_a_linked_folder_from_a_nested_mount_is_refused() {
        if std::env::var_os(BIND_INNER).is_none() {
            return;
        }
        let layout = bound_layout("nested-mount");
        let nested = layout.base.join("home/.local/share/ardia/Cache");
        fs::create_dir_all(&nested).unwrap();
        let target = std::ffi::CString::new(nested.as_os_str().as_bytes()).unwrap();
        let mounted = unsafe {
            libc::mount(
                c"tmpfs".as_ptr(),
                target.as_ptr(),
                c"tmpfs".as_ptr(),
                0,
                std::ptr::null(),
            )
        };
        assert_eq!(mounted, 0, "{}", io::Error::last_os_error());
        fs::create_dir_all(nested.join("secret")).unwrap();
        let dotfiles = dir(&layout.base.join("dotfiles/ardia-plugins/notes"));
        let linked_dotfiles =
            vec![sys::open_dir(&layout.base.join("dotfiles/ardia-plugins/notes")).unwrap()];
        assert_eq!(
            checked(&layout, &dotfiles, &linked_dotfiles),
            Ok(ProgramPlacement::None)
        );
        let alias = layout.base.join("dotfiles/ardia-plugins/alias");
        fs::create_dir_all(&alias).unwrap();
        bind(&nested.join("secret"), &alias);
        let plugin = sys::open_dir(&alias).unwrap();
        let linked_alias = vec![sys::open_dir(&alias).unwrap()];
        let refused = checked(&layout, &plugin, &linked_alias).unwrap_err();
        assert!(
            refused.0.contains("Ardia's data or settings"),
            "{}",
            refused.0
        );
    }

    #[test]
    fn a_mount_shadowed_at_a_private_root_still_counts_as_private() {
        run_inside_a_namespace(
            "roots::tests::inside_a_namespace_a_linked_folder_from_a_shadowed_mount_is_refused",
        );
    }

    #[test]
    fn inside_a_namespace_a_linked_folder_from_a_shadowed_mount_is_refused() {
        if std::env::var_os(BIND_INNER).is_none() {
            return;
        }
        let base = scratch("shadowed");
        let home = base.join("home");
        let config = home.join(".config/ardia");
        let app_data = home.join(".local/share/ardia");
        fs::create_dir_all(config.join("plugins")).unwrap();
        fs::create_dir_all(&app_data).unwrap();
        let tmpfs = |target: &Path| {
            let target = std::ffi::CString::new(target.as_os_str().as_bytes()).unwrap();
            let mounted = unsafe {
                libc::mount(
                    c"tmpfs".as_ptr(),
                    target.as_ptr(),
                    c"tmpfs".as_ptr(),
                    0,
                    std::ptr::null(),
                )
            };
            assert_eq!(mounted, 0, "{}", io::Error::last_os_error());
        };
        tmpfs(&app_data);
        fs::create_dir_all(app_data.join("Profiles/secret")).unwrap();
        let alias = base.join("dotfiles/ardia-plugins/alias");
        fs::create_dir_all(&alias).unwrap();
        bind(&app_data.join("Profiles/secret"), &alias);
        tmpfs(&app_data);
        fs::create_dir_all(app_data.join("PluginData/notes")).unwrap();
        let forbidden = vec![sys::open_dir(&home).unwrap()];
        let private = vec![
            sys::open_dir(&config).unwrap(),
            sys::open_dir(&app_data).unwrap(),
        ];
        let parents = vec![sys::open_dir(&config.join("plugins")).unwrap()];
        let data = sys::open_dir(&app_data.join("PluginData/notes")).unwrap();
        let plugin = sys::open_dir(&alias).unwrap();
        let linked = vec![sys::open_dir(&alias).unwrap()];
        let refused = check(&Granted {
            plugin: plugin.as_raw_fd(),
            data: Some(data.as_raw_fd()),
            program: None,
            plugin_parents: &parents,
            linked_plugins: &linked,
            private_roots: &private,
            forbidden: &forbidden,
        })
        .unwrap_err();
        assert!(
            refused.0.contains("Ardia's data or settings"),
            "{}",
            refused.0
        );
    }

    #[test]
    fn a_detached_mount_is_never_taken_for_the_root_folder() {
        run_inside_a_namespace("roots::tests::inside_a_namespace_a_detached_mount_is_refused");
    }

    #[test]
    fn inside_a_namespace_a_detached_mount_is_refused() {
        if std::env::var_os(BIND_INNER).is_none() {
            return;
        }
        const OPEN_TREE_CLONE: libc::c_uint = 1;
        let base = scratch("detached");
        let folder = base.join("tree/inner");
        fs::create_dir_all(&folder).unwrap();
        let path = std::ffi::CString::new(base.join("tree").as_os_str().as_bytes()).unwrap();
        let detached = unsafe {
            libc::syscall(
                libc::SYS_open_tree,
                libc::AT_FDCWD,
                path.as_ptr(),
                OPEN_TREE_CLONE | libc::O_CLOEXEC as libc::c_uint,
            )
        };
        assert!(detached >= 0, "{}", io::Error::last_os_error());
        let detached =
            unsafe { <OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(detached as RawFd) };
        let inner = sys::openat(
            detached.as_raw_fd(),
            Path::new("inner"),
            libc::O_PATH | libc::O_DIRECTORY,
            0,
        )
        .unwrap();
        let refused = ancestors(inner.as_raw_fd()).unwrap_err();
        assert!(refused.to_string().contains("root folder"), "{refused}");
        let base_fd = sys::open_dir(&base).unwrap();
        assert!(contains(base_fd.as_raw_fd(), inner.as_raw_fd()).is_err());
    }

    #[test]
    fn inside_a_namespace_a_self_bound_folder_keeps_its_ancestors() {
        if std::env::var_os(BIND_INNER).is_none() {
            return;
        }
        let base = scratch("bind");
        let outer = base.join("outer");
        let inner = outer.join("inner");
        fs::create_dir_all(&inner).unwrap();
        let source = std::ffi::CString::new(outer.as_os_str().as_bytes()).unwrap();
        let target = std::ffi::CString::new(inner.as_os_str().as_bytes()).unwrap();
        let bound = unsafe {
            libc::mount(
                source.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                libc::MS_BIND,
                std::ptr::null(),
            )
        };
        assert_eq!(bound, 0, "{}", io::Error::last_os_error());
        let mount_root = sys::open_dir(&inner).unwrap();
        let outer_fd = sys::open_dir(&outer).unwrap();
        assert_eq!(
            sys::identity(mount_root.as_raw_fd()).unwrap(),
            sys::identity(outer_fd.as_raw_fd()).unwrap()
        );
        let base_fd = sys::open_dir(&base).unwrap();
        assert!(contains(base_fd.as_raw_fd(), mount_root.as_raw_fd()).unwrap());
    }

    #[test]
    fn containment_follows_the_real_tree() {
        let base = scratch("contain");
        let outer = dir(&base.join("a"));
        let inner = dir(&base.join("a/b/c"));
        let other = dir(&base.join("d"));
        assert!(contains(outer.as_raw_fd(), inner.as_raw_fd()).unwrap());
        assert!(!contains(inner.as_raw_fd(), outer.as_raw_fd()).unwrap());
        assert!(!contains(other.as_raw_fd(), inner.as_raw_fd()).unwrap());
        assert!(contains(outer.as_raw_fd(), outer.as_raw_fd()).unwrap());
        assert!(!strictly_contains(outer.as_raw_fd(), outer.as_raw_fd()).unwrap());
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn plugin_folders_that_take_in_home_or_leave_the_plugins_folder_are_refused() {
        let base = scratch("refuse");
        let home = dir(&base.join("home"));
        let plugins = dir(&base.join("home/.config/ardia/plugins"));
        let good = dir(&base.join("home/.config/ardia/plugins/good"));
        let data = dir(&base.join("home/.local/share/ardia/PluginData/good"));
        let stray = dir(&base.join("elsewhere/plugin"));
        let parents = vec![plugins];
        let forbidden = vec![home];
        let ok = Granted {
            plugin: good.as_raw_fd(),
            data: Some(data.as_raw_fd()),
            program: None,
            plugin_parents: &parents,
            linked_plugins: &[],
            private_roots: &[],
            forbidden: &forbidden,
        };
        assert_eq!(check(&ok), Ok(ProgramPlacement::None));
        let takes_home = Granted {
            plugin: forbidden[0].as_raw_fd(),
            ..ok
        };
        assert!(check(&takes_home).is_err());
        let wanders = Granted {
            plugin: stray.as_raw_fd(),
            ..ok
        };
        assert!(check(&wanders).unwrap_err().0.contains("isn't inside"));
        let plugins_itself = Granted {
            plugin: parents[0].as_raw_fd(),
            ..ok
        };
        assert!(check(&plugins_itself).is_err());
        let data_inside_plugin = dir(&base.join("home/.config/ardia/plugins/good/data"));
        let overlapping = Granted {
            data: Some(data_inside_plugin.as_raw_fd()),
            ..ok
        };
        assert!(check(&overlapping).unwrap_err().0.contains("overlap"));
        let program_root = sys::open_dir(Path::new("/")).unwrap();
        let whole_disk = Granted {
            program: Some(program_root.as_raw_fd()),
            ..ok
        };
        assert!(check(&whole_disk).unwrap_err().0.contains("whole disk"));
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn a_linked_plugin_folder_is_accepted_only_as_the_folder_its_link_names() {
        let base = scratch("linked");
        let home = dir(&base.join("home"));
        let plugins = dir(&base.join("home/.config/ardia/plugins"));
        let target = dir(&base.join("dotfiles/ardia-plugins/notes"));
        let neighbor = dir(&base.join("dotfiles/ardia-plugins/other"));
        let data = dir(&base.join("home/.local/share/ardia/PluginData/notes"));
        let parents = vec![plugins];
        let forbidden = vec![home];
        let linked = vec![dir(&base.join("dotfiles/ardia-plugins/notes"))];
        let accepted = Granted {
            plugin: target.as_raw_fd(),
            data: Some(data.as_raw_fd()),
            program: None,
            plugin_parents: &parents,
            linked_plugins: &linked,
            private_roots: &[],
            forbidden: &forbidden,
        };
        assert_eq!(check(&accepted), Ok(ProgramPlacement::None));
        let unlinked = Granted {
            linked_plugins: &[],
            ..accepted
        };
        assert!(check(&unlinked).unwrap_err().0.contains("isn't inside"));
        let beside_it = Granted {
            plugin: neighbor.as_raw_fd(),
            ..accepted
        };
        assert!(check(&beside_it).unwrap_err().0.contains("isn't inside"));
        let linked_home = vec![dir(&base.join("home"))];
        let takes_home = Granted {
            plugin: forbidden[0].as_raw_fd(),
            linked_plugins: &linked_home,
            ..accepted
        };
        assert!(check(&takes_home).unwrap_err().0.contains("would take in"));
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn a_linked_plugin_folder_inside_ardias_data_or_settings_is_refused() {
        let base = scratch("private");
        let home = dir(&base.join("home"));
        let config = dir(&base.join("home/.config/ardia"));
        let app_data = dir(&base.join("home/.local/share/ardia"));
        let plugins = dir(&base.join("home/.config/ardia/plugins"));
        let store = dir(&base.join("home/.config/ardia/plugins/good"));
        let secrets = dir(&base.join("home/.config/ardia/secrets"));
        let profiles = dir(&base.join("home/.local/share/ardia/Profiles/Default"));
        let outside = dir(&base.join("dotfiles/ardia-plugins/notes"));
        let data = dir(&base.join("home/.local/share/ardia/PluginData/notes"));
        let parents = vec![plugins];
        let forbidden = vec![home];
        let private = vec![config, app_data];
        let linked_to = |path: &str| vec![dir(&base.join(path))];
        let into_secrets = linked_to("home/.config/ardia/secrets");
        let into_profiles = linked_to("home/.local/share/ardia/Profiles/Default");
        let into_dotfiles = linked_to("dotfiles/ardia-plugins/notes");
        let granted = |plugin: &OwnedFd, linked: &[OwnedFd]| -> Result<ProgramPlacement, Refusal> {
            check(&Granted {
                plugin: plugin.as_raw_fd(),
                data: Some(data.as_raw_fd()),
                program: None,
                plugin_parents: &parents,
                linked_plugins: linked,
                private_roots: &private,
                forbidden: &forbidden,
            })
        };
        assert!(granted(&secrets, &into_secrets)
            .unwrap_err()
            .0
            .contains("Ardia's data or settings"));
        assert!(granted(&profiles, &into_profiles)
            .unwrap_err()
            .0
            .contains("Ardia's data or settings"));
        assert_eq!(
            granted(&outside, &into_dotfiles),
            Ok(ProgramPlacement::None)
        );
        assert_eq!(granted(&store, &[]), Ok(ProgramPlacement::None));
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn no_granted_folder_may_take_in_or_sit_inside_ardias_private_folders() {
        let base = scratch("private-both-ways");
        let home = dir(&base.join("home"));
        let config = dir(&base.join("home/.config/ardia"));
        let app_data = dir(&base.join("home/.local/share/ardia"));
        let plugins = dir(&base.join("home/.config/ardia/plugins"));
        let store = dir(&base.join("home/.config/ardia/plugins/good"));
        let data = dir(&base.join("home/.local/share/ardia/PluginData/good"));
        let tools = dir(&base.join("tools/notes/bin"));
        let parents = vec![plugins];
        let forbidden = vec![home];
        let private = vec![config, app_data];
        let ok = Granted {
            plugin: store.as_raw_fd(),
            data: Some(data.as_raw_fd()),
            program: Some(tools.as_raw_fd()),
            plugin_parents: &parents,
            linked_plugins: &[],
            private_roots: &private,
            forbidden: &forbidden,
        };
        assert_eq!(check(&ok), Ok(ProgramPlacement::Separate));
        let dot_config = dir(&base.join("home/.config"));
        let linked_config = vec![dir(&base.join("home/.config"))];
        let ancestor_plugin = Granted {
            plugin: dot_config.as_raw_fd(),
            linked_plugins: &linked_config,
            ..ok
        };
        assert!(check(&ancestor_plugin)
            .unwrap_err()
            .0
            .contains("Ardia's data or settings"));
        let share = dir(&base.join("home/.local/share"));
        let ancestor_data = Granted {
            data: Some(share.as_raw_fd()),
            ..ok
        };
        assert!(check(&ancestor_data)
            .unwrap_err()
            .0
            .contains("Ardia's data or settings"));
        let profile = dir(&base.join("home/.local/share/ardia/Profiles/Default"));
        let private_program = Granted {
            program: Some(profile.as_raw_fd()),
            ..ok
        };
        assert!(check(&private_program)
            .unwrap_err()
            .0
            .contains("Ardia's data or settings"));
        fs::remove_dir_all(base).unwrap();
    }
}
