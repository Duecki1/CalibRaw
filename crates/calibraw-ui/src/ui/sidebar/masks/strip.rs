use super::*;
use crate::app::{MaskStripActions, MaskStripCommand};
use crate::i18n::tr;

impl Sidebar {
    fn strip_drag_id() -> egui::Id {
        egui::Id::new("mask-strip-drag")
    }

    pub(in crate::ui::sidebar) fn show_masks(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        layout: ScreenLayout,
        frame: &eframe::Frame,
    ) -> Option<egui::Rect> {
        Self::show_ai_update_card(ui, app, frame);

        if app.masks.stack.masks.is_empty() {
            Self::show_first_mask_picker(ui, app, frame);
            return None;
        }

        match layout {
            ScreenLayout::Vertical => {
                Self::show_masks_vertical_details(ui, app, frame);
                None
            }
            ScreenLayout::Horizontal => Self::show_masks_horizontal_details(ui, app, frame),
        }
    }

    /// Without masks, the panel offers the kind tiles directly; a click
    /// creates the first group as the strip's picker does.
    fn show_first_mask_picker(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame) {
        let picked = moduwu_design::section_card(ui, tr("No masks yet"), |ui| {
            ui.add_space(moduwu_design::SPACE_XS);
            super::kind_picker::mask_kind_tiles(ui)
        })
        .inner;
        let Some(kind) = picked else {
            return;
        };
        Self::requesting_new_content(app, frame, |app| {
            let actions = MaskStripActions {
                command: Some(MaskStripCommand::CreateGroup(kind)),
                edits: Vec::new(),
                open_group: None,
            };
            if app.apply_mask_strip_actions(ui.ctx(), frame, actions) {
                Self::refresh_mask_thumbnails(ui, app);
            }
        });
    }

    /// Whether the Develop layout shows the mask card strip: on the Masks
    /// tab once a mask exists. Without masks the panel's kind picker is the
    /// only way to start one, so the strip would only hold its add card.
    pub(crate) fn shows_mask_strip(app: &CalibRawApp) -> bool {
        app.ui.sidebar_tab == SidebarTab::Masks && !app.masks.stack.masks.is_empty()
    }

    /// The panel frame of the strip along the right edge, with side margins
    /// narrow enough for the open group's panel around a group card.
    pub(crate) fn horizontal_mask_strip_frame(ui: &Ui) -> egui::Frame {
        let mut frame = moduwu_design::panel_frame(ui);
        let side = ((Self::HORIZONTAL_MASK_STRIP_WIDTH
            - MaskCardSize::Group.card_size().x
            - 2.0 * OPEN_GROUP_FRAME_MARGIN)
            / 2.0)
            .floor() as i8;
        frame.inner_margin.left = side.min(frame.inner_margin.left);
        frame.inner_margin.right = side.min(frame.inner_margin.right);
        frame
    }

    pub(crate) fn show_vertical_mask_strip(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
    ) {
        Self::show_mask_strip(ui, app, frame, MaskStripOrientation::Horizontal);
    }

    pub(crate) fn show_horizontal_mask_strip(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
    ) {
        Self::show_mask_strip(ui, app, frame, MaskStripOrientation::Vertical);
    }

    fn show_mask_strip(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
        orientation: MaskStripOrientation,
    ) {
        Self::requesting_new_content(app, frame, |app| {
            ui.spacing_mut().item_spacing =
                egui::vec2(moduwu_design::SPACE_XS, moduwu_design::SPACE_XXS);
            app.masks.stack.ensure_selection();
            Self::refresh_mask_thumbnails(ui, app);
            let actions = Self::show_mask_strip_contents(ui, &MaskStripInput::of(app), orientation);
            if app.apply_mask_strip_actions(ui.ctx(), frame, actions) {
                Self::refresh_mask_thumbnails(ui, app);
            }
            Self::show_mask_rename_dialog(ui.ctx(), app);
            Self::show_mask_delete_dialog(ui, app);
        });
    }

    /// Draw the group and sub-mask cards and return what the user changed.
    fn show_mask_strip_contents(
        ui: &mut Ui,
        input: &MaskStripInput<'_>,
        orientation: MaskStripOrientation,
    ) -> MaskStripActions {
        let pointer = ui.input(|input| StripPointer {
            position: input.pointer.interact_pos(),
            down: input.pointer.primary_down(),
            released: input.pointer.primary_released(),
        });
        let mut drag = StripDrag::load(ui.ctx());
        let scroll_source = mask_strip_scroll_source(
            moduwu_design::Metrics::of(ui.ctx()).touch_layout,
            drag.state.is_some(),
        );
        let mut requests = MaskStripRequests::default();
        let mut show_cards = |ui: &mut Ui| {
            if let (Some(_), Some(position)) = (&drag.state, pointer.position) {
                Self::scroll_strip_near_edge(ui, orientation, position);
            }
            Self::show_mask_cards(ui, input, orientation, pointer, &mut drag, &mut requests);
        };
        match orientation {
            MaskStripOrientation::Horizontal => {
                egui::ScrollArea::horizontal()
                    .id_salt("vertical-mask-card-strip")
                    .scroll_source(scroll_source)
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        // Centre the cards across the strip's full height,
                        // which the open group's taller panel needs.
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            show_cards(ui)
                        });
                    });
            }
            MaskStripOrientation::Vertical => {
                egui::ScrollArea::vertical()
                    .id_salt("horizontal-mask-card-strip")
                    .scroll_source(scroll_source)
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.vertical_centered(|ui| show_cards(ui));
                    });
            }
        }

        let drop = drag.finish(ui, pointer);
        MaskStripActions {
            command: requests.command(ui.ctx(), drop),
            edits: requests.edits,
            open_group: drag.open_group,
        }
    }

    fn show_mask_cards(
        ui: &mut Ui,
        input: &MaskStripInput<'_>,
        orientation: MaskStripOrientation,
        pointer: StripPointer,
        drag: &mut StripDrag,
        requests: &mut MaskStripRequests,
    ) {
        ui.add_enabled_ui(input.can_add_group(), |ui| {
            Self::create_mask_group_card(ui, &mut requests.new_mask, orientation);
        });
        ui.add_space(moduwu_design::SPACE_XXS);

        // The strip lists the stack top-down, so the last group comes first.
        // A group drag collapses the sub-masks so only group gaps remain.
        let dragged_group = drag.dragged_group();
        for index in (0..input.masks.len()).rev() {
            if drag.displayed_drop_target == Some(StripDropTarget::Group(index + 1)) {
                Self::show_drop_placeholder(ui, pointer, drag, MaskCardSize::Group);
            }
            if dragged_group == Some(index) {
                continue;
            }
            if dragged_group.is_none() && input.selected_mask == Some(index) {
                Self::open_group_frame(ui, orientation, |ui| {
                    Self::show_mask_group_card(
                        ui,
                        input,
                        index,
                        orientation,
                        pointer,
                        drag,
                        requests,
                    );
                    Self::show_submask_cards(
                        ui,
                        input,
                        index,
                        orientation,
                        pointer,
                        drag,
                        requests,
                    );
                    Self::create_submask_card(ui, &mut requests.add_component, orientation);
                });
                ui.add_space(moduwu_design::SPACE_XXS);
            } else {
                Self::show_mask_group_card(ui, input, index, orientation, pointer, drag, requests);
            }
        }
        if drag.displayed_drop_target == Some(StripDropTarget::Group(0)) {
            Self::show_drop_placeholder(ui, pointer, drag, MaskCardSize::Group);
        }
    }

    /// Lay out the open group's card, its sub-masks and their creation
    /// buttons on one tinted panel, so the sub-masks read as parts of that
    /// group rather than as further groups.
    fn open_group_frame(
        ui: &mut Ui,
        orientation: MaskStripOrientation,
        add_contents: impl FnOnce(&mut Ui),
    ) {
        const STROKE: f32 = 1.0;
        // The strip centres a child across its axis only when it knows the
        // child's size first, so the panel claims its cross size up front.
        let cross = MaskCardSize::Group.card_size()
            + egui::Vec2::splat(2.0 * (OPEN_GROUP_FRAME_MARGIN + STROKE));
        let (desired, inner_layout) = match orientation {
            MaskStripOrientation::Horizontal => (
                egui::vec2(ui.available_width(), cross.y),
                egui::Layout::left_to_right(egui::Align::Center),
            ),
            MaskStripOrientation::Vertical => (
                egui::vec2(cross.x, ui.available_height()),
                egui::Layout::top_down(egui::Align::Center),
            ),
        };
        let visuals = ui.visuals();
        let accent = visuals.selection.bg_fill;
        let frame = egui::Frame::new()
            .fill(visuals.panel_fill.lerp_to_gamma(accent, 0.10))
            .stroke(egui::Stroke::new(STROKE, accent.gamma_multiply(0.55)))
            .corner_radius(8.0)
            .inner_margin(egui::Margin::same(OPEN_GROUP_FRAME_MARGIN as i8));
        ui.allocate_ui_with_layout(desired, egui::Layout::top_down(egui::Align::Min), |ui| {
            frame.show(ui, |ui| {
                ui.with_layout(inner_layout, add_contents);
            });
        });
    }

    /// Scroll toward the end of the strip a dragged card nears, because
    /// touch drags move the card instead of the strip.
    fn scroll_strip_near_edge(ui: &Ui, orientation: MaskStripOrientation, pointer: egui::Pos2) {
        /// Distance from an end, in points, over which the speed ramps up.
        const EDGE: f32 = 40.0;
        /// Points per second with the pointer at or past an end.
        const MAX_SPEED: f32 = 600.0;

        let visible = ui.clip_rect();
        if !visible.expand(EDGE).contains(pointer) {
            return;
        }
        let axis = match orientation {
            MaskStripOrientation::Horizontal => 0,
            MaskStripOrientation::Vertical => 1,
        };
        let (start, end, position) = (visible.min[axis], visible.max[axis], pointer[axis]);
        // Positive moves the content toward the end, revealing the start.
        let push = if position < start + EDGE {
            (start + EDGE - position) / EDGE
        } else if position > end - EDGE {
            (end - EDGE - position) / EDGE
        } else {
            return;
        };
        let dt = ui.input(|input| input.stable_dt).min(0.1);
        let mut delta = egui::Vec2::ZERO;
        delta[axis] = push.clamp(-1.0, 1.0) * MAX_SPEED * dt;
        ui.scroll_with_delta_animation(delta, egui::style::ScrollAnimation::none());
        ui.ctx().request_repaint();
    }

    fn show_mask_group_card(
        ui: &mut Ui,
        input: &MaskStripInput<'_>,
        index: usize,
        orientation: MaskStripOrientation,
        pointer: StripPointer,
        drag: &mut StripDrag,
        requests: &mut MaskStripRequests,
    ) {
        let mask = &input.masks[index];
        let badge = CardBadge::Count(mask.components.len());
        let response = Self::mask_thumbnail_card(
            ui,
            input.group_textures.get(index),
            &mask.name,
            input.selected_mask == Some(index),
            badge,
            mask.enabled,
            MaskCardSize::Group,
        );
        let group_can_drag = input.masks.len() > 1;
        if group_can_drag && response.is_pointer_button_down_on() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        let can_add_group = input.can_add_group();
        // Touch has no secondary click; an overflow button opens the menu.
        let overflow_clicked = moduwu_design::Metrics::of(ui.ctx()).touch_layout && {
            let menu_id = ui.make_persistent_id(("android-mask-group-overflow", index));
            crate::ui::android_overflow_menu(ui, response.rect, menu_id, 22.0, |ui| {
                Self::mask_group_context_menu(ui, mask, can_add_group, index, requests);
            })
            .clicked()
        };
        if response.clicked() && !overflow_clicked {
            requests.select_mask = Some(index);
        }
        if group_can_drag && drag.state.is_none() && card_drag_started(ui, &response) {
            drag.state = Some(StripDragState {
                source: StripDragSource::Group(index),
                source_texture: input.group_textures.get(index).cloned(),
                source_name: mask.name.clone(),
                source_badge: badge,
                source_enabled: mask.enabled,
                hover_group: None,
                drop_target: Some(StripDropTarget::Group(index)),
                target_loss_started: None,
            });
        }
        if let (Some(state), Some(position)) = (&mut drag.state, pointer.position) {
            if response.rect.contains(position) {
                match state.source {
                    StripDragSource::Group(_) => {
                        // The leading half shows the group before this card,
                        // which is above it in the stack.
                        let above = in_leading_half(orientation, response.rect, position);
                        state.drop_target =
                            Some(StripDropTarget::Group(index + usize::from(above)));
                    }
                    StripDragSource::Component { .. } => {
                        paint_drop_highlight(ui, response.rect);
                        drag.hovered_group = Some(index);
                        state.drop_target = Some(StripDropTarget::Component {
                            mask_index: index,
                            insert: mask.components.len(),
                        });
                        match state.hover_group {
                            Some((hovered, started)) if hovered == index => {
                                if started.elapsed() >= std::time::Duration::from_millis(650) {
                                    drag.open_group = Some(index);
                                }
                            }
                            _ => {
                                state.hover_group = Some((index, std::time::Instant::now()));
                            }
                        }
                    }
                }
            }
        }
        // On touch screens a long press drags the card, and its overflow
        // button opens the menu.
        if !moduwu_design::Metrics::of(ui.ctx()).touch_layout {
            moduwu_design::context_menu(&response, |ui| {
                Self::mask_group_context_menu(ui, mask, can_add_group, index, requests);
            });
        }
    }

    fn show_submask_cards(
        ui: &mut Ui,
        input: &MaskStripInput<'_>,
        mask_index: usize,
        orientation: MaskStripOrientation,
        pointer: StripPointer,
        drag: &mut StripDrag,
        requests: &mut MaskStripRequests,
    ) {
        let component_count = input.masks[mask_index].components.len();
        for component_index in 0..component_count {
            let target = StripDropTarget::Component {
                mask_index,
                insert: component_index,
            };
            if drag.displayed_drop_target == Some(target) {
                Self::show_drop_placeholder(ui, pointer, drag, MaskCardSize::Submask);
            }
            let source_is_dragging = drag.state.as_ref().is_some_and(|state| {
                state.source
                    == StripDragSource::Component {
                        mask_index,
                        component_index,
                    }
            });
            if source_is_dragging {
                continue;
            }
            Self::show_submask_card(
                ui,
                input,
                (mask_index, component_index),
                orientation,
                pointer,
                drag,
                requests,
            );
        }
        if matches!(
            drag.displayed_drop_target,
            Some(StripDropTarget::Component { mask_index: mask, insert })
                if mask == mask_index && insert >= component_count
        ) {
            Self::show_drop_placeholder(ui, pointer, drag, MaskCardSize::Submask);
        }
    }

    /// Keep last frame's drop target while the pointer is over its placeholder.
    fn show_drop_placeholder(
        ui: &mut Ui,
        pointer: StripPointer,
        drag: &mut StripDrag,
        card_size: MaskCardSize,
    ) {
        let placeholder = Self::drop_placeholder(ui, card_size);
        if pointer
            .position
            .is_some_and(|position| placeholder.rect.contains(position))
        {
            if let Some(state) = &mut drag.state {
                state.drop_target = drag.displayed_drop_target;
                state.hover_group = None;
            }
        }
    }

    fn show_submask_card(
        ui: &mut Ui,
        input: &MaskStripInput<'_>,
        (mask_index, component_index): (usize, usize),
        orientation: MaskStripOrientation,
        pointer: StripPointer,
        drag: &mut StripDrag,
        requests: &mut MaskStripRequests,
    ) {
        let component_count = input.masks[mask_index].components.len();
        let component = &input.masks[mask_index].components[component_index];
        let component_badge = CardBadge::of_component(component_index, component.combine);
        let response = Self::mask_thumbnail_card(
            ui,
            input.component_textures.get(component_index),
            &component.name,
            input.selected_component == Some(component_index),
            component_badge,
            component.enabled,
            MaskCardSize::Submask,
        );
        let component_can_drag = component_count > 1;
        if component_can_drag && response.is_pointer_button_down_on() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        let menu = SubmaskMenu {
            mask_index,
            component_index,
            can_delete: component_count > 1,
            can_add_component: component_count < MAX_MASK_COMPONENTS,
        };
        let overflow_clicked = moduwu_design::Metrics::of(ui.ctx()).touch_layout && {
            let menu_id =
                ui.make_persistent_id(("android-submask-overflow", mask_index, component_index));
            crate::ui::android_overflow_menu(ui, response.rect, menu_id, 20.0, |ui| {
                Self::submask_context_menu(ui, component, menu, requests);
            })
            .clicked()
        };
        if response.clicked() && !overflow_clicked {
            requests.select_component = Some(component_index);
        }
        if component_can_drag && drag.state.is_none() && card_drag_started(ui, &response) {
            drag.state = Some(StripDragState {
                source: StripDragSource::Component {
                    mask_index,
                    component_index,
                },
                source_texture: input.component_textures.get(component_index).cloned(),
                source_name: component.name.clone(),
                source_badge: component_badge,
                source_enabled: component.enabled,
                hover_group: None,
                drop_target: Some(StripDropTarget::Component {
                    mask_index,
                    insert: component_index,
                }),
                target_loss_started: None,
            });
        }
        if let (Some(state), Some(position)) = (&mut drag.state, pointer.position) {
            if response.rect.contains(position) {
                paint_drop_highlight(ui, response.rect);
                let before = in_leading_half(orientation, response.rect, position);
                state.drop_target = Some(StripDropTarget::Component {
                    mask_index,
                    insert: component_index + usize::from(!before),
                });
                state.hover_group = None;
            }
        }
        // On touch screens a long press drags the card, and its overflow
        // button opens the menu.
        if !moduwu_design::Metrics::of(ui.ctx()).touch_layout {
            moduwu_design::context_menu(&response, |ui| {
                Self::submask_context_menu(ui, component, menu, requests);
            });
        }
    }
}

/// Space between the open group's panel edge and its cards, in points.
const OPEN_GROUP_FRAME_MARGIN: f32 = 4.0;

/// The mask stack and thumbnails the strip shows.
struct MaskStripInput<'a> {
    masks: &'a [LocalMask],
    selected_mask: Option<usize>,
    selected_component: Option<usize>,
    group_textures: &'a [egui::TextureHandle],
    /// Thumbnails of the selected group's sub-masks.
    component_textures: &'a [egui::TextureHandle],
}

impl<'a> MaskStripInput<'a> {
    fn of(app: &'a CalibRawApp) -> Self {
        Self {
            masks: &app.masks.stack.masks,
            selected_mask: app.masks.stack.selected_mask,
            selected_component: app.masks.stack.selected_component,
            group_textures: &app.masks.thumbnail_group_textures,
            component_textures: &app.masks.thumbnail_component_textures,
        }
    }

    fn can_add_group(&self) -> bool {
        self.masks.len() < MAX_LOCAL_MASKS
    }
}

#[derive(Clone, Copy)]
struct StripPointer {
    position: Option<egui::Pos2>,
    down: bool,
    released: bool,
}

/// A group or sub-mask drag across frames, kept in egui memory.
struct StripDrag {
    state: Option<StripDragState>,
    /// Where last frame showed the drop placeholder.
    displayed_drop_target: Option<StripDropTarget>,
    hovered_group: Option<usize>,
    open_group: Option<usize>,
}

impl StripDrag {
    fn load(ctx: &egui::Context) -> Self {
        let mut state = ctx.data(|data| data.get_temp::<StripDragState>(Sidebar::strip_drag_id()));
        let displayed_drop_target = state.as_ref().and_then(|drag| drag.drop_target);
        if let Some(drag) = &mut state {
            drag.drop_target = None;
        }
        Self {
            state,
            displayed_drop_target,
            hovered_group: None,
            open_group: None,
        }
    }

    fn dragged_group(&self) -> Option<usize> {
        match self.state.as_ref()?.source {
            StripDragSource::Group(index) => Some(index),
            StripDragSource::Component { .. } => None,
        }
    }

    /// Keep a briefly lost drop target, paint the floating card, and store
    /// the drag. Returns the drag source and its target when the pointer is
    /// released.
    fn finish(
        &mut self,
        ui: &Ui,
        pointer: StripPointer,
    ) -> Option<(StripDragSource, StripDropTarget)> {
        if let Some(drag) = &mut self.state {
            if drag.drop_target.is_some() {
                drag.target_loss_started = None;
            } else if let Some(previous_target) = self.displayed_drop_target {
                let lost_at = drag
                    .target_loss_started
                    .get_or_insert_with(std::time::Instant::now);
                if lost_at.elapsed() < std::time::Duration::from_millis(120) {
                    drag.drop_target = Some(previous_target);
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(16));
                }
            }
            if self.hovered_group.is_none() && drag.drop_target.is_none() {
                drag.hover_group = None;
            }
            if drag.drop_target.is_none() {
                if let Some(position) = pointer.position {
                    Sidebar::paint_floating_card(ui, drag, position);
                }
            }
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
        }

        let drop = if pointer.released {
            self.state
                .take()
                .and_then(|drag| drag.drop_target.map(|target| (drag.source, target)))
        } else {
            None
        };
        if !pointer.down && !pointer.released {
            self.state = None;
        }
        ui.ctx().data_mut(|data| {
            if let Some(drag) = self.state.clone() {
                data.insert_temp(Sidebar::strip_drag_id(), drag);
            } else {
                data.remove::<StripDragState>(Sidebar::strip_drag_id());
            }
        });
        drop
    }
}

impl MaskStripRequests {
    /// The one structural change of the frame, by priority: a drop, then
    /// copies, then creation, then selection.
    fn command(
        &self,
        ctx: &egui::Context,
        drop: Option<(StripDragSource, StripDropTarget)>,
    ) -> Option<MaskStripCommand> {
        match drop {
            Some((StripDragSource::Group(source_mask), StripDropTarget::Group(target_insert))) => {
                return Some(MaskStripCommand::MoveGroup {
                    source_mask,
                    target_insert,
                });
            }
            Some((
                StripDragSource::Component {
                    mask_index: source_mask,
                    component_index: source_component,
                },
                StripDropTarget::Component {
                    mask_index: target_mask,
                    insert: target_insert,
                },
            )) => {
                return Some(MaskStripCommand::MoveComponent {
                    source_mask,
                    source_component,
                    target_mask,
                    target_insert,
                });
            }
            // A drag only ever targets cards of its own kind.
            Some(_) | None => {}
        }
        if let Some((mask_index, invert)) = self.duplicate_mask {
            return Some(MaskStripCommand::DuplicateGroup { mask_index, invert });
        }
        if let Some(mask_index) = self.paste_mask {
            return Sidebar::copied_mask_group(ctx).map(|mask| MaskStripCommand::PasteGroup {
                mask_index,
                mask: Box::new(mask),
            });
        }
        if let Some((mask_index, component_index, invert)) = self.duplicate_component {
            return Some(MaskStripCommand::DuplicateComponent {
                mask_index,
                component_index,
                invert,
            });
        }
        if let Some((mask_index, component_index)) = self.paste_component {
            return Sidebar::copied_mask_component(ctx).map(|component| {
                MaskStripCommand::PasteComponent {
                    mask_index,
                    component_index,
                    component: Box::new(component),
                }
            });
        }
        if let Some(kind) = self.new_mask {
            return Some(MaskStripCommand::CreateGroup(kind));
        }
        if let Some((kind, combine)) = self.add_component {
            return Some(MaskStripCommand::AddComponent(kind, combine));
        }
        if let Some(mask_index) = self.select_mask {
            return Some(MaskStripCommand::SelectGroup(mask_index));
        }
        self.select_component.map(MaskStripCommand::SelectComponent)
    }
}

/// Whether `position` lies in the half of `rect` that comes first along the strip.
fn in_leading_half(
    orientation: MaskStripOrientation,
    rect: egui::Rect,
    position: egui::Pos2,
) -> bool {
    match orientation {
        MaskStripOrientation::Horizontal => position.x < rect.center().x,
        MaskStripOrientation::Vertical => position.y < rect.center().y,
    }
}

/// Whether a card drag starts. On Android a touch drag scrolls the strip, so a
/// card is picked up by resting a touch on it instead.
fn card_drag_started(ui: &Ui, response: &egui::Response) -> bool {
    /// Matches the hold that shows the original preview.
    const HOLD_SECONDS: f64 = 0.35;

    if !moduwu_design::Metrics::of(ui.ctx()).touch_layout {
        return response.drag_started();
    }
    if !response.is_pointer_button_down_on() {
        return false;
    }
    // A touch that moved first, or rested past a click, is no hold: the
    // strip scroll or the long-touch context menu owns it.
    let held = ui.input(|input| {
        let pointer = &input.pointer;
        pointer
            .could_any_button_be_click()
            .then(|| pointer.press_start_time().map(|start| input.time - start))
            .flatten()
    });
    match held {
        Some(held) if held >= HOLD_SECONDS => true,
        Some(held) => {
            ui.ctx()
                .request_repaint_after_secs((HOLD_SECONDS - held) as f32);
            false
        }
        None => false,
    }
}

fn paint_drop_highlight(ui: &Ui, rect: egui::Rect) {
    ui.painter().rect_stroke(
        rect.shrink(1.0),
        5.0,
        egui::Stroke::new(2.0, ui.visuals().selection.bg_fill),
        egui::StrokeKind::Inside,
    );
}
