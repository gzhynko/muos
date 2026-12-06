use core::marker::PhantomData;

pub(crate) struct Read;
pub(crate) struct Write;

/// validated user memory slice with compile-time access mode A.
/// valid only within the syscall that created it
pub(crate) struct UserSlice<A> {
    addr: usize,
    size: usize,
    _access: PhantomData<A>,
}

impl<A> Copy for UserSlice<A> {}

impl<A> Clone for UserSlice<A> {
    #[inline]
    fn clone(&self) -> Self {
        *self
    }
}

impl<A> core::fmt::Debug for UserSlice<A> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("UserSlice")
            .field("addr", &self.addr)
            .field("size", &self.size)
            .finish()
    }
}

impl<A> UserSlice<A> {
    #[inline]
    pub(crate) const fn len(&self) -> usize {
        self.size
    }

    #[inline]
    pub(crate) const fn is_empty(&self) -> bool {
        self.size == 0
    }

    /// returns a sub-slice without re-running TestTarget; panics if out of bounds
    #[inline]
    pub(crate) fn slice(&self, offset: usize, len: usize) -> Self {
        let end = offset.checked_add(len).expect("overflow");
        assert!(end <= self.size, "out of bounds");
        Self {
            addr: self.addr + offset,
            size: len,
            _access: PhantomData,
        }
    }

    /// divides one UserSlice into two at mid without re-running TestTarget
    #[inline]
    pub(crate) fn split_at(&self, mid: usize) -> (Self, Self) {
        assert!(mid <= self.size, "out of bounds");
        (
            Self {
                addr: self.addr,
                size: mid,
                _access: PhantomData,
            },
            Self {
                addr: self.addr + mid,
                size: self.size - mid,
                _access: PhantomData,
            },
        )
    }

    /// return an iterator over non-overlapping chunks of at most chunk_size bytes
    #[inline]
    pub(crate) fn chunks(&self, chunk_size: usize) -> Chunks<A> {
        assert!(chunk_size > 0, "chunk_size must be nonzero");
        Chunks {
            rem: *self,
            chunk_size,
        }
    }

    /// copies dst.len() bytes starting at offset from user memory into dst.
    /// panics if offset + dst.len() > self.len()
    pub(crate) fn copy_to_kernel(&self, offset: usize, dst: &mut [u8]) {
        let sub = self.slice(offset, dst.len());
        for (i, byte) in dst.iter_mut().enumerate() {
            // SAFETY: sub is within the range validated at construction
            *byte = unsafe { ((sub.addr + i) as *const u8).read_volatile() };
        }
    }
}

impl UserSlice<Read> {
    /// validates unprivileged read access against the MPU config
    pub(crate) fn new(addr: usize, size: usize) -> Option<Self> {
        if size == 0 {
            return Some(Self {
                addr,
                size: 0,
                _access: PhantomData,
            });
        }
        let res = crate::arch::memory::user_access(
            addr,
            size,
        );
        if res == crate::arch::memory::UserAccess::NoAccess {
            return None;
        }
        // both read and read+write are ok

        Some(Self {
            addr,
            size,
            _access: PhantomData,
        })
    }
}

impl UserSlice<Write> {
    /// validates unprivileged read+write access against the MPU config
    pub(crate) fn new(addr: usize, size: usize) -> Option<Self> {
        if size == 0 {
            return Some(Self {
                addr,
                size: 0,
                _access: PhantomData,
            });
        }

        let res = crate::arch::memory::user_access(
            addr,
            size,
        );

        (res == crate::arch::memory::UserAccess::ReadWritable).then_some(Self {
            addr,
            size,
            _access: PhantomData,
        })
    }

    /// downgrades a writable user buffer into a readable UserSlice without re-running TestTarget
    #[inline]
    pub(crate) const fn as_read(&self) -> UserSlice<Read> {
        UserSlice {
            addr: self.addr,
            size: self.size,
            _access: PhantomData,
        }
    }

    /// copies src.len() bytes from src into user memory starting at offset.
    /// panics if offset + src.len() > self.len()
    pub(crate) fn copy_from_kernel(&self, offset: usize, src: &[u8]) {
        let sub = self.slice(offset, src.len());
        for (i, &byte) in src.iter().enumerate() {
            // SAFETY: sub is within the range validated at construction
            unsafe { ((sub.addr + i) as *mut u8).write_volatile(byte) };
        }
    }
}

pub(crate) struct Chunks<A> {
    rem: UserSlice<A>,
    chunk_size: usize,
}

impl<A> Iterator for Chunks<A> {
    type Item = UserSlice<A>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.rem.is_empty() {
            return None;
        }
        let take = self.rem.len().min(self.chunk_size);
        let (head, tail) = self.rem.split_at(take);
        self.rem = tail;
        Some(head)
    }
}
