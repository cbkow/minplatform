//! A shared block: named memory cut into slots of one size. The HOST makes it and owns it; the provider maps it.
//! POSIX systems: `shm_open` + `mmap`. Windows: a file mapping on the page file, named `Local\` + the block's name
//! without its leading slash (one desktop session: a host starts its provider in its own).
use std::io;

fn total(slots: u32, slot_bytes: usize) -> io::Result<usize> {
    if slots == 0 || slot_bytes == 0 { return Err(io::Error::new(io::ErrorKind::InvalidInput, "a block needs slots, and bytes in them")) }
    (slots as usize).checked_mul(slot_bytes).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the block is too large"))
}

impl Block {
    pub fn slots(&self) -> u32 { self.slots }
    pub fn slot_bytes(&self) -> usize { self.slot_bytes }
    pub fn slot(&self, n: u32) -> *mut u8 { assert!(n < self.slots); unsafe { self.ptr.add(n as usize * self.slot_bytes) } }
    /// # Safety
    /// Nobody writes the slot meanwhile: its request has been answered, and no new one names it.
    pub unsafe fn bytes(&self, n: u32) -> &[u8] { unsafe { std::slice::from_raw_parts(self.slot(n), self.slot_bytes) } }
}
unsafe impl Send for Block {}
unsafe impl Sync for Block {}

#[cfg(unix)]
pub use posix::Block;
#[cfg(windows)]
pub use win::Block;

#[cfg(unix)]
mod posix {
    use super::total;
    use std::ffi::CString;
    use std::io;
    pub struct Block { pub(super) ptr: *mut u8, len: usize, pub(super) slots: u32, pub(super) slot_bytes: usize, name: CString }
    fn c_name(name: &str) -> io::Result<CString> { CString::new(name).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "the block's name")) }
    impl Block {
        /// The host's call. `name` starts with a slash and is short (31 bytes on macOS).
        pub fn create(name: &str, slots: u32, slot_bytes: usize) -> io::Result<Block> {
            let (len, name) = (total(slots, slot_bytes)?, c_name(name)?);
            unsafe {
                let fd = libc::shm_open(name.as_ptr(), libc::O_CREAT | libc::O_EXCL | libc::O_RDWR, 0o600 as libc::c_uint);
                if fd < 0 { return Err(io::Error::last_os_error()) }
                if libc::ftruncate(fd, len as libc::off_t) != 0 { let e = io::Error::last_os_error(); libc::close(fd); libc::shm_unlink(name.as_ptr()); return Err(e) }
                Block::map(fd, len, slots, slot_bytes, name)
            }
        }
        /// The provider's call.
        pub fn open(name: &str, slots: u32, slot_bytes: usize) -> io::Result<Block> {
            let (len, name) = (total(slots, slot_bytes)?, c_name(name)?);
            unsafe {
                let fd = libc::shm_open(name.as_ptr(), libc::O_RDWR, 0 as libc::c_uint);
                if fd < 0 { return Err(io::Error::last_os_error()) }
                let mut st: libc::stat = std::mem::zeroed();
                if libc::fstat(fd, &mut st) != 0 || (st.st_size as u64) < len as u64 { libc::close(fd); return Err(io::Error::new(io::ErrorKind::InvalidInput, "the block is smaller than its slots")) }
                Block::map(fd, len, slots, slot_bytes, name)
            }
        }
        unsafe fn map(fd: i32, len: usize, slots: u32, slot_bytes: usize, name: CString) -> io::Result<Block> {
            let ptr = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, fd, 0) };
            let e = io::Error::last_os_error();
            unsafe { libc::close(fd) };
            if ptr == libc::MAP_FAILED { return Err(e) }
            Ok(Block { ptr: ptr as *mut u8, len, slots, slot_bytes, name })
        }
        /// Take the name away. The memory lives on while a process has it mapped; the host calls this once the provider has
        /// attached, so that nothing is left behind when both ends die.
        pub fn unlink(&self) { unsafe { libc::shm_unlink(self.name.as_ptr()); } }
    }
    impl Drop for Block { fn drop(&mut self) { unsafe { libc::munmap(self.ptr as *mut libc::c_void, self.len); } } }
}

#[cfg(windows)]
mod win {
    use super::total;
    use std::io;
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Memory::{CreateFileMappingW, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, VirtualQuery, FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_BASIC_INFORMATION, MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE};
    pub struct Block { pub(super) ptr: *mut u8, pub(super) slots: u32, pub(super) slot_bytes: usize, handle: HANDLE }
    /// `/name` on the wire is the mapping `Local\name` here.
    fn wide(name: &str) -> io::Result<Vec<u16>> {
        let bare = name.trim_start_matches('/');
        if bare.is_empty() || bare.contains(['\\', '/', '\0']) { return Err(io::Error::new(io::ErrorKind::InvalidInput, "the block's name")) }
        Ok(format!("Local\\{bare}").encode_utf16().chain(std::iter::once(0)).collect())
    }
    impl Block {
        /// The host's call. The memory is the page file's: it is charged when the block is made and held when a slot is written.
        pub fn create(name: &str, slots: u32, slot_bytes: usize) -> io::Result<Block> {
            let (len, name) = (total(slots, slot_bytes)? as u64, wide(name)?);
            unsafe {
                let handle = CreateFileMappingW(INVALID_HANDLE_VALUE, std::ptr::null(), PAGE_READWRITE, (len >> 32) as u32, (len & 0xFFFF_FFFF) as u32, name.as_ptr());
                if handle.is_null() { return Err(io::Error::last_os_error()) }
                // (a name somebody else made is not ours to write into)
                if GetLastError() == ERROR_ALREADY_EXISTS { CloseHandle(handle); return Err(io::Error::new(io::ErrorKind::AlreadyExists, "a block of that name exists")) }
                Block::map(handle, len as usize, slots, slot_bytes)
            }
        }
        /// The provider's call.
        pub fn open(name: &str, slots: u32, slot_bytes: usize) -> io::Result<Block> {
            let (len, name) = (total(slots, slot_bytes)?, wide(name)?);
            unsafe {
                let handle = OpenFileMappingW(FILE_MAP_READ | FILE_MAP_WRITE, 0, name.as_ptr());
                if handle.is_null() { return Err(io::Error::last_os_error()) }
                let b = Block::map(handle, 0, slots, slot_bytes)?;
                // the whole mapping came into view: it must hold the slots
                let mut info: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
                if VirtualQuery(b.ptr as *const _, &mut info, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) == 0 || info.RegionSize < len { return Err(io::Error::new(io::ErrorKind::InvalidInput, "the block is smaller than its slots")) }
                Ok(b)
            }
        }
        unsafe fn map(handle: HANDLE, len: usize, slots: u32, slot_bytes: usize) -> io::Result<Block> {
            let ptr = unsafe { MapViewOfFile(handle, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, len) }.Value as *mut u8;
            if ptr.is_null() { let e = io::Error::last_os_error(); unsafe { CloseHandle(handle) }; return Err(e) }
            Ok(Block { ptr, slots, slot_bytes, handle })
        }
        /// Nothing to take away here: a mapping's name goes with its last handle and view, so nothing is left behind
        /// when both ends die. (The POSIX call of the same name removes the name at once.)
        pub fn unlink(&self) {}
    }
    impl Drop for Block { fn drop(&mut self) { unsafe { UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.ptr as *mut _ }); CloseHandle(self.handle); } } }
}
