use super::*;
use crate::i18n::tr;
use crate::ui::develop_viewport::SheetSize;

impl CalibRawApp {
    /// A desktop app with default settings and no GPU, for tests.
    #[cfg(test)]
    pub(crate) fn empty(ctx: &egui::Context) -> Self {
        Self::empty_on(
            ctx,
            crate::platform::fake::FakePlatform::new(PlatformCaps::DESKTOP),
        )
    }

    /// An app on `platform` with default settings and no GPU, for tests.
    #[cfg(test)]
    pub(crate) fn empty_on(ctx: &egui::Context, platform: Arc<dyn Platform>) -> Self {
        Self::from_performance_settings(
            ctx,
            None,
            crate::performance_settings::PerformanceSettings::default(),
            platform,
        )
    }

    pub(in crate::app) fn from_performance_settings(
        ctx: &egui::Context,
        performance_settings_path: Option<PathBuf>,
        performance: crate::performance_settings::PerformanceSettings,
        platform: Arc<dyn Platform>,
    ) -> Self {
        let caps = platform.caps();
        let xmp_review = if caps.xmp_reviews {
            crate::sidecar::xmp_review::XmpReviewSettings {
                sync: performance.xmp_review_sync,
                sidecar_name: performance.xmp_sidecar_name,
                label_names: performance.xmp_label_names.clone(),
            }
        } else {
            crate::sidecar::xmp_review::XmpReviewSettings::default()
        };
        crate::sidecar::xmp_review::set_xmp_review_settings(xmp_review.clone());
        let discord_presence = DiscordPresence::new(performance.discord_rich_presence);
        let last_library_folder = performance.last_library_folder.clone();
        let last_library_selected_folder = performance.last_library_selected_folder.clone();
        // Folder storage reads profiles from a folder on disk, found in the
        // standard locations when asked to; a media library uses the copy
        // it imported, prewarmed before this.
        let (camera_profile_folder, camera_profile_folder_label) = if caps.has_folders() {
            let mut camera_profile_folder = performance.camera_profile_folder.clone();
            let mut camera_profile_folder_label = performance.camera_profile_folder_label.clone();
            if performance.camera_profile_auto_detect
                && camera_profile_folder
                    .as_ref()
                    .is_none_or(|folder| !folder.is_dir())
            {
                camera_profile_folder = crate::platform::detected_camera_profile_folder();
                if let Some(folder) = &camera_profile_folder {
                    calibraw_core::diagnostics::record(format!(
                        "DCP profiles: auto-detected folder {}",
                        folder.display()
                    ));
                    camera_profile_folder_label =
                        Some(tr("DCP profiles (auto-detected)").to_owned());
                } else {
                    camera_profile_folder_label = None;
                }
            }
            prewarm_dcp_profile_folder(camera_profile_folder.clone());
            (camera_profile_folder, camera_profile_folder_label)
        } else {
            (
                performance.camera_profile_folder.clone(),
                performance.camera_profile_folder_label.clone(),
            )
        };
        let exposure = ExposureParams::scene_referred_default();
        let geometry = GeometryTransform::default();
        let masks = MaskStack::default();
        let lens_correction = LensCorrectionState::default();
        let edit_history = EditHistory::new(
            &exposure,
            geometry,
            &masks,
            &lens_correction,
            crate::app::edit_history::EditLooks::NONE,
        );
        let manual_runtime = if caps.configurable_ai_runtime {
            Self::load_onnx_runtime_selection(performance_settings_path.as_deref())
        } else {
            None
        };
        let library_preferences = crate::ui::library::LibraryPreferences {
            thumbnail_workers: performance.thumbnail_workers,
            automatic_thumbnail_workers: performance.thumbnail_workers_automatic,
            hdd_mode: crate::ui::library::HddMode::new(
                performance.hdd_mode_automatic,
                performance.hdd_mode,
            ),
            view: crate::ui::library::LibraryView {
                thumbnail_size: performance.library_thumbnail_size,
                square_thumbnails: performance.library_square_thumbnails,
                include_subfolders: performance.library_include_subfolders,
                focus_crops: performance.library_focus_crops,
            },
            sort_order: performance.library_sort_order,
            stack_raw_companions: performance.library_stack_raw_companions,
            pinned_folders: performance.pinned_library_folders,
        };
        let app = Self {
            develop: DevelopState {
                current_path: None,
                review: crate::sidecar::PhotoReview::default(),
                original_raw: None,
                loaded_raw: None,
                preview_raw: None,
                exposure,
                decoded_raws: DecodedRawCache::new(performance.raw_cache_files),
                neighbour_prefetch: Default::default(),
                selected_camera_profile: CameraProfileChoice::Automatic,
                look_lut: None,
                look_lut_table: None,
                camera_match: crate::pipeline::camera_look::CameraMatch::Off,
                custom_match: Default::default(),
                camera_preview: None,
                camera_match_requested: None,
                target_look: None,
                local_white_balance: None,
                target_local_white_balance: None,
                target_profile_color: None,
                profile_preview: Default::default(),
                geometry,
                geometry_revision: 0,
                lens_correction,
                target_exposure: exposure,
                lens_correction_dirty: false,
                hot_pixels_removed: false,
                hot_pixels_failed: None,
                running_load: None,
                load_slot: Default::default(),
                loading_label: None,
                loading_view: None,
                image_status: tr("Open a RAW, TIFF, JPEG or PNG photo to get started.").to_owned(),
                current_label: None,
            },
            preview: PreviewState {
                histogram: Default::default(),
                clipping: Default::default(),
                focus_overlay: Default::default(),
                gpu_pipeline: None,
                program_template: None,
                retired_textures: TextureRetirement::new(ctx.clone()),
                quality: performance.preview_quality,
                zoom: 1.0,
                center: [0.5, 0.5],
                visible_uv: PreviewUvRect::FULL,
                viewport_pixels: [1, 1],
                fitted_viewport_pixels: [1, 1],
                source_axes_swapped: false,
                motion_at: None,
                touch_navigation_active: false,
                space_pan_active: false,
                brush_adjust: Default::default(),
                native_zoom: None,
                pending_view: None,
                revision: 0,
                detail: None,
                navigation: None,
                detail_pending_stage: None,
                navigation_pending_stage: None,
                tone_statistics_moved: false,
                detail_urgent: false,
                detail_block: None,
                detail_failed: None,
                quality_dirty: false,
                full_resolution: FullResolutionState::new(
                    performance.preview_full_resolution
                        && PlatformCaps::CURRENT.full_resolution_preview(),
                ),
                interactive: InteractiveState::default(),
                shrink_oversized: false,
                fitted_rebuild: None,
                detail_rebuild: None,
                original_exposure: exposure,
                original_requested: false,
                original_toggled: false,
                original_rendered_state: None,
                original_hold: None,
                compare_original: OriginalPictures::default(),
                original_fade: OriginalFade::default(),
                pending_stage: None,
                draft_rendered: false,
                dispatch_gate: PreviewDispatchGate::default(),
                highlight_fit: HighlightModelFit::default(),
                lens_original_cache: None,
                lens_corrected_cache: None,
            },
            compare: CompareState::default(),
            develop_ui: DevelopUiState {
                histogram_open: performance.develop_histogram_open,
                histogram_overlay: performance.develop_histogram_overlay,
                tone_curve_overlay: crate::app::ToneCurveOverlay {
                    vertical: performance.tone_curve_overlay_vertical,
                    sidebar: performance.tone_curve_overlay_sidebar,
                },
                loading_thumbnail: DevelopLoadingThumbnailState::default(),
                filmstrip_open: performance.develop_filmstrip_open,
                filmstrip_centered: None,
                sidebar_open: true,
                info_open: false,
                side_panel_open: performance.develop_side_panel_open,
                side_panel_tab: performance.develop_side_panel_tab,
                crop_constraint_reference: None,
                crop_drag: None,
                crop_turn: None,
                crop_tool: CropTool::Crop,
                straighten_drag: None,
                perspective_guides: Vec::new(),
                guide_drag: None,
                area_picker: None,
                area_picker_drag: None,
                adjustment_section: AdjustmentSection::default(),
                reveal_lens_card: false,
                reveal_color_mixer_card: false,
                reveal_camera_match_card: false,
                manual_lens_dialog: None,
                mask_section: MaskSection::default(),
                effect_component: None,
                mask_effect_component: None,
                mask_effect_mask: None,
                effect_instances: Default::default(),
                effect_graphics: Default::default(),
                ai_update_prompt: false,
                edit_packages: Default::default(),
                tone_curve_tab: ToneCurveTab::default(),
                copied_tone_curve: None,
                color_grade_tab: ColorGradeTab::default(),
                hsl_mixer_color: HslMixerColor::default(),
                point_color: Default::default(),
                point_color_tab: false,
                mask_point_color: Default::default(),
                mask_point_color_tab: false,
                mask_point_color_mask: None,
                full_screen: None,
            },
            masks: MaskState {
                stack: masks,
                active_tool: None,
                brush_mode: BrushMode::Paint,
                subject_refinement_active: false,
                refine_tool: AreaTool::Brush,
                refine_pointer: AreaPointer::default(),
                refine_prompt_overlay: None,
                selected_refine_area: None,
                drag: None,
                last_brush_point: None,
                awaiting_draw: None,
                touch_gesture_backup: None,
                interaction_dirty_layer: None,
                interaction_last_upload: None,
                interaction_has_uncommitted_change: false,
                overlay_revision: 0,
                coverage: CoverageOverlay::default(),
                overlay_blink: None,
                thumbnail_revision: 0,
                thumbnail_group_textures: Vec::new(),
                thumbnail_component_mask: None,
                thumbnail_component_textures: Vec::new(),
                source_cache: None,
                source_capture: None,
                subject_cache: None,
                sky_cache: None,
                depth_cache: None,
                quality_changed: calibraw_ai::AiFeatureSet::EMPTY,
                dirty_layers: [false; MAX_LOCAL_MASKS],
                detail_dirty_layers: [false; MAX_LOCAL_MASKS],
                navigation_dirty_layers: [false; MAX_LOCAL_MASKS],
                reduced_dirty_layers: [false; MAX_LOCAL_MASKS],
            },
            ai: AiState {
                subject_mask_quality: performance.subject_mask_quality,
                people_mask_quality: performance.people_mask_quality,
                sky_mask_quality: performance.sky_mask_quality,
                object_mask_quality: performance.object_mask_quality,
                ai_denoise_quality: performance.ai_denoise_quality,
                ai_remove_quality: performance.ai_remove_quality,
                denoise_run: None,
                scene_depth_quality: performance.scene_depth_quality,
                gpu_acceleration: match caps.gpu_ai {
                    GpuAi::Setting => performance.ai_gpu_acceleration,
                    GpuAi::Experimental => performance.experimental_gpu_ai,
                    // Allowed, so that placement tells the runtime has no GPU
                    // build rather than a setting that does not exist.
                    GpuAi::Unavailable => true,
                },
                gpu_offered: true,
                update_needed: false,
                wanted: VecDeque::new(),
                update: None,
                needs_preview_memory: false,
                runtime_mode: performance.onnx_runtime_mode,
                manual_runtime,
                library_mask_refresh: None,
                consent: None,
                consent_answer: None,
                previous_models: calibraw_ai::AiFeatureSet::EMPTY,
                object_pending_target: None,
                objects_waiting: Vec::new(),
                object_cache: None,
                people: PeopleState::default(),
                denoise_resume_pending: false,
            },
            inpaint: InpaintState {
                tool: InpaintTool::Remove,
                brush_size: 0.055,
                brush_hardness: 0.5,
                brush_opacity: 1.0,
                source_mode: RetouchSourceMode::Auto,
                alignment: RetouchAlignment::None,
                source_point: None,
                source_pick_active: false,
                source_placement_press: false,
                aligned_offset: None,
                edits: Arc::new(RemoveEditState::default()),
                active_points: Vec::new(),
                last_brush_uv: None,
                area_tool: AreaTool::Brush,
                area_mode: BrushMode::Paint,
                draft: Area::default(),
                draft_revision: 0,
                area_pointer: AreaPointer::default(),
                draft_overlay: None,
                prompt_overlay: None,
                pending_remove: None,
                pending_brush: None,
                pending_retouch: None,
                pending_source_switch: None,
                latest_sources: None,
                job: None,
                cancellation: None,
                processing_progress: None,
                hovered_stroke: None,
                selected_strokes: ListSelection::default(),
                picking_strokes: false,
                stroke_opacity_edit_pending: false,
                ai_edit_mark: AiEditMarkCache::default(),
            },
            export: ExportState {
                format: performance.export_format,
                gpu_prewarm: None,
                program_warmup: ProgramWarmup::default(),
                settings: performance.export_output.apply_to(ExportSettings {
                    color_space: performance.export_color_space,
                    include_rating: performance.export_include_rating,
                    ..ExportSettings::default()
                }),
                settings_unsaved: false,
                task: None,
                batch: None,
                publishing: None,
                folder_request: None,
                saved_elsewhere: None,
                android_batch_load_pending: false,
                share_mime_type: None,
                edit_in: None,
                override_choice: ExportOverrideChoice::default(),
                watermark: WatermarkState::new(performance.export_watermark),
                frame: FrameState::new(performance.export_frame),
                carousel: CarouselState::new(performance.export_carousel),
                slide_publish: None,
                mask_destinations: None,
            },
            persistence: PersistenceState {
                history: edit_history,
                document_start: DocumentStart::Settled(crate::sidecar::SidecarStart::Keep),
                known_edits: crate::sidecar::KnownEdits::default(),
                snapshots: SnapshotState::default(),
                lens_restore_masks: None,
                sidecar_target: None,
                document_generation: 0,
                sidecar_saved_revision: None,
                sidecar_failed_revision: None,
                sidecar_pending: VecDeque::new(),
                sidecar_in_flight: None,
                writing_target: None,
                waiting_open: None,
                close_after_save: false,
                sidecar_receiver: None,
                sidecar_save_error_dialog: None,
                sidecar_recovery: None,
                review_xmp_unsaved: None,
                typed: false,
                sidecar_autosave_deadline: None,
                developed_thumbnail_check: None,
                developed_thumbnail_pending: None,
                developed_thumbnail_in_flight: None,
                developed_thumbnail_receiver: None,
            },
            usage: UsageState {
                app_persisted: Duration::from_millis(performance.app_usage_ms),
                app_started_at: Instant::now(),
                raw_accumulated: Duration::ZERO,
                raw_active_since: None,
            },
            presets: PresetState::load(
                performance_settings_path
                    .as_deref()
                    .and_then(crate::app::presets::preset_folder_for_settings),
            ),
            luts: LutState::open(
                performance_settings_path
                    .as_deref()
                    .map(crate::luts::lut_folder_for_settings),
            ),
            preferences: PreferencesState {
                interactive_preview_fallback: performance.interactive_preview_fallback,
                show_performance_stats: performance.show_performance_stats,
                image_relative_brush_size: performance.image_relative_brush_size,
                show_develop_navigation_labels: performance.show_develop_navigation_labels,
                portrait_transparency: performance.portrait_transparency,
                reduce_animation: performance.reduce_animation,
                mask_list_placement: performance.mask_list_placement,
                mask_list_collapsed: performance.mask_list_collapsed,
                mask_list_corner: performance.mask_list_corner,
                mask_overlay_tint: performance.mask_overlay_tint,
                close_other_cards: performance.close_other_cards,
                close_other_preset_groups: performance.close_other_preset_groups,
                always_show_thumbnail_details: performance.always_show_thumbnail_details,
                develop_card_order: performance.develop_card_order.clone(),
                shortcuts: performance.keyboard_shortcuts.clone(),
                automatic_lens_correction: AutomaticLensCorrection {
                    enabled: performance.automatic_lens_correction,
                    corrections: LensfunCorrections {
                        geometry: performance.automatic_lens_geometry,
                        vignetting: performance.automatic_lens_vignetting,
                    },
                },
                missing_lens_profile_prompt: performance.missing_lens_profile_prompt,
                edited_thumbnail_failure_dialog: performance.edited_thumbnail_failure_dialog,
                new_photo_preset: performance.new_photo_preset.clone(),
                preset_amount: PresetAmount::new(performance.preset_amount),
                preset_amount_unsaved: false,
                camera_match_new_photos: performance.camera_match_new_photos,
                export_name_template: performance.export_name_template.clone(),
                export_folder: crate::export_folders::ExportFolderSetting::new(
                    performance.export_folder.clone(),
                    performance.last_export_folder.clone(),
                ),
                export_location: performance.export_location,
                edit_replay_detail: performance.edit_replay_detail,
                edit_in: crate::edit_in::EditInSettings {
                    folder: performance.edit_in_folder.clone(),
                    format: performance.edit_in_format,
                    color_space: performance.edit_in_color_space,
                    editors: performance.edit_in_editors.clone(),
                },
                discord_rich_presence: performance.discord_rich_presence,
                xmp_review,
                graphics_backend: performance.graphics_backend,
                ui_design: performance.ui_design,
                ui_density: performance.ui_density,
                preview_backdrop: performance.preview_backdrop,
                ui_scale: performance.ui_scale,
                // Also drops the height an earlier version saved on Android.
                // migration: remove in v2.0.0. Listed in `calibraw_core`'s `migrations`.
                develop_sheet_size: if caps.is_mobile() {
                    SheetSize::Auto
                } else {
                    performance.develop_sheet_size
                },
                compare_layout: performance.compare_layout,
                compare_orientation: performance.compare_orientation,
                crop_overlay: performance.crop_overlay,
                crop_overlay_flip: performance.crop_overlay_flip,
                language: performance.language,
                onboarding_completed: performance.onboarding_completed,
                subject_mask_quality_chosen: performance.subject_mask_quality_chosen,
                people_mask_quality_chosen: performance.people_mask_quality_chosen,
                scene_depth_quality_chosen: performance.scene_depth_quality_chosen,
                object_mask_quality_chosen: performance.object_mask_quality_chosen,
                guide: GuidePreferences {
                    tutorials_enabled: performance.tutorials_enabled,
                    seen: performance.seen_tutorials.clone(),
                    popups_enabled: performance.feature_popups_enabled,
                },
                auto_check_updates: performance.auto_check_updates,
                github_update_check_allowed: performance.github_update_check_allowed,
                ignored_update_version: performance.ignored_update_version.clone(),
                adjustment_copy_settings: performance.adjustment_copy_settings,
                performance_settings_path,
                camera_profile_mode: performance.camera_profile_mode,
                camera_profile_folder,
                camera_profile_folder_label,
                lut_folder: performance.lut_folder.clone(),
                camera_profile_auto_detect: performance.camera_profile_auto_detect,
                last_camera_profile: performance.last_camera_profile.clone(),
            },
            ui: UiState {
                thumbnail_cache_size: None,
                thumbnail_cache_size_receiver: None,
                installed_editors: None,
                installed_editors_receiver: None,
                active_tab: AppTab::default(),
                tab_transition: crate::ui::tab_transition::TabTransition::default(),
                tab_before_settings: AppTab::default(),
                sidebar_tab: SidebarTab::default(),
                desktop_picker_receiver: None,
                focus_after_open_request: false,
                status: tr("Open a RAW, TIFF, JPEG or PNG photo to get started.").to_owned(),
                adaptive_preview_backdrop: crate::ui::theme::CANVAS_BACKDROP,
                notice: None,
                announcements: Default::default(),
                error_dialogs: ErrorDialogQueue::default(),
                unsupported_file_dialog: None,
                missing_lens_profile_prompt: None,
                runtime_restart_prompt: None,
                // Set below; the pending steps depend on the AI runtime state.
                setup: None,
                ai_qualities_preselected: false,
                guide: Default::default(),
                progress_tips: Default::default(),
                version_check: Default::default(),
                settings_page: caps.is_desktop().then_some(SettingsPage::General),
                settings_search: String::new(),
                shell: crate::ui::layout::Shell::current(caps, ctx),
                shortcut_recording: None,
                shortcut_feedback: None,
                settings_dialog: None,
                label_name_drafts: Default::default(),
                soft_keyboard: Default::default(),
                review_feedback: None,
                performance_stats: Default::default(),
                panel_widths: performance.panel_widths,
            },
            library: if caps.has_media_library() {
                LibraryState::new_android(
                    Arc::clone(&platform),
                    ctx,
                    library_preferences,
                    performance.last_android_library_root,
                    performance.last_android_library_folder,
                )
            } else {
                LibraryState::new_desktop(
                    Arc::clone(&platform),
                    library_preferences,
                    performance.library_folder_sidebar_open,
                )
            },
            discord_presence,
            gamepad: Default::default(),
            egui_ctx: ctx.clone(),
            task_service: TaskServiceState::default(),
            adjustment_job: None,
            foreground_operation: None,
            android: AndroidState {
                picker_pending: false,
                requested_photo: None,
                library_open: None,
                companion_publishes: Vec::new(),
                pending_android_library_reload: None,
                camera_profile_folder_importing_label: None,
                pending_android_profile_reload: None,
                photo_import: None,
            },
            platform,
        };
        let mut app = app;
        app.load_saved_watermark();
        app.load_imported_fonts();
        app.ui.setup = SetupFlow::open(&app);
        if caps.has_folders() {
            if let Some(folder) = last_library_folder.filter(|folder| folder.is_dir()) {
                app.library
                    .restore_folder(folder, last_library_selected_folder, ctx);
            }
        }
        app
    }

    /// Removes a file or folder an older version left in app data and nothing
    /// reads any more, on a background thread so start-up does not wait.
    ///
    /// migration: remove in v1.7.0, with the last of its callers. Listed in
    /// `calibraw_core`'s `migrations`.
    pub(in crate::app) fn remove_retired_app_data(path: PathBuf, description: &'static str) {
        let spawned = std::thread::Builder::new()
            .name("calibraw-retired-data-cleanup".to_owned())
            .spawn(move || {
                let removed = if path.is_dir() {
                    std::fs::remove_dir_all(&path)
                } else {
                    std::fs::remove_file(&path)
                };
                match removed {
                    Ok(()) => log::info!("removed {description} {}", path.display()),
                    Err(error) => log::warn!("could not remove {}: {error}", path.display()),
                }
            });
        if let Err(error) = spawned {
            log::warn!("could not start removing the {description}: {error}");
        }
    }

    /// The editor on `platform`, started from its saved settings.
    pub(crate) fn new(cc: &eframe::CreationContext<'_>, platform: Arc<dyn Platform>) -> Self {
        let caps = platform.caps();
        // First, so the device and GPU details that follow reach the file too.
        if let Some(directory) = platform
            .performance_settings_path()
            .ok()
            .flatten()
            .as_deref()
            .and_then(std::path::Path::parent)
        {
            // Android's entry already persists, with the system's record of the last exit.
            calibraw_core::diagnostics::persist_to(&directory.join("diagnostics"), None);
        }
        let mut editor_gpu = None;
        if let Some(render_state) = cc.wgpu_render_state.as_ref() {
            calibraw_gpu::install_uncaptured_gpu_error_handler(&render_state.device);
            calibraw_gpu::stage_timing::install(&render_state.device, &render_state.queue);
            // A lost device is recovered by restarting (`handle_gpu_device_loss`).
            if caps.can_restart {
                calibraw_gpu::install_gpu_device_lost_handler(&render_state.device);
            }
            editor_gpu = Some(calibraw_ai::GpuIdentity::new(&render_state.device));
        }
        let repaint = cc.egui_ctx.clone();
        platform.attach_ui(Box::new(move || repaint.request_repaint()));
        match platform.device_diagnostics() {
            Ok(Some(info)) => calibraw_core::diagnostics::set_device_info(info),
            Ok(None) => {}
            Err(error) => calibraw_core::diagnostics::record(error),
        }
        calibraw_core::diagnostics::record(if caps.is_mobile() {
            tr("CalibRaw Android UI initialized")
        } else {
            tr("CalibRaw desktop UI initialized")
        });
        let performance_settings_path = platform
            .performance_settings_path()
            .map_err(|error| log::warn!("{error}"))
            .ok()
            .flatten();
        let gpu_pipeline_cache_root = platform
            .gpu_pipeline_cache_dir()
            .map_err(|error| log::warn!("{error}"))
            .ok()
            .flatten();
        if std::env::var_os("CALIBRAW_LENSFUN_DB").is_none() {
            match platform.lensfun_database_dir() {
                Ok(Some(path)) => {
                    std::env::set_var("CALIBRAW_LENSFUN_DB", &path);
                    calibraw_core::diagnostics::record(format!(
                        "bundled Lensfun database materialized at {}",
                        path.display()
                    ));
                }
                Ok(None) => {}
                Err(error) => log::warn!("{error}"),
            }
        }
        // Before the app reads the ONNX Runtime selection or looks for models.
        let moved_ai_file_failures: Vec<String> = if caps.is_desktop() {
            [Self::move_onnx_runtime_selection(
                performance_settings_path.as_deref(),
            )]
            .into_iter()
            .flatten()
            .collect()
        } else {
            Vec::new()
        };
        let performance = crate::performance_settings::load(performance_settings_path.as_deref());
        // A media library uses imported copies of profile folders; drop the
        // ones no setting names any more.
        if caps.has_media_library() {
            if let Err(error) = platform
                .scavenge_camera_profile_mirrors(performance.camera_profile_folder.as_deref())
            {
                log::warn!("{error}");
            }
            prewarm_dcp_profile_folder(performance.camera_profile_folder.clone());
        }
        let mut app = Self::from_performance_settings(
            &cc.egui_ctx,
            performance_settings_path,
            performance,
            platform,
        );
        // Before `configure` lets sessions use the GPU. Also turns off a
        // setting saved by a version that offered GPU AI on this device.
        if caps.gpu_ai == GpuAi::Experimental && !calibraw_ai::gpu_ai_supported(editor_gpu.as_ref())
        {
            app.ai.gpu_offered = false;
            app.ai.gpu_acceleration = false;
        }
        app.open_lut_folder();
        if let Some(render_state) = cc.wgpu_render_state.as_ref() {
            let programs = Arc::new(crate::pipeline::GpuProgramPrewarm::on_demand(
                gpu_pipeline_cache_root,
            ));
            app.export.gpu_prewarm = Some(Arc::clone(&programs));
            app.library
                .set_saved_edits_gpu(crate::app::SavedEditsGpu::new(
                    render_state.device.clone(),
                    render_state.queue.clone(),
                    programs,
                ));
        }
        if let Err(error) = crate::i18n::set_active(app.preferences.language.resolve()) {
            app.report_error(ErrorKind::Settings, error.to_string());
        }
        crate::ui::theme::install(&cc.egui_ctx);
        app.apply_theme();
        crate::ui::theme::apply_scale(&cc.egui_ctx, app.preferences.ui_scale);
        if let Err(error) = app
            .platform
            .set_light_system_bars(!app.preferences.ui_design.is_dark())
        {
            log::warn!("{error}");
        }
        for failure in moved_ai_file_failures {
            app.report_error(ErrorKind::AiFilesNotMoved, failure);
        }
        app.remove_retired_depth_model();
        if let Some(folder) = app.platform.edit_in_cache_dir() {
            crate::app::edit_in::spawn_edit_in_cache_cleanup(folder);
        }
        let interrupted_gpu_ai = calibraw_ai::configure(calibraw_ai::AiConfig {
            acceleration: app.ai.gpu_acceleration,
            runtime: app.ai_runtime_source(),
            model_root: app.ai_model_root(),
            job_record_path: app.platform.gpu_ai_job_record_path(),
            gpu: editor_gpu,
        });
        if let Some(activity) = interrupted_gpu_ai {
            app.handle_interrupted_gpu_ai(&activity);
        }
        app.report_previous_session_end();
        app
    }
}
