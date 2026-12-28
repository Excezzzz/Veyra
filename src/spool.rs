//! Append-only session cache. Each cache gets a fresh key. The block number
//! is both the nonce and the position, so blocks cannot be reordered.
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
    sync::Mutex,
};
const BLOCK: usize = 256 * 1024;
const TAG: usize = 16;

struct Cache {
    file: File,
    block: Option<u64>,
    bytes: Vec<u8>,
}
pub(super) struct Data {
    cache: Mutex<Cache>,
    key: aead::LessSafeKey,
    pub(super) len: u64,
}
fn nonce(n: u64) -> aead::Nonce {
    let mut b = [0; 12];
    b[4..].copy_from_slice(&n.to_be_bytes());
    aead::Nonce::assume_unique_for_key(b)
}
fn invalid() -> io::Error {
    io::Error::other("Session cache authentication failed")
}
#[cfg(unix)]
fn free(file: &File, _: &Path) -> io::Result<u64> {
    use std::os::fd::AsRawFd;
    let mut v = std::mem::MaybeUninit::uninit();
    if unsafe { libc::fstatvfs(file.as_raw_fd(), v.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let v = unsafe { v.assume_init() };
    Ok(v.f_bavail.saturating_mul(v.f_frsize))
}
#[cfg(windows)]
fn free(_: &File, dir: &Path) -> io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    let path: Vec<_> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut available = 0;
    if unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            path.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(available)
}
impl Data {
    pub(super) fn from_stream(mut input: impl Read) -> io::Result<Self> {
        #[cfg(unix)]
        let dir = super::home();
        #[cfg(windows)]
        let dir = std::env::temp_dir();
        let mut file = tempfile::tempfile_in(&dir)?;
        let mut secret = [0; 32];
        SystemRandom::new()
            .fill(&mut secret)
            .map_err(|_| invalid())?;
        let key = aead::LessSafeKey::new(
            aead::UnboundKey::new(&aead::AES_256_GCM, &secret).map_err(|_| invalid())?,
        );
        let mut bytes = Vec::with_capacity(BLOCK + TAG);
        let mut len = 0u64;
        loop {
            bytes.clear();
            let n = input.by_ref().take(BLOCK as u64).read_to_end(&mut bytes)?;
            if n == 0 {
                break;
            }
            if len.is_multiple_of(16 << 20) && free(&file, &dir)? < (528 << 20) {
                return Err(io::Error::other(
                    "Insufficient space for encrypted session cache",
                ));
            }
            key.seal_in_place_append_tag(nonce(len / BLOCK as u64), aead::Aad::empty(), &mut bytes)
                .map_err(|_| invalid())?;
            file.write_all(&bytes)?;
            len = len.checked_add(n as u64).ok_or_else(invalid)?;
        }
        Ok(Self {
            key,
            len,
            cache: Mutex::new(Cache {
                file,
                bytes,
                block: None,
            }),
        })
    }
    pub(super) fn read_exact_at(&self, mut out: &mut [u8], mut pos: u64) -> io::Result<()> {
        if pos > self.len || out.len() as u64 > self.len - pos {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let mut guard = self.cache.lock().map_err(|_| invalid())?;
        let Cache { file, bytes, block } = &mut *guard;
        while !out.is_empty() {
            let i = pos / BLOCK as u64;
            if *block != Some(i) {
                *block = None;
                file.seek(SeekFrom::Start(
                    i.checked_mul((BLOCK + TAG) as u64).ok_or_else(invalid)?,
                ))?;
                let size = (self.len - i * BLOCK as u64).min(BLOCK as u64) as usize;
                bytes.resize(size + TAG, 0);
                file.read_exact(bytes)?;
                self.key
                    .open_in_place(nonce(i), aead::Aad::empty(), bytes)
                    .map_err(|_| invalid())?;
                bytes.truncate(size);
                *block = Some(i);
            }
            let start = (pos % BLOCK as u64) as usize;
            let n = (bytes.len() - start).min(out.len());
            out[..n].copy_from_slice(&bytes[start..start + n]);
            pos += n as u64;
            out = &mut out[n..];
        }
        Ok(())
    }
    pub(super) fn reader(&self, pos: u64) -> Reader<'_> {
        Reader { data: self, pos }
    }
}
pub(super) struct Reader<'a> {
    data: &'a Data,
    pos: u64,
}
impl Read for Reader<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = self.data.len.saturating_sub(self.pos).min(out.len() as u64) as usize;
        self.data.read_exact_at(&mut out[..n], self.pos)?;
        self.pos += n as u64;
        Ok(n)
    }
}
impl Seek for Reader<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.pos = match to {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::Current(n) => self.pos.checked_add_signed(n),
            SeekFrom::End(n) => self.data.len.checked_add_signed(n),
        }
        .ok_or_else(invalid)?;
        Ok(self.pos)
    }
}
