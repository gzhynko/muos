pub(crate) const CONTROL_NPRIV_MASK: u32 = 1 << 0;
pub(crate) const CONTROL_SPSEL_MASK: u32 = 1 << 1;

pub(crate) fn with_privilege(mut control: u32, privileged: bool) -> u32 {
    if privileged {
        control &= !CONTROL_NPRIV_MASK; // nPRIV = 0 (priv)
    } else {
        control |= CONTROL_NPRIV_MASK;  // nPRIV = 1 (unpriv)
    }

    control
}

pub(crate) fn with_spsel(mut control: u32, is_psp: bool) -> u32 {
    if is_psp {
        control |= CONTROL_SPSEL_MASK;  // SPSEL = 1 (use PSP in thread mode)
    } else {
        control &= !CONTROL_SPSEL_MASK; // SPSEL = 0 (use MSP in thread mode)
    }

    control
}

pub(crate) fn is_privileged(control: u32) -> bool {
    control & CONTROL_NPRIV_MASK == 0
}