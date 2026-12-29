// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! The functions that compiled code calls itself when a function is entered and left.
//!
//! On the fast path the runtime gives its compiler the function of the profiler, and
//! the code of a function calls it the way it calls a helper of the runtime: with the
//! value of the function in a register of the compiler's choice, and with values that
//! the code still needs in registers that an ordinary function may overwrite.
//!
//! A stub is what stands between the two. It keeps every register that the calling
//! convention of the platform lets a function overwrite, calls a function of the SDK
//! the ordinary way, and puts the registers back, so that the code of the function
//! finds every register as it left it, whichever of them the compiler relies on.
//!
//! | Target | Value of the function | Kept by the stub |
//! | --- | --- | --- |
//! | x86-64 Windows | `rcx` | `rax`, `rcx`, `rdx`, `r8` to `r11`, `xmm0` to `xmm5` |
//! | x86-64 Unix | `r14` when entered, `rdi` when left | `rax`, `rcx`, `rdx`, `rsi`, `rdi`, `r8` to `r11`, `xmm0` to `xmm15` |
//! | AArch64 | `x10` | `x0` to `x17`, `q0` to `q7`, `q16` to `q31` |
//!
//! The other registers are kept by the function that the stub calls, as the calling
//! convention requires of it. A stub aligns the stack on x86-64, and leaves a frame
//! with unwind information on every target.
//!
//! Where the value of the function arrives is what the compiler of the runtime does,
//! see `docs/safety.md`, and not something that this module can check.
use crate::sys;
use std::{
    mem, ptr,
    sync::atomic::{AtomicPtr, Ordering},
};

/// What a stub calls: a function of the dispatch of the profiler type whose callback
/// object set the hooks, with the value of the function.
pub(crate) type Handler = unsafe extern "C" fn(usize);

/// The functions that the runtime is given on the fast path.
pub(crate) type Stubs = (
    sys::FunctionEnter3,
    sys::FunctionLeave3,
    sys::FunctionTailcall3,
);

/// The handler of one stub. A stub is not generic, so that it is assembled with the
/// SDK and not with each profiler, and finds the handler of the profiler type here.
struct Slot(AtomicPtr<()>);

impl Slot {
    const fn new() -> Self {
        Self(AtomicPtr::new(ptr::null_mut()))
    }

    fn set(&self, handler: Option<Handler>) {
        let handler = handler.map_or(ptr::null_mut(), |handler| handler as *mut ());
        self.0.store(handler, Ordering::Release);
    }

    fn call(&self, id: usize) {
        let handler = self.0.load(Ordering::Acquire);
        if handler.is_null() {
            return;
        }
        // SAFETY: the slot holds nothing or a `Handler`, which `set` stored as a
        // pointer of the same size.
        let handler = unsafe { mem::transmute::<*mut (), Handler>(handler) };
        // SAFETY: a handler takes any value, and contains the panics of the profiler.
        unsafe { handler(id) }
    }
}

static ENTER: Slot = Slot::new();
static LEAVE: Slot = Slot::new();
static TAIL_CALL: Slot = Slot::new();

/// Have the stubs call `handlers`: those of entering, leaving and leaving by a tail
/// call. With nothing the stubs return at once.
pub(crate) fn install(handlers: Option<[Handler; 3]>) {
    let [enter, leave, tail_call] = match handlers {
        Some(handlers) => handlers.map(Some),
        None => [None; 3],
    };
    ENTER.set(enter);
    LEAVE.set(leave);
    TAIL_CALL.set(tail_call);
}

extern "C" fn enter(id: usize) {
    ENTER.call(id);
}

extern "C" fn leave(id: usize) {
    LEAVE.call(id);
}

extern "C" fn tail_call(id: usize) {
    TAIL_CALL.call(id);
}

/// Define a stub that calls `$handler` with the value of the function. The last
/// argument says where the value arrives: as `enter` when the function is entered, or
/// as `leave` when it is left, by a return or by a tail call.
///
/// The declared argument is the one of the native type. It is where the value
/// arrives on x86-64 Windows only, and nothing but compiled code calls a stub.
#[cfg(all(target_arch = "x86_64", windows))]
macro_rules! stub {
    ($(#[$meta:meta])* $name:ident => $handler:path, $from:ident) => {
        $(#[$meta])*
        #[unsafe(naked)]
        unsafe extern "system" fn $name(_: sys::FunctionIDOrClientID) {
            // The frame is one that the unwinder of Windows can describe: the frame
            // pointer is set in the prologue, and the stack pointer moves only after
            // it. Below the frame pointer lie, from the stack pointer up, the 32 bytes
            // that the handler may use, seven registers of 8 bytes, 8 bytes of
            // padding and six registers of 16 bytes: 192 bytes, a multiple of 16.
            // The value of the function is in `rcx`, where the handler expects it.
            std::arch::naked_asm!(
                ".seh_proc {this}",
                "push rbp",
                ".seh_pushreg rbp",
                "mov rbp, rsp",
                ".seh_setframe rbp, 0",
                ".seh_endprologue",
                "and rsp, -16",
                "sub rsp, 192",
                "mov [rsp + 32], rax",
                "mov [rsp + 40], rcx",
                "mov [rsp + 48], rdx",
                "mov [rsp + 56], r8",
                "mov [rsp + 64], r9",
                "mov [rsp + 72], r10",
                "mov [rsp + 80], r11",
                "movaps [rsp + 96], xmm0",
                "movaps [rsp + 112], xmm1",
                "movaps [rsp + 128], xmm2",
                "movaps [rsp + 144], xmm3",
                "movaps [rsp + 160], xmm4",
                "movaps [rsp + 176], xmm5",
                "call {handler}",
                "movaps xmm5, [rsp + 176]",
                "movaps xmm4, [rsp + 160]",
                "movaps xmm3, [rsp + 144]",
                "movaps xmm2, [rsp + 128]",
                "movaps xmm1, [rsp + 112]",
                "movaps xmm0, [rsp + 96]",
                "mov r11, [rsp + 80]",
                "mov r10, [rsp + 72]",
                "mov r9, [rsp + 64]",
                "mov r8, [rsp + 56]",
                "mov rdx, [rsp + 48]",
                "mov rcx, [rsp + 40]",
                "mov rax, [rsp + 32]",
                "lea rsp, [rbp]",
                "pop rbp",
                "ret",
                ".seh_endproc",
                this = sym $name,
                handler = sym $handler,
            )
        }
    };
}

/// As above. The value of the function arrives in `r14` when the function is
/// entered, since its arguments are in the registers of the first arguments then,
/// and in `rdi` when it is left.
#[cfg(all(target_arch = "x86_64", unix))]
macro_rules! stub {
    ($(#[$meta:meta])* $name:ident => $handler:path, enter) => {
        stub!(@define $(#[$meta])* $name => $handler, "mov rdi, r14");
    };
    ($(#[$meta:meta])* $name:ident => $handler:path, leave) => {
        stub!(@define $(#[$meta])* $name => $handler, "");
    };
    (@define $(#[$meta:meta])* $name:ident => $handler:path, $value:literal) => {
        $(#[$meta])*
        #[unsafe(naked)]
        unsafe extern "system" fn $name(_: sys::FunctionIDOrClientID) {
            // Below the frame pointer lie, from the stack pointer up, nine registers
            // of 8 bytes, 8 bytes of padding and sixteen registers of 16 bytes: 336
            // bytes, a multiple of 16.
            std::arch::naked_asm!(
                ".cfi_startproc",
                "push rbp",
                ".cfi_def_cfa_offset 16",
                ".cfi_offset rbp, -16",
                "mov rbp, rsp",
                ".cfi_def_cfa_register rbp",
                "and rsp, -16",
                "sub rsp, 336",
                "mov [rsp], rax",
                "mov [rsp + 8], rcx",
                "mov [rsp + 16], rdx",
                "mov [rsp + 24], rsi",
                "mov [rsp + 32], rdi",
                "mov [rsp + 40], r8",
                "mov [rsp + 48], r9",
                "mov [rsp + 56], r10",
                "mov [rsp + 64], r11",
                "movaps [rsp + 80], xmm0",
                "movaps [rsp + 96], xmm1",
                "movaps [rsp + 112], xmm2",
                "movaps [rsp + 128], xmm3",
                "movaps [rsp + 144], xmm4",
                "movaps [rsp + 160], xmm5",
                "movaps [rsp + 176], xmm6",
                "movaps [rsp + 192], xmm7",
                "movaps [rsp + 208], xmm8",
                "movaps [rsp + 224], xmm9",
                "movaps [rsp + 240], xmm10",
                "movaps [rsp + 256], xmm11",
                "movaps [rsp + 272], xmm12",
                "movaps [rsp + 288], xmm13",
                "movaps [rsp + 304], xmm14",
                "movaps [rsp + 320], xmm15",
                $value,
                "call {handler}",
                "movaps xmm15, [rsp + 320]",
                "movaps xmm14, [rsp + 304]",
                "movaps xmm13, [rsp + 288]",
                "movaps xmm12, [rsp + 272]",
                "movaps xmm11, [rsp + 256]",
                "movaps xmm10, [rsp + 240]",
                "movaps xmm9, [rsp + 224]",
                "movaps xmm8, [rsp + 208]",
                "movaps xmm7, [rsp + 192]",
                "movaps xmm6, [rsp + 176]",
                "movaps xmm5, [rsp + 160]",
                "movaps xmm4, [rsp + 144]",
                "movaps xmm3, [rsp + 128]",
                "movaps xmm2, [rsp + 112]",
                "movaps xmm1, [rsp + 96]",
                "movaps xmm0, [rsp + 80]",
                "mov r11, [rsp + 64]",
                "mov r10, [rsp + 56]",
                "mov r9, [rsp + 48]",
                "mov r8, [rsp + 40]",
                "mov rdi, [rsp + 32]",
                "mov rsi, [rsp + 24]",
                "mov rdx, [rsp + 16]",
                "mov rcx, [rsp + 8]",
                "mov rax, [rsp]",
                "mov rsp, rbp",
                "pop rbp",
                ".cfi_def_cfa rsp, 8",
                "ret",
                ".cfi_endproc",
                handler = sym $handler,
            )
        }
    };
}

/// The registers of an AArch64 stub, which lie above the saved frame pointer and
/// return address: eighteen registers of 8 bytes from 16, and twenty-four of 16
/// bytes from 160, which with the first 16 bytes are 544 bytes, a multiple of 16.
/// `x18` belongs to the platform and is not touched.
#[cfg(target_arch = "aarch64")]
macro_rules! keep {
    () => {
        "stp x0, x1, [sp, #16]
        stp x2, x3, [sp, #32]
        stp x4, x5, [sp, #48]
        stp x6, x7, [sp, #64]
        stp x8, x9, [sp, #80]
        stp x10, x11, [sp, #96]
        stp x12, x13, [sp, #112]
        stp x14, x15, [sp, #128]
        stp x16, x17, [sp, #144]
        stp q0, q1, [sp, #160]
        stp q2, q3, [sp, #192]
        stp q4, q5, [sp, #224]
        stp q6, q7, [sp, #256]
        stp q16, q17, [sp, #288]
        stp q18, q19, [sp, #320]
        stp q20, q21, [sp, #352]
        stp q22, q23, [sp, #384]
        stp q24, q25, [sp, #416]
        stp q26, q27, [sp, #448]
        stp q28, q29, [sp, #480]
        stp q30, q31, [sp, #512]"
    };
}

/// The reverse of [`keep`].
#[cfg(target_arch = "aarch64")]
macro_rules! put_back {
    () => {
        "ldp q30, q31, [sp, #512]
        ldp q28, q29, [sp, #480]
        ldp q26, q27, [sp, #448]
        ldp q24, q25, [sp, #416]
        ldp q22, q23, [sp, #384]
        ldp q20, q21, [sp, #352]
        ldp q18, q19, [sp, #320]
        ldp q16, q17, [sp, #288]
        ldp q6, q7, [sp, #256]
        ldp q4, q5, [sp, #224]
        ldp q2, q3, [sp, #192]
        ldp q0, q1, [sp, #160]
        ldp x16, x17, [sp, #144]
        ldp x14, x15, [sp, #128]
        ldp x12, x13, [sp, #112]
        ldp x10, x11, [sp, #96]
        ldp x8, x9, [sp, #80]
        ldp x6, x7, [sp, #64]
        ldp x4, x5, [sp, #48]
        ldp x2, x3, [sp, #32]
        ldp x0, x1, [sp, #16]"
    };
}

/// As above. The value of the function arrives in `x10`, entered or left.
#[cfg(all(target_arch = "aarch64", windows))]
macro_rules! stub {
    ($(#[$meta:meta])* $name:ident => $handler:path, $from:ident) => {
        $(#[$meta])*
        #[unsafe(naked)]
        unsafe extern "system" fn $name(_: sys::FunctionIDOrClientID) {
            // Each instruction of the prologue and of the epilogue has its unwind
            // code, as the unwinder of Windows requires.
            std::arch::naked_asm!(
                ".seh_proc {this}",
                "sub sp, sp, #544",
                ".seh_stackalloc 544",
                "stp x29, x30, [sp]",
                ".seh_save_fplr 0",
                "mov x29, sp",
                ".seh_set_fp",
                ".seh_endprologue",
                keep!(),
                "mov x0, x10",
                "bl {handler}",
                put_back!(),
                ".seh_startepilogue",
                "ldp x29, x30, [sp]",
                ".seh_save_fplr 0",
                "add sp, sp, #544",
                ".seh_stackalloc 544",
                ".seh_endepilogue",
                "ret",
                ".seh_endproc",
                this = sym $name,
                handler = sym $handler,
            )
        }
    };
}

/// As above. The value of the function arrives in `x10`, entered or left.
#[cfg(all(target_arch = "aarch64", unix))]
macro_rules! stub {
    ($(#[$meta:meta])* $name:ident => $handler:path, $from:ident) => {
        $(#[$meta])*
        #[unsafe(naked)]
        unsafe extern "system" fn $name(_: sys::FunctionIDOrClientID) {
            std::arch::naked_asm!(
                ".cfi_startproc",
                "sub sp, sp, #544",
                ".cfi_def_cfa_offset 544",
                "stp x29, x30, [sp]",
                ".cfi_offset x29, -544",
                ".cfi_offset x30, -536",
                "mov x29, sp",
                keep!(),
                "mov x0, x10",
                "bl {handler}",
                put_back!(),
                "ldp x29, x30, [sp]",
                ".cfi_restore x29",
                ".cfi_restore x30",
                "add sp, sp, #544",
                ".cfi_def_cfa_offset 0",
                "ret",
                ".cfi_endproc",
                handler = sym $handler,
            )
        }
    };
}

/// Whether this target has stubs.
macro_rules! supported {
    ($($item:item)*) => {
        $(
            #[cfg(any(
                all(target_arch = "x86_64", any(windows, unix)),
                all(target_arch = "aarch64", any(windows, unix)),
            ))]
            $item
        )*
    };
}

supported! {
    stub!(
        /// `FunctionEnter3`.
        enter_stub => enter, enter
    );
    stub!(
        /// `FunctionLeave3`.
        leave_stub => leave, leave
    );
    stub!(
        /// `FunctionTailcall3`.
        tail_call_stub => tail_call, leave
    );

    /// The stubs of this target.
    pub(crate) fn stubs() -> Option<Stubs> {
        Some((enter_stub, leave_stub, tail_call_stub))
    }
}

/// This target has no stubs.
#[cfg(not(any(
    all(target_arch = "x86_64", any(windows, unix)),
    all(target_arch = "aarch64", any(windows, unix)),
)))]
pub(crate) fn stubs() -> Option<Stubs> {
    None
}

/// Calls of a stub as compiled code makes them, for the tests of the SDK. Miri runs
/// no assembly.
#[cfg(all(
    test,
    not(miri),
    any(
        all(target_arch = "x86_64", any(windows, unix)),
        all(target_arch = "aarch64", any(windows, unix)),
    )
))]
pub(crate) mod compiled {
    use std::arch::asm;

    /// The registers that a function may overwrite, in the order of the table of the
    /// module. On x86-64 Unix the last integer is `r14`, which every function keeps
    /// and which carries the value of the function into a function that is entered.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) struct Registers {
        pub integers: [u64; INTEGERS],
        pub vectors: [[u64; 2]; VECTORS],
    }

    impl Registers {
        /// A different value in each register and in each half of one.
        pub(crate) fn numbered() -> Self {
            let mut next = 0x1001_u64;
            let mut number = || {
                next += 0x0101_0101_0101;
                next
            };
            Self {
                integers: std::array::from_fn(|_| number()),
                vectors: std::array::from_fn(|_| [number(), number()]),
            }
        }

        /// The same registers with `id` where the value of a function arrives, when
        /// it is entered or when it is left.
        pub(crate) fn with_value(mut self, id: u64, entered: bool) -> Self {
            self.integers[if entered { ENTERED } else { LEFT }] = id;
            self
        }
    }

    #[cfg(all(target_arch = "x86_64", windows))]
    mod target {
        pub(crate) const INTEGERS: usize = 7;
        pub(crate) const VOLATILE: usize = 7;
        pub(crate) const VECTORS: usize = 6;
        /// `rcx`, where the value of a function arrives.
        pub(super) const ENTERED: usize = 1;
        pub(super) const LEFT: usize = 1;
        /// By how much the stack can be off its alignment when a stub is called.
        pub(crate) const SKEWS: &[u64] = &[0, 8];
    }

    #[cfg(all(target_arch = "x86_64", unix))]
    mod target {
        pub(crate) const INTEGERS: usize = 10;
        pub(crate) const VOLATILE: usize = 9;
        pub(crate) const VECTORS: usize = 16;
        /// `r14`, where the value of a function that is entered arrives.
        pub(super) const ENTERED: usize = 9;
        /// `rdi`, where the value of a function that is left arrives.
        pub(super) const LEFT: usize = 4;
        /// By how much the stack can be off its alignment when a stub is called.
        pub(crate) const SKEWS: &[u64] = &[0, 8];
    }

    #[cfg(target_arch = "aarch64")]
    mod target {
        pub(crate) const INTEGERS: usize = 18;
        pub(crate) const VOLATILE: usize = 18;
        pub(crate) const VECTORS: usize = 24;
        /// `x10`, where the value of a function arrives.
        pub(super) const ENTERED: usize = 10;
        pub(super) const LEFT: usize = 10;
        /// The processor keeps the stack aligned.
        pub(crate) const SKEWS: &[u64] = &[0];
    }

    use target::{ENTERED, LEFT};
    pub(crate) use target::{INTEGERS, SKEWS, VECTORS, VOLATILE};

    /// Calls the function in `r12` with the stack pointer `r15` bytes below a multiple
    /// of 16, and touches no other register.
    ///
    /// The stack pointer moves here and not in the assembly of [`call`], because this
    /// frame is one that an unwinder can describe: the frame pointer is set in the
    /// prologue and the stack pointer moves only after it. A panic in a handler takes
    /// a backtrace, which walks from the handler through the stub and through here,
    /// and the unwinder finds the frame of a function that moved its stack pointer
    /// without saying so in the wrong place.
    #[cfg(all(target_arch = "x86_64", windows))]
    #[unsafe(naked)]
    unsafe extern "C" fn skewed() {
        std::arch::naked_asm!(
            ".seh_proc {this}",
            "push rbp",
            ".seh_pushreg rbp",
            "mov rbp, rsp",
            ".seh_setframe rbp, 0",
            ".seh_endprologue",
            "and rsp, -16",
            "sub rsp, r15",
            "call r12",
            "lea rsp, [rbp]",
            "pop rbp",
            "ret",
            ".seh_endproc",
            this = sym skewed,
        )
    }

    /// As above.
    #[cfg(all(target_arch = "x86_64", unix))]
    #[unsafe(naked)]
    unsafe extern "C" fn skewed() {
        std::arch::naked_asm!(
            ".cfi_startproc",
            "push rbp",
            ".cfi_def_cfa_offset 16",
            ".cfi_offset rbp, -16",
            "mov rbp, rsp",
            ".cfi_def_cfa_register rbp",
            "and rsp, -16",
            "sub rsp, r15",
            "call r12",
            "mov rsp, rbp",
            "pop rbp",
            ".cfi_def_cfa rsp, 8",
            "ret",
            ".cfi_endproc",
        )
    }

    /// Call `stub` with the registers set from `registers` and the stack `skew` bytes
    /// off its alignment, and return what the registers hold afterwards.
    ///
    /// # Safety
    /// `stub` is a stub of this module, or a function that keeps the registers of the
    /// calling convention at least.
    #[cfg(all(target_arch = "x86_64", windows))]
    pub(crate) unsafe fn call(stub: *const (), skew: u64, registers: Registers) -> Registers {
        use std::{arch::x86_64::__m128i, mem::transmute};
        let Registers {
            integers: mut i,
            vectors,
        } = registers;
        // SAFETY: both are 16 bytes of integers.
        let mut v = vectors.map(|vector| unsafe { transmute::<[u64; 2], __m128i>(vector) });
        // SAFETY: `skewed` moves the stack pointer in a frame of its own and puts it
        // back, with room below it for the 32 bytes that a called function may use.
        // Every register that the stub or its handler may overwrite is an output.
        unsafe {
            asm!(
                "call {skewed}",
                skewed = sym skewed,
                in("r12") stub,
                in("r15") 32 + skew,
                inout("rax") i[0],
                inout("rcx") i[1],
                inout("rdx") i[2],
                inout("r8") i[3],
                inout("r9") i[4],
                inout("r10") i[5],
                inout("r11") i[6],
                inout("xmm0") v[0],
                inout("xmm1") v[1],
                inout("xmm2") v[2],
                inout("xmm3") v[3],
                inout("xmm4") v[4],
                inout("xmm5") v[5],
            );
        }
        Registers {
            integers: i,
            // SAFETY: both are 16 bytes of integers.
            vectors: v.map(|vector| unsafe { transmute::<__m128i, [u64; 2]>(vector) }),
        }
    }

    /// As above.
    ///
    /// # Safety
    /// As above.
    #[cfg(all(target_arch = "x86_64", unix))]
    pub(crate) unsafe fn call(stub: *const (), skew: u64, registers: Registers) -> Registers {
        use std::{arch::x86_64::__m128i, mem::transmute};
        let Registers {
            integers: mut i,
            vectors,
        } = registers;
        // SAFETY: both are 16 bytes of integers.
        let mut v = vectors.map(|vector| unsafe { transmute::<[u64; 2], __m128i>(vector) });
        // SAFETY: `skewed` moves the stack pointer in a frame of its own and puts it
        // back. The assembly is not marked as leaving the stack alone, so this
        // function keeps nothing in the 128 bytes below its stack pointer. Every
        // register that the stub or its handler may overwrite is an output.
        unsafe {
            asm!(
                "call {skewed}",
                skewed = sym skewed,
                in("r12") stub,
                inout("r14") i[9],
                in("r15") skew,
                inout("rax") i[0],
                inout("rcx") i[1],
                inout("rdx") i[2],
                inout("rsi") i[3],
                inout("rdi") i[4],
                inout("r8") i[5],
                inout("r9") i[6],
                inout("r10") i[7],
                inout("r11") i[8],
                inout("xmm0") v[0],
                inout("xmm1") v[1],
                inout("xmm2") v[2],
                inout("xmm3") v[3],
                inout("xmm4") v[4],
                inout("xmm5") v[5],
                inout("xmm6") v[6],
                inout("xmm7") v[7],
                inout("xmm8") v[8],
                inout("xmm9") v[9],
                inout("xmm10") v[10],
                inout("xmm11") v[11],
                inout("xmm12") v[12],
                inout("xmm13") v[13],
                inout("xmm14") v[14],
                inout("xmm15") v[15],
            );
        }
        Registers {
            integers: i,
            // SAFETY: both are 16 bytes of integers.
            vectors: v.map(|vector| unsafe { transmute::<__m128i, [u64; 2]>(vector) }),
        }
    }

    /// As above.
    ///
    /// # Safety
    /// As above.
    #[cfg(target_arch = "aarch64")]
    pub(crate) unsafe fn call(stub: *const (), _skew: u64, registers: Registers) -> Registers {
        use std::{arch::aarch64::uint64x2_t, mem::transmute};
        let Registers {
            integers: mut i,
            vectors,
        } = registers;
        // SAFETY: both are 16 bytes of integers.
        let mut v = vectors.map(|vector| unsafe { transmute::<[u64; 2], uint64x2_t>(vector) });
        // SAFETY: every register that the stub or its handler may overwrite is an
        // output, and so is the link register that the call sets.
        unsafe {
            asm!(
                "blr x20",
                in("x20") stub,
                out("lr") _,
                inout("x0") i[0],
                inout("x1") i[1],
                inout("x2") i[2],
                inout("x3") i[3],
                inout("x4") i[4],
                inout("x5") i[5],
                inout("x6") i[6],
                inout("x7") i[7],
                inout("x8") i[8],
                inout("x9") i[9],
                inout("x10") i[10],
                inout("x11") i[11],
                inout("x12") i[12],
                inout("x13") i[13],
                inout("x14") i[14],
                inout("x15") i[15],
                inout("x16") i[16],
                inout("x17") i[17],
                inout("v0") v[0],
                inout("v1") v[1],
                inout("v2") v[2],
                inout("v3") v[3],
                inout("v4") v[4],
                inout("v5") v[5],
                inout("v6") v[6],
                inout("v7") v[7],
                inout("v16") v[8],
                inout("v17") v[9],
                inout("v18") v[10],
                inout("v19") v[11],
                inout("v20") v[12],
                inout("v21") v[13],
                inout("v22") v[14],
                inout("v23") v[15],
                inout("v24") v[16],
                inout("v25") v[17],
                inout("v26") v[18],
                inout("v27") v[19],
                inout("v28") v[20],
                inout("v29") v[21],
                inout("v30") v[22],
                inout("v31") v[23],
            );
        }
        Registers {
            integers: i,
            // SAFETY: both are 16 bytes of integers.
            vectors: v.map(|vector| unsafe { transmute::<uint64x2_t, [u64; 2]>(vector) }),
        }
    }
}

/// Call `stub` as compiled code calls it, with `id` as the value of a function that
/// is entered or left. Returns whether the registers came back as they were.
///
/// # Safety
/// `stub` is a stub of this module.
#[cfg(all(
    test,
    not(miri),
    any(
        all(target_arch = "x86_64", any(windows, unix)),
        all(target_arch = "aarch64", any(windows, unix)),
    )
))]
pub(crate) unsafe fn call_as_compiled_code(stub: *const (), id: usize, entered: bool) -> bool {
    let before = compiled::Registers::numbered().with_value(id as u64, entered);
    // SAFETY: the caller's.
    unsafe { compiled::call(stub, 0, before) == before }
}

#[cfg(all(
    test,
    not(miri),
    any(
        all(target_arch = "x86_64", any(windows, unix)),
        all(target_arch = "aarch64", any(windows, unix)),
    )
))]
mod tests {
    use super::{
        compiled::{Registers, SKEWS, VOLATILE, call},
        sys,
    };
    use std::{arch::asm, cell::Cell};

    thread_local! {
        /// The values that the handler of the test stubs was given.
        static GIVEN: Cell<Vec<usize>> = const { Cell::new(Vec::new()) };
        /// By how much the stack was off its alignment in the handler, at most.
        static SKEWED: Cell<usize> = const { Cell::new(0) };
    }

    /// A handler that overwrites every register that a function may overwrite: the
    /// compiler loads each with ones for the assembly, which is told to have changed
    /// it. The stack is aligned for a call there, if it was when the handler was
    /// called.
    extern "C" fn overwrite(id: usize) {
        let mut given = GIVEN.take();
        given.push(id);
        GIVEN.set(given);
        let stack: usize;
        #[cfg(all(target_arch = "x86_64", windows))]
        // SAFETY: the assembly reads the stack pointer, and every register that it
        // is given is an output.
        unsafe {
            use std::arch::x86_64::_mm_set1_epi8;
            let ones = _mm_set1_epi8(-1);
            asm!(
                "mov {stack}, rsp",
                stack = out(reg) stack,
                inout("rax") u64::MAX => _,
                inout("rcx") u64::MAX => _,
                inout("rdx") u64::MAX => _,
                inout("r8") u64::MAX => _,
                inout("r9") u64::MAX => _,
                inout("r10") u64::MAX => _,
                inout("r11") u64::MAX => _,
                inout("xmm0") ones => _,
                inout("xmm1") ones => _,
                inout("xmm2") ones => _,
                inout("xmm3") ones => _,
                inout("xmm4") ones => _,
                inout("xmm5") ones => _,
            );
        }
        #[cfg(all(target_arch = "x86_64", unix))]
        // SAFETY: as above.
        unsafe {
            use std::arch::x86_64::_mm_set1_epi8;
            let ones = _mm_set1_epi8(-1);
            asm!(
                "mov {stack}, rsp",
                stack = out(reg) stack,
                inout("rax") u64::MAX => _,
                inout("rcx") u64::MAX => _,
                inout("rdx") u64::MAX => _,
                inout("rsi") u64::MAX => _,
                inout("rdi") u64::MAX => _,
                inout("r8") u64::MAX => _,
                inout("r9") u64::MAX => _,
                inout("r10") u64::MAX => _,
                inout("r11") u64::MAX => _,
                inout("xmm0") ones => _,
                inout("xmm1") ones => _,
                inout("xmm2") ones => _,
                inout("xmm3") ones => _,
                inout("xmm4") ones => _,
                inout("xmm5") ones => _,
                inout("xmm6") ones => _,
                inout("xmm7") ones => _,
                inout("xmm8") ones => _,
                inout("xmm9") ones => _,
                inout("xmm10") ones => _,
                inout("xmm11") ones => _,
                inout("xmm12") ones => _,
                inout("xmm13") ones => _,
                inout("xmm14") ones => _,
                inout("xmm15") ones => _,
            );
        }
        #[cfg(target_arch = "aarch64")]
        // SAFETY: as above.
        unsafe {
            use std::arch::aarch64::vdupq_n_u64;
            let ones = vdupq_n_u64(u64::MAX);
            asm!(
                "mov {stack}, sp",
                stack = out(reg) stack,
                inout("x0") u64::MAX => _,
                inout("x1") u64::MAX => _,
                inout("x2") u64::MAX => _,
                inout("x3") u64::MAX => _,
                inout("x4") u64::MAX => _,
                inout("x5") u64::MAX => _,
                inout("x6") u64::MAX => _,
                inout("x7") u64::MAX => _,
                inout("x8") u64::MAX => _,
                inout("x9") u64::MAX => _,
                inout("x10") u64::MAX => _,
                inout("x11") u64::MAX => _,
                inout("x12") u64::MAX => _,
                inout("x13") u64::MAX => _,
                inout("x14") u64::MAX => _,
                inout("x15") u64::MAX => _,
                inout("x16") u64::MAX => _,
                inout("x17") u64::MAX => _,
                inout("v0") ones => _,
                inout("v1") ones => _,
                inout("v2") ones => _,
                inout("v3") ones => _,
                inout("v4") ones => _,
                inout("v5") ones => _,
                inout("v6") ones => _,
                inout("v7") ones => _,
                inout("v16") ones => _,
                inout("v17") ones => _,
                inout("v18") ones => _,
                inout("v19") ones => _,
                inout("v20") ones => _,
                inout("v21") ones => _,
                inout("v22") ones => _,
                inout("v23") ones => _,
                inout("v24") ones => _,
                inout("v25") ones => _,
                inout("v26") ones => _,
                inout("v27") ones => _,
                inout("v28") ones => _,
                inout("v29") ones => _,
                inout("v30") ones => _,
                inout("v31") ones => _,
            );
        }
        SKEWED.set(SKEWED.get().max(stack % 16));
    }

    thread_local! {
        /// The stack that the tracing handler found itself on.
        static TRACE: Cell<String> = const { Cell::new(String::new()) };
    }

    /// A handler that walks the stack that it is on, as a panic in a hook does when
    /// backtraces are on.
    extern "C" fn trace(_: usize) {
        TRACE.set(std::backtrace::Backtrace::force_capture().to_string());
    }

    stub!(
        /// A stub of a function that is entered, with the handler above.
        entered => overwrite, enter
    );
    stub!(
        /// A stub of a function that is entered, with the handler that walks the stack.
        traced => trace, enter
    );
    stub!(
        /// A stub of a function that is left, with the handler above.
        left => overwrite, leave
    );

    #[test]
    fn a_stub_hands_over_the_value_and_puts_every_register_back() {
        let stubs: [(unsafe extern "system" fn(sys::FunctionIDOrClientID), bool); 2] =
            [(entered, true), (left, false)];
        let mut expected = Vec::new();
        for (index, (stub, entered)) in stubs.into_iter().enumerate() {
            for &skew in SKEWS {
                let id = 0x00c0_ffee_0000 + index * 16 + skew as usize;
                let before = Registers::numbered().with_value(id as u64, entered);
                // SAFETY: the function is a stub of this module.
                let after = unsafe { call(stub as *const (), skew, before) };
                assert_eq!(after, before, "entered: {entered}, skew: {skew}");
                expected.push(id);
            }
        }
        // The handler was called each time, with the value and an aligned stack.
        assert_eq!(GIVEN.take(), expected);
        assert_eq!(SKEWED.get(), 0);
    }

    /// The unwind information of a stub describes its frame: a walk of the stack from
    /// the handler passes the stub and reaches the function that called it, at either
    /// alignment of the stack.
    #[test]
    fn a_walk_of_the_stack_from_a_handler_passes_the_stub() {
        for &skew in SKEWS {
            // SAFETY: the function is a stub of this module.
            let after = unsafe { call(traced as *const (), skew, Registers::numbered()) };
            assert_eq!(after, Registers::numbered(), "skew: {skew}");
            let trace = TRACE.take();
            assert!(
                trace.contains("a_walk_of_the_stack_from_a_handler_passes_the_stub"),
                "skew: {skew}, the walk ended early:\n{trace}"
            );
        }
    }

    /// The harness sees a function that keeps no more than the calling convention
    /// asks of it, so a stub that saved nothing would not pass.
    #[test]
    fn the_handler_alone_loses_the_registers() {
        let before = Registers::numbered();
        // SAFETY: the handler keeps the registers of the calling convention.
        let after = unsafe { call(overwrite as *const (), 0, before) };
        assert!(
            after.integers[..VOLATILE]
                .iter()
                .zip(before.integers)
                .all(|(after, before)| *after != before),
            "{after:x?}"
        );
        assert_eq!(after.integers[VOLATILE..], before.integers[VOLATILE..]);
        assert!(
            after
                .vectors
                .iter()
                .zip(before.vectors)
                .all(|(after, before)| after[0] != before[0] && after[1] != before[1]),
            "{after:x?}"
        );
        GIVEN.take();
    }
}
