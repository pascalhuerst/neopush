//! Allocation free text formatting.

/// A fixed capacity string buffer for `write!`. Output beyond `N` bytes is
/// silently truncated.
pub struct FmtBuf<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> Default for FmtBuf<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> FmtBuf<N> {
    pub const fn new() -> Self {
        Self { buf: [0; N], len: 0 }
    }
    pub fn as_str(&self) -> &str {
        // Only whole `&str`s that fit are copied in, so this is always valid UTF-8.
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> core::fmt::Write for FmtBuf<N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for ch in s.chars() {
            let mut tmp = [0u8; 4];
            let bytes = ch.encode_utf8(&mut tmp).as_bytes();
            if self.len + bytes.len() > N {
                break;
            }
            self.buf[self.len..self.len + bytes.len()].copy_from_slice(bytes);
            self.len += bytes.len();
        }
        Ok(())
    }
}

/// Formats into a [`FmtBuf`] of the given capacity.
#[macro_export]
macro_rules! fmt_buf {
    ($cap:literal, $($arg:tt)*) => {{
        let mut buf = $crate::fmt::FmtBuf::<$cap>::new();
        let _ = core::fmt::Write::write_fmt(&mut buf, format_args!($($arg)*));
        buf
    }};
}
