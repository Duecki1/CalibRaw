//! Exclusive choices, such as LUTs or camera profiles, whose rows preview on
//! the photo while a pointer rests on them: an inline [`preview_list`] or a
//! [`preview_combo`] dropdown. Both report the row that was clicked and the
//! row under a hovering pointer; the caller decides what a choice means and
//! how its preview renders.
use eframe::egui::{self, Ui};
use moduwu_design::ScrollFade;

/// One row of a [`preview_list`] or [`preview_combo`].
pub(crate) struct PreviewListItem<K> {
    pub(crate) key: K,
    pub(crate) label: String,
    pub(crate) selected: bool,
    /// A disabled row is shown, as a missing choice the photo still uses, but
    /// can be neither clicked nor previewed.
    pub(crate) enabled: bool,
    /// A glyph before the label, for a list row that is not a choice.
    pub(crate) icon: Option<&'static str>,
    /// Weak text after the label of a list row, such as where it is from.
    pub(crate) detail: Option<String>,
}

impl<K> PreviewListItem<K> {
    pub(crate) fn choice(key: K, label: impl Into<String>, selected: bool) -> Self {
        Self {
            key,
            label: label.into(),
            selected,
            enabled: true,
            icon: None,
            detail: None,
        }
    }

    /// The text of a list row, whose accessible name is the text alone.
    fn row_text(&self, ui: &Ui) -> egui::text::LayoutJob {
        let font = egui::TextStyle::Button.resolve(ui.style());
        let mut text = egui::text::LayoutJob::default();
        let indent = if self.icon.is_some() {
            ROW_ICON_COLUMN
        } else {
            0.0
        };
        text.append(
            &self.label,
            indent,
            // The row's own colour, which follows its state.
            egui::TextFormat::simple(font.clone(), egui::Color32::PLACEHOLDER),
        );
        if let Some(detail) = &self.detail {
            text.append(
                detail,
                moduwu_design::SPACE_SM,
                egui::TextFormat::simple(font, ui.visuals().weak_text_color()),
            );
        }
        text
    }
}

pub(crate) struct PreviewListResponse<K> {
    pub(crate) clicked: Option<K>,
    /// The row a hovering pointer rests on. Touches never report one: a tap
    /// applies the choice instead.
    pub(crate) hovered: Option<K>,
}

impl<K> Default for PreviewListResponse<K> {
    fn default() -> Self {
        Self {
            clicked: None,
            hovered: None,
        }
    }
}

/// How tall a [`preview_list`] is at most; shorter when its rows all fit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ListHeight {
    Rows(f32),
    Points(f32),
}

impl ListHeight {
    fn points(self) -> f32 {
        match self {
            Self::Rows(rows) => ROW_PITCH * rows,
            Self::Points(points) => points,
        }
    }

    /// What is left of the height below `rows` [`preview_list_header`]s.
    pub(crate) fn below_headers(self, rows: usize) -> Self {
        Self::Points((self.points() - ROW_PITCH * rows as f32).max(ROW_PITCH))
    }
}

/// Whether the pointer hovers without pressing. A touch or a held button
/// means the pointer is doing something else.
fn pointer_hovers(ui: &Ui) -> bool {
    ui.input(|input| !input.any_touches() && !input.pointer.any_down())
}

/// Whether the pointer hovers without pressing, so resting on a row can
/// preview it. A touch, a held button and an open menu all mean the pointer is
/// doing something else.
pub(crate) fn pointer_previews(ui: &Ui) -> bool {
    pointer_hovers(ui) && !egui::Popup::is_any_open(ui.ctx())
}

/// Vertical gap between two rows of a [`preview_list`], small so they read as
/// one list.
const ROW_GAP: f32 = moduwu_design::SPACE_XXS;

/// The height a [`preview_list`] gives each of its rows, with the gap below.
pub(crate) const ROW_PITCH: f32 = moduwu_design::LIST_ROW_HEIGHT + ROW_GAP;

/// Space a list row keeps for its icon.
const ROW_ICON_COLUMN: f32 = 22.0;

/// Draws `count` items one below another as compact list rows, in a scroll
/// area `height` tall, or shorter when they all fit. A row of
/// [`ListHeight::Rows`] is one item. Only the rows in view are drawn, and one
/// more on either side for the arrow keys to move to, so `item` is asked for
/// those alone. `from_top` scrolls back to the first row.
pub(crate) fn preview_list<K: Clone>(
    ui: &mut Ui,
    id_salt: impl egui::AsIdSalt,
    height: ListHeight,
    from_top: bool,
    count: usize,
    item: impl Fn(usize) -> PreviewListItem<K>,
) -> PreviewListResponse<K> {
    let previews = pointer_previews(ui);
    let height = height.points();
    let mut area = egui::ScrollArea::vertical();
    if from_top {
        area = area.vertical_scroll_offset(0.0);
    }
    area.id_salt(id_salt)
        .max_height(height)
        // A scroll area never grows past the room left in the one around it,
        // which below the fold of the Develop panel is none; without this the
        // list would shrink to egui's 64 px minimum there.
        .min_scrolled_height(height)
        .auto_shrink([false, true])
        .show_viewport_faded(ui, |ui, viewport| {
            ui.set_height((ROW_PITCH * count as f32 - ROW_GAP).max(0.0));
            let first = ((viewport.min.y / ROW_PITCH).floor().max(0.0) as usize)
                .saturating_sub(1)
                .min(count);
            let end = ((viewport.max.y / ROW_PITCH).ceil().max(0.0) as usize + 1).min(count);
            let bounds = ui.max_rect();
            let rows = egui::Rect::from_x_y_ranges(
                bounds.x_range(),
                bounds.top() + ROW_PITCH * first as f32..=bounds.top() + ROW_PITCH * end as f32,
            );
            ui.scope_builder(egui::UiBuilder::new().max_rect(rows), |ui| {
                // A row keeps its id while the list scrolls.
                ui.skip_ahead_auto_ids(first);
                ui.spacing_mut().item_spacing.y = ROW_GAP;
                show_items(ui, (first..end).map(item), previews, show_list_row)
            })
            .inner
        })
        .inner
}

/// Draws `item` as a compact list row outside a [`preview_list`], above it.
pub(crate) fn preview_list_header<K: Clone>(
    ui: &mut Ui,
    item: PreviewListItem<K>,
) -> PreviewListResponse<K> {
    let previews = pointer_previews(ui);
    let mut response = PreviewListResponse::default();
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = ROW_GAP;
        show_item(ui, item, previews, &mut response, show_list_row);
    });
    response
}

fn show_list_row<K>(ui: &mut Ui, item: &PreviewListItem<K>) -> egui::Response {
    let text = item.row_text(ui);
    let content = ui.available_width() - ui.spacing().button_padding.x * 2.0;
    let truncated = ui.painter().layout_job(text.clone()).size().x > content;
    let tip = truncated.then(|| text.text.clone());
    let row = moduwu_design::list_row(ui, text, item.selected, egui::Sense::click());
    if let Some(icon) = item.icon {
        let column = egui::Rect::from_min_size(
            row.rect.left_top() + egui::vec2(ui.spacing().button_padding.x, 0.0),
            egui::vec2(ROW_ICON_COLUMN - moduwu_design::SPACE_XS, row.rect.height()),
        );
        moduwu_design::Glyph::from(icon).paint_in(
            ui.painter(),
            column,
            moduwu_design::BUTTON_ICON_SIZE,
            ui.style().interact(&row).text_color(),
        );
    }
    match tip {
        Some(tip) => row.on_hover_text(tip),
        None => row,
    }
}

/// A full-width dropdown of `items` whose closed field reads the selected
/// row. Resting the pointer on a row of the open menu reports it as hovered.
pub(crate) fn preview_combo<K: Clone>(
    ui: &mut Ui,
    id_salt: impl egui::AsIdSalt,
    items: Vec<PreviewListItem<K>>,
) -> PreviewListResponse<K> {
    let selected_text = items
        .iter()
        .find(|item| item.selected)
        .map(|item| item.label.clone())
        .unwrap_or_default();
    // The open menu is this dropdown's own, so only the pointer decides.
    let previews = pointer_hovers(ui);
    let mut response = PreviewListResponse::default();
    moduwu_design::combo_box(id_salt, selected_text, ui.available_width()).show_ui(ui, |ui| {
        response = show_items(ui, items, previews, |ui, item| {
            let row = ui.add(moduwu_design::MenuItem::new(&item.label).selected(item.selected));
            if row.clicked() {
                ui.close();
            }
            row
        });
    });
    response
}

/// Draws `items` one below another, each with `row`, and reports the clicked
/// row and, when `previews`, the hovered one.
fn show_items<K: Clone>(
    ui: &mut Ui,
    items: impl IntoIterator<Item = PreviewListItem<K>>,
    previews: bool,
    mut row: impl FnMut(&mut Ui, &PreviewListItem<K>) -> egui::Response,
) -> PreviewListResponse<K> {
    let mut response = PreviewListResponse::default();
    for item in items {
        show_item(ui, item, previews, &mut response, &mut row);
    }
    response
}

/// Draws `item` with `row` and records it in `response` when it is clicked
/// or, when `previews`, hovered or focused: the keyboard previews the row it
/// rests on as the pointer does. egui focuses a row only from the keyboard.
fn show_item<K: Clone>(
    ui: &mut Ui,
    item: PreviewListItem<K>,
    previews: bool,
    response: &mut PreviewListResponse<K>,
    row: impl FnOnce(&mut Ui, &PreviewListItem<K>) -> egui::Response,
) {
    let shown = ui.add_enabled_ui(item.enabled, |ui| row(ui, &item)).inner;
    if shown.clicked() {
        response.clicked = Some(item.key.clone());
    }
    if previews && (shown.hovered() || shown.has_focus()) && item.enabled {
        response.hovered = Some(item.key);
    }
}
