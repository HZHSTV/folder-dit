//! Full-content readback for the built-in copy engine.
use sha2::{Digest, Sha256};
use std::fs::OpenOptions;
use std::io::{self, Read};
use std::path::Path;
use std::sync::atomic::AtomicBool;

pub(super) fn verify(
    path: &Path,
    expected: &[u8; 32],
    length: u64,
    cancelled: &AtomicBool,
) -> io::Result<()> {
    super::check_copy_cancelled(cancelled)?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_NO_BUFFERING, FILE_SHARE_READ};
        // Avoid checking only data remaining in the Windows write cache.
        options
            .custom_flags(FILE_FLAG_NO_BUFFERING)
            .share_mode(FILE_SHARE_READ);
    }
    let mut file = options.open(path)?;
    if file.metadata()?.len() != length {
        return Err(io::Error::other("复制后的文件大小与原文件不一致"));
    }
    let actual = hash_reader(&mut file, length, cancelled)?;
    super::check_copy_cancelled(cancelled)?;
    if &actual != expected || file.metadata()?.len() != length {
        return Err(io::Error::other("复制后的文件哈希校验失败，原文件已保留"));
    }
    Ok(())
}

pub(super) fn hash_reader(
    reader: &mut impl Read,
    length: u64,
    cancelled: &AtomicBool,
) -> io::Result<[u8; 32]> {
    super::check_copy_cancelled(cancelled)?;
    let mut buffer = ReadBuffer::new();
    let mut remaining = length;
    let mut hash = Sha256::new();
    while remaining > 0 {
        super::check_copy_cancelled(cancelled)?;
        let count = reader.read(buffer.as_mut())?;
        super::check_copy_cancelled(cancelled)?;
        if count == 0 || count as u64 > remaining {
            return Err(io::Error::other("复制后的文件在校验时发生变化"));
        }
        hash.update(&buffer.as_mut()[..count]);
        remaining -= count as u64;
        // Do not issue another unbuffered read at an unaligned EOF. The last
        // sector may contain a partial file, including ordinary tiny files.
    }
    super::check_copy_cancelled(cancelled)?;
    Ok(hash.finalize().into())
}

#[cfg(windows)]
struct ReadBuffer {
    pointer: std::ptr::NonNull<u8>,
    layout: std::alloc::Layout,
}

#[cfg(windows)]
impl ReadBuffer {
    fn new() -> Self {
        let layout = std::alloc::Layout::from_size_align(1024 * 1024, 65536).unwrap();
        // Align to 64 KiB, covering Windows sector sizes without changing the
        // buffered copy loop. The allocation is zeroed before forming a slice.
        let pointer = std::ptr::NonNull::new(unsafe { std::alloc::alloc_zeroed(layout) })
            .unwrap_or_else(|| std::alloc::handle_alloc_error(layout));
        Self { pointer, layout }
    }

    fn as_mut(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.pointer.as_ptr(), self.layout.size()) }
    }
}

#[cfg(windows)]
impl Drop for ReadBuffer {
    fn drop(&mut self) {
        unsafe { std::alloc::dealloc(self.pointer.as_ptr(), self.layout) };
    }
}

#[cfg(not(windows))]
struct ReadBuffer(Vec<u8>);

#[cfg(not(windows))]
impl ReadBuffer {
    fn new() -> Self {
        Self(vec![0; 1024 * 1024])
    }

    fn as_mut(&mut self) -> &mut [u8] {
        &mut self.0
    }
}
