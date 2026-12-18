use super::list::{
    component_group, component_row, mask_row, ComponentThumbnail, MaskListMetrics, MaskListStyle,
    SELECTED_ROW_TINT,
};
use super::thumbnails::{strip_card_size, strip_thumbnail_size, thumbnail_size};
use super::*;
use crate::app::{MaskStripActions, MaskStripCommand};
use moduwu_design::ScrollFade;

/// How the selected mask's components draw: as rows `height` points tall
/// (the desktop list), or as cards after their mask in a mask strip.
#[derive(Clone, Copy, PartialEq)]
enum ComponentLayout {
    Rows(f32),
    Cards,
}

impl Sidebar {
    fn strip_drag_id() -> egui::Id {
        egui::Id::new("mask-strip-drag")
    }

    pub(in crate::ui::sidebar) fn show_masks(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        layout: ScreenLayout,
        frame: &eframe::Frame,
    ) {
        // The overlay layout's mask selector, New mask included, is the
        // sheet's context bar; without masks the panel offers every kind.
        if app.masks.stack.masks.is_empty() {
            Self::show_mask_start(ui, app, frame);
            return;
        }
        let sheet = crate::ui::layout::DevelopArrangement::current(app.caps(), ui.ctx())
            == crate::ui::layout::DevelopArrangement::Overlay;
        let top = ui.cursor().top();

        match layout {
            ScreenLayout::Vertical => {
                Self::show_masks_vertical_details(ui, app, frame);
                // The Mask tab ends with the overlay colour and switch.
                if sheet && app.develop_ui.mask_section == MaskSection::Properties {
                    moduwu_design::section_divider(ui);
                    ui.add_space(crate::ui::layout::panel_padding(ui.ctx()) * 0.5);
                    Self::show_mask_overlay_controls(ui, app);
                }
            }
            ScreenLayout::Horizontal => {
                Self::show_masks_horizontal_details(ui, app, frame);
                if sheet {
                    moduwu_design::section_divider(ui);
                    ui.add_space(crate::ui::layout::panel_padding(ui.ctx()) * 0.5);
                    Self::show_mask_overlay_controls(ui, app);
                }
            }
        }
        anchors::mark_block(ui, Anchor::MaskAdjustments, top);
    }

    /// The Masks panel of a photo without masks: every kind as a tile, the
    /// most used larger, each creating its mask as New mask's picker does.
    fn show_mask_start(ui: &mut Ui, app: &mut CalibRawApp, frame: &eframe::Frame) {
        let tiles = ui.scope(|ui| {
            ui.add_space(moduwu_design::SPACE_XS);
            kind_picker::mask_start_tiles(ui)
        });
        anchors::mark(ui, Anchor::MaskKinds, tiles.response.rect);
        let picked = tiles.inner;
        let Some(kind) = picked else {
            return;
        };
        Self::requesting_new_content(app, frame, |app| {
            Self::apply_mask_list_actions(
                ui,
                app,
                frame,
                MaskStripActions {
                    command: Some(MaskStripCommand::CreateGroup(kind)),
                    ..MaskStripActions::default()
                },
            );
        });
    }

    /// The overlay layout's mask selector: the mask strip across `ui`, at
    /// the top of the sheet.
    pub(in crate::ui::sidebar) fn show_mask_selector(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
    ) {
        let rect = ui
            .max_rect()
            .shrink2(egui::vec2(moduwu_design::SPACE_SM, 0.0));
        anchors::mark(ui, Anchor::MaskList, rect);
        let mut strip = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        Self::show_mask_strip(
            &mut strip,
            app,
            frame,
            MaskListStyle::Strip(MaskStripOrientation::Horizontal),
        );
    }

    /// The masks as `style` draws them, with their drags and dialogs.
    /// Returns the height all the cards take, those scrolled out of view
    /// included.
    pub(super) fn show_mask_strip(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
        style: MaskListStyle,
    ) -> f32 {
        Self::requesting_new_content(app, frame, |app| {
            ui.spacing_mut().item_spacing =
                egui::vec2(moduwu_design::SPACE_XS, moduwu_design::SPACE_XXS);
            app.masks.stack.ensure_selection();
            Self::refresh_mask_thumbnails(ui, app);
            let mut input = MaskStripInput::of(ui.ctx(), app, style.orientation());
            let selection = (input.selected_mask, input.selected_component);
            let revealed_id = egui::Id::new("mask-selector-revealed");
            input.reveal_selected = style == MaskListStyle::Strip(MaskStripOrientation::Horizontal)
                && ui.data(|data| data.get_temp::<MaskSelection>(revealed_id)) != Some(selection);
            if input.reveal_selected {
                ui.data_mut(|data| data.insert_temp(revealed_id, selection));
            }
            let (actions, height, open_settings) =
                Self::show_mask_strip_contents(ui, &input, style);
            Self::apply_mask_list_actions(ui, app, frame, actions);
            if open_settings {
                app.develop_ui.mask_section = MaskSection::Properties;
                app.develop_ui.mask_effect_component = None;
            }
            Self::show_mask_rename_dialog(ui.ctx(), app);
            Self::show_mask_delete_dialog(ui, app);
            height
        })
    }

    pub(super) fn apply_mask_list_actions(
        ui: &mut Ui,
        app: &mut CalibRawApp,
        frame: &eframe::Frame,
        actions: MaskStripActions,
    ) {
        let select_mask = matches!(
            actions.command,
            Some(
                MaskStripCommand::CreateGroup(_)
                    | MaskStripCommand::SelectGroup(_)
                    | MaskStripCommand::AddComponent(..)
            )
        );
        if app.apply_mask_strip_actions(ui.ctx(), frame, actions) {
            Self::refresh_mask_thumbnails(ui, app);
        }
        if select_mask {
            app.develop_ui.mask_section = MaskSection::Properties;
            app.develop_ui.mask_effect_component = None;
        }
    }

    /// Draw the group and sub-mask cards and return what the user changed,
    /// the height the cards took, and whether a tap on the selected component
    /// asks for its settings.
    fn show_mask_strip_contents(
        ui: &mut Ui,
        input: &MaskStripInput<'_>,
        style: MaskListStyle,
    ) -> (MaskStripActions, f32, bool) {
        let orientation = style.orientation();
        let pointer = StripPointer::of(ui);
        let mut drag = StripDrag::load(ui.ctx(), Self::strip_drag_id());
        let scroll_source = mask_strip_scroll_source(
            moduwu_design::Metrics::of(ui.ctx()).touch_layout,
            drag.state.is_some(),
        );
        // The list's header offers New mask; the strip shows it first.
        let mut requests = MaskStripRequests::default();
        let mut show_cards = |ui: &mut Ui| {
            if let (Some(_), Some(position)) = (&drag.state, pointer.position) {
                Self::scroll_strip_near_edge(ui, orientation, position);
            }
            Self::show_mask_cards(ui, input, style, pointer, &mut drag, &mut requests)
        };
        let height = match orientation {
            MaskStripOrientation::Horizontal => {
                let full = ui.available_rect_before_wrap();
                let mut row = ui.new_child(egui::UiBuilder::new().max_rect(full));
                row.shrink_clip_rect(full);
                egui::ScrollArea::horizontal()
                    .id_salt("vertical-mask-card-strip")
                    .scroll_source(scroll_source)
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .auto_shrink([false, false])
                    .show_faded(&mut row, |ui| {
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            show_cards(ui)
                        });
                    });
                ui.advance_cursor_after_rect(full);
                full.height()
            }
            MaskStripOrientation::Vertical => {
                ui.spacing_mut().scroll = moduwu_design::solid_scroll_style(ui);
                egui::ScrollArea::vertical()
                    .id_salt("desktop-mask-list-scroll")
                    .scroll_source(scroll_source)
                    .scroll_bar_visibility(if style == MaskListStyle::Rows {
                        egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded
                    } else {
                        egui::scroll_area::ScrollBarVisibility::AlwaysHidden
                    })
                    // As tall as its cards, so the list's last row follows
                    // them.
                    .auto_shrink([false, true])
                    .show_faded(ui, |ui| {
                        if style == MaskListStyle::Rows {
                            return show_cards(ui);
                        }
                        // The side strip centres its cards across it.
                        ui.vertical_centered(|ui| {
                            ui.spacing_mut().item_spacing.y = moduwu_design::SPACE_XS;
                            show_cards(ui)
                        });
                    })
                    .content_size
                    .y
            }
        };

        let drop = drag.finish(ui, pointer);
        let open_settings = requests.open_component_settings;
        let actions = MaskStripActions {
            command: requests.command(ui.ctx(), drop),
            edits: requests.edits,
            open_group: drag.open_group,
        };
        (actions, height, open_settings)
    }

    /// Draw a card per mask, the last mask first.
    fn show_mask_cards(
        ui: &mut Ui,
        input: &MaskStripInput<'_>,
        style: MaskListStyle,
        pointer: StripPointer,
        drag: &mut StripDrag,
        requests: &mut MaskStripRequests,
    ) {
        let group_placeholder = match style {
            MaskListStyle::Rows => MaskCardSize::Group.card_size(),
            MaskListStyle::Strip(_) => input.strip_placeholder(input.strip_tiles.thumbnail),
        };
        let strip = matches!(style, MaskListStyle::Strip(_));
        if strip {
            requests.new_mask =
                kind_picker::new_mask(ui, Some(input.strip_tiles), input.can_add_group());
        }
        let dragged_group = drag.dragged_group();
        for index in (0..input.masks.len()).rev() {
            if drag.displayed_drop_target == Some(StripDropTarget::Group(index + 1)) {
                Self::show_drop_placeholder(ui, pointer, drag, group_placeholder);
            }
            if dragged_group == Some(index) {
                continue;
            }
            ui.push_id(("mask-group-row", index), |ui| {
                let open = dragged_group.is_none() && input.selected_mask == Some(index);
                if strip {
                    // A mask strip opens the selected mask in place: its
                    // card, its components and Add on one surface.
                    if !open {
                        Self::show_mask_group_card(
                            ui, input, index, style, pointer, drag, requests,
                        );
                        return;
                    }
                    open_mask_frame(ui, input.strip_tiles, |ui| {
                        let card = Self::show_mask_group_card(
                            ui, input, index, style, pointer, drag, requests,
                        );
                        if input.reveal_selected && input.selected_component.is_none() {
                            card.scroll_to_me(None);
                        }
                        Self::show_submask_cards(
                            ui,
                            input,
                            index,
                            ComponentLayout::Cards,
                            pointer,
                            drag,
                            requests,
                        );
                        requests.add_component = kind_picker::add_component_buttons(
                            ui,
                            input.masks[index].components.len() < MAX_MASK_COMPONENTS,
                            kind_picker::AddComponentStyle::Tiles(input.strip_tiles),
                        );
                    });
                    return;
                }
                // The floating list and the column open the selected mask:
                // its components indented below its row.
                Self::show_mask_group_card(ui, input, index, style, pointer, drag, requests);
                if open {
                    let row = MaskListMetrics::of(ui.ctx()).component_row;
                    ui.add_space(moduwu_design::SPACE_XXS);
                    component_group(ui, |ui| {
                        Self::show_submask_cards(
                            ui,
                            input,
                            index,
                            ComponentLayout::Rows(row),
                            pointer,
                            drag,
                            requests,
                        );
                        requests.add_component = kind_picker::add_component_buttons(
                            ui,
                            input.masks[index].components.len() < MAX_MASK_COMPONENTS,
                            kind_picker::AddComponentStyle::Row(row),
                        );
                    });
                    ui.add_space(moduwu_design::SPACE_XS);
                }
            });
        }
        if drag.displayed_drop_target == Some(StripDropTarget::Group(0)) {
            Self::show_drop_placeholder(ui, pointer, drag, group_placeholder);
        }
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

    /// A mask's row in the list (`style` Rows), or its thumbnail in a mask
    /// strip. Returns the card's response.
    #[allow(clippy::too_many_arguments)]
    fn show_mask_group_card(
        ui: &mut Ui,
        input: &MaskStripInput<'_>,
        index: usize,
        style: MaskListStyle,
        pointer: StripPointer,
        drag: &mut StripDrag,
        requests: &mut MaskStripRequests,
    ) -> egui::Response {
        let mask = &input.masks[index];
        let badge = CardBadge::Count(mask.components.len());
        let selected = input.selected_mask == Some(index);
        let thumbnail = input.group_textures.get(index);
        let can_add_group = input.can_add_group();
        let can_export = input.can_export;
        let response = if style == MaskListStyle::Rows {
            let paint_thumbnail = |painter: &egui::Painter, rect: egui::Rect, radius: f32| {
                Self::paint_mask_cover_thumbnail(
                    painter,
                    rect,
                    input.photo,
                    thumbnail,
                    mask.enabled,
                    input.tint,
                    radius,
                );
            };
            let menu = |ui: &mut Ui| {
                Self::mask_group_context_menu(ui, mask, can_add_group, can_export, index, requests)
            };
            let (selection, eye_clicked) = mask_row(
                ui,
                &mask.name,
                selected,
                mask.enabled,
                thumbnail_size(
                    input.photo,
                    MaskListMetrics::of(ui.ctx()).mask_thumbnail_area,
                ),
                paint_thumbnail,
                menu,
            );
            if eye_clicked {
                requests.edits.push(MaskStripEdit::SetGroupEnabled {
                    mask_index: index,
                    enabled: !mask.enabled,
                });
            }
            selection
        } else {
            Self::mask_thumbnail_card(
                ui,
                input.strip_tiles,
                input.photo,
                thumbnail,
                &mask.name,
                selected,
                mask.enabled,
                input.tint,
            )
        };
        if selected {
            anchors::mark(ui, Anchor::MaskMenu, response.rect);
        }
        let group_can_drag = input.masks.len() > 1;
        if group_can_drag && response.is_pointer_button_down_on() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        if card_tapped(ui, &response) {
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
            if response.interact_rect.contains(position) {
                match state.source {
                    StripDragSource::Group(_) => {
                        // The leading half shows the group before this card,
                        // which is above it in the stack.
                        let above = in_leading_half(style.orientation(), response.rect, position);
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
        Self::delete_on_key(&response, MaskDeleteTarget::Group(index), &mask.name);
        // A secondary click opens the menu, and on touch screens a long press.
        moduwu_design::context_menu(&response, |ui| {
            Self::mask_group_context_menu(ui, mask, can_add_group, can_export, index, requests);
        });
        response
    }

    fn show_submask_cards(
        ui: &mut Ui,
        input: &MaskStripInput<'_>,
        mask_index: usize,
        layout: ComponentLayout,
        pointer: StripPointer,
        drag: &mut StripDrag,
        requests: &mut MaskStripRequests,
    ) {
        let component_count = input.masks[mask_index].components.len();
        let placeholder = match layout {
            ComponentLayout::Rows(_) => MaskCardSize::Submask.card_size(),
            ComponentLayout::Cards => {
                input.strip_placeholder(input.strip_tiles.component_thumbnail)
            }
        };
        for component_index in 0..component_count {
            let target = StripDropTarget::Component {
                mask_index,
                insert: component_index,
            };
            if drag.displayed_drop_target == Some(target) {
                Self::show_drop_placeholder(ui, pointer, drag, placeholder);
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
            ui.push_id(("mask-component-row", mask_index, component_index), |ui| {
                Self::show_submask_card(
                    ui,
                    input,
                    (mask_index, component_index),
                    layout,
                    pointer,
                    drag,
                    requests,
                );
            });
        }
        if matches!(
            drag.displayed_drop_target,
            Some(StripDropTarget::Component { mask_index: mask, insert })
                if mask == mask_index && insert >= component_count
        ) {
            Self::show_drop_placeholder(ui, pointer, drag, placeholder);
        }
    }

    /// Keep last frame's drop target while the pointer is over its placeholder.
    fn show_drop_placeholder(
        ui: &mut Ui,
        pointer: StripPointer,
        drag: &mut StripDrag,
        size: egui::Vec2,
    ) {
        let placeholder = Self::drop_placeholder(ui, size);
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
        layout: ComponentLayout,
        pointer: StripPointer,
        drag: &mut StripDrag,
        requests: &mut MaskStripRequests,
    ) {
        let component_count = input.masks[mask_index].components.len();
        let component = &input.masks[mask_index].components[component_index];
        let component_badge = CardBadge::of_component(component_index, component.combine);
        let menu = SubmaskMenu {
            mask_index,
            component_index,
            can_delete: component_count > 1,
            can_add_component: component_count < MAX_MASK_COMPONENTS,
        };
        let selected = input.selected_component == Some(component_index);
        let (response, eye_clicked) = match layout {
            ComponentLayout::Rows(height) => component_row(
                ui,
                &component.name,
                selected,
                component.enabled,
                height,
                ComponentThumbnail {
                    combine: (component_index > 0).then_some(component.combine),
                    size: thumbnail_size(
                        input.photo,
                        MaskListMetrics::of(ui.ctx()).component_thumbnail_area,
                    ),
                    paint: |painter: &egui::Painter, rect: egui::Rect| {
                        Self::paint_mask_cover_thumbnail(
                            painter,
                            rect,
                            input.photo,
                            input.component_textures.get(component_index),
                            component.enabled,
                            input.tint,
                            Self::COVER_RADIUS,
                        );
                    },
                },
            ),
            ComponentLayout::Cards => (
                Self::component_thumbnail_card(
                    ui,
                    input.strip_tiles,
                    &component.name,
                    input.photo,
                    (component_index > 0).then_some(component.combine),
                    selected,
                    component.enabled,
                    |painter, rect| {
                        Self::paint_mask_cover_thumbnail(
                            painter,
                            rect,
                            input.photo,
                            input.component_textures.get(component_index),
                            component.enabled,
                            input.tint,
                            Self::COVER_RADIUS,
                        );
                    },
                ),
                false,
            ),
        };
        if input.reveal_selected && selected && layout == ComponentLayout::Cards {
            response.scroll_to_me(None);
        }
        let component_can_drag = component_count > 1;
        if component_can_drag && response.is_pointer_button_down_on() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        if eye_clicked {
            requests.edits.push(MaskStripEdit::SetComponentEnabled {
                mask_index,
                component_index,
                enabled: !component.enabled,
            });
        }
        if card_tapped(ui, &response) {
            // In the strip, a tap selects the component and keeps the
            // sheet's tab; a tap on the selected one opens its settings.
            if layout == ComponentLayout::Cards && selected {
                requests.open_component_settings = true;
            } else {
                requests.select_component = Some(component_index);
            }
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
            if response.interact_rect.contains(position)
                && matches!(state.source, StripDragSource::Component { .. })
            {
                paint_drop_highlight(ui, response.rect);
                let orientation = match layout {
                    ComponentLayout::Rows(_) => MaskStripOrientation::Vertical,
                    ComponentLayout::Cards => input.strip_tiles.orientation,
                };
                let before = in_leading_half(orientation, response.rect, position);
                state.drop_target = Some(StripDropTarget::Component {
                    mask_index,
                    insert: component_index + usize::from(!before),
                });
                state.hover_group = None;
            }
        }
        if menu.can_delete {
            let target = MaskDeleteTarget::Component {
                mask_index,
                component_index,
            };
            Self::delete_on_key(&response, target, &component.name);
        }
        // A secondary click opens the menu, and on touch screens a long press.
        moduwu_design::context_menu(&response, |ui| {
            Self::submask_context_menu(ui, component, menu, requests);
        });
    }
}

/// The mask stack and thumbnails the strip shows.
struct MaskStripInput<'a> {
    masks: &'a [LocalMask],
    selected_mask: Option<usize>,
    selected_component: Option<usize>,
    photo: Option<(egui::TextureId, [u32; 2])>,
    group_textures: &'a [egui::TextureHandle],
    /// Thumbnails of the selected group's sub-masks.
    component_textures: &'a [egui::TextureHandle],
    /// The colour thumbnails show coverage in: the whole-mask overlay colour.
    tint: egui::Color32,
    /// A mask strip's direction, card depth and tile sizes.
    strip_tiles: kind_picker::StripTiles,
    /// The selection changed since the mask selector last showed it: scroll
    /// to the selected card.
    reveal_selected: bool,
    /// Masks can be exported now ([`CalibRawApp::can_export`]).
    can_export: bool,
}

/// The selected mask and component.
type MaskSelection = (Option<usize>, Option<usize>);

impl<'a> MaskStripInput<'a> {
    fn of(ctx: &egui::Context, app: &'a CalibRawApp, orientation: MaskStripOrientation) -> Self {
        Self {
            masks: &app.masks.stack.masks,
            selected_mask: app.masks.stack.selected_mask,
            selected_component: app.masks.stack.selected_component,
            photo: Sidebar::mask_photo(app),
            group_textures: &app.masks.thumbnail_group_textures,
            component_textures: &app.masks.thumbnail_component_textures,
            tint: app
                .preferences
                .mask_overlay_tint
                .color()
                .unwrap_or(crate::ui::theme::MASK_ADD),
            strip_tiles: Sidebar::strip_tiles(
                ctx,
                orientation,
                Sidebar::mask_photo(app),
                super::list::pickers_open_left(app),
            ),
            reveal_selected: false,
            can_export: app.can_export(),
        }
    }

    /// The size of the card a dragged one would take in a mask strip, whose
    /// thumbnails of its kind are `depth` points across the strip.
    fn strip_placeholder(&self, depth: f32) -> egui::Vec2 {
        let thumbnail = strip_thumbnail_size(self.photo, depth, self.strip_tiles.orientation);
        strip_card_size(self.strip_tiles, thumbnail)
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

impl StripPointer {
    fn of(ui: &Ui) -> Self {
        ui.input(|input| Self {
            position: input.pointer.interact_pos(),
            down: input.pointer.primary_down(),
            released: input.pointer.primary_released(),
        })
    }
}

/// A group or component drag across frames, kept in egui memory.
struct StripDrag {
    id: egui::Id,
    state: Option<StripDragState>,
    /// Where last frame showed the drop placeholder.
    displayed_drop_target: Option<StripDropTarget>,
    hovered_group: Option<usize>,
    open_group: Option<usize>,
}

impl StripDrag {
    fn load(ctx: &egui::Context, id: egui::Id) -> Self {
        let mut state = ctx.data(|data| data.get_temp::<StripDragState>(id));
        let displayed_drop_target = state.as_ref().and_then(|drag| drag.drop_target);
        if let Some(drag) = &mut state {
            drag.drop_target = None;
        }
        Self {
            id,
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
                data.insert_temp(self.id, drag);
            } else {
                data.remove::<StripDragState>(self.id);
            }
        });
        drop
    }
}

impl MaskStripRequests {
    /// The one structural change of the frame, by priority: a drop, then
    /// copies, then creation, then selection.
    pub(super) fn command(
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
        if let Some(mask_index) = self.export_mask {
            return Some(MaskStripCommand::ExportGroup { mask_index });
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

/// Whether a card drag starts. Only a pointer drags cards: on touch screens
/// a drag scrolls the strip and a long press opens the card's menu.
fn card_drag_started(ui: &Ui, response: &egui::Response) -> bool {
    !moduwu_design::Metrics::of(ui.ctx()).touch_layout && response.drag_started()
}

/// Whether `response`'s card was tapped. Lifting a long press, which opened
/// the card's menu, is no tap.
fn card_tapped(ui: &Ui, response: &egui::Response) -> bool {
    response.clicked() && !moduwu_design::touch_hold(ui.ctx()).suppress_tap
}

fn paint_drop_highlight(ui: &Ui, rect: egui::Rect) {
    ui.painter().rect_stroke(
        rect.shrink(1.0),
        5.0,
        egui::Stroke::new(2.0, ui.visuals().selection.bg_fill),
        egui::StrokeKind::Inside,
    );
}

/// Lays out the selected mask's card, its component cards and Add, Subtract
/// and Intersect on one surface in a mask strip (`strip`), tinted like a selected row, so the
/// components read as that mask's parts.
fn open_mask_frame(
    ui: &mut Ui,
    strip: kind_picker::StripTiles,
    add_contents: impl FnOnce(&mut Ui),
) {
    /// Space between the surface's edge and the cards across the side strip;
    /// the mask selector, a slimmer bar, keeps one point.
    const MARGIN: i8 = 3;
    const SELECTOR_MARGIN: i8 = 1;
    /// The same along it.
    const END_MARGIN: i8 = 2;
    let radius = moduwu_design::Metrics::of(ui.ctx()).card_radius * 0.75;
    let frame = egui::Frame::new()
        .fill(
            ui.visuals()
                .selection
                .bg_fill
                .gamma_multiply(SELECTED_ROW_TINT),
        )
        .corner_radius(radius);
    match strip.orientation {
        MaskStripOrientation::Horizontal => {
            // The strip centres a child across it only when it knows the
            // child's height first, so the surface claims it up front.
            let height = strip.card_depth + 2.0 * f32::from(SELECTOR_MARGIN);
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    frame
                        .inner_margin(egui::Margin::symmetric(END_MARGIN, SELECTOR_MARGIN))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = moduwu_design::SPACE_XXS;
                                add_contents(ui);
                            });
                        });
                },
            );
        }
        MaskStripOrientation::Vertical => {
            frame
                .inner_margin(egui::Margin::symmetric(MARGIN, END_MARGIN))
                .show(ui, |ui| {
                    // Across the whole strip, as the mask selector's
                    // surface spans its height.
                    ui.set_width(strip.card_depth);
                    ui.vertical_centered(|ui| {
                        ui.spacing_mut().item_spacing.y = moduwu_design::SPACE_XXS;
                        add_contents(ui);
                    });
                });
        }
    }
}
