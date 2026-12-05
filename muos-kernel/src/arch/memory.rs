use cortex_m::asm;

const FLASH_BASE: usize = 0x1000_0000;
const FLASH_SIZE: usize = 2 * 1024 * 1024;  // 2048 KiB

const SRAM_BASE:  usize = 0x2000_0000;
const SRAM_SIZE:  usize = 512 * 1024;       //  512 KiB

const RBAR_AP_PRIV_RO_USER_RO: u32 = 0b11 << 1;   // Flash
const RBAR_AP_PRIV_RW_USER_NO: u32 = 0b00 << 1;   // SRAM (temp)
const RBAR_AP_PRIV_RW_USER_RW: u32 = 0b01 << 1;   // Stacks
const RBAR_XN:                  u32 = 1 << 0;     // eXecute‑Never

const RLAR_ATTRIDX0:            u32 = 0 << 1;
const RLAR_ATTRIDX1:            u32 = 1 << 1;     // For device memory
const RLAR_ENABLE:              u32 = 1 << 0;

// linker symbols
unsafe extern "C" {
    pub(crate) static _stack_start: u32;
    pub(crate) static __stext: u32;
    pub(crate) static __etext: u32;
}
pub(crate) const KERNEL_STACK_SIZE: u32 = 4096; // 4KB

const PSPLIM_BUFFER: u32 = 96;

const STKOFHFNMIGN_MASK: u32 = 1 << 10;

/// Calculate the minimum required alignment for a region of given size
fn calculate_alignment(size: usize) -> usize {
    // ARMv8-M MPU requires alignment to be at least 32 bytes,
    // and for larger regions, alignment must be at least the next power of 2
    let mut alignment = 32;
    while alignment < size {
        alignment *= 2;
    }
    alignment
}

unsafe fn mpu_program_region(region: u8, base: usize, size: usize, rbar_ap: u32, xn: bool, attr_idx: u32) {
    let mpu = &*cortex_m::peripheral::MPU::PTR;

    // Calculate proper alignment
    let alignment = calculate_alignment(size);
    let aligned_base = (base / alignment) * alignment;

    // Ensure the region covers the intended memory
    let end_addr = base + size;
    let aligned_end = ((end_addr + alignment - 1) / alignment) * alignment;
    let aligned_size = aligned_end - aligned_base;

    let base_reg = (aligned_base as u32) & !0x1F;
    let limit_reg = ((aligned_base + aligned_size - 1) as u32) & !0x1F;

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
    let scb = unsafe { &*cortex_m::peripheral::SCB::PTR };

    // 1) Turn MPU off while we program
    mpu.ctrl.write(0);

    // Memory barrier to ensure MPU is disabled before proceeding
    asm::dsb();
    asm::isb();

    // 2) MAIR configuration
    // MAIR[0] = Normal memory, Write-Back Write-Allocate (inner and outer)
    mpu.mair[0].write(0xFF);
    // MAIR[1] = Device-nGnRE memory (for peripherals)
    mpu.mair[1].write(0x04);

    // 3) Region 0 → FLASH (exec OK, RO for all)
    mpu_program_region(
        0,
        FLASH_BASE,
        FLASH_SIZE,
        RBAR_AP_PRIV_RO_USER_RO,
        false,
        RLAR_ATTRIDX0
    );

    // 4) Region 1 → SRAM (noexec, PrivRW/UserNA)
    mpu_program_region(
        1,
        SRAM_BASE,
        SRAM_SIZE,
        RBAR_AP_PRIV_RW_USER_RW,
        true,
        RLAR_ATTRIDX0
    );

    // 5) Region 3 → SIO (for defmt_rtt and other peripherals)
    const SIO_BASE: usize = 0xD000_0000;
    const SIO_SIZE: usize = 0x4000;        // 16 KiB covers the whole block

    mpu_program_region(
        3,
        SIO_BASE,
        SIO_SIZE,
        RBAR_AP_PRIV_RW_USER_RW, // user can read (enough for defmt_rtt)
        true,                    // XN – never execute from a peripheral block
        RLAR_ATTRIDX1           // Use device memory attributes
    );

    // turn MPU back on with background region disabled for privileged access
    // PRIVDEFENA=1 (privileged default memory map), ENABLE=1
    mpu.ctrl.write((1 << 2) | (1 << 0));

    // Memory barriers to ensure MPU configuration takes effect
    asm::dsb();
    asm::isb();
}

unsafe fn mpu_program_thread(stack_addr: usize, stack_size: usize) {
    // Reprogram region 2 for thread stack
    mpu_program_region(
        2,
        stack_addr,
        stack_size,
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
        let stack_limit = (&_stack_start as *const u32) as u32 - KERNEL_STACK_SIZE;
        cortex_m::register::msplim::write(stack_limit);

        // let fault handlers ignore the limit by setting the STKOFHFNMIGN bit
        scb.ccr.modify(|r| {
            r | STKOFHFNMIGN_MASK
        });
    }
}

pub(crate) unsafe fn protect_for_thread(stack_addr: usize, stack_size: usize) {
    cortex_m::register::psplim::write(stack_addr as u32 + PSPLIM_BUFFER); // set PSPLIM to the incoming thread's stack base, with a buffer for PendSV's register save
    mpu_program_thread(stack_addr, stack_size);
}
