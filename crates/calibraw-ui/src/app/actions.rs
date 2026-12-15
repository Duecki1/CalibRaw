use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AppAction {
    UndoEdit,
    RedoEdit,
    SaveEdits,
    SelectSidebarTab(SidebarTab),
    SelectInpaintTool(InpaintTool),
    /// Return the edit to a state of its history (the History panel).
    JumpToEditStep(EditStepId),
}

impl CalibRawApp {
    pub(crate) fn action_enabled(&self, action: AppAction) -> bool {
        match action {
            AppAction::UndoEdit => self.can_undo_edit(),
            AppAction::RedoEdit => self.can_redo_edit(),
            AppAction::SaveEdits => self.can_save_edits(),
            AppAction::SelectSidebarTab(_) | AppAction::SelectInpaintTool(_) => true,
            AppAction::JumpToEditStep(_) => self.develop.loaded_raw.is_some(),
        }
    }

    pub(crate) fn dispatch_action(&mut self, action: AppAction) -> bool {
        if !self.action_enabled(action) {
            return false;
        }
        match action {
            AppAction::UndoEdit => self.undo_edit(),
            AppAction::RedoEdit => self.redo_edit(),
            AppAction::SaveEdits => self.save_edits_now(),
            AppAction::SelectSidebarTab(tab) => self.select_sidebar_tab_action(tab),
            AppAction::SelectInpaintTool(tool) => self.select_inpaint_tool_action(tool),
            AppAction::JumpToEditStep(step) => self.jump_to_edit_step(step),
        }
        true
    }

    fn shortcut_overlays_clear(&self, ctx: &egui::Context) -> bool {
        !egui::Popup::is_any_open(ctx)
            && ctx.memory(|memory| memory.top_modal_layer().is_none())
            && !self.transient_ui_open(ctx)
    }

    /// Opens Settings when the system menu asked for it (macOS Settings…);
    /// an open dialog or popup keeps it closed, as it blocks the tab.
    pub(in crate::app) fn handle_settings_request(&mut self, ctx: &egui::Context) {
        if self.platform.take_settings_request() && self.shortcut_overlays_clear(ctx) {
            self.activate_tab(AppTab::Settings);
        }
    }

    pub(crate) fn app_shortcuts_allowed(&self, ctx: &egui::Context) -> bool {
        !ctx.egui_wants_keyboard_input() && self.shortcut_overlays_clear(ctx)
    }

    pub(crate) fn edit_history_shortcuts_allowed(&self, ctx: &egui::Context) -> bool {
        self.shortcut_overlays_clear(ctx)
    }

    pub(crate) fn navigation_shortcuts_allowed(&self, ctx: &egui::Context) -> bool {
        self.app_shortcuts_allowed(ctx) && ctx.memory(|memory| memory.focused().is_none())
    }

    fn transient_ui_open(&self, ctx: &egui::Context) -> bool {
        self.ui.tip.is_some() || self.dialog_open(ctx)
    }

    /// Settings is waiting for the keys of a new shortcut, which no other
    /// shortcut may take.
    fn shortcut_recording(&self) -> bool {
        self.ui.active_tab == AppTab::Settings && self.ui.shortcut_recording.is_some()
    }

    /// Whether a dialog other than a feature tip is open; a tip waits for it.
    pub(in crate::app) fn dialog_open(&self, ctx: &egui::Context) -> bool {
        self.ui.onboarding_step.is_some()
            || self.ui.unsupported_file_dialog.is_some()
            || self.ui.missing_lens_profile_prompt.is_some()
            || self.ui.runtime_restart_prompt.is_some()
            || self.develop_ui.manual_lens_dialog.is_some()
            || self.shortcut_recording()
            || (self.ui.active_tab == AppTab::Settings && self.ui.settings_dialog.is_some())
            || self.ui.version_check.dialog_open()
            || self.library.transient_dialog_open()
            || self.presets.dialog_open()
            || self.ai.consent.is_some()
            || self.persistence.sidecar_save_error_dialog.is_some()
            || self.ui.error_dialogs.is_open()
            || self.foreground_operation.is_some()
            || self.ai.library_mask_refresh.is_some()
            || crate::ui::sidebar::Sidebar::mask_dialog_open(ctx)
    }

    fn select_sidebar_tab_action(&mut self, tab: SidebarTab) {
        let previous = self.ui.sidebar_tab;
        if previous == tab {
            // A sheet folded for a new mask to be drawn unfolds, as its
            // handle does.
            self.develop_ui.sidebar_open =
                self.masks.stop_awaiting_draw() || !self.develop_ui.sidebar_open;
            return;
        }
        self.develop_ui.sidebar_open = true;
        self.ui.sidebar_tab = tab;
        if previous == SidebarTab::Crop && tab != SidebarTab::Crop {
            self.develop_ui.set_crop_tool(CropTool::Crop);
        }
        if tab != SidebarTab::Adjustments {
            self.develop_ui.cancel_point_color_preview();
            self.develop_ui.cancel_area_picker();
        }
        if tab == SidebarTab::Masks {
            self.offer_tip(crate::ui::tips::Tip::MasksTab);
        } else {
            self.cancel_mask_point_color_preview();
        }
        if tab == SidebarTab::Inpainting && self.inpaint.tool == InpaintTool::Remove {
            self.offer_tip(crate::ui::tips::Tip::Remove);
        }
        self.sync_ai_runtime();
    }

    /// Stops picking point colors for the selected mask and hides their range
    /// overlay. The overlay is baked into the cached mask preview, so hiding it
    /// requires a refresh.
    pub(crate) fn cancel_mask_point_color_preview(&mut self) {
        let was_visualizing = self.develop_ui.mask_point_color.visualize_range;
        self.develop_ui.mask_point_color.picker_active = false;
        self.develop_ui.mask_point_color.visualize_range = false;
        if was_visualizing {
            self.refresh_mask_overlay_preview();
        }
    }

    pub(crate) fn refresh_mask_overlay_preview(&mut self) {
        super::preview_visibility::PreviewVisibility::invalidate_mask_cache(&self.egui_ctx);
        self.queue_preview_processing(crate::pipeline::ProcessingStage::Output);
    }

    fn select_inpaint_tool_action(&mut self, tool: InpaintTool) {
        if self.inpaint.tool == tool {
            return;
        }
        self.finish_inpaint_stroke_opacity_edit();
        self.inpaint.tool = tool;
        self.inpaint.active_points.clear();
        self.inpaint.last_brush_uv = None;
        self.inpaint.source_pick_active = false;
        self.inpaint.source_placement_press = false;
        self.inpaint.aligned_offset = None;
        self.inpaint.hovered_stroke = None;
        self.inpaint.selected_strokes.clear();
        self.inpaint.picking_strokes = false;
        if tool == InpaintTool::Remove {
            self.offer_tip(crate::ui::tips::Tip::Remove);
        }
    }
}
