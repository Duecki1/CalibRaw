//! Compiling the programs a render needs before it encodes them.
//!
//! A pass compiles its program the first time it is encoded
//! (`ComputeProgram::get`), on whichever thread encodes, one program after
//! another. A pipeline's construction first encodes its stages into a
//! collecting `WorkEncoder`, which encodes nothing and notes the program each
//! pass would use ([`ProgramDemand`]), then compiles the missing ones side by
//! side ([`compile_demands`]). Pipeline creation is thread-safe in Vulkan and
//! Metal, and nearly all of a compile is the driver's compiler, so a few
//! threads cut the wait to about the longest compile. Direct3D 12, GL, Android
//! and iOS, and the compile probe's `serial` option keep one thread
//! (`compile_threads`); `compile_compute_pipeline` serializes the driver
//! calls of other threads where the backend's compiler is not thread-safe.
//!
//! [`RawGpuProgramTemplate::compile_programs`](super::RawGpuProgramTemplate::compile_programs)
//! compiles programs no edit has asked for yet, one at a time on a background
//! thread ([`compile_in_order`]).

use super::effect_programs::{EffectProgramNeed, EffectSet, Readiness};
use super::ComputeProgram;
use crate::gpu_errors::GpuErrorScopes;
use anyhow::{anyhow, Result};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// A program a render compiles before it encodes, if it is missing.
pub(super) struct ProgramDemand {
    program: Arc<ComputeProgram>,
    kind: DemandKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DemandKind {
    /// The program itself: for a program that dispatches effects the one
    /// with every effect, for the Bayer demosaic finish its variant 0.
    Base,
    /// A Bayer demosaic finish variant other than 0 (`demosaic_variant`).
    DemosaicVariant(usize),
    /// The program for an effect set (`effect_programs`).
    Effects(EffectSet),
}

impl ProgramDemand {
    pub(super) fn base(program: &Arc<ComputeProgram>) -> Self {
        Self {
            program: Arc::clone(program),
            kind: DemandKind::Base,
        }
    }

    /// Demosaic variant `variant` of `program`, or the program itself for
    /// one other than the Bayer demosaic finish (`for_demosaic_params`).
    pub(super) fn demosaic(program: &Arc<ComputeProgram>, variant: usize) -> Self {
        let kind = if program.is_bayer_demosaic() && variant != 0 {
            DemandKind::DemosaicVariant(variant)
        } else {
            DemandKind::Base
        };
        Self {
            program: Arc::clone(program),
            kind,
        }
    }

    /// What encoding `program` for an edit whose active effects are `set`
    /// compiles first, with `readiness` (`RawGpuPipeline::effect_program`):
    /// `None` when that is nothing.
    pub(super) fn effects(
        program: &Arc<ComputeProgram>,
        set: EffectSet,
        readiness: Readiness,
    ) -> Option<Self> {
        let Some(effects) = &program.effects else {
            return Some(Self::base(program));
        };
        match effects.need(set, readiness) {
            EffectProgramNeed::Generic => Some(Self::base(program)),
            EffectProgramNeed::Set(key) => Some(Self {
                program: Arc::clone(program),
                kind: DemandKind::Effects(key),
            }),
            EffectProgramNeed::Ready => None,
        }
    }

    pub(super) fn is_compiled(&self) -> bool {
        match self.kind {
            DemandKind::Base => self.program.compiled.get().is_some(),
            DemandKind::DemosaicVariant(variant) => {
                self.program.demosaic_variants[variant - 1].get().is_some()
            }
            // A set whose program failed renders with every effect, which the
            // render then compiles; this demand is done either way.
            DemandKind::Effects(set) => self.program.effects.as_ref().is_none_or(|effects| {
                !matches!(
                    effects.need(set, Readiness::Wait),
                    EffectProgramNeed::Set(_)
                )
            }),
        }
    }

    fn compile(&self) {
        match self.kind {
            DemandKind::Base => {
                self.program.get();
            }
            DemandKind::DemosaicVariant(variant) => {
                self.program.demosaic_variant(variant);
            }
            DemandKind::Effects(set) => {
                if let Some(effects) = &self.program.effects {
                    effects.program(set, Readiness::Wait);
                }
            }
        }
    }

    fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.program, &other.program) && self.kind == other.kind
    }
}

/// The demands among `demands` that are not compiled, each once.
fn missing(demands: Vec<ProgramDemand>) -> Vec<ProgramDemand> {
    let mut missing: Vec<ProgramDemand> = Vec::new();
    for demand in demands {
        if !demand.is_compiled() && !missing.iter().any(|kept| kept.same(&demand)) {
            missing.push(demand);
        }
    }
    missing
}

/// Compiles the missing programs among `demands`, the calling thread and up to
/// two more side by side, and returns once all are compiled. A failure is
/// reported as the calling thread's own compile would be: the calling thread
/// compiles within its caller's error scopes, and each other thread holds
/// its own, whose first error is returned (error scopes belong to a thread).
pub(super) fn compile_demands(device: &wgpu::Device, demands: Vec<ProgramDemand>) -> Result<()> {
    let missing = missing(demands);
    let threads = compile_threads(device).min(missing.len());
    if threads <= 1 {
        missing.iter().for_each(ProgramDemand::compile);
        return Ok(());
    }
    let next = AtomicUsize::new(0);
    let compile_next = || {
        while let Some(demand) = missing.get(next.fetch_add(1, Ordering::Relaxed)) {
            demand.compile();
        }
    };
    std::thread::scope(|scope| {
        let mut helpers = Vec::with_capacity(threads - 1);
        for index in 1..threads {
            let spawned = std::thread::Builder::new()
                .name(format!("calibraw-program-compile-{index}"))
                .spawn_scoped(scope, || {
                    let scopes = GpuErrorScopes::push(device);
                    compile_next();
                    scopes.finish("compile GPU programs")
                });
            match spawned {
                Ok(helper) => helpers.push(helper),
                Err(error) => {
                    // The threads already running and this one compile the rest.
                    log::warn!("could not start a GPU program compile thread: {error}");
                    break;
                }
            }
        }
        compile_next();
        let mut result = Ok(());
        for helper in helpers {
            let outcome = helper
                .join()
                .unwrap_or_else(|_| Err(anyhow!("a GPU program compile thread panicked")));
            if result.is_ok() {
                result = outcome;
            }
        }
        result
    })
}

/// Compiles the missing programs among `demands` one at a time on the calling
/// thread, each within its own error scopes. A program that fails is logged
/// and left as the driver returned it, as a render's own compile would leave
/// it; the rest still compile. Returns how many compiled.
pub(super) fn compile_in_order(
    device: &wgpu::Device,
    demands: Vec<ProgramDemand>,
    cancelled: &dyn Fn() -> bool,
) -> usize {
    let mut compiled = 0;
    for demand in missing(demands) {
        if cancelled() {
            break;
        }
        // Another thread may have compiled it since.
        if demand.is_compiled() {
            continue;
        }
        let scopes = GpuErrorScopes::push(device);
        demand.compile();
        match scopes.finish("compile a GPU program ahead") {
            Ok(()) => compiled += 1,
            Err(error) => log::error!(
                "GPU program {} could not be compiled ahead: {error:#}",
                demand.program.entry
            ),
        }
    }
    compiled
}

/// How many threads [`compile_demands`] uses: half the cores, at most three.
/// A graph's compiles are uneven (one often takes most of the wait), each
/// holds a driver compiler's memory, and the decode and the UI keep the other
/// cores.
///
/// One under the compile probe's `serial` option, on a backend that compiles
/// one program at a time (`backend_compiles_concurrently`), and on Android
/// and iOS: their drivers' behaviour under parallel compiles has not been
/// measured, and each compile holds a driver compiler's memory beside the
/// open's on a device with little of it.
fn compile_threads(device: &wgpu::Device) -> usize {
    if cfg!(any(target_os = "android", target_os = "ios"))
        || super::diagnostics::compile_probe().serial
        || !super::resources::backend_compiles_concurrently(device.adapter_info().backend)
    {
        return 1;
    }
    std::thread::available_parallelism().map_or(1, |cores| (cores.get() / 2).clamp(1, 3))
}
