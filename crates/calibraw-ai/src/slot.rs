//! The loaded model sessions, one unit of models at a time (`LoadUnit`), and
//! which features may keep theirs loaded between jobs.

use crate::placement::{
    ai_acceleration_enabled, create_session_with_fallback, provider_generation, FallbackSession,
    GpuJobRecord, SessionOptions,
};
use crate::registry::{AiFeature, AiModel};
use crate::run_times;
use anyhow::Result;
use std::{
    ops::{Deref, DerefMut},
    path::Path,
    sync::{
        atomic::{AtomicU8, Ordering},
        Mutex, MutexGuard, OnceLock, TryLockError,
    },
    time::Instant,
};

/// Features whose models may stay loaded between jobs, typically those whose
/// tools are on screen, while a GPU model also leaves the editor room
/// (`FallbackSession::may_stay_loaded`). It only governs memory: a running
/// job always finishes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AiFeatureSet(u8);

impl AiFeatureSet {
    pub const EMPTY: Self = Self(0);

    #[must_use]
    pub const fn with(self, feature: AiFeature) -> Self {
        Self(self.0 | Self::bit(feature))
    }

    pub const fn contains(self, feature: AiFeature) -> bool {
        self.0 & Self::bit(feature) != 0
    }

    const fn bit(feature: AiFeature) -> u8 {
        1 << feature as u8
    }
}

impl FromIterator<AiFeature> for AiFeatureSet {
    fn from_iter<I: IntoIterator<Item = AiFeature>>(features: I) -> Self {
        features.into_iter().fold(Self::EMPTY, Self::with)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ModelRetention {
    /// Stays loaded after a job while the model's feature is warm.
    WhileWarm,
    /// Unloads as soon as its job releases the session.
    OneShot,
}

/// The models the slot holds together: they load beside each other and
/// unload as one. SAM's encoder and decoder are one unit: an object job runs
/// the encoder for each new crop and the decoder after it, so held apart
/// they would unload and load each other on every crop; where leases are
/// one-shot, the job keeps one for its CPU sessions (`SamSessions`). FLUX's
/// three models are one unit so that a Remove job with GPU room for all of
/// them keeps them loaded through its passes
/// ([`ModelSessionGuard::switch_to`]); its leases are otherwise one-shot, so
/// each model still loads alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LoadUnit {
    Model(AiModel),
    Sam,
    SamHq,
    Flux,
}

impl LoadUnit {
    const fn of(model: AiModel) -> Self {
        match model {
            AiModel::SamEncoder | AiModel::SamDecoder => Self::Sam,
            AiModel::SamHqEncoder | AiModel::SamHqDecoder => Self::SamHq,
            AiModel::FluxEncoder | AiModel::FluxTransformer | AiModel::FluxDecoder => Self::Flux,
            _ => Self::Model(model),
        }
    }
}

struct LoadedModel<S> {
    model: AiModel,
    session: S,
}

/// The loaded sessions of one `LoadUnit`, at most one per model.
struct ActiveUnit<S> {
    unit: LoadUnit,
    /// The retention its last lease asked for; it applies to the whole unit.
    retention: ModelRetention,
    provider_generation: u64,
    acceleration_enabled: bool,
    models: Vec<LoadedModel<S>>,
}

impl<S> ActiveUnit<S> {
    fn session(&self, model: AiModel) -> Option<&S> {
        self.models
            .iter()
            .find(|loaded| loaded.model == model)
            .map(|loaded| &loaded.session)
    }

    fn session_mut(&mut self, model: AiModel) -> Option<&mut S> {
        self.models
            .iter_mut()
            .find(|loaded| loaded.model == model)
            .map(|loaded| &mut loaded.session)
    }

    fn model_ids(&self) -> Vec<AiModel> {
        self.models.iter().map(|loaded| loaded.model).collect()
    }
}

struct RuntimeSlot<S> {
    active: Option<ActiveUnit<S>>,
}

impl<S> Default for RuntimeSlot<S> {
    fn default() -> Self {
        Self { active: None }
    }
}

impl<S> RuntimeSlot<S> {
    /// The loaded session of `model`, or a new one from `create`. A loaded
    /// session is reused while the providers are unchanged and `reusable`
    /// accepts it. A model of another unit unloads the loaded unit first; a
    /// model of the loaded unit loads beside the sessions already there.
    fn ensure_model<E>(
        &mut self,
        model: AiModel,
        retention: ModelRetention,
        provider_generation: u64,
        acceleration_enabled: bool,
        reusable: impl FnOnce(&S) -> bool,
        create: impl FnOnce() -> std::result::Result<S, E>,
    ) -> std::result::Result<&mut S, E> {
        let unit = LoadUnit::of(model);
        let other_unit = self.active.as_ref().is_some_and(|active| {
            active.unit != unit
                || active.provider_generation != provider_generation
                || active.acceleration_enabled != acceleration_enabled
        });
        if other_unit {
            self.unload("unloading cached AI model session");
        }
        let active = self.active.get_or_insert_with(|| ActiveUnit {
            unit,
            retention,
            provider_generation,
            acceleration_enabled,
            models: Vec::new(),
        });
        active.retention = retention;
        let loaded = active
            .models
            .iter()
            .position(|loaded| loaded.model == model);
        let index = match loaded {
            Some(index) if reusable(&active.models[index].session) => Ok(index),
            stale => {
                if let Some(index) = stale {
                    let stale = active.models.swap_remove(index);
                    log::info!("unloading cached AI model session: {:?}", stale.model);
                    drop(stale);
                }
                create().map(|session| {
                    log::info!("loaded AI model session: {model:?}");
                    active.models.push(LoadedModel { model, session });
                    active.models.len() - 1
                })
            }
        };
        let index = match index {
            Ok(index) => index,
            Err(error) => {
                if self
                    .active
                    .as_ref()
                    .is_some_and(|active| active.models.is_empty())
                {
                    self.active = None;
                }
                return Err(error);
            }
        };
        Ok(&mut self
            .active
            .as_mut()
            .expect("the AI model unit was just loaded")
            .models[index]
            .session)
    }

    fn reconcile(
        &mut self,
        warm: AiFeatureSet,
        provider_generation: u64,
        acceleration_enabled: bool,
    ) {
        let retain = self.active.as_ref().is_some_and(|active| {
            active.provider_generation == provider_generation
                && active.acceleration_enabled == acceleration_enabled
                && active.retention == ModelRetention::WhileWarm
                && active
                    .models
                    .iter()
                    .all(|loaded| warm.contains(loaded.model.spec().feature))
        });
        if !retain {
            self.unload("unloading AI model session");
        }
    }

    /// Unloads the loaded unit, logging each of its models with `message`.
    fn unload(&mut self, message: &str) {
        if let Some(active) = self.active.take() {
            for model in active.model_ids() {
                log::info!("{message}: {model:?}");
            }
            drop(active);
            calibraw_core::system_memory::release_free_heap();
        }
    }

    /// Unloads the loaded unit if `unload` says so of any of its sessions,
    /// returning its models.
    fn unload_if(&mut self, mut unload: impl FnMut(&S) -> bool) -> Option<Vec<AiModel>> {
        let active = self
            .active
            .take_if(|active| active.models.iter().any(|loaded| unload(&loaded.session)))?;
        let models = active.model_ids();
        drop(active);
        calibraw_core::system_memory::release_free_heap();
        Some(models)
    }
}

fn runtime() -> &'static Mutex<RuntimeSlot<FallbackSession>> {
    static RUNTIME: OnceLock<Mutex<RuntimeSlot<FallbackSession>>> = OnceLock::new();
    RUNTIME.get_or_init(|| Mutex::new(RuntimeSlot::default()))
}

static WARM_FEATURES: AtomicU8 = AtomicU8::new(0);

fn warm_features() -> AiFeatureSet {
    AiFeatureSet(WARM_FEATURES.load(Ordering::Acquire))
}

fn lock_runtime() -> MutexGuard<'static, RuntimeSlot<FallbackSession>> {
    runtime()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn try_reconcile<S>(
    runtime: &Mutex<RuntimeSlot<S>>,
    warm: AiFeatureSet,
    provider_generation: u64,
    acceleration_enabled: bool,
) -> bool {
    match runtime.try_lock() {
        Ok(mut slot) => {
            slot.reconcile(warm, provider_generation, acceleration_enabled);
            true
        }
        Err(TryLockError::Poisoned(error)) => {
            let mut slot = error.into_inner();
            slot.reconcile(warm, provider_generation, acceleration_enabled);
            true
        }
        Err(TryLockError::WouldBlock) => false,
    }
}

/// Declares which features may keep their model loaded between jobs. Models
/// of other features unload now, or once their running job releases them.
pub fn set_warm_ai_features(features: AiFeatureSet) {
    WARM_FEATURES.store(features.0, Ordering::Release);
    unload_cold_session();
}

/// Unloads the loaded session unless it may stay warm with the current warm
/// features and providers, or leaves that to its running job's release.
pub(crate) fn unload_cold_session() {
    let _ = try_reconcile(
        runtime(),
        warm_features(),
        provider_generation(),
        ai_acceleration_enabled(),
    );
}

/// Unloads the loaded session if it runs on a GPU and no job holds it, so its
/// GPU memory returns after the editor ran out. A held session is left to its
/// job; the next job of an unloaded model places it again.
pub fn release_idle_gpu_session() {
    let mut slot = match runtime().try_lock() {
        Ok(slot) => slot,
        Err(TryLockError::Poisoned(error)) => error.into_inner(),
        Err(TryLockError::WouldBlock) => return,
    };
    if let Some(models) = slot.unload_if(FallbackSession::on_gpu) {
        log::info!("unloaded idle AI model sessions {models:?} to free GPU memory");
    }
}

pub(crate) struct ModelSessionGuard {
    runtime: Option<MutexGuard<'static, RuntimeSlot<FallbackSession>>>,
    /// The model whose session the lease runs.
    model: AiModel,
    /// Marks the lease as GPU work until it ends; see `placement::job_record`.
    gpu_job: Option<GpuJobRecord>,
}

impl Deref for ModelSessionGuard {
    type Target = FallbackSession;

    fn deref(&self) -> &Self::Target {
        self.runtime
            .as_ref()
            .expect("AI model session lease was already released")
            .active
            .as_ref()
            .and_then(|active| active.session(self.model))
            .expect("AI model session lease has no active session")
    }
}

impl DerefMut for ModelSessionGuard {
    fn deref_mut(&mut self) -> &mut Self::Target {
        let model = self.model;
        self.runtime
            .as_mut()
            .expect("AI model session lease was already released")
            .active
            .as_mut()
            .and_then(|active| active.session_mut(model))
            .expect("AI model session lease has no active session")
    }
}

impl Drop for ModelSessionGuard {
    fn drop(&mut self) {
        let Some(mut guard) = self.runtime.take() else {
            return;
        };
        guard.reconcile(
            warm_features(),
            provider_generation(),
            ai_acceleration_enabled(),
        );
        // A warm GPU session holds its peak; its unit stays only while the
        // GPU keeps room for the editor beside it.
        if let Some(models) = guard.unload_if(|session| !session.may_stay_loaded()) {
            log::info!("unloaded AI model sessions {models:?} after their job to free GPU memory");
        }
        // End the record while the lease is held: once it is released, the
        // next lease may begin its own record, which this one must not clear.
        drop(self.gpu_job.take());
        drop(guard);

        let _ = try_reconcile(
            runtime(),
            warm_features(),
            provider_generation(),
            ai_acceleration_enabled(),
        );
    }
}

impl ModelSessionGuard {
    /// Points the lease at `model`, loading its session beside the sessions
    /// of the unit the lease holds, or reusing a loaded one. The lease keeps
    /// the slot locked, so every session it loads stays loaded until it ends.
    /// A model of another unit unloads the held unit first. After an error,
    /// drop the lease rather than run it.
    pub(crate) fn switch_to(
        &mut self,
        model: AiModel,
        source: impl AsRef<Path>,
        options: SessionOptions,
        retention: ModelRetention,
    ) -> Result<()> {
        // End the previous session's record before the next one begins.
        drop(self.gpu_job.take());
        let runtime = self
            .runtime
            .as_mut()
            .expect("AI model session lease was already released");
        self.gpu_job = ensure_session(runtime, model, source, options, retention)?.record_gpu_job();
        self.model = model;
        Ok(())
    }
}

/// The session of `model` in `runtime`, loaded if it is not.
fn ensure_session(
    runtime: &mut RuntimeSlot<FallbackSession>,
    model: AiModel,
    source: impl AsRef<Path>,
    options: SessionOptions,
    retention: ModelRetention,
) -> Result<&mut FallbackSession> {
    runtime.ensure_model(
        model,
        retention,
        provider_generation(),
        ai_acceleration_enabled(),
        // A session on the CPU for lack of GPU memory moves to the GPU once
        // the GPU has room.
        |session| !session.gpu_now_fits(),
        // Loading counts toward the job's time on this device: a job of
        // several models outside one unit loads them again each time.
        || {
            let started = Instant::now();
            let session = create_session_with_fallback(model, source, options)?;
            run_times::note_run(model, session.run_device(), started.elapsed());
            anyhow::Ok(session)
        },
    )
}

pub(crate) fn acquire_model_session(
    model: AiModel,
    source: impl AsRef<Path>,
    options: SessionOptions,
    retention: ModelRetention,
) -> Result<ModelSessionGuard> {
    let mut runtime = lock_runtime();
    let gpu_job = ensure_session(&mut runtime, model, source, options, retention)?.record_gpu_job();
    Ok(ModelSessionGuard {
        runtime: Some(runtime),
        model,
        gpu_job,
    })
}

pub(crate) fn with_model_session<T>(
    model: AiModel,
    source: impl AsRef<Path>,
    options: SessionOptions,
    retention: ModelRetention,
    run: impl FnOnce(&mut FallbackSession) -> Result<T>,
) -> Result<T> {
    let mut session = acquire_model_session(model, source, options, retention)?;
    run(&mut session)
}
