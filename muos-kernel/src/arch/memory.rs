use cortex_m::asm;
use cortex_m::cmse::AccessType;

const RBAR_AP_PRIV_RO_USER_RO: u32 = 0b11 << 1;   // Flash
// TODO: will be used when mpu regions are fixed
// const RBAR_AP_PRIV_RW_USER_NO: u32 = 0b00 << 1;   // SRAM (temp)
const RBAR_AP_PRIV_RW_USER_RW: u32 = 0b01 << 1;   // Stacks
const RBAR_XN:                  u32 = 1 << 0;     // eXecute‑Never

const RLAR_ATTRIDX0:            u32 = 0 << 1;
// TODO: will be used when mpu regions are fixed
// const RLAR_ATTRIDX1:            u32 = 1 << 1;     // For device memory
const RLAR_ENABLE:              u32 = 1 << 0;

// linker symbols
unsafe extern "C" {
    pub(crate) static _muos_flash_base: u32;
    pub(crate) static _muos_flash_size: u32;
    pub(crate) static _muos_flash_end: u32;

    pub(crate) static _muos_sram_base: u32;
    pub(crate) static _muos_sram_size: u32;
    pub(crate) static _muos_sram_end: u32;

    pub(crate) static _muos_sstacks: u32;

    pub(crate) static _stack_start: u32;
    pub(crate) static _stack_end: u32;

    pub(crate) static __stext: u32;
    pub(crate) static __etext: u32;
}

const STKOFHFNMIGN_MASK: u32 = 1 << 10;

unsafe fn mpu_program_region(region: u8, base: usize, end: usize, rbar_ap: u32, xn: bool, attr_idx: u32) {
    // SAFETY: kernel boot consumed the MPU and SCB instances
    let mpu = unsafe { &*cortex_m::peripheral::MPU::PTR };

    assert_eq!(base % 32, 0);
    assert_eq!(end % 32, 0);

    let base_reg = (base as u32) & !0x1F;
    let limit_reg = ((end - 1) as u32) & !0x1F;

    // Select region
    mpu.rnr.write(region as u32);

    // RBAR: base[31:5] | SH[4:3] | AP[2:1] | XN[0]
    let mut rbar = base_reg | rbar_ap;
    if xn {
        rbar |= RBAR_XN;
    }
    mpu.rbar.write(rbar);

    // RLAR: limit[31:5] | PXN[4] | AttrIndx[3:1] | ENABLE[0]
    let rlar = limit_reg | attr_idx | RLAR_ENABLE;
    mpu.rlar.write(rlar);
}

/// Static MPU init – no per‐thread slicing yet.
pub(crate) unsafe fn mpu_init_static() {
    // SAFETY: kernel boot consumed the MPU and SCB instances
    let mpu = unsafe { &*cortex_m::peripheral::MPU::PTR };

    // turn mpu off while we program
    mpu.ctrl.write(0);

    // ensure mpu is disabled before proceeding
    asm::dsb();
    asm::isb();

    // clear all 8 mpu regions
    for region in 0..8u32 {
        unsafe {
            mpu.rnr.write(region);
            mpu.rlar.write(0);
        }
    }

    // 2) MAIR configuration
    // MAIR[0] = Normal memory, Write-Back Write-Allocate (inner and outer)
    mpu.mair[0].write(0xFF);
    // MAIR[1] = Device-nGnRE memory (for peripherals)
    // TODO: re-enable this once we touch peripherals/drivers
    // mpu.mair[1].write(0x04);

    // region 0: FLASH (exec OK, RO for all)
    mpu_program_region(
        0,
        (&raw const _muos_flash_base) as usize,
        (&raw const _muos_flash_end) as usize,
        RBAR_AP_PRIV_RO_USER_RO,
        false,
        RLAR_ATTRIDX0
    );

    // region 1: SRAM (noexec, PrivRW UserRW)
    mpu_program_region(
        1,
        (&raw const _muos_sram_base) as usize,
        (&raw const _muos_sstacks) as usize, // end at .stacks start
        RBAR_AP_PRIV_RW_USER_RW,
        true,
        RLAR_ATTRIDX0
    );

    // turn MPU back on with background region disabled for privileged access
    // PRIVDEFENA=1 (privileged default memory map), ENABLE=1
    mpu.ctrl.write((1 << 2) | (1 << 0));

    // ensure mpu config takes effect
    asm::dsb();
    asm::isb();
}

unsafe fn mpu_program_thread(stack_addr: usize, stack_size: usize) {
    // Reprogram region 2 for thread stack
    mpu_program_region(
        2,
        stack_addr,
        stack_addr + stack_size,
        RBAR_AP_PRIV_RW_USER_RW,
        true,  // XN - stacks should not be executable
        RLAR_ATTRIDX0
    );

    // Memory barriers after changing MPU configuration
    asm::dsb();
    asm::isb();
}

pub(crate) fn setup_msplim(scb: &cortex_m::peripheral::SCB) {
    // set MSPLIM to the kernel stack limit
    unsafe {
        let stack_limit = (&_stack_end as *const u32) as u32;
        cortex_m::register::msplim::write(stack_limit);

        // let fault handlers ignore the limit by setting the STKOFHFNMIGN bit
        scb.ccr.modify(|r| {
            r | STKOFHFNMIGN_MASK
        });
    }
}

pub(crate) unsafe fn protect_for_thread(stack_addr: usize, stack_size: usize) {
    cortex_m::register::psplim::write(stack_addr as u32 + crate::arch::switch::PSPLIM_BUFFER); // set PSPLIM to the incoming thread's stack base, with a buffer for PendSV's register save
    mpu_program_thread(stack_addr, stack_size);
}

#[derive(PartialEq, Eq)]
pub(crate) enum UserAccess {
    NoAccess,
    Readable,
    ReadWritable,
}

pub(crate) fn user_access(addr: usize, size: usize) -> UserAccess {
    let res = cortex_m::cmse::TestTarget::check_range(addr as *mut u32, size, AccessType::Unprivileged);
    if let Some(res) = res {
        if res.read_and_writable() {
            UserAccess::ReadWritable
        } else if res.readable() {
            UserAccess::Readable
        } else {
            UserAccess::NoAccess
        }
    } else {
        UserAccess::NoAccess
    }
}
