//! File copies that share the source's disk blocks where the filesystem can.
//!
//! A block clone (a reflink) gives the new file its own name, metadata and
//! copy-on-write view of the source's data blocks: no data is written, and
//! the two files only take more space as either is changed. Writing to one
//! never changes the other, so a cache blob cloned into a build directory
//! stays intact when Cargo or rustc later rewrites the build's copy. This is
//! unlike a hard link, which would let such a rewrite change the blob.
//!
//! Supported: Btrfs, XFS and other Linux filesystems with `FICLONE`, and ReFS
//! (including Windows Dev Drives) through `FSCTL_DUPLICATE_EXTENTS_TO_FILE`.
//! Anywhere else (another volume, NTFS, ext4, tmpfs) the bytes are copied.
//! `BELLOWS_CLONE=0` always copies.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use std::time::SystemTime;

/// How [`clone_or_copy`] produced its destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyMethod {
    /// The destination shares the source's blocks.
    Cloned,
    /// The destination holds its own copy of the bytes.
    Copied,
}

/// Whether copies may share blocks: true unless `BELLOWS_CLONE=0`.
pub fn cloning_enabled() -> bool {
    std::env::var_os("BELLOWS_CLONE").is_none_or(|value| value != "0")
}

/// Creates `destination`, which must not exist, with the contents of
/// `source`: a block clone where the filesystem supports one between the two
/// paths, otherwise an ordinary copy. Like a freshly written file, the result
/// is synced, has the current time as its modification time, and has default
/// permissions; nothing else of the source's metadata is carried over. On
/// error `destination` is removed.
pub fn clone_or_copy(source: &Path, destination: &Path) -> io::Result<CopyMethod> {
    if cloning_enabled() {
        match clone_file(source, destination) {
            Ok(()) => return Ok(CopyMethod::Cloned),
            // The source is missing or unreadable: a copy would fail too.
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(error),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Err(error),
            Err(_) => {}
        }
    }
    copy_file(source, destination)?;
    Ok(CopyMethod::Copied)
}

/// Creates `destination`, which must not exist, as a block clone of
/// `source`, or fails (removing `destination`) where the filesystem cannot
/// clone between the two paths. Prefer [`clone_or_copy`]; this exists so
/// callers and tests can tell whether a volume clones.
pub fn clone_file(source: &Path, destination: &Path) -> io::Result<()> {
    let source = File::open(source)?;
    finish(destination, |target| {
        sys::clone(&source, target)?;
        Ok(())
    })
}

/// A plain read and write of every byte. (`io::copy` between files would use
/// `copy_file_range` on Linux, which Btrfs and XFS turn into a clone: with
/// cloning turned off, a copy must not share blocks either.)
fn copy_file(source: &Path, destination: &Path) -> io::Result<()> {
    let mut source = File::open(source)?;
    finish(destination, |target| {
        let mut buffer = vec![0u8; 1 << 20];
        loop {
            let read = match source.read(&mut buffer) {
                Ok(0) => return Ok(()),
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            target.write_all(&buffer[..read])?;
        }
    })
}

/// Creates `destination`, fills it, and gives it the metadata of a newly
/// written file; removes it again if anything fails.
fn finish(destination: &Path, fill: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    let mut target = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(destination)?;
    let result = (|| {
        fill(&mut target)?;
        // Collection and Cargo's freshness checks read modification times:
        // the result must look as new as a file written now.
        target.set_modified(SystemTime::now())?;
        target.sync_all()
    })();
    if result.is_err() {
        drop(target);
        let _ = fs::remove_file(destination);
    }
    result
}

#[cfg(any(target_os = "linux", target_os = "android"))]
mod sys {
    use std::fs::File;
    use std::io;
    use std::os::fd::AsRawFd;

    pub fn clone(source: &File, target: &File) -> io::Result<()> {
        // SAFETY: both descriptors are open for the duration of the call, and
        // FICLONE takes the source descriptor as its integer argument.
        let result = unsafe { libc::ioctl(target.as_raw_fd(), libc::FICLONE, source.as_raw_fd()) };
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

#[cfg(windows)]
mod sys {
    use std::ffi::c_void;
    use std::fs::File;
    use std::io;
    use std::os::windows::fs::MetadataExt;
    use std::os::windows::io::AsRawHandle;

    // CTL_CODE(FILE_DEVICE_FILE_SYSTEM, function, METHOD_BUFFERED, access).
    const FSCTL_GET_INTEGRITY_INFORMATION: u32 = 0x0009_027C;
    const FSCTL_SET_INTEGRITY_INFORMATION: u32 = 0x0009_C280;
    const FSCTL_SET_SPARSE: u32 = 0x0009_00C4;
    const FSCTL_DUPLICATE_EXTENTS_TO_FILE: u32 = 0x0009_8344;
    const FILE_ATTRIBUTE_SPARSE_FILE: u32 = 0x200;
    /// Each request stays well below the 4 GiB a single one may cover.
    const CHUNK: u64 = 1 << 30;

    #[repr(C)]
    #[derive(Default)]
    struct GetIntegrityInformation {
        checksum_algorithm: u16,
        reserved: u16,
        flags: u32,
        checksum_chunk_size_in_bytes: u32,
        cluster_size_in_bytes: u32,
    }

    #[repr(C)]
    struct SetIntegrityInformation {
        checksum_algorithm: u16,
        reserved: u16,
        flags: u32,
    }

    #[repr(C)]
    struct DuplicateExtentsData {
        file_handle: *mut c_void,
        source_file_offset: i64,
        target_file_offset: i64,
        byte_count: i64,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn DeviceIoControl(
            device: *mut c_void,
            code: u32,
            input: *const c_void,
            input_size: u32,
            output: *mut c_void,
            output_size: u32,
            returned: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
    }

    fn control<I, O>(
        file: &File,
        code: u32,
        input: Option<&I>,
        output: Option<&mut O>,
    ) -> io::Result<()> {
        let (input, input_size) = match input {
            Some(input) => ((input as *const I).cast(), std::mem::size_of::<I>() as u32),
            None => (std::ptr::null(), 0),
        };
        let (output, output_size) = match output {
            Some(output) => ((output as *mut O).cast(), std::mem::size_of::<O>() as u32),
            None => (std::ptr::null_mut(), 0),
        };
        let mut returned = 0u32;
        // SAFETY: the handle is open, each buffer is valid for its stated
        // size for the duration of this synchronous call, and no overlapped
        // structure is passed (std opens files for synchronous I/O).
        let ok = unsafe {
            DeviceIoControl(
                file.as_raw_handle().cast(),
                code,
                input,
                input_size,
                output,
                output_size,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    fn integrity(file: &File) -> io::Result<GetIntegrityInformation> {
        let mut info = GetIntegrityInformation::default();
        control::<(), _>(file, FSCTL_GET_INTEGRITY_INFORMATION, None, Some(&mut info))?;
        Ok(info)
    }

    /// ReFS block cloning. The target must match the source's integrity
    /// stream and sparse settings and be at least as long, and each range
    /// must start and end on a cluster boundary; the last cluster may extend
    /// past the end of the file.
    pub fn clone(source: &File, target: &File) -> io::Result<()> {
        // Fails on volumes that cannot clone (NTFS, FAT): the caller copies.
        let info = integrity(source)?;
        let cluster = u64::from(info.cluster_size_in_bytes);
        if cluster == 0 || !cluster.is_power_of_two() || !CHUNK.is_multiple_of(cluster) {
            return Err(io::Error::other(format!(
                "unexpected cluster size {cluster}"
            )));
        }
        let current = integrity(target)?;
        if current.checksum_algorithm != info.checksum_algorithm || current.flags != info.flags {
            let wanted = SetIntegrityInformation {
                checksum_algorithm: info.checksum_algorithm,
                reserved: 0,
                flags: info.flags,
            };
            control::<_, ()>(target, FSCTL_SET_INTEGRITY_INFORMATION, Some(&wanted), None)?;
        }
        let metadata = source.metadata()?;
        if metadata.file_attributes() & FILE_ATTRIBUTE_SPARSE_FILE != 0 {
            control::<(), ()>(target, FSCTL_SET_SPARSE, None, None)?;
        }
        let len = metadata.len();
        target.set_len(len)?;
        let end = len.div_ceil(cluster) * cluster;
        let mut offset = 0u64;
        while offset < end {
            let count = CHUNK.min(end - offset);
            let request = DuplicateExtentsData {
                file_handle: source.as_raw_handle().cast(),
                source_file_offset: offset as i64,
                target_file_offset: offset as i64,
                byte_count: count as i64,
            };
            control::<_, ()>(
                target,
                FSCTL_DUPLICATE_EXTENTS_TO_FILE,
                Some(&request),
                None,
            )?;
            offset += count;
        }
        Ok(())
    }
}

#[cfg(not(any(target_os = "linux", target_os = "android", windows)))]
mod sys {
    use std::fs::File;
    use std::io;

    pub fn clone(_source: &File, _target: &File) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "block cloning is not implemented on this platform",
        ))
    }
}

#[cfg(test)]
#[path = "../tests/src/clone_test.rs"]
mod tests;
