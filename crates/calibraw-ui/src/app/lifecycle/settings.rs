use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::ui::develop_viewport::SheetSize;

impl CalibRawApp {
    pub(crate) fn set_ui_design(&mut self, design: crate::appearance::UiDesign) {
        if self.preferences.ui_design == design {
            return;
        }
        self.preferences.ui_design = design;
        self.apply_theme();
        if let Err(error) = self.platform.set_light_system_bars(!design.is_dark()) {
            log::warn!("{error}");
        }
        self.persist_performance_settings();
    }

    pub(crate) fn set_ui_density(&mut self, density: crate::appearance::UiDensity) {
        if self.preferences.ui_density == density {
            return;
        }
        self.preferences.ui_density = density;
        self.apply_theme();
        self.persist_performance_settings();
    }

    /// Installs the theme for the design and density with the metrics of
    /// the current shell.
    pub(crate) fn apply_theme(&mut self) {
        self.ui.shell = crate::ui::layout::Shell::current(self.caps(), &self.egui_ctx);
        crate::ui::theme::apply(
            &self.egui_ctx,
            self.preferences.ui_design,
            self.preferences.ui_density,
            self.caps(),
            self.ui.shell,
        );
        crate::ui::theme::apply_motion(&self.egui_ctx, self.preferences.reduce_animation);
    }

    pub(crate) fn set_reduce_animation(&mut self, reduced: bool) {
        if self.preferences.reduce_animation == reduced {
            return;
        }
        self.preferences.reduce_animation = reduced;
        self.apply_theme();
        self.persist_performance_settings();
    }

    /// Follows a change of shell, as when a tablet enters split screen or a
    /// foldable opens, before the frame lays anything out.
    pub(crate) fn sync_shell(&mut self) {
        if crate::ui::layout::Shell::current(self.caps(), &self.egui_ctx) != self.ui.shell {
            self.apply_theme();
        }
    }

    /// The shell of the frame being drawn.
    pub(crate) fn shell(&self) -> crate::ui::layout::Shell {
        self.ui.shell
    }

    pub(crate) fn set_ui_scale(&mut self, scale: crate::appearance::UiScale) {
        if self.preferences.ui_scale == scale {
            return;
        }
        self.preferences.ui_scale = scale;
        crate::ui::theme::apply_scale(&self.egui_ctx, scale);
        self.persist_performance_settings();
    }

    /// Remembers how tall the Portrait tool sheet opens, on phones and tablets
    /// until the app ends.
    pub(crate) fn set_develop_sheet_size(&mut self, size: SheetSize) {
        if self.preferences.develop_sheet_size == size {
            return;
        }
        self.preferences.develop_sheet_size = size;
        if !self.caps().is_mobile() {
            self.persist_performance_settings();
        }
    }

    /// Whether this device can show the docked Develop arrangement in some
    /// orientation: desktops and tablets, not phones.
    pub(crate) fn can_dock(&self) -> bool {
        crate::ui::layout::DevelopArrangement::can_dock(self.caps(), &self.egui_ctx)
    }

    pub(crate) fn set_preview_backdrop(&mut self, backdrop: crate::appearance::PreviewBackdrop) {
        if self.preferences.preview_backdrop == backdrop {
            return;
        }
        self.preferences.preview_backdrop = backdrop;
        self.persist_performance_settings();
        self.egui_ctx.request_repaint();
    }

    /// Saves `backend` for the next start; the running device stays as it is.
    pub(crate) fn set_graphics_backend(
        &mut self,
        backend: crate::graphics_backend::GraphicsBackend,
    ) {
        if self.preferences.graphics_backend == backend {
            return;
        }
        self.preferences.graphics_backend = backend;
        self.persist_performance_settings();
        self.egui_ctx.request_repaint();
    }

    pub(crate) fn set_language(&mut self, language: crate::i18n::LanguageChoice) {
        if self.preferences.language == language {
            return;
        }
        self.preferences.language = language;
        if let Err(error) = crate::i18n::set_active(language.resolve()) {
            self.report_error(ErrorKind::Settings, error.to_string());
        }
        // Installing the fonts also installs a placeholder theme.
        crate::ui::theme::install(&self.egui_ctx);
        self.apply_theme();
        self.persist_performance_settings();
        self.egui_ctx.request_repaint();
    }

    /// Shows the sidebar's Develop cards in `order`.
    pub(crate) fn set_develop_card_order(&mut self, order: crate::app::DevelopCardOrder) {
        if self.preferences.develop_card_order == order {
            return;
        }
        self.preferences.develop_card_order = order;
        self.persist_performance_settings();
    }

    /// Applies `edit` to the keyboard shortcuts and saves them if it changed
    /// them. Any shortcut waiting for its keys stops waiting.
    fn edit_shortcuts<R>(&mut self, edit: impl FnOnce(&mut crate::app::Shortcuts) -> R) -> R {
        self.ui.shortcut_recording = None;
        let before = self.preferences.shortcuts.clone();
        let result = edit(&mut self.preferences.shortcuts);
        if self.preferences.shortcuts != before {
            self.persist_performance_settings();
        }
        result
    }

    /// Binds the key press `binding` as `recording` asked. A shortcut that
    /// answered the same press loses it, which the row of the recorded
    /// shortcut then says.
    pub(crate) fn record_shortcut(
        &mut self,
        recording: crate::app::ShortcutRecording,
        binding: crate::app::KeyBinding,
    ) {
        let action = recording.action;
        let result =
            self.edit_shortcuts(|shortcuts| shortcuts.assign(action, recording.replace, binding));
        self.ui.shortcut_feedback = match result {
            Ok(taken) if taken.is_empty() => None,
            Ok(taken) => Some((
                action,
                crate::i18n::tr_fmt(
                    "{shortcut} no longer does: {actions}",
                    &[
                        ("shortcut", &binding.label(action)),
                        (
                            "actions",
                            &taken
                                .iter()
                                .map(|taken| taken.label())
                                .collect::<Vec<_>>()
                                .join(", "),
                        ),
                    ],
                ),
            )),
            Err(refusal) => Some((action, refusal.message().to_owned())),
        };
    }

    pub(crate) fn start_shortcut_recording(&mut self, recording: crate::app::ShortcutRecording) {
        self.ui.shortcut_feedback = None;
        self.ui.shortcut_recording = Some(recording);
    }

    pub(crate) fn cancel_shortcut_recording(&mut self) {
        self.ui.shortcut_recording = None;
    }

    pub(crate) fn remove_shortcut(&mut self, action: crate::app::ShortcutAction, index: usize) {
        self.ui.shortcut_feedback = None;
        self.edit_shortcuts(|shortcuts| shortcuts.remove(action, index));
    }

    pub(crate) fn reset_shortcut(&mut self, action: crate::app::ShortcutAction) {
        self.ui.shortcut_feedback = None;
        self.edit_shortcuts(|shortcuts| shortcuts.reset(action));
    }

    pub(crate) fn reset_all_shortcuts(&mut self) {
        self.ui.shortcut_feedback = None;
        self.edit_shortcuts(crate::app::Shortcuts::reset_all);
    }

    pub(crate) fn preview_backdrop_color(&self) -> egui::Color32 {
        let backdrop = self
            .preferences
            .preview_backdrop
            .color(self.ui.adaptive_preview_backdrop);
        crate::ui::photo_flight::canvas_color(&self.egui_ctx, backdrop)
    }

    pub(crate) fn set_raw_cache_limit(&mut self, limit: usize) {
        let limit = limit.min(maximum_raw_cache_limit());
        if self.develop.decoded_raws.limit() == limit {
            return;
        }
        self.develop.decoded_raws.set_limit(limit);
        self.persist_performance_settings();
    }

    pub(crate) fn thumbnail_worker_count(&self) -> usize {
        self.library.thumbnail_worker_count()
    }

    pub(crate) fn set_thumbnail_worker_count(&mut self, workers: usize) {
        let context = self.egui_ctx.clone();
        let previous = self.library.thumbnail_worker_count();
        self.library.set_thumbnail_worker_count(workers, &context);
        if self.library.thumbnail_worker_count() != previous {
            self.persist_performance_settings();
        }
    }

    pub(crate) fn set_automatic_thumbnail_workers(&mut self, automatic: bool) {
        if self.library.automatic_thumbnail_workers() == automatic {
            return;
        }
        let context = self.egui_ctx.clone();
        self.library
            .set_automatic_thumbnail_workers(automatic, &context);
        self.persist_performance_settings();
    }

    pub(crate) fn set_ai_gpu_acceleration(&mut self, enabled: bool) {
        if self.ai.gpu_acceleration == enabled {
            return;
        }
        self.ai.gpu_acceleration = enabled;
        calibraw_ai::update(calibraw_ai::AiConfigChange::Acceleration(enabled));
        self.sync_ai_runtime();
        self.persist_performance_settings();
        self.ui.notice = Some(if enabled {
            tr("AI GPU acceleration enabled. New AI model sessions will use it when available.")
                .to_owned()
        } else {
            tr("AI GPU acceleration disabled. New AI model sessions will run on CPU.").to_owned()
        });
        self.egui_ctx.request_repaint();
    }

    pub(crate) fn set_automatic_hdd_mode(&mut self, automatic: bool) {
        self.library.set_automatic_hdd_mode(automatic);
        self.persist_performance_settings();
    }

    pub(crate) fn set_manual_hdd_mode(&mut self, enabled: bool) {
        self.library.set_manual_hdd_mode(enabled);
        self.persist_performance_settings();
    }

    /// Reads and saves ratings with `settings` from now on. Ratings the
    /// rating saver is still saving finish under the old ones; the library
    /// and an open folder photo show their ratings as the new ones read them.
    /// An open media-library photo's review is saved with its edits, so one
    /// still waiting to be saved is written to XMP as the new settings say;
    /// the photo shows its rating as they read it once it is opened again.
    pub(crate) fn set_xmp_review_settings(
        &mut self,
        settings: crate::sidecar::xmp_review::XmpReviewSettings,
    ) {
        if self.preferences.xmp_review == settings {
            return;
        }
        self.settle_library_review_saves();
        self.preferences.xmp_review = settings.clone();
        crate::sidecar::xmp_review::set_xmp_review_settings(settings);
        self.persist_performance_settings();
        if let Some(crate::sidecar::SidecarTarget::Desktop(photo)) =
            &self.persistence.sidecar_target
        {
            match crate::sidecar::load_photo_review(photo) {
                Ok(review) => self.develop.review = review,
                Err(error) => log::warn!("could not read the rating of the open photo: {error}"),
            }
        }
        self.library.refresh(&self.egui_ctx);
    }

    pub(crate) fn set_discord_rich_presence(&mut self, enabled: bool) {
        if self.preferences.discord_rich_presence == enabled {
            return;
        }
        if let Err(error) = self.discord_presence.set_enabled(enabled) {
            self.report_error(ErrorKind::Settings, error);
            return;
        }

        self.preferences.discord_rich_presence = enabled;
        self.sync_discord_presence();
        self.persist_performance_settings();
        self.ui.notice = Some(if enabled {
            tr("Discord Rich Presence enabled. Discord will show Library browsing or the current edit timer when its desktop client is running.")
                .to_owned()
        } else {
            tr("Discord Rich Presence disabled and cleared.").to_owned()
        });
    }

    pub(crate) fn discord_rich_presence_supported(&self) -> bool {
        self.discord_presence.is_supported()
    }

    pub(crate) fn discord_rich_presence_configured(&self) -> bool {
        self.discord_presence.is_configured()
    }

    pub(in crate::app) fn sync_discord_presence(&mut self) {
        let document_id = self
            .develop
            .loaded_raw
            .as_ref()
            .map(|_| self.persistence.document_generation);
        self.discord_presence.sync(self.ui.active_tab, document_id);
    }

    pub(crate) fn thumbnail_cache_size_label(&mut self) -> String {
        let update = self
            .ui
            .thumbnail_cache_size_receiver
            .as_ref()
            .map(mpsc::Receiver::try_recv);
        match update {
            Some(Ok(result)) => {
                if let Err(error) = &result {
                    log::warn!("could not measure thumbnail cache: {error}");
                }
                self.ui.thumbnail_cache_size = Some(result);
                self.ui.thumbnail_cache_size_receiver = None;
            }
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                self.ui.thumbnail_cache_size = Some(Err(tr(
                    "thumbnail cache size worker stopped unexpectedly",
                )
                .to_owned()));
                self.ui.thumbnail_cache_size_receiver = None;
            }
            Some(Err(mpsc::TryRecvError::Empty)) | None => {}
        }

        if self.ui.thumbnail_cache_size.is_none() && self.ui.thumbnail_cache_size_receiver.is_none()
        {
            let (sender, receiver) = mpsc::channel();
            let repaint = self.egui_ctx.clone();
            let platform = Arc::clone(&self.platform);
            let spawn = std::thread::Builder::new()
                .name("calibraw-thumbnail-cache-size".to_owned())
                .spawn(move || {
                    let result = platform.thumbnail_cache_size_bytes();
                    let _ = sender.send(result);
                    repaint.request_repaint();
                });
            match spawn {
                Ok(_) => self.ui.thumbnail_cache_size_receiver = Some(receiver),
                Err(error) => {
                    self.ui.thumbnail_cache_size = Some(Err(tr_fmt(
                        "could not start cache size worker: {error}",
                        &[("error", &error)],
                    )));
                }
            }
        }

        match self.ui.thumbnail_cache_size.as_ref() {
            Some(Ok(0)) => tr("0 MB used").to_owned(),
            Some(Ok(bytes)) if *bytes < 100_000 => tr("<0.1 MB used").to_owned(),
            Some(Ok(bytes)) => tr_fmt(
                "{size} MB used",
                &[("size", &format!("{:.1}", *bytes as f64 / 1_000_000.0))],
            ),
            Some(Err(_)) => tr("Size unavailable").to_owned(),
            None => tr("Calculating size…").to_owned(),
        }
    }

    pub(crate) fn clear_thumbnail_cache(&mut self) {
        self.ui.thumbnail_cache_size = None;
        self.ui.thumbnail_cache_size_receiver = None;
        self.library.prepare_for_thumbnail_cache_clear();
        let decode_gate = self.library.decode_gate();
        let platform = Arc::clone(&self.platform);
        self.start_library_job(
            LibraryJob::ClearThumbnails,
            // The gate opens once the decodes that run have ended.
            move || match decode_gate.write() {
                Ok(_decode_guard) => platform.clear_thumbnail_cache(),
                Err(_) => Err(tr("thumbnail decode gate was poisoned").to_owned()),
            },
            |app, _, _, result| app.finish_thumbnail_cache_clear(result),
        );
    }

    fn finish_thumbnail_cache_clear(&mut self, result: Result<(), String>) {
        // A size measured meanwhile may count what is gone.
        self.ui.thumbnail_cache_size = None;
        self.ui.thumbnail_cache_size_receiver = None;
        match result {
            Ok(()) => {
                self.ui.thumbnail_cache_size = Some(Ok(0));
                self.announce(tr("Thumbnail cache cleared. Rebuilding previews…").to_owned());
                self.library.refresh(&self.egui_ctx);
            }
            Err(error) => {
                self.report_error(
                    ErrorKind::Settings,
                    tr_fmt(
                        "Could not clear thumbnail cache: {error}",
                        &[("error", &error)],
                    ),
                );
                self.library
                    .set_status(tr("Could not clear the thumbnail cache."));
            }
        }
    }

    pub(crate) fn set_adjustment_copy_settings(&mut self, settings: AdjustmentCopySettings) {
        if self.preferences.adjustment_copy_settings == settings {
            return;
        }
        self.preferences.adjustment_copy_settings = settings;
        self.persist_performance_settings();
    }

    pub(crate) fn set_automatic_lens_correction(&mut self, automatic: AutomaticLensCorrection) {
        if self.preferences.automatic_lens_correction == automatic {
            return;
        }
        self.preferences.automatic_lens_correction = automatic;
        self.persist_performance_settings();
    }

    /// Whether photos that open without a sidecar are matched to their
    /// camera's look; answers the setup question too.
    pub(crate) fn set_camera_match_new_photos(&mut self, enabled: bool) {
        if self.preferences.camera_match_new_photos == Some(enabled) {
            return;
        }
        self.preferences.camera_match_new_photos = Some(enabled);
        self.persist_performance_settings();
    }

    pub(crate) fn set_missing_lens_profile_prompt(&mut self, prompt: bool) {
        if self.preferences.missing_lens_profile_prompt == prompt {
            return;
        }
        self.preferences.missing_lens_profile_prompt = prompt;
        self.persist_performance_settings();
    }

    pub(crate) fn set_edited_thumbnail_failure_dialog(&mut self, show: bool) {
        if self.preferences.edited_thumbnail_failure_dialog == show {
            return;
        }
        self.preferences.edited_thumbnail_failure_dialog = show;
        self.persist_performance_settings();
    }

    pub(crate) fn set_new_photo_preset(&mut self, preset: Option<PathBuf>) {
        if self.preferences.new_photo_preset == preset {
            return;
        }
        self.preferences.new_photo_preset = preset;
        self.persist_performance_settings();
    }

    pub(crate) fn set_export_folder(&mut self, folder: crate::export_folders::ExportFolder) {
        if self.preferences.export_folder.choice == folder {
            return;
        }
        self.preferences.export_folder.choice = folder;
        self.persist_performance_settings();
    }

    pub(crate) fn set_export_location(
        &mut self,
        location: crate::export_folders::PublishedExportLocation,
    ) {
        if self.preferences.export_location == location {
            return;
        }
        self.preferences.export_location = location;
        self.persist_performance_settings();
    }

    /// Remembers the folder of `exported`, an image an export dialog's export
    /// saved, for the Last export folder choice.
    pub(in crate::app) fn remember_export_folder(&mut self, exported: &Path) {
        let Some(folder) = exported
            .parent()
            .filter(|folder| !folder.as_os_str().is_empty())
        else {
            return;
        };
        if self.preferences.export_folder.remember(folder) {
            self.persist_performance_settings();
        }
    }

    pub(crate) fn set_edit_replay_detail(&mut self, detail: crate::services::replay::ReplayDetail) {
        if self.preferences.edit_replay_detail == detail {
            return;
        }
        self.preferences.edit_replay_detail = detail;
        self.persist_performance_settings();
    }

    /// Asks for the folder export dialogs open in; it applies once chosen.
    pub(crate) fn choose_export_folder(&mut self) {
        let current = match &self.preferences.export_folder.choice {
            crate::export_folders::ExportFolder::Folder(folder) => Some(folder.clone()),
            crate::export_folders::ExportFolder::LastExport => self
                .preferences
                .export_folder
                .last_export()
                .map(Path::to_path_buf),
            crate::export_folders::ExportFolder::PhotoFolder => None,
        };
        self.choose_settings_folder(current, crate::app::DesktopPickerEvent::ExportFolder);
    }

    /// Opens a native folder dialog at `current`; `event` carries the answer
    /// to `poll_desktop_picker`.
    pub(in crate::app) fn choose_settings_folder(
        &mut self,
        current: Option<PathBuf>,
        event: fn(Option<PathBuf>) -> crate::app::DesktopPickerEvent,
    ) {
        if self.ui.desktop_picker_receiver.is_some() {
            return;
        }
        let mut dialog = crate::platform::FileDialog::new();
        if let Some(folder) = current.filter(|folder| folder.is_dir()) {
            dialog = dialog.set_directory(folder);
        }
        self.ui.desktop_picker_receiver = Some(spawn_ui_worker(&self.egui_ctx, move || {
            event(dialog.pick_folder_on_worker())
        }));
    }

    pub(crate) fn set_library_view(&mut self, view: crate::ui::library::LibraryView) {
        if self.library.set_view(view, &self.egui_ctx) {
            self.persist_performance_settings();
            self.egui_ctx.request_repaint();
        }
    }

    /// Shows the library's active photo in Quick preview.
    pub(crate) fn open_quick_preview(&mut self) {
        self.library.open_quick_preview(&self.egui_ctx);
    }

    pub(crate) fn set_library_sort_order(
        &mut self,
        sort_order: crate::ui::library::LibrarySortOrder,
    ) {
        if self.library.set_sort_order(sort_order) {
            self.persist_performance_settings();
            self.egui_ctx.request_repaint();
        }
    }

    pub(crate) fn set_library_stack_raw_companions(&mut self, stack: bool) {
        if self.library.set_stack_raw_companions(stack) {
            self.persist_performance_settings();
            self.egui_ctx.request_repaint();
        }
    }

    pub(crate) fn set_library_folder_sidebar_open(&mut self, open: bool) {
        if self.library.set_folder_sidebar_open(open) {
            // Desktop windows reopen with the sidebar as it was left.
            if self.caps().is_desktop() {
                self.persist_performance_settings();
            }
            self.egui_ctx.request_repaint();
        }
    }

    /// Shows `folder` of a linked folder, or of the media library for an empty
    /// key, which need not be the one shown.
    pub(crate) fn select_android_library_root_folder(&mut self, root: String, folder: String) {
        if self
            .library
            .select_android_root_folder(root, folder, &self.egui_ctx)
        {
            self.persist_performance_settings();
        }
    }

    /// Shows the top of a linked folder, or of the media library for an empty
    /// key.
    pub(crate) fn select_android_library_root(&mut self, key: String) {
        if self.library.select_android_root(key, &self.egui_ctx) {
            self.persist_performance_settings();
        }
    }

    pub(crate) fn set_develop_filmstrip_open(&mut self, open: bool) {
        if self.develop_ui.filmstrip_open == open {
            return;
        }
        self.develop_ui.filmstrip_open = open;
        if open {
            self.develop_ui.filmstrip_centered = None;
        }
        self.persist_performance_settings();
        self.egui_ctx.request_repaint();
    }

    /// Shows or hides the docked Develop layout's left panel.
    pub(crate) fn set_develop_side_panel_open(&mut self, open: bool) {
        if self.develop_ui.side_panel_open == open {
            return;
        }
        self.develop_ui.side_panel_open = open;
        self.persist_performance_settings();
        self.egui_ctx.request_repaint();
    }

    /// The width `panel` was last dragged to, on a desktop. Phones and
    /// tablets keep the default widths.
    pub(crate) fn saved_panel_width(&self, panel: crate::app::ResizablePanel) -> Option<f32> {
        if self.caps().is_desktop() {
            self.ui.panel_widths.get(panel)
        } else {
            None
        }
    }

    /// Saves `width`, the outer width `panel` was dragged to, on a desktop.
    pub(crate) fn remember_panel_width(
        &mut self,
        panel: crate::app::ResizablePanel,
        width: Option<f32>,
    ) {
        let Some(width) = width.filter(|_| self.caps().is_desktop()) else {
            return;
        };
        if self.ui.panel_widths.set(panel, width) {
            self.persist_performance_settings();
        }
    }

    /// Shows `tab` in the docked Develop layout's left panel.
    pub(crate) fn select_develop_side_panel_tab(&mut self, tab: crate::app::SidePanelTab) {
        if self.develop_ui.side_panel_tab == tab {
            return;
        }
        self.develop_ui.side_panel_tab = tab;
        self.persist_performance_settings();
    }

    /// What the History and Info buttons and keys do in the docked Develop
    /// layout: show `tab` in the left panel, or hide the panel when it shows
    /// `tab` already. Where the panel gives way to the photo, Info opens in
    /// the top bar's popover instead and History does nothing. The overlay
    /// layout has Info in its tool panel and no history.
    pub(crate) fn toggle_develop_side_panel(&mut self, tab: crate::app::SidePanelTab) {
        use crate::ui::layout::{develop_side_panel_fits, DevelopArrangement};
        let ctx = &self.egui_ctx;
        if DevelopArrangement::current(self.caps(), ctx) != DevelopArrangement::Docked {
            return;
        }
        if !develop_side_panel_fits(ctx) {
            if tab == crate::app::SidePanelTab::Info {
                self.develop_ui.info_open = !self.develop_ui.info_open;
            }
            return;
        }
        if self.develop_ui.side_panel_open && self.develop_ui.side_panel_tab == tab {
            self.set_develop_side_panel_open(false);
        } else {
            self.select_develop_side_panel_tab(tab);
            self.set_develop_side_panel_open(true);
        }
    }

    pub(crate) fn select_library_folder(&mut self, folder: PathBuf) {
        if self.library.select_folder(folder, &self.egui_ctx) {
            self.persist_performance_settings();
        }
    }

    /// Shows the pinned `folder`, in the tree open now where it has it and in
    /// that of `root` otherwise.
    pub(crate) fn show_pinned_library_folder(&mut self, root: PathBuf, folder: PathBuf) {
        if self.library.show_folder_below(root, folder, &self.egui_ctx) {
            self.persist_performance_settings();
        }
    }

    pub(crate) fn set_mask_list_placement(
        &mut self,
        placement: crate::performance_settings::MaskListPlacement,
    ) {
        if self.preferences.mask_list_placement != placement {
            self.preferences.mask_list_placement = placement;
            self.persist_performance_settings();
        }
    }

    pub(crate) fn set_mask_list_collapsed(&mut self, collapsed: bool) {
        if self.preferences.mask_list_collapsed != collapsed {
            self.preferences.mask_list_collapsed = collapsed;
            self.persist_performance_settings();
        }
    }

    pub(crate) fn set_mask_list_corner(
        &mut self,
        corner: crate::performance_settings::MaskListCorner,
    ) {
        if self.preferences.mask_list_corner != corner {
            self.preferences.mask_list_corner = corner;
            self.persist_performance_settings();
        }
    }

    pub(crate) fn set_mask_overlay_tint(
        &mut self,
        tint: crate::performance_settings::MaskOverlayTint,
    ) {
        if self.preferences.mask_overlay_tint != tint {
            self.preferences.mask_overlay_tint = tint;
            self.persist_performance_settings();
        }
    }

    pub(crate) fn set_crop_overlay(&mut self, overlay: crate::app::CropOverlay) {
        if self.preferences.crop_overlay != overlay {
            self.preferences.crop_overlay = overlay;
            self.persist_performance_settings();
        }
    }

    /// Shows the crop overlay after the current one in the menu order.
    pub(crate) fn show_next_crop_overlay(&mut self) {
        self.set_crop_overlay(self.preferences.crop_overlay.next());
    }

    /// Turns an asymmetric crop overlay to its next orientation. Does nothing
    /// for a symmetric one, so its saved orientation does not change unseen.
    pub(crate) fn turn_crop_overlay(&mut self) {
        if self.preferences.crop_overlay.turns() {
            self.preferences.crop_overlay_flip = self.preferences.crop_overlay_flip.next();
            self.persist_performance_settings();
        }
    }

    pub(crate) fn persist_performance_settings(&self) -> bool {
        let settings = crate::performance_settings::PerformanceSettings {
            develop_histogram_open: self.develop_ui.histogram_open,
            mask_list_placement: self.preferences.mask_list_placement,
            mask_list_collapsed: self.preferences.mask_list_collapsed,
            mask_list_corner: self.preferences.mask_list_corner,
            mask_overlay_tint: self.preferences.mask_overlay_tint,
            develop_histogram_overlay: self.develop_ui.histogram_overlay,
            tone_curve_overlay_vertical: self.develop_ui.tone_curve_overlay.vertical,
            tone_curve_overlay_sidebar: self.develop_ui.tone_curve_overlay.sidebar,
            app_usage_ms: crate::app::duration_millis_saturating(self.app_usage_duration()),
            raw_cache_files: self.develop.decoded_raws.limit(),
            thumbnail_workers: self.library.thumbnail_worker_count(),
            thumbnail_workers_automatic: self.library.automatic_thumbnail_workers(),
            library_thumbnail_size: self.library.view().thumbnail_size,
            library_square_thumbnails: self.library.view().square_thumbnails,
            always_show_thumbnail_details: self.preferences.always_show_thumbnail_details,
            library_include_subfolders: self.library.view().include_subfolders,
            library_focus_crops: self.library.view().focus_crops,
            library_sort_order: self.library.sort_order(),
            library_stack_raw_companions: self.library.stacks_raw_companions(),
            preview_quality: self.preview.quality,
            preview_full_resolution: self.preview.full_resolution.enabled(),
            interactive_preview_fallback: self.preferences.interactive_preview_fallback,
            show_performance_stats: self.preferences.show_performance_stats,
            image_relative_brush_size: self.preferences.image_relative_brush_size,
            show_develop_navigation_labels: self.preferences.show_develop_navigation_labels,
            portrait_transparency: self.preferences.portrait_transparency,
            reduce_animation: self.preferences.reduce_animation,
            close_other_cards: self.preferences.close_other_cards,
            close_other_preset_groups: self.preferences.close_other_preset_groups,
            develop_card_order: self.preferences.develop_card_order.clone(),
            keyboard_shortcuts: self.preferences.shortcuts.clone(),
            export_name_template: self.preferences.export_name_template.clone(),
            export_format: self.export.format,
            export_color_space: self.export.settings.color_space,
            export_include_rating: self.export.settings.include_rating,
            export_output: crate::performance_settings::SavedExportOutput::of(
                &self.export.settings,
            ),
            export_watermark: self.export.watermark.saved(),
            export_carousel: self.export.carousel.saved(),
            export_frame: self.export.frame.saved(),
            export_folder: self.preferences.export_folder.choice.clone(),
            last_export_folder: self
                .preferences
                .export_folder
                .last_export()
                .map(Path::to_path_buf),
            export_location: self.preferences.export_location,
            edit_replay_detail: self.preferences.edit_replay_detail,
            edit_in_folder: self.preferences.edit_in.folder.clone(),
            edit_in_format: self.preferences.edit_in.format,
            edit_in_color_space: self.preferences.edit_in.color_space,
            edit_in_editors: self.preferences.edit_in.editors.clone(),
            ui_design: self.preferences.ui_design,
            ui_density: self.preferences.ui_density,
            preview_backdrop: self.preferences.preview_backdrop,
            ui_scale: self.preferences.ui_scale,
            develop_sheet_size: if self.caps().is_mobile() {
                SheetSize::Auto
            } else {
                self.preferences.develop_sheet_size
            },
            compare_layout: self.preferences.compare_layout,
            compare_orientation: self.preferences.compare_orientation,
            crop_overlay: self.preferences.crop_overlay,
            crop_overlay_flip: self.preferences.crop_overlay_flip,
            language: self.preferences.language,
            onboarding_completed: self.preferences.onboarding_completed,
            subject_mask_quality_chosen: self.preferences.subject_mask_quality_chosen,
            people_mask_quality_chosen: self.preferences.people_mask_quality_chosen,
            scene_depth_quality_chosen: self.preferences.scene_depth_quality_chosen,
            object_mask_quality_chosen: self.preferences.object_mask_quality_chosen,
            tutorials_enabled: self.preferences.guide.tutorials_enabled,
            seen_tutorials: self.preferences.guide.seen.clone(),
            feature_popups_enabled: self.preferences.guide.popups_enabled,
            auto_check_updates: self.preferences.auto_check_updates,
            github_update_check_allowed: self.preferences.github_update_check_allowed,
            ignored_update_version: self.preferences.ignored_update_version.clone(),
            subject_mask_quality: self.ai.subject_mask_quality,
            people_mask_quality: self.ai.people_mask_quality,
            sky_mask_quality: self.ai.sky_mask_quality,
            object_mask_quality: self.ai.object_mask_quality,
            ai_denoise_quality: self.ai.ai_denoise_quality,
            ai_remove_quality: self.ai.ai_remove_quality,
            scene_depth_quality: self.ai.scene_depth_quality,
            // The default where it is not read.
            ai_gpu_acceleration: self.caps().gpu_ai != GpuAi::Setting || self.ai.gpu_acceleration,
            experimental_gpu_ai: self.caps().gpu_ai == GpuAi::Experimental
                && self.ai.gpu_acceleration,
            onnx_runtime_mode: self.ai.runtime_mode,
            graphics_backend: self.preferences.graphics_backend,
            discord_rich_presence: self.preferences.discord_rich_presence,
            hdd_mode_automatic: self.library.hdd_mode().automatic,
            hdd_mode: self.library.hdd_mode().manual,
            xmp_review_sync: self.preferences.xmp_review.sync,
            xmp_sidecar_name: self.preferences.xmp_review.sidecar_name,
            xmp_label_names: self.preferences.xmp_review.label_names.clone(),
            camera_profile_mode: self.preferences.camera_profile_mode,
            camera_profile_folder: self.preferences.camera_profile_folder.clone(),
            camera_profile_folder_label: self.preferences.camera_profile_folder_label.clone(),
            lut_folder: self.preferences.lut_folder.clone(),
            camera_profile_auto_detect: self.preferences.camera_profile_auto_detect,
            last_camera_profile: self.preferences.last_camera_profile.clone(),
            automatic_lens_correction: self.preferences.automatic_lens_correction.enabled,
            automatic_lens_geometry: self
                .preferences
                .automatic_lens_correction
                .corrections
                .geometry,
            automatic_lens_vignetting: self
                .preferences
                .automatic_lens_correction
                .corrections
                .vignetting,
            missing_lens_profile_prompt: self.preferences.missing_lens_profile_prompt,
            edited_thumbnail_failure_dialog: self.preferences.edited_thumbnail_failure_dialog,
            new_photo_preset: self.preferences.new_photo_preset.clone(),
            preset_amount: self.preferences.preset_amount.get(),
            camera_match_new_photos: self.preferences.camera_match_new_photos,
            adjustment_copy_settings: self.preferences.adjustment_copy_settings,
            last_android_library_folder: self.library.android_folder().to_owned(),
            last_android_library_root: self.library.android_root().to_owned(),
            last_library_folder: self
                .library
                .root_folder()
                .map(|folder| folder.to_path_buf()),
            last_library_selected_folder: self.library.folder().map(|folder| folder.to_path_buf()),
            pinned_library_folders: self.library.pinned_folders().to_vec(),
            library_folder_sidebar_open: self.library.folder_sidebar_open(),
            develop_filmstrip_open: self.develop_ui.filmstrip_open,
            develop_side_panel_open: self.develop_ui.side_panel_open,
            develop_side_panel_tab: self.develop_ui.side_panel_tab,
            panel_widths: self.ui.panel_widths,
            ..Default::default()
        };
        let Some(settings_path) = self.preferences.performance_settings_path.as_deref() else {
            return false;
        };
        match crate::performance_settings::save(Some(settings_path), settings) {
            Ok(()) => true,
            Err(error) => {
                log::warn!("{error}");
                false
            }
        }
    }
}
