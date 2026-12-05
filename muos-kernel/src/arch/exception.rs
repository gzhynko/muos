pub(crate) const EXC_RETURN_THREAD_PSP: u32 = 0xFFFF_FFFD;

pub(crate) const EXC_RETURN_MODE_MASK: u32 = 1 << 3;
pub(crate) const EXC_RETURN_SPSEL_MASK: u32 = 1 << 2;

#[derive(Copy, Clone)]
pub(crate) struct ExcReturn(pub(crate) u32);
impl ExcReturn {
    pub(crate) fn is_thread_mode(&self) -> bool {
        self.0 & EXC_RETURN_MODE_MASK != 0
    }
    pub(crate) fn uses_psp(&self) -> bool {
        self.0 & EXC_RETURN_SPSEL_MASK != 0
    }
}