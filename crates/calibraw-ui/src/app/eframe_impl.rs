use super::frame_watch::FrameWatch;
use super::*;
use crate::app::ResizablePanel;
use crate::i18n::{tr, tr_fmt};
use crate::ui::layout::PanelSide;
use crate::ui::progress_dialog::ShownProgress;
use crate::ui::{photo_contents, photo_flight};

fn set_develop_sidebar_panel_width(ctx: &egui::Context, panel_id: egui::Id, width: f32) {
    ctx.data_mut(|data| {
        data.insert_persisted(panel_id.with("user-width"), width);

        // A Panel reads its own persisted state before it draws. Restore that
        // state to the user-selected width before the next frame so content
        // expansion can never become the new sidebar width.
        let mut outer_rect = data
            .get_persisted::<egui::PanelState>(panel_id)
            .map(|state| state.outer_rect)
            .unwrap_or_else(|| egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 1.0)));
        // The Develop sidebar is attached to the right edge, so retain that
        // fixed edge when changing its stored width.
        outer_rect.min.x = outer_rect.max.x - width;
        data.insert_persisted(panel_id, egui::PanelState { outer_rect });
    });
}

fn dragged_develop_sidebar_width(
    ctx: &egui::Context,
    panel_id: egui::Id,
    min_width: f32,
    max_width: f32,
) -> Option<f32> {
    ctx.read_response(panel_id.with("__resize"))
        .filter(|response| response.dragged() || response.drag_stopped())
        .and_then(|response| response.interact_pointer_pos())
        .and_then(|pointer| {
            egui::PanelState::load(ctx, panel_id)
                .map(|state| (state.outer_rect.right() - pointer.x).clamp(min_width, max_width))
        })
}

impl CalibRawApp {
    pub(super) fn release_optional_gpu_memory(&mut self) {
        self.discard_auxiliary_previews();
        self.preview.drop_detail_rebuild();
        self.preview.focus_overlay.release_hidden();
        self.preview.detail_pending_stage = None;
        self.preview.navigation_pending_stage = None;
        self.preview.detail_urgent = false;
        self.preview.zoom = 1.0;
        self.preview.center = [0.5, 0.5];
        self.masks.coverage.clear();
        self.masks.thumbnail_group_textures.clear();
        self.masks.thumbnail_component_textures.clear();
        self.masks.thumbnail_component_mask = None;
    }

    /// Writes what is still unsaved: settings, the open photo's edits and
    /// ratings.
    pub(super) fn persist_on_exit(&mut self) {
        self.persist_performance_settings();
        self.flush_sidecar_on_exit();
        self.finish_library_review_saves_on_exit();
    }

    /// Saves folders pinned or unpinned, and pins that followed a moved or
    /// deleted folder.
    fn save_changed_pinned_folders(&mut self) {
        if self.library.take_pinned_folders_changed() {
            self.persist_performance_settings();
        }
    }

    fn stop_ai_after_gpu_failure(&mut self) {
        self.cancel_foreground_operation();
        if self.ai.update.is_some() {
            self.cancel_ai_update();
        }
        self.masks.forget_source();
        self.ai.object_cache = None;
        if self.caps().gpu_ai != GpuAi::Unavailable && self.ai.gpu_acceleration {
            self.set_ai_gpu_acceleration(false);
        }
        self.release_optional_gpu_memory();
    }
}

/// The phases of one frame, in the order `ui` runs them.
impl CalibRawApp {
    /// Reports GPU failures of AI or processing work that CalibRaw survived.
    fn handle_gpu_failures(&mut self) {
        // An AI model that runs out of GPU memory finishes its job on the CPU
        // instead; Settings show where each model runs.
        if calibraw_ai::take_ai_gpu_device_loss() {
            self.stop_ai_after_gpu_failure();
            self.report_error(
                ErrorKind::GpuAi,
                tr("The GPU stopped responding while an AI model ran on it. The job was stopped and AI tools now use the CPU; you can turn GPU acceleration back on in Settings."),
            );
        }
        if calibraw_gpu::take_gpu_out_of_memory() {
            self.handle_gpu_out_of_memory(calibraw_ai::gpu_job_in_progress());
        }
    }

    /// The editor, an export or a thumbnail render ran out of GPU memory
    /// while `ai_gpu_job` ran on the GPU, if one did. Only an AI job on the
    /// GPU competed for that memory, so only then is the job stopped and GPU
    /// AI switched off. Otherwise optional preview textures and an idle AI
    /// session left on the GPU are released, and AI work goes on.
    fn handle_gpu_out_of_memory(&mut self, ai_gpu_job: Option<String>) {
        match ai_gpu_job {
            Some(job) => {
                self.stop_ai_after_gpu_failure();
                self.report_error(
                    ErrorKind::GpuMemory,
                    tr_fmt(
                        "GPU memory was exhausted while {job} was running. CalibRaw stopped the AI job, switched AI tools to the CPU and released optional preview textures. You can turn GPU acceleration back on in Settings.",
                        &[("job", &job)],
                    ),
                );
            }
            None => {
                calibraw_ai::release_idle_gpu_session();
                self.release_optional_gpu_memory();
                self.report_error(
                    ErrorKind::GpuMemory,
                    tr("GPU memory was exhausted. CalibRaw released optional preview textures. Close other GPU-heavy apps or lower Preview Quality before retrying."),
                );
            }
        }
    }

    /// Imports RAW files dropped onto the window.
    fn import_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped_paths = ctx.input(|input| {
            input
                .raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_path_buf())
                .collect::<Vec<_>>()
        });
        if !dropped_paths.is_empty() {
            self.library.import_dropped_raws(dropped_paths, ctx);
        }
        self.library.poll_dropped_raw_import(ctx);
    }

    /// Picker and publish results, the back button, the Touch & hold delay,
    /// system-bar safe areas, and the soft keyboard's height, which dialogs
    /// stay above.
    fn handle_android_platform_events(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.poll_android_picker(frame);
        self.poll_android_export_publish();
        self.poll_export_folder_pick(frame);
        if self.platform.take_back_request() {
            if self.ui.error_dialogs.is_open() {
                self.ui.error_dialogs.dismiss_current();
            } else if self.ui.guide.slides_open() {
                // In front of the picker they explain.
                self.close_tour();
            } else if moduwu_design::dismiss_menu_sheet(ui.ctx()) {
                // Back left a menu's submenu page, or closed the menu.
            } else if self.library.dismiss_selection_dialog()
                || self.android_foreground_task_active()
            {
                ui.ctx().request_repaint();
            } else if std::mem::take(&mut self.develop_ui.ai_update_prompt)
                || self.develop_ui.effect_graphics.crop.take().is_some()
            {
                // Back closed the dialog.
            } else if self.ui.guide.tour_open() {
                // After the dialogs, which the tutorial waits behind.
                self.close_tour();
            } else if self.ui.active_tab == AppTab::Library && self.folders_page_open() {
                self.set_library_folder_sidebar_open(false);
            } else if self.ui.active_tab == AppTab::Library
                && self.library.quick_preview_open()
                // Not behind a dialog that stays.
                && !self.library.transient_dialog_open()
            {
                self.library.close_quick_preview();
            } else if self.ui.active_tab == AppTab::Library
                && self.library.is_selecting()
                && !self.library.transient_dialog_open()
            {
                self.library.clear_selection();
            } else if self.ui.active_tab == AppTab::Settings {
                self.back_from_settings(true);
            } else if self.full_screen() {
                self.set_full_screen(false);
            } else {
                self.activate_tab(AppTab::Library);
            }
        }
        // Read as a touch begins, so a changed Touch & hold delay applies
        // from the next touch on.
        if ui.input(|input| input.any_touches() && input.pointer.any_pressed()) {
            moduwu_design::set_long_press_duration(ui.ctx(), self.platform.long_press_duration());
        }

        let pixels_per_point = ui.ctx().pixels_per_point();
        let [left, top, right, bottom] = self.platform.system_bar_insets_points(pixels_per_point);
        // egui's content rect does not shrink for Android's system bars, so menus and
        // dialogs measure the bottom bar as covered too. The soft keyboard sits above the
        // navigation bar, so the larger of the two covers both.
        moduwu_design::set_keyboard_inset(
            ui.ctx(),
            self.platform
                .keyboard_inset_points(pixels_per_point)
                .max(bottom),
        );
        // The safe areas are blank system-bar space: a separator would draw a line
        // along the status and navigation bars that no other layout shows.
        if top > 0.0 {
            egui::Panel::top("android_status_bar_safe_area")
                .resizable(false)
                .show_separator_line(false)
                .exact_size(top)
                .show(ui, |_| {});
        }
        if bottom > 0.0 {
            egui::Panel::bottom("android_navigation_bar_safe_area")
                .resizable(false)
                .show_separator_line(false)
                .exact_size(bottom)
                .show(ui, |_| {});
        }
        if left > 0.0 {
            egui::Panel::left("android_left_system_safe_area")
                .resizable(false)
                .show_separator_line(false)
                .exact_size(left)
                .show(ui, |_| {});
        }
        if right > 0.0 {
            egui::Panel::right("android_right_system_safe_area")
                .resizable(false)
                .show_separator_line(false)
                .exact_size(right)
                .show(ui, |_| {});
        }
    }

    /// Shows the soft keyboard for the text field that has the focus.
    fn sync_soft_keyboard(&mut self, ctx: &egui::Context) {
        let covered = self.platform.keyboard_inset_points(ctx.pixels_per_point());
        if let Some(keyboard) = self.ui.soft_keyboard.end_frame(ctx, covered) {
            if let Err(error) = self.platform.set_soft_keyboard(keyboard) {
                log::warn!("{error}");
            }
        }
    }

    /// Applies the results of background workers that finished since the last frame.
    fn poll_workers(&mut self, frame: &mut eframe::Frame) {
        self.poll_load_worker(frame);
        self.poll_preview_rebuild_worker(frame);
        self.poll_preview_detail_rebuild_worker(frame);
        self.poll_full_resolution();
        let caps = self.caps();
        self.poll_batch_edits_check();
        if caps.has_folders() {
            self.poll_library_batch_export_worker();
        }
        self.poll_export_worker(frame);
        self.warm_programs_at_idle(frame);
        if caps.has_media_library() {
            self.resume_android_library_batch_export_if_possible(frame);
        }
        self.poll_foreground_operation(frame);
        self.poll_people_composes(frame);
        self.poll_library_ai_mask_refresh(frame);
        self.poll_merge(frame);
        self.poll_library_review_saves();
        self.poll_adjustment_job(frame);
        self.resume_pending_ai_denoise();
    }

    /// Edit-history, save, image-navigation and review shortcuts. The
    /// library grid handles its own keys, as they depend on its layout.
    fn handle_keyboard_shortcuts(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // Taken every frame, so none waits for a later screen.
        let gamepad_commands = self.gamepad.take_commands();
        if self.caps().is_desktop() {
            self.handle_settings_request(ctx);
        } else if self.android_foreground_task_active() {
            return;
        }
        self.handle_edit_history_shortcuts(ctx);
        self.handle_sidecar_shortcut(ctx);
        self.handle_screen_shortcuts(ctx);
        if self.ui.active_tab == AppTab::Develop {
            Develop::handle_gamepad_commands(ctx, self, frame, &gamepad_commands);
            Develop::handle_shortcuts(ctx, self, frame);
        }
    }

    /// Advances preview, remove and lens work after the views ran, and schedules repaints while work is pending.
    fn advance_background_work(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.sync_preset_hover_preview();
        self.sync_history_hover_preview();
        self.advance_snapshots(frame);
        self.sync_lut_hover_preview();
        self.sync_camera_profile_preview();
        self.sync_preview_visibility();
        self.advance_remove_worker(frame);
        self.apply_pending_lens_correction(frame);
        // Constrained devices render the fitted preview on a worker and show
        // a copy of it; elsewhere expensive renders can use the worker temporarily,
        // then the graph presents its own output again.
        let keeps_display_copy = self.caps().constrained_memory();
        if let Some(graph) = self.preview.gpu_pipeline.as_mut() {
            match graph.poll() {
                Ok(Some(timing)) => {
                    if keeps_display_copy
                        || timing.heavy_on_shared_gpu
                        || self.preview.dispatch_gate.holds_up_frames(Batch::Fitted)
                    {
                        self.preview.dispatch_gate.record_worker_render(
                            Batch::Fitted,
                            BatchTime::uninterrupted(timing.elapsed),
                        );
                    }
                    if keeps_display_copy {
                        if let Some(render) = frame.wgpu_render_state() {
                            graph.snapshot(render, &self.preview.retired_textures);
                        }
                    } else {
                        // A temporary worker can include driver compilation.
                        graph.show_live();
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    if graph.presented().is_none() {
                        self.preview.gpu_pipeline = None;
                        self.preview.quality_dirty = true;
                    } else if !keeps_display_copy {
                        graph.show_live();
                    }
                    self.report_error(ErrorKind::Preview, error.to_string());
                }
            }
        }
        // Before the dispatch, which would keep the fitted graph busy.
        self.advance_mask_source_capture(frame);
        self.request_wanted_content(frame);
        self.yield_preview_memory_to_ai(frame);
        self.apply_pending_preview_quality(frame);
        self.render_fitted_exposure();
        if !self.preview.fitted_rendering() {
            self.advance_preview_detail(frame);
            if self.sync_original_preview(frame) {
                return;
            }
            self.sync_compare_original(frame);
        }
        self.poll_compare_reference();
        self.advance_interactive_preview(frame);
        if !self.preview.original_requested {
            self.advance_preview_dispatch(frame);
        }
        self.prefetch_neighbours_at_idle(frame);
        self.advance_full_resolution(frame);
        self.refresh_status();

        self.update_preview_histogram(frame);
        self.refresh_preview_clipping(frame);
        self.update_focus_overlay();

        // A preview worker requests the frame that takes its render.
        if !self.preview.worker_rendering()
            && self.preview.processing_pending()
            && !self.defer_background_preview_processing()
        {
            ctx.request_repaint();
        }
        if self.foreground_operation_active()
            || self.export.task.is_some()
            || self.export.publishing.is_some()
            || self.preview.fitted_rebuild.is_some()
            || self.preview.detail_rebuild.is_some()
            || self.preview.worker_rendering()
            || self.inpaint_processing()
        {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
        if self.ui.desktop_picker_receiver.is_some() || self.android.picker_pending {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
    }

    /// Shows the application dialogs, in stacking order, and returns the
    /// progress dialog this frame shows, if one.
    fn show_dialogs(
        &mut self,
        ctx: &egui::Context,
        frame: &mut eframe::Frame,
    ) -> Option<ShownProgress> {
        crate::ui::onboarding::show(ctx, self);
        self.show_unsupported_file_dialog(ctx);
        self.show_version_check_consent_dialog(ctx);
        self.show_version_update_dialog(ctx);
        self.show_ai_consent_dialog(ctx, frame);
        self.show_sidecar_save_error_dialog(ctx);
        self.show_missing_lens_profile_dialog(ctx);
        self.show_runtime_restart_dialog(ctx);
        crate::ui::manual_lens_dialog::show(ctx, self);
        crate::ui::preview::image_crop_dialog::show(ctx, self);
        crate::ui::presets::show_dialogs(ctx, self);
        crate::ui::snapshots::show_dialog(ctx, self);
        self.show_error_dialog(ctx);
        self.show_foreground_operation_dialog(ctx);
        self.show_mask_source_dialog(ctx);
        self.show_background_task_dialog(ctx);
        self.show_batch_edits_dialog(ctx);
        self.show_remove_progress_dialog(ctx);
        self.show_library_job_dialog(ctx);
        // Every progress view of the frame has been drawn.
        self.end_progress_tips();
        // Over the views and behind any dialog above.
        self.show_guide(ctx);
        ShownProgress::take(ctx)
    }

    /// Records edit history and saves sidecars and developed thumbnails.
    fn sync_persistence(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        let edit_interaction_active = self.edit_in_progress(ctx);
        self.observe_edit_history(ctx);
        self.schedule_sidecar_autosave(ctx, edit_interaction_active);
        self.poll_sidecar_save();
        if self.caps().has_folders() {
            self.finish_saves_before_close(ctx);
        }
        self.poll_developed_thumbnail(frame);
    }
}

impl eframe::App for CalibRawApp {
    /// Only the native window is persisted; egui's own memory (panel sizes, scroll
    /// and focus state) starts fresh each launch as it always has.
    fn persist_egui_memory(&self) -> bool {
        false
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        self.keep_saved_window_out_of_full_screen(storage);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let mut watch = FrameWatch::start();
        let caps = self.caps();
        if caps.tasks_run_in_service {
            self.begin_task_service_frame(ui.ctx());
        }
        self.sync_shell();
        if caps.can_restart {
            self.handle_gpu_device_loss(ui.ctx());
        }
        self.handle_gpu_failures();
        self.release_retired_egui_textures(frame);
        self.poll_version_check();
        // Photos dropped onto the window are copied into the open folder.
        let raw_drop_hovered =
            caps.has_folders() && ui.ctx().input(|input| !input.raw.hovered_files.is_empty());
        if caps.has_folders() {
            self.import_dropped_files(ui.ctx());
        }
        self.save_changed_pinned_folders();

        self.poll_desktop_picker(frame);
        self.poll_open_requests(frame);
        self.poll_luts();
        self.start_requested_camera_match(frame);
        self.poll_watermark();
        self.poll_effect_graphics();
        self.poll_edit_packages(frame);
        self.poll_preset_import();
        self.poll_frame();
        self.poll_preset_amount();
        self.poll_export_settings();
        if caps.is_mobile() {
            self.handle_android_platform_events(ui, frame);
        }

        watch.end_part("events");
        self.poll_workers(frame);
        watch.end_part("results of workers");
        crate::ui::keyboard_focus::begin_frame(ui.ctx());
        self.follow_typing(ui.ctx());
        self.handle_keyboard_shortcuts(ui.ctx(), frame);
        self.settle_brush_adjust(ui.ctx());
        // Before any view draws, which reads what it turns on.
        self.begin_guide_frame(ui.ctx());

        if self.android_foreground_task_active() && !self.adjusting_photos() {
            // A short file action ends before its dialog shows.
            let dimmed = self.library.file_action_shows_in().is_none();
            show_android_foreground_task_blocker(ui.ctx(), dimmed);
        }

        let viewport_size = ui.max_rect().size();
        let layout = ScreenLayout::from_size(viewport_size);

        // The panels below are laid out for this tab. A switch made while they
        // are (the top bar's Library/Develop control, the grid's open,
        // Portrait's back button) discards the pass, so no frame shows one
        // tab's panels around the other's content, which would also lay the
        // Library grid out at the wrong size and clamp its scroll position.
        let laid_out_tab = self.ui.active_tab;
        // Full screen shows the photo alone, in either arrangement.
        let full_screen_develop = self.ui.active_tab == AppTab::Develop && self.full_screen();
        let overlay_develop = self.ui.active_tab == AppTab::Develop
            && !full_screen_develop
            && crate::ui::layout::DevelopArrangement::current(caps, ui.ctx())
                == crate::ui::layout::DevelopArrangement::Overlay;
        super::canvas_gesture::begin_frame(ui.ctx(), overlay_develop);
        photo_flight::begin_frame(ui.ctx(), self.ui.active_tab == AppTab::Develop);
        self.ui.tab_transition.begin_frame(ui.ctx(), laid_out_tab);
        self.settle_awaiting_draw(ui.ctx(), overlay_develop);
        self.refresh_status();
        let surfaces = crate::ui::layout::DockedSurfaces::of(ui.ctx());
        let docked_develop =
            self.ui.active_tab == AppTab::Develop && !overlay_develop && !full_screen_develop;
        photo_contents::begin_frame(
            ui.ctx(),
            self.ui.active_tab == AppTab::Develop,
            photo_contents::loading(self),
        );
        if !overlay_develop && !full_screen_develop && surfaces.inset() {
            // The window colour around the inset surfaces and behind the
            // top bar and tool rail.
            ui.painter()
                .rect_filled(ui.max_rect(), 0.0, ui.visuals().window_fill);
        }
        // After that fill, which covers the whole window, and before every
        // other panel but Android's system-bar insets, so the strip spans the
        // window and nothing is drawn over or under it.
        if self.preferences.show_performance_stats {
            self.ui.performance_stats.show(ui, frame.info().cpu_usage);
        }
        // On a phone the library and settings draw their own headers; the
        // desktop shell keeps the Library/Develop switch and Settings in its
        // bar on every destination.
        let desktop_shell = self.shell() == crate::ui::layout::Shell::Desktop;
        if !overlay_develop
            && !full_screen_develop
            && (self.ui.active_tab == AppTab::Develop
                || (desktop_shell
                    && matches!(self.ui.active_tab, AppTab::Library | AppTab::Settings)))
        {
            // The desktop shell's bar, on desktops and tablets alike.
            let metrics = moduwu_design::Metrics::of(ui.ctx());
            egui::Panel::top("top_bar")
                .show_separator_line(!surfaces.inset())
                .frame(moduwu_design::toolbar_frame(ui))
                .exact_size(moduwu_design::toolbar_frame_height(metrics))
                .show(ui, |ui| TopBar::show(ui, self, frame));
        }

        // Docked Develop: the tool rail, adjustment panel and optional mask column.
        // They and the filmstrip fade in around a photo from the Library, at
        // their place from the start: the top bar is the Library's too.
        let opacity = ui.opacity();
        let mut mask_list_docked = false;
        if docked_develop {
            photo_flight::fade_in(ui);
            egui::Panel::right(crate::ui::layout::DEVELOP_TOOL_RAIL_ID)
                .resizable(false)
                .show_separator_line(!surfaces.inset())
                .exact_size(Sidebar::docked_tool_rail_width(ui.ctx()))
                .frame(surfaces.rail_frame(ui))
                .show(ui, |ui| {
                    crate::ui::layout::docked_panel_contents(ui, |ui| {
                        Sidebar::show_docked_tool_rail(ui, self)
                    })
                });

            if self.develop_ui.sidebar_open {
                let panel_id = egui::Id::new(crate::ui::layout::DEVELOP_SIDEBAR_ID);
                let panel_max = crate::ui::layout::develop_sidebar_max_width(viewport_size);
                let panel_min = crate::ui::layout::develop_sidebar_min_width(ui.ctx());
                let panel_default = self
                    .saved_panel_width(ResizablePanel::DevelopSidebar)
                    .unwrap_or_else(|| crate::ui::layout::develop_sidebar_default_width(ui.ctx()));
                let panel_width = crate::ui::layout::develop_sidebar_user_width(
                    ui.ctx(),
                    panel_id,
                    panel_default.clamp(panel_min, panel_max),
                    panel_min,
                    panel_max,
                );
                let panel_width =
                    dragged_develop_sidebar_width(ui.ctx(), panel_id, panel_min, panel_max)
                        .unwrap_or(panel_width);
                set_develop_sidebar_panel_width(ui.ctx(), panel_id, panel_width);
                let panel_frame = surfaces.panel_frame(ui);
                let (_, resized) = surfaces.show_resizable_panel(
                    ui,
                    PanelSide::Right,
                    panel_id,
                    panel_frame,
                    |panel| {
                        panel
                            .min_size(panel_min)
                            // Keep the sidebar at the user's chosen width
                            // even while it is being resized. This prevents
                            // newly shown mask controls from widening the
                            // panel through their layout.
                            .max_size(panel_width)
                            .default_size(panel_width)
                    },
                    |ui| Sidebar::show(ui, self, layout, frame),
                );
                self.remember_panel_width(ResizablePanel::DevelopSidebar, resized);
            }
            if let Some(width) = Sidebar::mask_list_docked_width(self, ui) {
                mask_list_docked = true;
                egui::Panel::right(crate::ui::layout::DEVELOP_MASK_STRIP_ID)
                    .resizable(false)
                    .show_separator_line(!surfaces.inset())
                    .exact_size(width)
                    .frame(Sidebar::mask_list_frame(ui, surfaces))
                    .show(ui, |ui| {
                        crate::ui::layout::docked_panel_contents(ui, |ui| {
                            Sidebar::show_desktop_mask_list(ui, self, frame, true);
                        });
                    });
            }
            // Before the filmstrip, so the panel runs the window's height
            // and the filmstrip stays the canvas's lower end.
            let side_panel_max = crate::ui::layout::develop_side_panel_max_width(
                ui.available_rect_before_wrap().width(),
                viewport_size.x,
            );
            crate::ui::layout::remember_develop_side_panel_fits(ui.ctx(), side_panel_max.is_some());
            if let Some(max) = side_panel_max.filter(|_| self.develop_ui.side_panel_open) {
                // Clamped here: a default below the minimum would lower it.
                let default_width = self
                    .saved_panel_width(ResizablePanel::DevelopSidePanel)
                    .unwrap_or_else(|| {
                        crate::ui::layout::develop_side_panel_default_width(ui.ctx())
                    })
                    .clamp(crate::ui::layout::DEVELOP_SIDE_PANEL_MIN_WIDTH, max);
                let panel_frame = surfaces.side_panel_frame(ui);
                let (_, resized) = surfaces.show_resizable_panel(
                    ui,
                    PanelSide::Left,
                    egui::Id::new(crate::ui::layout::DEVELOP_SIDE_PANEL_ID),
                    panel_frame,
                    |panel| {
                        panel
                            .min_size(crate::ui::layout::DEVELOP_SIDE_PANEL_MIN_WIDTH)
                            .max_size(max)
                            .default_size(default_width)
                    },
                    |ui| crate::ui::side_panel::show(ui, self),
                );
                self.remember_panel_width(ResizablePanel::DevelopSidePanel, resized);
            }
        }

        if docked_develop && self.develop_ui.filmstrip_open {
            let backdrop = self.preview_backdrop_color();
            egui::Panel::bottom("filmstrip")
                .resizable(false)
                .show_separator_line(false)
                .exact_size(crate::ui::develop::filmstrip_height(ui.ctx()) + surfaces.gap())
                .frame(surfaces.filmstrip_frame(backdrop))
                .show(ui, |ui| {
                    crate::ui::layout::docked_panel_contents(ui, |ui| {
                        Develop::show_filmstrip(ui, self, frame)
                    })
                });
        }
        ui.set_opacity(opacity);

        let folder_column = self.ui.active_tab == AppTab::Library
            && self.library.folder_sidebar_open()
            && desktop_shell;
        let gap = surfaces.gap() as i8;
        if folder_column {
            const PANEL_MIN: f32 = 244.0;
            let panel_max = (viewport_size.x * 0.42).clamp(PANEL_MIN, 380.0);
            let default_width = self
                .saved_panel_width(ResizablePanel::LibraryFolders)
                .unwrap_or_else(|| {
                    if moduwu_design::Metrics::of(ui.ctx()).density.is_compact() {
                        244.0
                    } else {
                        280.0
                    }
                });
            let panel_frame = surfaces.destination_frame(ui).outer_margin(egui::Margin {
                left: gap,
                right: gap,
                bottom: gap,
                top: 0,
            });
            let (_, resized) = surfaces.show_resizable_panel(
                ui,
                PanelSide::Left,
                egui::Id::new("library_folder_sidebar"),
                panel_frame,
                |panel| {
                    panel
                        .min_size(PANEL_MIN)
                        .max_size(panel_max)
                        // Clamped here: a default below the minimum would lower it.
                        .default_size(default_width.clamp(PANEL_MIN, panel_max))
                },
                |ui| Library::show_folder_sidebar(ui, self),
            );
            self.remember_panel_width(ResizablePanel::LibraryFolders, resized);
        }

        self.flush_mask_geometry_interaction();
        let central_panel = if docked_develop {
            egui::CentralPanel::default().frame(surfaces.canvas_frame(
                self.preview_backdrop_color(),
                self.develop_ui.filmstrip_open,
            ))
        } else if self.ui.active_tab == AppTab::Develop {
            egui::CentralPanel::default().frame(
                egui::Frame::new()
                    .fill(self.preview_backdrop_color())
                    .inner_margin(egui::Margin::same(0)),
            )
        } else if self.ui.active_tab == AppTab::Library {
            egui::CentralPanel::default().frame(surfaces.destination_frame(ui).outer_margin(
                egui::Margin {
                    left: if folder_column { 0 } else { gap },
                    right: gap,
                    bottom: gap,
                    top: 0,
                },
            ))
        } else {
            egui::CentralPanel::default().frame(moduwu_design::window_frame(ui))
        };
        // The central panel's outer rect, which the filmstrip toggle sits in.
        let panel = ui.available_rect_before_wrap();
        let central = central_panel.show(ui, |ui| match self.ui.active_tab {
            // Drawn again for the new tab in the next pass.
            tab if tab != laid_out_tab => {}
            AppTab::Library => Library::show(ui, self, frame),
            AppTab::Develop if full_screen_develop => crate::ui::full_screen::show(ui, self, frame),
            AppTab::Develop if overlay_develop => {
                crate::ui::develop_viewport::show(ui, self, frame)
            }
            AppTab::Develop => {
                let canvas = ui.available_rect_before_wrap();
                let list = Sidebar::mask_list_on_canvas(
                    self,
                    ui.ctx(),
                    canvas,
                    mask_list_docked,
                    Develop::filmstrip_toggle_rect(panel),
                );
                crate::ui::preview::remember_mask_list(ui.ctx(), list.map(|(rect, _)| rect));
                // Compare sits in the top bar here, not over the photo.
                crate::ui::preview::remember_photo_control(ui.ctx(), None);
                if let Some((rect, shown)) = list {
                    Sidebar::show_mask_list_on_photo(ui.ctx(), self, frame, rect, canvas, shown);
                }
                let area = Sidebar::docked_photo_area(ui.ctx(), canvas);
                Sidebar::show_ai_update_on_photo(ui.ctx(), self, frame, area);
                Sidebar::show_remove_draft_on_photo(ui.ctx(), self, frame, area);
                let swipe = self.show_preview(ui, frame, None, None);
                surfaces.round_canvas_corners(ui, canvas, self.develop_ui.filmstrip_open);
                // Once the photo's frame is drawn: opening the next one closes it.
                crate::ui::develop::follow_touch_swipe(ui.ctx(), self, swipe, frame);
            }
            AppTab::Settings => Settings::show(ui, self),
        });
        if self.ui.active_tab != laid_out_tab {
            // egui lays the frame out again at once (`max_passes` is 2); a
            // second pass gets no input, so it cannot switch again.
            ui.ctx().request_discard("tab switched during layout");
            ui.ctx().request_repaint();
        }
        if docked_develop {
            Develop::show_filmstrip_toggle(ui.ctx(), self, central.response.rect);
        }
        self.sync_ai_runtime();
        self.sync_discord_presence();

        // The panel menu and filmstrip share the Library's photo dialogs.
        if self.ui.active_tab == AppTab::Develop {
            crate::ui::library::show_library_action_overlays(ui, self, frame);
        }

        watch.end_part("the views");
        self.advance_background_work(ui.ctx(), frame);
        watch.end_part("the previews");
        if raw_drop_hovered {
            show_raw_drop_overlay(ui, self.library.folder());
        }
        crate::ui::library::show_review_feedback(ui.ctx(), &mut self.ui.review_feedback);
        self.show_announcements(ui.ctx());
        let shown_progress = self.show_dialogs(ui.ctx(), frame);
        if self.ui.active_tab == laid_out_tab {
            self.ui.tab_transition.end_frame(ui.ctx());
        }
        watch.end_part("the dialogs");
        self.sync_persistence(ui.ctx(), frame);
        watch.end_part("saving");
        if caps.tasks_run_in_service {
            self.sync_task_service(ui.ctx(), shown_progress);
        }
        self.copy_to_system_clipboard(ui.ctx());
        // Before Tab moves the focus from the field that asked for a keyboard.
        if caps.is_mobile() {
            self.sync_soft_keyboard(ui.ctx());
        }
        crate::ui::keyboard_focus::end_frame(ui.ctx());
        // The only place the system back-press routing is published: after
        // every view and handler has run, so it reflects this frame's state.
        let handles_back = (self.handles_back_navigation() && !self.back_leaves_task_running())
            || moduwu_design::menu_sheet_open(ui.ctx());
        self.platform.set_back_navigation_active(handles_back);
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        self.platform.take_input_events(&mut raw_input.events);
        let mut gamepad = Vec::new();
        self.platform.take_gamepad_input(&mut gamepad);
        let time = raw_input.time.unwrap_or_default();
        if let Some(repeat) = self.gamepad.feed(&gamepad, time, &mut raw_input.events) {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(repeat));
        }
        self.paste_from_system_clipboard(&mut raw_input.events);
        super::set_keyboard_layout(self.platform.keyboard_layout());
    }

    fn on_exit(&mut self) {
        calibraw_ai::set_warm_ai_features(calibraw_ai::AiFeatureSet::EMPTY);
        calibraw_ai::end_gpu_job_records();
        self.discord_presence.shutdown();
        self.platform.detach_ui();
        self.persist_on_exit();
        calibraw_core::diagnostics::mark_clean_exit();
        // Last, as Android may end the process with the task's service.
        self.end_task_service_on_exit();
    }
}

/// Covers panels and in-app windows while a foreground task runs. It sits in
/// `Order::Middle`, below the task's progress dialog (a modal in
/// `Order::Foreground`, which also blocks input to every layer beneath it):
/// within one order egui stacks the most recently shown area on top, and a
/// task started from a panel shows its dialog a frame before this blocker,
/// so in the same order the blocker would cover the dialog and take every
/// tap on its Cancel button.
pub(super) fn show_android_foreground_task_blocker(ctx: &egui::Context, dimmed: bool) {
    let content_rect = ctx.content_rect();
    egui::Area::new(egui::Id::new("android-foreground-task-input-blocker"))
        .order(egui::Order::Middle)
        .fixed_pos(content_rect.min)
        .movable(false)
        .interactable(true)
        .show(ctx, |ui| {
            let (rect, _response) =
                ui.allocate_exact_size(content_rect.size(), egui::Sense::click_and_drag());
            if dimmed {
                ui.painter()
                    .rect_filled(rect, 0.0, egui::Color32::from_black_alpha(96));
            }
        });
}

pub(super) fn show_raw_drop_overlay(ui: &egui::Ui, folder: Option<&std::path::Path>) {
    let rect = ui.max_rect().shrink(18.0);
    let painter = ui.ctx().layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new("calibraw-raw-drop-overlay"),
    ));
    painter.rect_filled(rect, 12.0, egui::Color32::from_black_alpha(210));
    painter.rect_stroke(
        rect,
        12.0,
        egui::Stroke::new(2.0, ui.visuals().selection.bg_fill),
        egui::StrokeKind::Inside,
    );
    let message = folder.map_or_else(
        || tr("Open a library folder before dropping photos").to_owned(),
        |folder| {
            tr_fmt(
                "Drop photos to import them into\n{folder}\n\nFolders are copied here too",
                &[("folder", &folder.display())],
            )
        },
    );
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        message,
        egui::FontId::proportional(18.0),
        egui::Color32::WHITE,
    );
}
