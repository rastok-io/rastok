//! M0.5 spike, volet A: the Rastok kernel on an emulated Cortex-M33
//! (QEMU mps2-an505). Boots from the sealed plan package, runs the echo
//! graph's transactions, and reports: package-open cost, per-transaction
//! cost, blake3 id cost (all in calibrated instruction counts), and
//! the heap watermark. Timing is a PROXY under `-icount` — the
//! verdict note states the caveats.

#![no_std]
#![no_main]

extern crate alloc;

use rastok_core::node;
use alloc::string::String;
use core::mem::MaybeUninit;

use cortex_m::peripheral::syst::SystClkSource;
use cortex_m_rt::entry;
use cortex_m_semihosting::{debug, hprintln};
use embedded_alloc::LlffHeap as Heap;
use panic_semihosting as _;

use rastok_core::connector::exchange::EnvelopeDraft;
use rastok_core::connector::exchange::IngressProposal;
use rastok_core::connector::exchange::IngressProvenance;
use rastok_core::connector::exchange::IngressSequence;
use rastok_core::envelope::{Data, Id, Namespace, Value};
use rastok_core::journal;
use rastok_core::journal::{MemJournal, Record};
use rastok_core::node::{Path, Port, Trigger};
use rastok_core::plan::GraphVersion;
use rastok_core::runtime::execution::Execution;

#[cfg(feature = "retry-qualification")]
mod retry;
#[cfg(feature = "node-layout-probe")]
mod node_layout;
#[cfg(feature = "stack-qualification")]
mod stack;

/// The allocator, wrapped to record a true high-water mark: the
/// peak is updated inside every successful allocation, so no
/// transient allocation can slip between two samples.
struct WatermarkHeap {
    inner: Heap,
    peak: core::sync::atomic::AtomicUsize,
}

// SAFETY: delegates allocation to the inner heap unchanged; the
// wrapper only observes `used()` after a successful alloc. Single
// core, no interrupts allocating — the critical-section feature of
// the inner heap covers the superloop.
unsafe impl core::alloc::GlobalAlloc for WatermarkHeap {
    unsafe fn alloc(&self, layout: core::alloc::Layout) -> *mut u8 {
        let ptr = unsafe { core::alloc::GlobalAlloc::alloc(&self.inner, layout) };
        if !ptr.is_null() {
            self.peak
                .fetch_max(self.inner.used(), core::sync::atomic::Ordering::Relaxed);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: core::alloc::Layout) {
        unsafe { core::alloc::GlobalAlloc::dealloc(&self.inner, ptr, layout) }
    }
}

#[global_allocator]
static HEAP: WatermarkHeap = WatermarkHeap {
    inner: Heap::empty(),
    peak: core::sync::atomic::AtomicUsize::new(0),
};

const HEAP_SIZE: usize = 256 * 1024;
/// Qualification bounds the measured peak, not the allocator's larger arena.
const HEAP_GATE_BYTES: usize = 128 * 1024;
static mut HEAP_MEM: [MaybeUninit<u8>; HEAP_SIZE] = [MaybeUninit::uninit(); HEAP_SIZE];

/// The sealed plan of examples/echo.rkg, produced by the compiler on
/// the host — the embedded entry point is the package, never source.
static ECHO_PACKAGE: &[u8] = include_bytes!(env!("RASTOK_SPIKE_PACKAGE"));

struct Ticks {
    syst: cortex_m::peripheral::SYST,
}

impl Ticks {
    fn new(mut syst: cortex_m::peripheral::SYST) -> Self {
        syst.set_clock_source(SystClkSource::Core);
        syst.set_reload(0x00FF_FFFF);
        syst.clear_current();
        syst.enable_counter();
        Self { syst }
    }

    /// Down-counting tick delta across `f`, single-wrap tolerant.
    fn measure<R>(&mut self, f: impl FnOnce() -> R) -> (u64, R) {
        self.syst.clear_current();
        let start = cortex_m::peripheral::SYST::get_current();
        let out = f();
        let end = cortex_m::peripheral::SYST::get_current();
        let delta = if end <= start {
            u64::from(start - end)
        } else {
            u64::from(start) + u64::from(0x00FF_FFFF - end)
        };
        (delta, out)
    }
}

/// The calibration loop: two instructions per iteration — `subs` +
/// `bne` — BY CONSTRUCTION, written in inline assembly so no
/// optimization level can change the count (the first measurement's
/// Rust loop compiled to five instructions via `black_box`, and
/// every conversion ran ≈ 2.5× low). Verified against the
/// disassembly; the verdict note carries the repro command.
fn spin(n: u32) {
    // SAFETY: register-only arithmetic on a scratch copy of `n`;
    // no memory access, no stack use; the condition flags are
    // clobbered, which `asm!` assumes by default.
    unsafe {
        core::arch::asm!(
            "1:",
            "subs {count}, {count}, #1",
            "bne 1b",
            count = inout(reg) n => _,
            options(nomem, nostack),
        );
    }
}

fn submission(message: &str, marker: u8) -> IngressProposal {
    let mut ext = Namespace::new();
    let _ = marker;
    let _ = &mut ext;
    IngressProposal {
        provenance: IngressProvenance::single(Path::new(["pico"]).unwrap()),
        draft: EnvelopeDraft {
            port: rastok_core::node::Port::new("in").unwrap(),
            data: Data::materialized(Value::String(String::from(message))),
            ext,
        },
        sequence: IngressSequence::Next,
        session: None,
    }
}

#[entry]
fn main() -> ! {
    // SAFETY: called exactly once, before the first allocation, on a
    // single core; HEAP_MEM is exclusively owned by the allocator
    // from here on.
    unsafe {
        HEAP.inner.init(&raw mut HEAP_MEM as usize, HEAP_SIZE);
    }
    let peripherals = cortex_m::Peripherals::take().unwrap();
    let mut ticks = Ticks::new(peripherals.SYST);

    // Calibration: 1M iterations of the asm-exact 2-instruction loop.
    let (calib_ticks, ()) = ticks.measure(|| spin(1_000_000));
    hprintln!(
        "calib: {} ticks for 2000000 instructions (asm-exact)",
        calib_ticks
    );

    // 1. Open the sealed package.
    #[cfg(feature = "stack-qualification")]
    stack::paint();
    let (open_ticks, opened) = ticks.measure(|| rastok_core::plan::decode(ECHO_PACKAGE));
    let (plan, hash) = opened.expect("the package opens");
    #[cfg(feature = "stack-qualification")]
    stack::report("pkg_decode");
    hprintln!("pkg_decode: {} ticks", open_ticks);
    hprintln!("semantic_hash: {}", hash);
    hprintln!("heap_after_open: {} bytes", HEAP.inner.used());
    hprintln!(
        "heap_peak_after_open: {} bytes",
        HEAP.peak.load(core::sync::atomic::Ordering::Relaxed)
    );
    hprintln!(
        "record_layout: record {} / inbound {} / transaction {} / outbound {} bytes",
        core::mem::size_of::<Record>(),
        core::mem::size_of::<journal::IngressRecord>(),
        core::mem::size_of::<journal::TransactionRecord>(),
        core::mem::size_of::<journal::EgressRecord>()
    );

    #[cfg(feature = "stack-qualification")]
    stack::reader_boundaries();

    if cfg!(feature = "decode-only") {
        finish(0);
    }

    #[cfg(feature = "node-layout-probe")]
    node_layout::compare(plan.plan());

    #[cfg(feature = "retry-qualification")]
    if plan.nodes.iter().any(|owner| owner.retry_spec().is_some()) {
        #[cfg(feature = "stack-qualification")]
        stack::paint();
        let records = retry::run(&plan, hash);
        finish(records);
    }

    // 2. Boot and run: each round injects one envelope and measures exactly
    //    the relay's port transaction. R4 makes every selected owner emit a
    //    lazy lifecycle transaction; those turns are real work but are not a
    //    relay sample, so the journal actor/trigger identifies the measured
    //    turn instead of assuming that one `step` has one static role.
    #[cfg(feature = "stack-qualification")]
    stack::paint();
    let mut journal = MemJournal::new(GraphVersion(1));
    let mut execution = Execution::new(&plan, GraphVersion(1));
    let relay_owner = node::OwnerPath::new(["relay"]).expect("the measured owner path is valid");
    let relay_trigger = Trigger::Port(Port::new("in").expect("the measured port is valid"));
    let mut tx_ticks_total: u64 = 0;
    let mut tx_min = u64::MAX;
    let mut tx_max = 0u64;
    const ROUNDS: u32 = 32;
    for round in 0..ROUNDS {
        execution.accept_input(&mut journal, submission("salut", round as u8))
            .expect("the submission lands");
        loop {
            let (t, stepped) = ticks.measure(|| execution.step(&mut journal));
            assert!(stepped.expect("ready work executes"), "work was ready");
            let relay_fired = matches!(
                journal.records().last(),
                Some(Record::Transaction(transaction))
                    if transaction.owner_path == relay_owner
                        && transaction.trigger == relay_trigger
            );
            if relay_fired {
                tx_ticks_total += t;
                tx_min = tx_min.min(t);
                tx_max = tx_max.max(t);
                break;
            }
        }
    }
    hprintln!(
        "relay_tx over {} rounds: avg {} / min {} / max {} ticks",
        ROUNDS,
        tx_ticks_total / u64::from(ROUNDS),
        tx_min,
        tx_max
    );

    // 3. blake3 id derivation on a 64-byte frame, 1000 rounds.
    let frame = [0x5Au8; 64];
    let (id_ticks, last) = ticks.measure(|| {
        let mut last = Id::from_bytes([0; 16]);
        for _ in 0..1000 {
            last = Id::derive(rastok_core::envelope::IdKind::Emission, &[&frame]);
        }
        last
    });
    hprintln!("blake3_id x1000: {} ticks total (last: {})", id_ticks, last);
    let _ = journal::ids::delivery_id("bench.out>echo.in", last);

    finish(journal.records().len())
}

fn finish(records: usize) -> ! {
    #[cfg(all(feature = "stack-qualification", not(feature = "decode-only")))]
    stack::report("execution");
    let peak = HEAP.peak.load(core::sync::atomic::Ordering::Relaxed);
    hprintln!(
        "heap_watermark: {} bytes of {} (allocator-tracked peak)",
        peak,
        HEAP_SIZE
    );
    hprintln!("records: {}", records);
    if peak > HEAP_GATE_BYTES {
        hprintln!("SPIKE_HEAP_LIMIT: {} > {} bytes", peak, HEAP_GATE_BYTES);
        debug::exit(debug::EXIT_FAILURE);
        loop {}
    }
    hprintln!("SPIKE_OK");
    debug::exit(debug::EXIT_SUCCESS);
    loop {}
}
