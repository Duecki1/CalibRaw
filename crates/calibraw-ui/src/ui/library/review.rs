use super::hover::BUTTON_HIGHLIGHT_RADIUS;
use super::*;
use crate::app::{KeyFocus, Shortcuts};
use crate::i18n::{tr, tr_fmt};
use crate::sidecar::{ColorLabel, PhotoFlag, PhotoReview};
use crate::ui::{photo_contents, theme};
use moduwu_design::GlyphPlace;

const STAR_COLOR: Color32 = Color32::from_rgb(234, 195, 112);
const STAR_PREVIEW_COLOR: Color32 = Color32::from_rgb(255, 232, 183);
const MUTED: Color32 = Color32::from_rgb(137, 145, 155);
/// The label colors the histogram's channels have no color for.
const LABEL_YELLOW: Color32 = Color32::from_rgb(236, 200, 72);
const LABEL_PURPLE: Color32 = Color32::from_rgb(176, 120, 232);
const EDITOR_WIDTH: f32 = 196.0;

/// How a rating, flag or label control or key changes a photo's review.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReviewChange {
    /// Sets the rating; 0 clears it.
    Rating(u8),
    /// Raises or lowers the rating by one star, within 0–5.
    StepRating(i8),
    Flag(PhotoFlag),
    /// Picks a photo that is not picked and unflags a picked one.
    TogglePick,
    /// Sets the color label; [`ColorLabel::None`] clears it.
    Label(ColorLabel),
}

impl ReviewChange {
    pub(crate) fn apply(self, mut review: PhotoReview) -> PhotoReview {
        match self {
            Self::Rating(rating) => review.rating = rating.min(5),
            Self::StepRating(step) => {
                review.rating = review.rating.saturating_add_signed(step).min(5)
            }
            Self::Flag(flag) => review.flag = flag,
            Self::TogglePick => {
                review.flag = if review.flag == PhotoFlag::Picked {
                    PhotoFlag::Unflagged
                } else {
                    PhotoFlag::Picked
                };
            }
            Self::Label(label) => review.label = label,
        }
        review
    }
}

/// A rating, flag or label key press.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ReviewKey {
    pub(crate) change: ReviewChange,
    /// Shift was held: after the change, move on to the next photo.
    pub(crate) advance: bool,
}

/// Takes this frame's first review key press, matched as
/// [`Shortcuts::take_review`] describes.
pub(crate) fn take_review_key(
    ctx: &egui::Context,
    shortcuts: &Shortcuts,
    focus: KeyFocus,
) -> Option<ReviewKey> {
    let (action, advance) = ctx.input_mut(|input| shortcuts.take_review(input, focus))?;
    Some(ReviewKey {
        change: action.review_change()?,
        advance,
    })
}

/// The confirmation shown briefly after a review key.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ReviewFeedback {
    /// For one photo, the rating or flag it now has.
    change: ReviewChange,
    count: usize,
    shown_at: f64,
}

impl ReviewFeedback {
    pub(crate) fn new(
        change: ReviewChange,
        count: usize,
        single_result: Option<PhotoReview>,
        now: f64,
    ) -> Self {
        let change = match (change, single_result) {
            (ReviewChange::StepRating(_), Some(review)) => ReviewChange::Rating(review.rating),
            (ReviewChange::TogglePick, Some(review)) => ReviewChange::Flag(review.flag),
            _ => change,
        };
        Self {
            change,
            count,
            shown_at: now,
        }
    }
}

const FEEDBACK_SECONDS: f64 = 1.2;
const FEEDBACK_FADE_SECONDS: f64 = 0.3;

/// Paints the confirmation over the middle of the window until it expires.
pub(crate) fn show_review_feedback(ctx: &egui::Context, feedback: &mut Option<ReviewFeedback>) {
    let Some(shown) = *feedback else {
        return;
    };
    let remaining = FEEDBACK_SECONDS - (ctx.input(|input| input.time) - shown.shown_at);
    if remaining <= 0.0 {
        *feedback = None;
        return;
    }
    egui::Area::new(egui::Id::new("library-review-feedback"))
        .order(egui::Order::Tooltip)
        .interactable(false)
        .anchor(Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| {
            ui.set_opacity((remaining / FEEDBACK_FADE_SECONDS).clamp(0.0, 1.0) as f32);
            egui::Frame::popup(ui.style())
                .inner_margin(egui::Margin::symmetric(14, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = moduwu_design::SPACE_XS;
                        paint_feedback_change(ui, shown.change);
                        if shown.count > 1 {
                            ui.label(tr_fmt("· {count} photos", &[("count", &shown.count)]));
                        }
                    });
                });
        });
    ctx.request_repaint();
}

fn paint_feedback_change(ui: &mut Ui, change: ReviewChange) {
    const ICON: f32 = 18.0;
    let icon = |ui: &mut Ui, paint: &dyn Fn(&egui::Painter, egui::Pos2)| {
        let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(ICON), Sense::hover());
        paint(ui.painter(), rect.center());
    };
    let star = |ui: &mut Ui| {
        icon(ui, &|painter, center| {
            paint_star(painter, GlyphPlace::At(center), ICON, STAR_COLOR, true)
        });
    };
    match change {
        ReviewChange::Rating(0) => {
            ui.label(tr("No rating"));
        }
        ReviewChange::Rating(rating) => {
            for _ in 0..rating {
                star(ui);
            }
        }
        ReviewChange::StepRating(step) => {
            star(ui);
            ui.label(if step > 0 { "+1" } else { "−1" });
        }
        ReviewChange::Flag(flag) => {
            icon(ui, &|painter, center| {
                paint_flag(
                    painter,
                    GlyphPlace::At(center),
                    ICON,
                    flag_color(flag),
                    flag != PhotoFlag::Unflagged,
                )
            });
            ui.label(flag_label(flag));
        }
        ReviewChange::TogglePick => {
            icon(ui, &|painter, center| {
                paint_flag(
                    painter,
                    GlyphPlace::At(center),
                    ICON,
                    flag_color(PhotoFlag::Picked),
                    true,
                )
            });
            ui.label(tr("Pick toggled"));
        }
        ReviewChange::Label(label) => {
            if let Some(color) = label_color(label) {
                icon(ui, &|painter, center| {
                    paint_label(painter, GlyphPlace::At(center), ICON, color, true)
                });
            }
            ui.label(color_label_name(label));
        }
    }
}

fn flag_label(flag: PhotoFlag) -> &'static str {
    match flag {
        PhotoFlag::Picked => tr("Pick"),
        PhotoFlag::Rejected => tr("Reject"),
        PhotoFlag::Unflagged => tr("Unflagged"),
    }
}

/// A color label by the name of its color, not the name XMP files give it.
pub(crate) fn color_label_name(label: ColorLabel) -> &'static str {
    match label {
        ColorLabel::None => tr("No label"),
        ColorLabel::Red => tr("Red"),
        ColorLabel::Yellow => tr("Yellow"),
        ColorLabel::Green => tr("Green"),
        ColorLabel::Blue => tr("Blue"),
        ColorLabel::Purple => tr("Purple"),
    }
}

fn label_color(label: ColorLabel) -> Option<Color32> {
    match label {
        ColorLabel::None => None,
        ColorLabel::Red => Some(theme::CHANNEL_RED),
        ColorLabel::Yellow => Some(LABEL_YELLOW),
        ColorLabel::Green => Some(theme::CHANNEL_GREEN),
        ColorLabel::Blue => Some(theme::CHANNEL_BLUE),
        ColorLabel::Purple => Some(LABEL_PURPLE),
    }
}

/// The height of a color label's strip along a photo's bottom edge, in
/// points: within the inset of the badges and the hover card, so all three
/// show at once.
const LABEL_STRIP_HEIGHT: f32 = 4.0;

/// Paints the color label of the photo at `rect`, whose corners are rounded by
/// `radius`, as a strip along its bottom edge. It takes no badge's place and
/// shows on tiles of any size.
pub(crate) fn paint_label_strip(
    painter: &egui::Painter,
    rect: egui::Rect,
    radius: f32,
    label: ColorLabel,
) {
    let Some(color) = label_color(label) else {
        return;
    };
    let strip = egui::Rect::from_min_max(
        egui::pos2(rect.left(), rect.bottom() - LABEL_STRIP_HEIGHT),
        rect.max,
    );
    // The whole shape, clipped, follows the rounded corners.
    painter
        .with_clip_rect(strip.intersect(painter.clip_rect()))
        .rect_filled(rect, radius, color);
}

/// The largest star and flag icon on rating and flag buttons, in points.
pub(super) const REVIEW_ICON_SIZE: f32 = 15.0;

/// Paints a thumbnail's flag badge in its bottom-right corner, or bottom-left
/// when the right has no room, and its rating badge in the bottom-left:
/// every star, or one star and the count ("★ 4") when they do not fit. The
/// flag goes first; the rating is left out where only one of them fits.
pub(crate) fn paint_review_badge(ui: &Ui, badges: &mut BadgeSlots, review: PhotoReview) {
    /// Between the centres of neighbouring stars, in points.
    const STAR_STEP: f32 = 15.0;
    const STAR_GLYPH: f32 = 11.0;

    let painter = ui.painter();
    if review.flag != PhotoFlag::Unflagged {
        let flag_corner = [Corner::BottomRight, Corner::BottomLeft]
            .into_iter()
            .find_map(|corner| Some((corner, badges.place(corner, BADGE_EDGE)?)));
        let Some((corner, slot)) = flag_corner else {
            return;
        };
        let badge = paint_badge_box(painter, slot);
        paint_flag(
            painter,
            GlyphPlace::In(badge),
            BADGE_GLYPH,
            flag_color(review.flag),
            true,
        );
        if corner == Corner::BottomLeft {
            return;
        }
    }
    if review.rating == 0 {
        return;
    }

    let full_width = BADGE_EDGE + f32::from(review.rating - 1) * STAR_STEP;
    let (slot, stars, count) = if let Some(slot) = badges.place(Corner::BottomLeft, full_width) {
        (slot, review.rating, None)
    } else if review.rating >= 2 {
        let count = painter.layout_no_wrap(
            review.rating.to_string(),
            FontId::proportional(STAR_GLYPH),
            Color32::WHITE,
        );
        // The count starts just past the star's badge-edge square and keeps
        // the star's side padding after it.
        let width = BADGE_EDGE - 1.0 + count.size().x + (BADGE_EDGE - STAR_GLYPH) / 2.0;
        let Some(slot) = badges.place(Corner::BottomLeft, width) else {
            return;
        };
        (slot, 1, Some(count))
    } else {
        return;
    };
    let badge = paint_badge_box(painter, slot);
    for index in 0..stars {
        paint_star(
            painter,
            GlyphPlace::At(egui::pos2(
                badge.left() + BADGE_EDGE / 2.0 + f32::from(index) * STAR_STEP,
                badge.center().y,
            )),
            STAR_GLYPH,
            STAR_COLOR,
            true,
        );
    }
    if let Some(count) = count {
        let origin = egui::pos2(
            badge.left() + BADGE_EDGE - 1.0,
            badge.center().y - count.size().y / 2.0,
        );
        painter.galley(origin, count, Color32::WHITE);
    }
}

fn flag_color(flag: PhotoFlag) -> Color32 {
    match flag {
        PhotoFlag::Picked => theme::CHANNEL_GREEN,
        PhotoFlag::Rejected => theme::CHANNEL_RED,
        PhotoFlag::Unflagged => MUTED,
    }
}

/// What review buttons sit on, which sets their idle look.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ReviewSurface {
    /// The Develop toolbar, on its button fill.
    Toolbar,
    /// A library photo, on its hover card.
    Photo,
}

/// The Develop toolbar's rating and flag editor in `bounds`: five stars, a
/// divider, then Pick and Reject.
fn review_editor(
    ui: &Ui,
    bounds: egui::Rect,
    id_salt: impl std::hash::Hash + std::fmt::Debug + Copy,
    review: PhotoReview,
) -> Option<ReviewChange> {
    // The same surface treatment as the app's standard toolbar buttons, so
    // the review controls read as one compact group.
    let painter = ui.painter_at(bounds);
    let idle = &ui.visuals().widgets.inactive;
    paint_button_frame(ui, &painter, bounds, idle, false);
    let edge = editor_button_width(bounds.width());
    let button = |index: usize| {
        let divider = if index >= 5 { 12.0 } else { 0.0 };
        editor_button(bounds, edge, index).translate(egui::vec2(divider, 0.0))
    };
    let icon_size = editor_icon_size(edge);
    let surface = ReviewSurface::Toolbar;
    let rating = star_buttons(
        ui,
        std::array::from_fn(button),
        icon_size,
        id_salt,
        review,
        surface,
    );
    let flag = flag_buttons(
        ui,
        [button(5), button(6)],
        icon_size,
        id_salt,
        review,
        surface,
    );
    let x = bounds.left() + 6.0 + edge * 5.0 + 6.0;
    painter.line_segment(
        [
            egui::pos2(x, bounds.top() + 9.0),
            egui::pos2(x, bounds.bottom() - 9.0),
        ],
        Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color),
    );
    rating.or(flag)
}

/// The rating and flag editor and the color label button after it, in a row
/// that fills from the right.
pub(super) fn full_review_editor(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug + Copy,
    review: PhotoReview,
) -> Option<ReviewChange> {
    let label = label_button(ui, id_salt, review);
    let height = moduwu_design::Metrics::of(ui.ctx()).control_height;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(EDITOR_WIDTH, height), Sense::hover());
    review_editor(ui, rect, id_salt, review).or(label)
}

/// How wide each star and flag is in an editor of `width`, which keeps 6
/// points free at its ends and 12 around the divider.
fn editor_button_width(width: f32) -> f32 {
    (width - 24.0) / 7.0
}

/// The place of the star or color label number `index` in the editor `bounds`.
fn editor_button(bounds: egui::Rect, width: f32, index: usize) -> egui::Rect {
    egui::Rect::from_min_size(
        egui::pos2(bounds.left() + 6.0 + width * index as f32, bounds.top()),
        egui::vec2(width, bounds.height()),
    )
}

fn editor_icon_size(button_width: f32) -> f32 {
    (button_width * 0.62).min(REVIEW_ICON_SIZE)
}

/// Five rating stars at `buttons`. Returns the rating the clicked star sets;
/// clicking the current rating clears it.
pub(super) fn star_buttons(
    ui: &Ui,
    buttons: [egui::Rect; 5],
    icon_size: f32,
    id_salt: impl std::hash::Hash + std::fmt::Debug + Copy,
    review: PhotoReview,
    surface: ReviewSurface,
) -> Option<ReviewChange> {
    let hovered_rating = buttons
        .iter()
        .position(|button| ui.rect_contains_pointer(*button))
        .map(|index| index as u8 + 1);
    let mut change = None;
    for (index, button) in buttons.into_iter().enumerate() {
        let rating = index as u8 + 1;
        let label = if rating == 1 {
            tr("1 star").to_owned()
        } else {
            tr_fmt("{rating} stars", &[("rating", &rating)])
        };
        let response = review_button(ui, button, ("photo-review", id_salt, index), surface, false);
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::RadioButton,
                true,
                review.rating == rating,
                &label,
            )
        });
        let active = review.rating >= rating;
        paint_star(
            ui.painter(),
            GlyphPlace::In(highlight_rect(ui, button, surface)),
            icon_size,
            if active {
                STAR_COLOR
            } else if hovered_rating.is_some_and(|hovered| hovered >= rating) {
                STAR_PREVIEW_COLOR
            } else {
                match surface {
                    ReviewSurface::Toolbar => ui.visuals().weak_text_color(),
                    ReviewSurface::Photo => MUTED,
                }
            },
            active,
        );
        if response.clicked() {
            change = Some(ReviewChange::Rating(if review.rating == rating {
                0
            } else {
                rating
            }));
        }
    }
    change
}

/// Pick, then Reject, at `buttons`. Returns the flag the clicked button sets;
/// clicking the photo's own flag clears it.
pub(super) fn flag_buttons(
    ui: &Ui,
    buttons: [egui::Rect; 2],
    icon_size: f32,
    id_salt: impl std::hash::Hash + std::fmt::Debug + Copy,
    review: PhotoReview,
    surface: ReviewSurface,
) -> Option<ReviewChange> {
    let flags = [PhotoFlag::Picked, PhotoFlag::Rejected];
    let mut change = None;
    for (index, (flag, button)) in flags.into_iter().zip(buttons).enumerate() {
        let active = review.flag == flag;
        // The toolbar keeps its set flag highlighted.
        let marked = surface == ReviewSurface::Toolbar && active;
        // Numbered after the stars.
        let id_salt = ("photo-review", id_salt, 5 + index);
        let response = review_button(ui, button, id_salt, surface, marked);
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, active, flag_label(flag))
        });
        paint_flag(
            ui.painter(),
            GlyphPlace::In(highlight_rect(ui, button, surface)),
            icon_size,
            flag_color(flag),
            active,
        );
        if response.clicked() {
            change = Some(ReviewChange::Flag(if active {
                PhotoFlag::Unflagged
            } else {
                flag
            }));
        }
    }
    change
}

/// The five color labels as dots `button_width` wide in `bounds`, placed and
/// drawn as the stars of [`review_editor`]. Clicking the photo's own label
/// clears it.
fn label_editor(
    ui: &Ui,
    bounds: egui::Rect,
    button_width: f32,
    id_salt: impl std::hash::Hash + std::fmt::Debug + Copy,
    review: PhotoReview,
) -> Option<ReviewChange> {
    let idle = &ui.visuals().widgets.inactive;
    paint_button_frame(ui, &ui.painter_at(bounds), bounds, idle, false);
    let icon_size = editor_icon_size(button_width);
    let surface = ReviewSurface::Toolbar;
    let mut change = None;
    for (index, label) in ColorLabel::COLORS.into_iter().enumerate() {
        let button = editor_button(bounds, button_width, index);
        let active = review.label == label;
        let id_salt = ("photo-label", id_salt, index);
        let response = review_button(ui, button, id_salt, surface, active);
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::RadioButton,
                ui.is_enabled(),
                active,
                color_label_name(label),
            )
        });
        if let Some(color) = label_color(label) {
            let place = GlyphPlace::In(highlight_rect(ui, button, surface));
            paint_label(ui.painter(), place, icon_size, color, active);
        }
        if response.clicked() {
            change = Some(ReviewChange::Label(if active {
                ColorLabel::None
            } else {
                label
            }));
        }
    }
    change
}

/// A rating, flag or label button's click area, highlighted while hovered, focused,
/// pressed or `marked`.
fn review_button(
    ui: &Ui,
    button: egui::Rect,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    surface: ReviewSurface,
    marked: bool,
) -> egui::Response {
    let response = ui.interact(button, ui.make_persistent_id(id_salt), Sense::click());
    let engaged = response.has_focus() || response.is_pointer_button_down_on();
    if !(marked || engaged || response.hovered()) {
        return response;
    }
    let painter = ui.painter();
    let highlight = highlight_rect(ui, button, surface);
    match surface {
        ReviewSurface::Toolbar => paint_button_frame(
            ui,
            painter,
            highlight,
            ui.style().interact(&response),
            response.has_focus(),
        ),
        // Fixed colours, as the card under the button is dark in every theme.
        ReviewSurface::Photo => {
            let fill = Color32::from_white_alpha(if engaged { 56 } else { 32 });
            painter.rect_filled(highlight, BUTTON_HIGHLIGHT_RADIUS, fill);
        }
    }
    response
}

/// The highlight of a rating or flag `button`, which its glyph is centred in.
/// Its corner and size are whole pixels, so every button of a row has the same
/// highlight and their glyphs are drawn at the same size.
fn highlight_rect(ui: &Ui, button: egui::Rect, surface: ReviewSurface) -> egui::Rect {
    let rect = match surface {
        ReviewSurface::Toolbar => button.shrink2(egui::vec2(1.0, 4.0)),
        ReviewSurface::Photo => button,
    };
    moduwu_design::pixel_box(rect, ui.pixels_per_point())
}

/// The surface of a secondary button with the `visuals` of its state: filled,
/// and outlined only while `focused`.
fn paint_button_frame(
    ui: &Ui,
    painter: &egui::Painter,
    rect: egui::Rect,
    visuals: &egui::style::WidgetVisuals,
    focused: bool,
) {
    let radius = moduwu_design::Metrics::of(ui.ctx()).control_radius();
    painter.rect_filled(rect, radius, visuals.weak_bg_fill);
    if focused {
        painter.rect_stroke(
            rect,
            radius,
            egui::Stroke::new(1.5, moduwu_design::selection_outline(ui.visuals())),
            StrokeKind::Inside,
        );
    }
}

fn paint_star(painter: &egui::Painter, place: GlyphPlace, size: f32, color: Color32, filled: bool) {
    paint_review_glyph(
        painter,
        place,
        size,
        color,
        filled,
        egui_phosphor::bold::STAR,
    );
}

fn paint_flag(painter: &egui::Painter, place: GlyphPlace, size: f32, color: Color32, filled: bool) {
    paint_review_glyph(
        painter,
        place,
        size,
        color,
        filled,
        egui_phosphor::bold::FLAG,
    );
}

fn paint_label(
    painter: &egui::Painter,
    place: GlyphPlace,
    size: f32,
    color: Color32,
    filled: bool,
) {
    let glyph = egui_phosphor::bold::CIRCLE;
    paint_review_glyph(painter, place, size, color, filled, glyph);
}

fn paint_review_glyph(
    painter: &egui::Painter,
    place: GlyphPlace,
    size: f32,
    color: Color32,
    filled: bool,
    glyph: &str,
) {
    let font = if filled {
        crate::ui::theme::filled_icon_font(size)
    } else {
        egui::FontId::proportional(size)
    };
    place.paint(painter, glyph, font, color);
}

pub(super) const COMPACT_REVIEW_EDITOR_WIDTH: f32 = 92.0;

/// A button showing the rating, flag and color label that opens the full
/// editor.
pub(super) fn compact_review_editor(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug + Copy,
    review: PhotoReview,
) -> Option<ReviewChange> {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(
            COMPACT_REVIEW_EDITOR_WIDTH,
            moduwu_design::Metrics::of(ui.ctx()).control_height,
        ),
        Sense::click(),
    );
    let painter = ui.painter_at(rect);
    paint_button_frame(
        ui,
        &painter,
        rect,
        ui.style().interact(&response),
        response.has_focus(),
    );
    paint_star(
        &painter,
        GlyphPlace::At(rect.left_center() + egui::vec2(14.0, 0.0)),
        14.0,
        if review.rating > 0 {
            STAR_COLOR
        } else {
            ui.visuals().weak_text_color()
        },
        review.rating > 0,
    );
    painter.text(
        rect.left_center() + egui::vec2(31.0, 0.0),
        Align2::CENTER_CENTER,
        review.rating.to_string(),
        FontId::proportional(12.0),
        ui.visuals().text_color(),
    );
    paint_flag(
        &painter,
        GlyphPlace::At(rect.left_center() + egui::vec2(56.0, 0.0)),
        14.0,
        if review.flag == PhotoFlag::Unflagged {
            ui.visuals().weak_text_color()
        } else {
            flag_color(review.flag)
        },
        review.flag != PhotoFlag::Unflagged,
    );
    painter.text(
        rect.right_center() - egui::vec2(13.0, 0.0),
        Align2::CENTER_CENTER,
        egui_phosphor::bold::CARET_DOWN,
        FontId::proportional(12.0),
        ui.visuals().weak_text_color(),
    );
    let radius = moduwu_design::Metrics::of(ui.ctx()).control_radius();
    paint_label_strip(&painter, rect, radius, review.label);
    let mut change = None;
    moduwu_design::dropdown_menu(&response, |ui| {
        change = menu_review_row(ui, id_salt, review);
        if change.is_some() {
            ui.close();
        }
    });
    change
}

/// A button showing the photo's color label that opens the five to choose
/// from.
fn label_button(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug + Copy,
    review: PhotoReview,
) -> Option<ReviewChange> {
    let edge = moduwu_design::Metrics::of(ui.ctx()).control_height;
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(edge), Sense::click());
    let visuals = ui.style().interact(&response);
    paint_button_frame(ui, ui.painter(), rect, visuals, response.has_focus());
    let place = GlyphPlace::In(rect);
    match label_color(review.label) {
        Some(color) => paint_label(ui.painter(), place, REVIEW_ICON_SIZE, color, true),
        None => {
            let color = ui.visuals().weak_text_color();
            paint_label(ui.painter(), place, REVIEW_ICON_SIZE, color, false);
        }
    }
    response.widget_info(|| {
        let mut info =
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), tr("Color label"));
        info.current_text_value = Some(color_label_name(review.label).to_owned());
        info
    });
    let response = response.on_hover_text(tr("Color label"));
    let mut change = None;
    moduwu_design::dropdown_menu(&response, |ui| {
        moduwu_design::menu_title(ui, tr("Color label"));
        change = menu_label_row(ui, id_salt, review);
        if change.is_some() {
            ui.close();
        }
    });
    change
}

/// The width of a menu's rating and flag row on touch screens: seven
/// finger-sized buttons.
const TOUCH_MENU_EDITOR_WIDTH: f32 = 7.0 * 44.0 + 24.0;

/// The rating and flag editor as a menu row with the color labels under it,
/// wider on touch screens.
pub(super) fn menu_review_row(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug + Copy,
    review: PhotoReview,
) -> Option<ReviewChange> {
    let size = menu_editor_size(ui);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let change = review_editor(ui, rect, id_salt, review);
    let label = menu_label_row(ui, id_salt, review);
    change.or(label)
}

/// The color labels as a menu row, each where the editor above it has a star.
fn menu_label_row(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug + Copy,
    review: PhotoReview,
) -> Option<ReviewChange> {
    let mut size = menu_editor_size(ui);
    let button_width = editor_button_width(size.x);
    size.x = button_width * ColorLabel::COLORS.len() as f32 + 12.0;
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    // A menu's layout widens its rows to the widest.
    let rect = egui::Rect::from_min_size(rect.min, size);
    label_editor(ui, rect, button_width, id_salt, review)
}

fn menu_editor_size(ui: &Ui) -> egui::Vec2 {
    let metrics = moduwu_design::Metrics::of(ui.ctx());
    let width = if metrics.touch_layout {
        TOUCH_MENU_EDITOR_WIDTH.min(ui.available_width())
    } else {
        EDITOR_WIDTH
    };
    egui::vec2(width, metrics.control_height)
}

/// The open photo's rating, flag and color label editor; `false` when no
/// photo is open. While one opens, its place is kept empty.
pub(crate) fn show_current_photo_review(ui: &mut Ui, app: &mut CalibRawApp, compact: bool) -> bool {
    let height = moduwu_design::Metrics::of(ui.ctx()).control_height;
    // The label button is as wide as it is high.
    let label_width = height + ui.spacing().item_spacing.x;
    let full =
        !compact && app.caps().has_folders() && ui.available_width() >= EDITOR_WIDTH + label_width;
    if photo_contents::loading(app) {
        let width = if full {
            EDITOR_WIDTH + label_width
        } else {
            COMPACT_REVIEW_EDITOR_WIDTH
        };
        ui.allocate_space(egui::vec2(width, height));
        return false;
    }
    if current_document_id(app).is_none() {
        return false;
    }
    const ID: &str = "develop-photo-review";
    let review = app.develop.review;
    let change = if full {
        full_review_editor(ui, ID, review)
    } else {
        compact_review_editor(ui, ID, review)
    };
    if let Some(change) = change {
        if let Some(asset) = current_photo_asset(app) {
            app.review_photos(vec![asset], change);
        }
    }
    true
}

/// The open photo's rating, flag and color label editor as menu rows; nothing
/// while no photo is open.
pub(crate) fn show_current_photo_review_row(ui: &mut Ui, app: &mut CalibRawApp) {
    if current_document_id(app).is_none() {
        return;
    }
    if let Some(change) = menu_review_row(ui, "develop-photo-review-menu", app.develop.review) {
        if let Some(asset) = current_photo_asset(app) {
            app.review_photos(vec![asset], change);
        }
    }
}

/// The library identity of the photo open in Develop.
fn current_document_id(app: &CalibRawApp) -> Option<LibraryAssetId> {
    app.persistence
        .sidecar_target
        .as_ref()
        .map(LibraryAssetId::from)
}

/// The photo Develop shows: the open one or, while another opens, that one.
/// The grid and the filmstrip mark and reveal it as soon as it is picked, so
/// nothing moves when it finishes opening.
pub(crate) fn shown_document_id(app: &CalibRawApp) -> Option<LibraryAssetId> {
    match &app.develop.running_load {
        Some(load) => Some(LibraryAssetId::from(load.target())),
        None => current_document_id(app),
    }
}

/// The photo open in Develop as a library asset: its library entry, or one
/// made for a photo opened from elsewhere.
pub(crate) fn current_photo_asset(app: &CalibRawApp) -> Option<LibraryAsset> {
    let photo = app.persistence.sidecar_target.as_ref()?;
    if let Some(index) = app.library.filmstrip_index(&LibraryAssetId::from(photo)) {
        return Some(app.library.entries[index].asset.clone());
    }
    Some(match photo {
        SidecarTarget::Desktop(photo) => {
            LibraryAsset::from_desktop_photo(photo.clone(), 0, 0, None)
        }
        SidecarTarget::Android(photo) => {
            LibraryAsset::from_android_document(crate::platform::LibraryDocument {
                uri: photo.raw_uri.clone(),
                display_name: photo.display_name.clone(),
                copy: photo.copy,
                display_path: photo.display_name.clone(),
                bytes: 0,
                modified_seconds: 0,
                sidecar: crate::platform::ListedSidecar::Unlisted,
                xmp_sidecars: None,
                subfolder: String::new(),
            })
        }
    })
}
