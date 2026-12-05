use core::arch::naked_asm;
use cortex_m::peripheral::SCB;
use cortex_m_rt::{exception, ExceptionFrame};
use defmt::{Format};
use crate::arch::fault::FaultResolution::Fatal;
use crate::thread::ExitReason;

// enable bits for our faults
const MEMFAULTENA_MASK: u32 = 1 << 16;
const BUSFAULTENA_MASK: u32 = 1 << 17;
const USGFAULTENA_MASK: u32 = 1 << 18;

pub(crate) fn enable_faults() {
    // SAFETY: kernel boot consumed the SCB instance
    let scb = unsafe{ &*SCB::PTR };

    // SAFETY: only writes the fault bits; the fault bits are well-known
    unsafe {
        scb.shcsr.modify(|r| r | MEMFAULTENA_MASK | BUSFAULTENA_MASK | USGFAULTENA_MASK);
    }
}

// MemManage Fault
const MMFARVALID_MASK: u32 = 1 << 7;
const MLSPERR_MASK: u32 = 1 << 5; // Floating-Point lazy stacking error
const MSTKERR_MASK: u32 = 1 << 4; // stacking error
const MUNSTKERR_MASK: u32 = 1 << 3; // unstacking error
const DACCVIOL_MASK: u32 = 1 << 1; // data access violation
const IACCVIOL_MASK: u32 = 1 << 0; // instruction access violation

// BusFault
const BFARVALID_MASK: u32 = 1 << 15;
const LSPERR_MASK: u32 = 1 << 13; // Floating-Point lazy stacking error
const STKERR_MASK: u32 = 1 << 12; // stacking error
const UNSTKERR_MASK: u32 = 1 << 11; // unstacking error
const IMPRECISERR_MASK: u32 = 1 << 10; // imprecise data access error
const PRECISERR_MASK: u32 = 1 << 9; // precise data access error
const IBUSERR_MASK: u32 = 1 << 8; // instruction access error

// UsageFault
const DIVBYZERO_MASK: u32 = 1 << 25; // divide by zero
const UNALIGNED_MASK: u32 = 1 << 24; // unaligned access fault
const STKOF_MASK: u32 = 1 << 20; // stack overflow (a violation of stack limit checking)
const NOCP_MASK: u32 = 1 << 19; // attempt to execute a coprocessor instruction or Arm Custom Instruction when the coprocessor/Arm Customer Instruction is not present/disabled/not accessible
const INVPC_MASK: u32 = 1 << 18; // exception return with a bad value in EXC_RETURN
const INVSTATE_MASK: u32 = 1 << 17; // attempt to switch to an invalid state
const UNDEFINSTR_MASK: u32 = 1 << 16; // attempt to execute undefined instruction

// HardFault
const DEBUGEVT_MASK: u32 = 1 << 31; // triggered by a debug event
const FORCED_MASK: u32 = 1 << 30; // triggered because of a bus fault, a mem manage fault or a usage fault
const VECTBL_MASK: u32 = 1 << 1; // triggered by a failed vector fetch

#[derive(Copy, Clone, PartialEq, Format)]
enum FaultKind {
    MpuViolationInstruction,
    MpuViolationData,
    MpuViolationStacking,
    MpuViolationUnstacking,
    MpuViolationLazyFP,
    BusErrorInstruction,
    BusErrorDataPrecise,
    BusErrorDataImprecise,
    BusErrorStacking,
    BusErrorUnstacking,
    BusErrorLazyFP,
    StackOverflow,
    UndefinedInstruction,
    InvalidState,
    InvalidExceptionReturn,
    DivideByZero,
    UnalignedAccess,
    NoCoprocessor,
}

#[derive(Copy, Clone, PartialEq)]
pub(crate) struct FaultSummary {
    kind: FaultKind,
    address: Option<u32>,
    pc: Option<u32>,
}

impl Format for FaultSummary {
    fn format(&self, fmt: defmt::Formatter) {
        defmt::write!(fmt, "kind: {}, address: ", self.kind);
        match self.address {
            Some(addr) => defmt::write!(fmt, "{:#010x}", addr),
            None => defmt::write!(fmt, "None"),
        }
        defmt::write!(fmt, ", pc: ");
        match self.pc {
            Some(pc) => defmt::write!(fmt, "{:#010x}", pc),
            None => defmt::write!(fmt, "None"),
        }
    }
}

impl FaultSummary {
    fn build(cfsr: u32, mmfar: u32, bfar: u32, frame_valid: bool, frame_ptr: u32) -> Option<Self> {
        let mmfar_valid = (cfsr & MMFARVALID_MASK) != 0;
        let bfar_valid  = (cfsr & BFARVALID_MASK) != 0;

        let address = if mmfar_valid { Some(mmfar) } else if bfar_valid { Some(bfar) } else { None };
        let pc = if frame_valid {
            // SAFETY: frame is valid => PC is at frame_base + 0x18
            unsafe {
                Some(*(frame_ptr.wrapping_add(0x18) as *const u32))
            }
        } else {
            None
        };

        let kind = Self::map_kind(cfsr);
        match kind {
            Some(kind) => Some(Self { kind, address, pc }),
            // rare; fatal
            None => None
        }
    }

    fn map_kind(cfsr: u32) -> Option<FaultKind> {
        // more than one bit can be set at once, so order of `CAUSES` decides which one wins (faults that are always the kernel's go first)
        const CAUSES: [(u32, FaultKind); 18] = [
            // always the kernel's fault since only the kernel performs exception returns
            (INVPC_MASK, FaultKind::InvalidExceptionReturn),
            (MUNSTKERR_MASK, FaultKind::MpuViolationUnstacking),
            (UNSTKERR_MASK, FaultKind::BusErrorUnstacking),
            // stacked frame may be missing or partial
            (STKOF_MASK, FaultKind::StackOverflow),
            (MSTKERR_MASK, FaultKind::MpuViolationStacking),
            (STKERR_MASK, FaultKind::BusErrorStacking),
            // lazy FP state save
            (MLSPERR_MASK, FaultKind::MpuViolationLazyFP),
            (LSPERR_MASK, FaultKind::BusErrorLazyFP),
            // MemManage, during an instruction
            (IACCVIOL_MASK, FaultKind::MpuViolationInstruction),
            (DACCVIOL_MASK, FaultKind::MpuViolationData),
            // BusFault, during an instruction
            (IBUSERR_MASK, FaultKind::BusErrorInstruction),
            (PRECISERR_MASK, FaultKind::BusErrorDataPrecise),
            (IMPRECISERR_MASK, FaultKind::BusErrorDataImprecise),
            // UsageFault
            (UNDEFINSTR_MASK, FaultKind::UndefinedInstruction),
            (INVSTATE_MASK, FaultKind::InvalidState),
            (NOCP_MASK, FaultKind::NoCoprocessor),
            (UNALIGNED_MASK, FaultKind::UnalignedAccess),
            (DIVBYZERO_MASK, FaultKind::DivideByZero),
        ];

        CAUSES
            .iter()
            .find(|(mask, _)| cfsr & mask != 0)
            .map(|&(_, kind)| kind)
    }
}

fn fatal(reason: FatalReason, summary: Option<FaultSummary>) -> ! {
    cortex_m::interrupt::disable();

    match summary {
        Some(summary) => {
            defmt::error!("FATAL: {}, summary: {:?}", reason, summary);
        },
        None => defmt::error!("FATAL: unknown fault; no summary"),
    }

    if cortex_m::peripheral::DCB::is_debugger_attached() {
        cortex_m::asm::bkpt();
        loop {}
    } else {
        cortex_m::peripheral::SCB::sys_reset();
    }
}

enum FaultOrigin {
    Thread,
    Boot,
    Kernel(Option<u16>), // interrupted exception handler
}

impl FaultOrigin {
    fn determine(exc_return: crate::arch::exception::ExcReturn, frame_valid: bool, frame_ptr: u32) -> Self {
        let exc_handler_num = match frame_valid {
            true => {
                // SAFETY: frame is valid => xPSR is at frame_base + 0x1C
                unsafe { Some(get_xpsr_handler_num(frame_ptr)) }
            },
            false => None,
        };

        if !exc_return.is_thread_mode() {
            Self::Kernel(exc_handler_num)
        } else if !exc_return.uses_psp() { // thread mode but uses msp == kernel during boot
            Self::Boot
        } else {
            Self::Thread
        }
    }
}

#[derive(Format, PartialEq)]
enum FatalReason {
    KillRefused,
    KernelFault,
    KernelFaultHandler(u16),
    Boot,
    Unknown,
}

#[derive(PartialEq)]
enum FaultResolution {
    KillThread,
    Fatal(FatalReason),
}

impl FaultResolution {
    fn determine(origin: FaultOrigin, summary: &Option<FaultSummary>) -> Self {
        match summary {
            Some(summary) =>
                match origin {
                    FaultOrigin::Thread => {
                        match summary.kind {
                            FaultKind::InvalidExceptionReturn | FaultKind::MpuViolationUnstacking | FaultKind::BusErrorUnstacking => {
                                Self::Fatal(FatalReason::KernelFault)
                            },
                            _ => Self::KillThread,
                        }
                    },
                    FaultOrigin::Kernel(fault_handler) => {
                        match fault_handler {
                            Some(fault_handler) => Self::Fatal(FatalReason::KernelFaultHandler(fault_handler)),
                            None => Self::Fatal(FatalReason::KernelFault)
                        }
                    },
                    FaultOrigin::Boot => Self::Fatal(FatalReason::Boot),
                },
            None => Self::Fatal(FatalReason::Unknown),
        }
    }
}

extern "C" fn handle_fault(
    lr: u32, // r0
    frame_ptr: u32, // r1
) {
    // SAFETY: kernel boot consumed the SCB instance
    let scb = unsafe { &*SCB::PTR };

    let cfsr = scb.cfsr.read();
    let mmfar = scb.mmfar.read();
    let bfar = scb.bfar.read();
    // SAFETY: write back the value we read to reset CFSR
    unsafe { scb.cfsr.write(cfsr); }

    let frame_valid = is_frame_valid(cfsr);
    let exc_return = crate::arch::exception::ExcReturn(lr);

    let summary = FaultSummary::build(cfsr, mmfar, bfar, frame_valid, frame_ptr);
    let origin = FaultOrigin::determine(exc_return, frame_valid, frame_ptr);

    let mut resolution = FaultResolution::determine(origin, &summary);
    if resolution == FaultResolution::KillThread {
        let exit_result = crate::scheduler::with_scheduler(|sched| {
            sched.exit_current_thread(ExitReason::Fault(summary.unwrap()))
        });

        if let Some(killed_tid) = exit_result {
            defmt::error!("Fault: thread {} killed; fault summary: {:?}", killed_tid, summary);
            cortex_m::peripheral::SCB::set_pendsv();
            return;
        } else {
            resolution = FaultResolution::Fatal(FatalReason::KillRefused);
        }
    }

    if let Fatal(reason) = resolution {
        fatal(reason, summary);
    }
}

#[unsafe(naked)]
extern "C" fn capture_fault() {
    naked_asm!(
    "mov r0, LR", // save LR to R0 (first arg)
    "tst LR, #4", // test bit 2 of EXC_RETURN (in LR)
    "ite eq", // if-then-else (checks Z = 1, where Z is set by tst above)
    "mrseq r1, MSP", // bit 2 == 0: main stack pointer (MSP) used => save it to R1 (second arg)
    "mrsne r1, PSP", // bit 2 == 1: process stack pointer (PSP) used => ditto

    "push {{r4, LR}}", // save original LR (include r4 as well for 8 byte stack alignment)
    "bl {handle}", // handle the fault

    // return from exception
    "pop {{r4, LR}}", // restore og LR
    "bx LR",

    handle = sym handle_fault,
    )
}

#[exception]
unsafe fn HardFault(ef: &ExceptionFrame) -> ! {
    // SAFETY: kernel boot consumed the SCB instance
    let scb = unsafe { &*SCB::PTR };

    let hfsr = scb.hfsr.read();
    defmt::error!("HardFault: DEBUGEVT: {}, FORCED: {}, VECTBL: {}", hfsr & DEBUGEVT_MASK != 0, hfsr & FORCED_MASK != 0, hfsr & VECTBL_MASK != 0);

    let cfsr = scb.cfsr.read();
    let mmfar = scb.mmfar.read();
    let bfar = scb.bfar.read();

    let frame_valid = is_frame_valid(cfsr);
    let frame_ptr = (ef as *const ExceptionFrame) as u32;
    let summary = FaultSummary::build(cfsr, mmfar, bfar, frame_valid, frame_ptr);

    let reason = if !frame_valid {
        FatalReason::KernelFault
    } else {
        // SAFETY: frame is valid => xPSR is at frame_base + 0x1C
        let handler_num = unsafe { get_xpsr_handler_num(frame_ptr) };
        if handler_num == 0 {
            // fault came from thread mode; we have configurable faults enabled, so hardfault can only be reached before enable_faults ran, i.e. boot
            FatalReason::Boot
        } else {
            FatalReason::KernelFaultHandler(handler_num)
        }
    };

    fatal(reason, summary);
}

#[unsafe(naked)]
#[unsafe(no_mangle)]
extern "C" fn UsageFault() -> ! {
    naked_asm!(
    "b {capture}",
    capture = sym capture_fault,
    )
}

#[unsafe(naked)]
#[unsafe(no_mangle)]
extern "C" fn BusFault() -> ! {
    naked_asm!(
    "b {disp}",
    disp = sym capture_fault,
    )
}

#[unsafe(naked)]
#[unsafe(no_mangle)]
extern "C" fn MemoryManagement() -> ! {
    naked_asm!(
    "b {disp}",
    disp = sym capture_fault,
    )
}

fn is_frame_valid(cfsr: u32) -> bool {
    (cfsr & STKOF_MASK) == 0 && (cfsr & STKERR_MASK) == 0 && (cfsr & MSTKERR_MASK) == 0
}

unsafe fn get_xpsr_handler_num(frame_ptr: u32) -> u16 {
    let xpsr = unsafe {
        *(frame_ptr.wrapping_add(0x1C) as *const u32)
    };
    (xpsr & 0x1FF) as u16
}
