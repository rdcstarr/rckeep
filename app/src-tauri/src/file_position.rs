//! How far another process has read into a file, taken from the descriptors it holds open on it.

use std::path::Path;

/// The highest offset among the descriptors process `pid` holds on `file`, or `None` when it holds none or the system cannot say.
///
/// A descriptor belongs to `file` when it has the same device and inode, so a symlink or a hard link to the file counts. A descriptor that closes while
/// being read is skipped.
pub fn read_so_far(pid: u32, file: &Path) -> Option<u64> {
    platform::read_so_far(pid, file)
}

/// Linux: the descriptors are the entries of `/proc/<pid>/fd` and the offset is the `pos:` line of `/proc/<pid>/fdinfo/<fd>`.
#[cfg(target_os = "linux")]
mod platform {
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;

    /// The highest `pos:` among the descriptors of `pid` that are open on `file`.
    pub fn read_so_far(pid: u32, file: &Path) -> Option<u64> {
        let wanted = std::fs::metadata(file).ok()?;
        std::fs::read_dir(format!("/proc/{pid}/fd"))
            .ok()?
            .flatten()
            .filter_map(|entry| {
                let opened = std::fs::metadata(entry.path()).ok()?;
                if (opened.dev(), opened.ino()) != (wanted.dev(), wanted.ino()) {
                    return None;
                }
                let name = entry.file_name();
                let info =
                    std::fs::read_to_string(format!("/proc/{pid}/fdinfo/{}", name.to_str()?))
                        .ok()?;
                info.lines()
                    .find_map(|line| line.strip_prefix("pos:")?.trim().parse::<u64>().ok())
            })
            .max()
    }
}

/// macOS: the descriptors come from `proc_pidinfo` and each vnode's offset and identity from `proc_pidfdinfo`, both declared by hand to keep a crate out.
#[cfg(target_os = "macos")]
mod platform {
    use std::ffi::{c_int, c_void};
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;
    use std::ptr::null_mut;

    /// The `proc_pidinfo` flavor that lists a process's descriptors.
    const PROC_PIDLISTFDS: c_int = 1;

    /// The `proc_pidfdinfo` flavor that describes a vnode descriptor with its path.
    const PROC_PIDFDVNODEPATHINFO: c_int = 2;

    /// The descriptor type of a vnode, which is a file or a folder on disk.
    const PROX_FDTYPE_VNODE: u32 = 1;

    /// One entry of the descriptor list, `struct proc_fdinfo`.
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct ProcFdInfo {
        proc_fd: i32,
        proc_fdtype: u32,
    }

    /// What the kernel knows of an open file besides what it is, `struct proc_fileinfo`.
    #[repr(C)]
    struct ProcFileInfo {
        fi_openflags: u32,
        fi_status: u32,
        fi_offset: i64,
        fi_type: i32,
        fi_guardflags: u32,
    }

    /// The stat of a vnode, `struct vinfo_stat`.
    #[repr(C)]
    struct VinfoStat {
        vst_dev: u32,
        vst_mode: u16,
        vst_nlink: u16,
        vst_ino: u64,
        vst_uid: u32,
        vst_gid: u32,
        vst_atime: i64,
        vst_atimensec: i64,
        vst_mtime: i64,
        vst_mtimensec: i64,
        vst_ctime: i64,
        vst_ctimensec: i64,
        vst_birthtime: i64,
        vst_birthtimensec: i64,
        vst_size: i64,
        vst_blocks: i64,
        vst_blksize: i32,
        vst_flags: u32,
        vst_gen: u32,
        vst_rdev: u32,
        vst_qspare: [i64; 2],
    }

    /// A vnode's stat with its type and file system, `struct vnode_info`.
    #[repr(C)]
    struct VnodeInfo {
        vi_stat: VinfoStat,
        vi_type: i32,
        vi_pad: i32,
        vi_fsid: [i32; 2],
    }

    /// A vnode with the tail of its path, `struct vnode_info_path`.
    #[repr(C)]
    struct VnodeInfoPath {
        vip_vi: VnodeInfo,
        vip_path: [u8; 1024],
    }

    /// What `PROC_PIDFDVNODEPATHINFO` fills in, `struct vnode_fdinfowithpath`.
    #[repr(C)]
    struct VnodeFdInfoWithPath {
        pfi: ProcFileInfo,
        pvip: VnodeInfoPath,
    }

    const _: () = assert!(size_of::<ProcFdInfo>() == 8);
    const _: () = assert!(size_of::<ProcFileInfo>() == 24);
    const _: () = assert!(size_of::<VinfoStat>() == 136);
    const _: () = assert!(size_of::<VnodeInfo>() == 152);
    const _: () = assert!(size_of::<VnodeInfoPath>() == 1176);
    const _: () = assert!(size_of::<VnodeFdInfoWithPath>() == 1200);

    unsafe extern "C" {
        /// libproc's query about a process, which lists its descriptors for `PROC_PIDLISTFDS`.
        fn proc_pidinfo(
            pid: c_int,
            flavor: c_int,
            arg: u64,
            buffer: *mut c_void,
            buffersize: c_int,
        ) -> c_int;

        /// libproc's query about one descriptor of a process.
        fn proc_pidfdinfo(
            pid: c_int,
            fd: c_int,
            flavor: c_int,
            buffer: *mut c_void,
            buffersize: c_int,
        ) -> c_int;
    }

    /// The highest offset among the vnode descriptors of `pid` that are open on `file`.
    pub fn read_so_far(pid: u32, file: &Path) -> Option<u64> {
        let wanted = std::fs::metadata(file).ok()?;
        let pid = c_int::try_from(pid).ok()?;
        descriptors(pid)?
            .into_iter()
            .filter(|descriptor| descriptor.proc_fdtype == PROX_FDTYPE_VNODE)
            .filter_map(|descriptor| {
                let info = vnode(pid, descriptor.proc_fd)?;
                // The kernel keeps a device number in 32 bits, while `st_dev` is wider and may carry more.
                if info.pvip.vip_vi.vi_stat.vst_dev != wanted.dev() as u32
                    || info.pvip.vip_vi.vi_stat.vst_ino != wanted.ino()
                {
                    return None;
                }
                u64::try_from(info.pfi.fi_offset).ok()
            })
            .max()
    }

    /// Every descriptor `pid` has open, or `None` when the process is gone or cannot be inspected.
    fn descriptors(pid: c_int) -> Option<Vec<ProcFdInfo>> {
        // SAFETY: a null buffer only asks how many bytes the list needs.
        let needed = unsafe { proc_pidinfo(pid, PROC_PIDLISTFDS, 0, null_mut(), 0) };
        let slots = usize::try_from(needed).ok()? / size_of::<ProcFdInfo>();
        // Room for descriptors opened between the two calls.
        let mut list = vec![
            ProcFdInfo {
                proc_fd: 0,
                proc_fdtype: 0
            };
            slots + 16
        ];
        let size = c_int::try_from(list.len() * size_of::<ProcFdInfo>()).ok()?;
        // SAFETY: the buffer holds `size` writable bytes, which is all the kernel may write.
        let written =
            unsafe { proc_pidinfo(pid, PROC_PIDLISTFDS, 0, list.as_mut_ptr().cast(), size) };
        list.truncate(usize::try_from(written).ok()? / size_of::<ProcFdInfo>());
        Some(list)
    }

    /// What `pid` has behind descriptor `fd`, or `None` when it closed meanwhile or the kernel returned less than a whole record.
    fn vnode(pid: c_int, fd: i32) -> Option<VnodeFdInfoWithPath> {
        // SAFETY: every field of the record is an integer, for which all-zero bytes are a valid value.
        let mut info: VnodeFdInfoWithPath = unsafe { std::mem::zeroed() };
        let size = size_of::<VnodeFdInfoWithPath>() as c_int;
        // SAFETY: `info` is `size` writable bytes.
        let written = unsafe {
            proc_pidfdinfo(
                pid,
                fd,
                PROC_PIDFDVNODEPATHINFO,
                (&raw mut info).cast(),
                size,
            )
        };
        (written == size).then_some(info)
    }
}

/// Any other system has no way to ask, so it never knows.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod platform {
    use std::path::Path;

    /// Always `None`.
    pub fn read_so_far(_pid: u32, _file: &Path) -> Option<u64> {
        None
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use super::read_so_far;

    /// How many 4096-byte blocks the child reads before it stops.
    const BLOCKS: u64 = 5;

    #[test]
    fn reports_the_offset_a_child_reached() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("data");
        std::fs::write(&file, vec![7u8; (2 * BLOCKS * 4096) as usize]).unwrap();
        // The shell opens the file as descriptor 3, `dd` advances the shared offset, and the shell then becomes `sleep` with the descriptor still open.
        let mut child = Command::new("sh")
            .args([
                "-c",
                &format!(
                    r#"exec 3<"$1"; dd bs=4096 count={BLOCKS} <&3 >/dev/null 2>&1; exec sleep 30"#
                ),
                "sh",
            ])
            .arg(&file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let expected = Some(BLOCKS * 4096);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut seen = read_so_far(child.id(), &file);
        while seen != expected && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
            seen = read_so_far(child.id(), &file);
        }
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(seen, expected);
    }

    #[test]
    fn knows_nothing_of_a_file_the_process_does_not_hold() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("data");
        std::fs::write(&file, b"closed").unwrap();
        assert_eq!(read_so_far(std::process::id(), &file), None);
        assert_eq!(
            read_so_far(std::process::id(), &folder.path().join("missing")),
            None
        );
    }
}
