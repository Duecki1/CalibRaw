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
    /// Ask for the name of a new snapshot of the edit.
    NewSnapshot,
    /// Return the edit to a snapshot.
    RestoreSnapshot(crate::sidecar::SnapshotId),
}

impl CalibRawApp {
    pub(crate) fn action_enabled(&self, action: AppAction) -> bool {
        match action {
            AppAction::UndoEdit => self.can_undo_edit(),
            AppAction::RedoEdit => self.can_redo_edit(),
            AppAction::SaveEdits | AppAction::NewSnapshot => self.can_save_edits(),
            AppAction::SelectSidebarTab(_) | AppAction::SelectInpaintTool(_) => true,
            AppAction::JumpToEditStep(_) | AppAction::RestoreSnapshot(_) => {
                self.develop.loaded_raw.is_some()
            }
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
            AppAction::NewSnapshot => self.name_new_snapshot(),
            AppAction::RestoreSnapshot(snapshot) => self.restore_snapshot(snapshot),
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

    /// The keys that switch screens and Develop tools
    /// ([`ShortcutGroup::Screens`](super::shortcuts::ShortcutGroup::Screens)).
    /// Settings opens rather than toggles, as the macOS menu's request does.
    /// A tool key opens Develop on that tool, which a click on the tool rail
    /// would then show.
    pub(in crate::app) fn handle_screen_shortcuts(&mut self, ctx: &egui::Context) {
        use super::ShortcutAction;
        let Some(focus) = self.shortcut_focus(ctx) else {
            return;
        };
        let mut actions = vec![
            ShortcutAction::ShowLibrary,
            ShortcutAction::ShowDevelop,
            ShortcutAction::ShowSettings,
        ];
        if self.ui.active_tab != AppTab::Settings {
            actions.extend(
                SidebarTab::EDITING_TOOLS
                    .into_iter()
                    .filter_map(SidebarTab::shortcut),
            );
        }
        let shortcuts = &self.preferences.shortcuts;
        let Some(action) = ctx.input_mut(|input| shortcuts.take(input, &actions, focus)) else {
            return;
        };
        match action {
            ShortcutAction::ShowLibrary => self.activate_tab(AppTab::Library),
            ShortcutAction::ShowDevelop => self.activate_tab(AppTab::Develop),
            ShortcutAction::ShowSettings => self.activate_tab(AppTab::Settings),
            _ => {
                let Some(tab) = SidebarTab::EDITING_TOOLS
                    .into_iter()
                    .find(|tab| tab.shortcut() == Some(action))
                else {
                    return;
                };
                let entering = self.ui.active_tab != AppTab::Develop;
                self.activate_tab(AppTab::Develop);
                // The rail folds the panel of the tool already open; a key
                // that brings the tool from another screen keeps it open.
                if !(entering && self.ui.sidebar_tab == tab && self.develop_ui.sidebar_open) {
                    self.dispatch_action(AppAction::SelectSidebarTab(tab));
                }
            }
        }
    }

    pub(crate) fn app_shortcuts_allowed(&self, ctx: &egui::Context) -> bool {
        !ctx.egui_wants_keyboard_input() && self.shortcut_overlays_clear(ctx)
    }

    /// Not while a field is typed in, which takes back its own text first.
    pub(crate) fn edit_history_shortcuts_allowed(&self, ctx: &egui::Context) -> bool {
        self.shortcut_overlays_clear(ctx) && !self.typing(ctx)
    }

    /// Where the keyboard is for the photo shortcuts, or `None` while a text
    /// field, dialog, menu or tutorial has it.
    pub(crate) fn shortcut_focus(&self, ctx: &egui::Context) -> Option<KeyFocus> {
        self.app_shortcuts_allowed(ctx)
            .then(|| crate::ui::keyboard_focus::key_focus(ctx))
    }

    fn transient_ui_open(&self, ctx: &egui::Context) -> bool {
        self.ui.guide.tour_open() || self.dialog_open(ctx)
    }

    /// Settings is waiting for the keys of a new shortcut, which no other
    /// shortcut may take.
    fn shortcut_recording(&self) -> bool {
        self.ui.active_tab == AppTab::Settings && self.ui.shortcut_recording.is_some()
    }

    /// Whether a dialog other than a tutorial is open; a tutorial waits for
    /// it.
    pub(in crate::app) fn dialog_open(&self, ctx: &egui::Context) -> bool {
        self.ui.setup.is_some()
            || self.ui.unsupported_file_dialog.is_some()
            || self.ui.missing_lens_profile_prompt.is_some()
            || self.ui.runtime_restart_prompt.is_some()
            || self.develop_ui.manual_lens_dialog.is_some()
            || self.develop_ui.ai_update_prompt
            || self.develop_ui.effect_graphics.crop.is_some()
            || self.shortcut_recording()
            || (self.ui.active_tab == AppTab::Settings && self.ui.settings_dialog.is_some())
            || self.ui.version_check.dialog_open()
            || self.library.transient_dialog_open()
            || self.presets.dialog_open()
            || self.persistence.snapshots.dialog.is_some()
            || self.ai.consent.is_some()
            || self.persistence.sidecar_save_error_dialog.is_some()
            || self.ui.error_dialogs.is_open()
            || self.batch_edits_question().is_some()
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
        if tab != SidebarTab::Masks {
            self.cancel_mask_point_color_preview();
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
    }
}
