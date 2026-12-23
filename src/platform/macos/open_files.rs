//! Which files processes hold open, from libproc. Only processes of the current user can be
//! read, which are the ones that write to the home folder.

use std::ffi::OsStr;
use std::mem;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use super::processes::all_pids;

/// `struct vnode_fdinfowithpath` from <sys/proc_info.h>, which the libc crate leaves out.
#[repr(C)]
struct VnodeFd {
    /// `struct proc_fileinfo`: two u32, an off_t, an i32 and a u32.
    file: [u64; 3],
    vnode: libc::vnode_info_path,
}

const PROC_PIDFDVNODEPATHINFO: i32 = 2;

fn descriptors(pid: i32) -> Vec<libc::proc_fdinfo> {
    let each = mem::size_of::<libc::proc_fdinfo>();
    // SAFETY: a null buffer asks for the size only.
    let bytes =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
    if bytes <= 0 {
        return Vec::new();
    }
    // Leave headroom for files opened between the two calls.
    let count = bytes as usize / each + 32;
    let mut list = vec![
        libc::proc_fdinfo {
            proc_fd: 0,
            proc_fdtype: 0
        };
        count
    ];
    // SAFETY: the buffer is valid for `count` entries.
    let filled = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDLISTFDS,
            0,
            list.as_mut_ptr().cast(),
            (count * each) as i32,
        )
    };
    list.truncate(filled.max(0) as usize / each);
    list
}

fn path_of(pid: i32, fd: i32) -> Option<PathBuf> {
    let size = mem::size_of::<VnodeFd>() as i32;
    // SAFETY: plain old data, valid when zeroed.
    let mut info: VnodeFd = unsafe { mem::zeroed() };
    // SAFETY: the buffer is a live VnodeFd of `size` bytes.
    let written = unsafe {
        libc::proc_pidfdinfo(
            pid,
            fd,
            PROC_PIDFDVNODEPATHINFO,
            (&mut info as *mut VnodeFd).cast(),
            size,
        )
    };
    if written != size {
        return None;
    }
    let bytes: Vec<u8> = info
        .vnode
        .vip_path
        .iter()
        .flatten()
        .map(|&c| c as u8)
        .take_while(|&c| c != 0)
        .collect();
    (!bytes.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(&bytes)))
}

/// Files and folders under `root` that some process has open.
pub fn open_files(root: &Path) -> Result<Vec<PathBuf>, String> {
    // The kernel reports resolved paths.
    let resolved = root.canonicalize().map_err(|e| e.to_string())?;
    let mut found = Vec::new();
    for pid in all_pids()? {
        for fd in descriptors(pid) {
            if fd.proc_fdtype != libc::PROX_FDTYPE_VNODE as u32 {
                continue;
            }
            if let Some(path) = path_of(pid, fd.proc_fd) {
                if let Ok(inside) = path.strip_prefix(&resolved) {
                    found.push(root.join(inside));
                }
            }
        }
    }
    found.sort();
    found.dedup();
    Ok(found)
}

#[cfg(test)]
mod tests {
    use crate::testdir::Dir;

    #[test]
    fn a_file_is_listed_only_while_it_is_open() {
        let dir = Dir::new("open-files");
        let path = dir.0.join("held.bin");
        let file = std::fs::File::create(&path).unwrap();
        assert_eq!(super::open_files(&dir.0).unwrap(), [path]);
        drop(file);
        assert!(super::open_files(&dir.0).unwrap().is_empty());
        assert!(super::open_files(&dir.0.join("missing")).is_err());
    }
}
