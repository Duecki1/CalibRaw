//! Adding effects: the Add effect button and the picker it opens, which shows
//! every effect family as an icon tile under its category.

use super::{add_effect_buttons, effect_description, egui, MaskEffect, Ui};
use crate::app::{CalibRawApp, CAMERA_MATCH_CARD_TITLE, FILM_NEGATIVE_CARD_TITLE};
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::{
    effect_places, EffectComponent, EffectFamily, FilmSource, MaskEffectCategory,
    MAX_EFFECT_COMPONENTS,
};
use crate::ui::guide::slides::{self, Deck};

/// The picker's width when its button is narrower, as the touch Add tab is.
const PICKER_MIN_WIDTH: f32 = 360.0;

/// What an effect picker adds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui::sidebar) enum EffectPick {
    Effect(MaskEffect),
    /// Develops the photo as the positive of a scanned film negative. It is
    /// not an effect, but people look for it among them; only photo-wide
    /// pickers offer it ([`PhotoTiles`]).
    FilmNegative,
    /// Fits the photo's look to its camera's own JPEG preview, which only
    /// photo-wide pickers offer too.
    CameraMatch,
}

impl EffectPick {
    pub(in crate::ui::sidebar) const fn effect(self) -> Option<MaskEffect> {
        match self {
            Self::Effect(effect) => Some(effect),
            Self::FilmNegative | Self::CameraMatch => None,
        }
    }
}

/// How a picker shows a tile that changes the whole photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui::sidebar) enum PhotoTile {
    /// Mask pickers, which cannot change part of a photo so, and photos the
    /// tile does not apply to.
    Hidden,
    Offered,
    /// The photo has it already.
    Added,
}

/// The tiles of a picker that change the whole photo rather than add an
/// effect: [`EffectPick::FilmNegative`] and [`EffectPick::CameraMatch`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui::sidebar) struct PhotoTiles {
    pub(in crate::ui::sidebar) film_negative: PhotoTile,
    pub(in crate::ui::sidebar) camera_match: PhotoTile,
}

impl PhotoTiles {
    /// The tiles of a mask's picker: none.
    pub(in crate::ui::sidebar) const HIDDEN: Self = Self {
        film_negative: PhotoTile::Hidden,
        camera_match: PhotoTile::Hidden,
    };

    /// The tiles of a photo-wide picker for the open photo.
    pub(in crate::ui::sidebar) fn for_photo(app: &CalibRawApp) -> Self {
        Self {
            film_negative: Self::film_negative(&app.develop.exposure.film),
            camera_match: if !app.develop.camera_match.is_off() {
                PhotoTile::Added
            } else if app.camera_match_offered() {
                PhotoTile::Offered
            } else {
                PhotoTile::Hidden
            },
        }
    }

    fn film_negative(film: &FilmSource) -> PhotoTile {
        if film.is_positive() {
            PhotoTile::Offered
        } else {
            PhotoTile::Added
        }
    }
}

/// The add controls of an Effects card: a quick-add button per effect in
/// `featured`, then [`add_effect_button`]. Returns what to add to
/// `components` or the photo.
pub(in crate::ui::sidebar) fn add_effect_controls(
    ui: &mut Ui,
    featured: &[MaskEffect],
    components: &[EffectComponent],
    photo_tiles: PhotoTiles,
) -> Option<EffectPick> {
    let featured_added = add_effect_buttons(ui, featured, components).map(EffectPick::Effect);
    // The same gap as between the quick-add buttons.
    ui.add_space((moduwu_design::SPACE_SM - ui.spacing().item_spacing.y).max(0.0));
    let picked = add_effect_button(ui, components, photo_tiles);
    featured_added.or(picked)
}

/// A full-width Add effect button that opens [`effect_picker_menu`].
/// Disabled once `components` is full. Returns what was picked.
pub(in crate::ui::sidebar) fn add_effect_button(
    ui: &mut Ui,
    components: &[EffectComponent],
    photo_tiles: PhotoTiles,
) -> Option<EffectPick> {
    let full = effect_places(components) >= MAX_EFFECT_COMPONENTS;
    let response = ui
        .add_enabled_ui(!full, |ui| {
            moduwu_design::dashed_button_with_height(
                ui,
                moduwu_design::Icon::Plus,
                tr("Add effect"),
                crate::ui::layout::add_row_height(ui.ctx()),
            )
        })
        .inner
        .on_disabled_hover_text(tr_fmt(
            "At most {max} effects can be added",
            &[("max", &MAX_EFFECT_COMPONENTS)],
        ));
    effect_picker_menu(&response, components, photo_tiles, tr("Add effect"))
}

/// Opens [`effect_picker`] when `button` is clicked: a popup as wide as the
/// button and at least [`PICKER_MIN_WIDTH`], on the side of the button with
/// more room, or on touch layouts a sheet titled `title`. Returns what was
/// picked.
pub(in crate::ui::sidebar) fn effect_picker_menu(
    button: &egui::Response,
    components: &[EffectComponent],
    photo_tiles: PhotoTiles,
    title: &str,
) -> Option<EffectPick> {
    slides::offer(button, || effect_slides(photo_tiles));
    moduwu_design::Picker::new(
        PICKER_MIN_WIDTH,
        moduwu_design::PickerPlacement::BelowOrAbove,
    )
    .title(title)
    .show_menu(button, |ui| effect_picker(ui, components, photo_tiles))
}

/// The families of `category` the picker offers, in its order: each once, where
/// its first effect is listed. Effects switched off for good or replaced are
/// never offered.
fn offered_families(category: MaskEffectCategory) -> impl Iterator<Item = EffectFamily> {
    MaskEffect::ALL
        .into_iter()
        .filter_map(|effect| {
            effect
                .family()
                .filter(|family| family.first_effect() == effect)
        })
        .filter(move |family| family.category() == Some(category))
        .filter(|family| family.styles().any(|style| style.effect().is_offered()))
}

/// A slide for each tile of the picker, in its order.
fn effect_slides(photo_tiles: PhotoTiles) -> Deck {
    let mut slides = Vec::new();
    for category in MaskEffectCategory::ALL {
        if category == MaskEffectCategory::FilmAndFinish {
            slides.extend(photo_wide_tiles(photo_tiles).map(|tile| tile.explainer()));
        }
        slides.extend(offered_families(category).map(|family| {
            // The effect its tile adds first.
            let effect = family
                .styles_to_add(&[])
                .next()
                .map_or(family.first_effect(), |style| style.effect());
            super::effect_explainer(effect, tr(family.label()))
        }));
    }
    Deck {
        key: "effect_slides",
        slides,
    }
}

/// One tile of the picker.
struct Tile {
    pick: EffectPick,
    label: &'static str,
    icon: moduwu_design::Glyph<'static>,
    help: Option<&'static str>,
    added: bool,
    enabled: bool,
}

impl Tile {
    /// The tile's feature popup and slide.
    fn explainer(&self) -> super::super::Explainer {
        let effect = self.pick.effect();
        let experimental = effect.is_some_and(MaskEffect::is_experimental);
        super::super::Explainer::new(self.label, self.icon)
            .body(self.help)
            .note(experimental.then(|| tr("Experimental")))
            .image(effect.and_then(super::effect_image))
    }
}

/// The tiles that change the whole photo, without those `photo_tiles` hides.
fn photo_wide_tiles(photo_tiles: PhotoTiles) -> impl Iterator<Item = Tile> {
    [
        (
            photo_tiles.film_negative,
            EffectPick::FilmNegative,
            FILM_NEGATIVE_CARD_TITLE,
            moduwu_design::Icon::Film,
            tr("Develop a scanned film negative as its positive."),
        ),
        (
            photo_tiles.camera_match,
            EffectPick::CameraMatch,
            CAMERA_MATCH_CARD_TITLE,
            moduwu_design::Icon::Camera,
            tr("Match the colors and tones of the camera's own JPEG or of another image."),
        ),
    ]
    .into_iter()
    .filter(|(state, ..)| *state != PhotoTile::Hidden)
    .map(|(state, pick, title, icon, help)| {
        let added = state == PhotoTile::Added;
        Tile {
            pick,
            label: super::super::adjustment_cards::card_title_text(title),
            icon: icon.into(),
            help: Some(help),
            added,
            enabled: !added,
        }
    })
}

/// Every effect family as a tile under its category's heading, to add one of
/// its effects to `components`: the first style whose effect `components`
/// lacks; the film negative and Camera match tiles lead Film & Finish unless
/// `photo_tiles` hides them. A family whose every effect `components` holds
/// shows a check mark and is disabled; once `components` is full, every
/// family is disabled. Returns the clicked tile's pick.
fn effect_picker(
    ui: &mut Ui,
    components: &[EffectComponent],
    photo_tiles: PhotoTiles,
) -> Option<EffectPick> {
    let full = effect_places(components) >= MAX_EFFECT_COMPONENTS;
    let gap = moduwu_design::SPACE_SM;
    let mut picked = None;
    ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
    // Narrower than the popup while the scrollbar shows.
    let columns = crate::ui::sidebar::masks::picker_columns(ui.available_width());
    let tile_width = moduwu_design::tile_width(ui, columns);
    for (index, category) in MaskEffectCategory::ALL.into_iter().enumerate() {
        let heading = moduwu_design::picker_heading(ui, tr(category.label()));
        if index == 0 {
            slides::info_button(ui, heading.rect, || effect_slides(photo_tiles));
        }
        let mut tiles = Vec::new();
        if category == MaskEffectCategory::FilmAndFinish {
            tiles.extend(photo_wide_tiles(photo_tiles));
        }
        tiles.extend(offered_families(category).map(|family| {
            let to_add = family.styles_to_add(components).next();
            let effect = to_add.map_or(family.first_effect(), |style| style.effect());
            let added = to_add.is_none();
            Tile {
                pick: EffectPick::Effect(effect),
                label: tr(family.label()),
                icon: effect_icon(family.first_effect()),
                help: effect_description(effect),
                added,
                enabled: !added && !full,
            }
        }));
        for row in tiles.chunks(columns) {
            ui.horizontal(|ui| {
                for tile in row {
                    let response =
                        effect_tile(ui, tile, tile_width).on_disabled_hover_text(if tile.added {
                            tr_fmt("{label} is already added", &[("label", &tile.label)])
                        } else {
                            tr_fmt(
                                "At most {max} effects can be added",
                                &[("max", &MAX_EFFECT_COMPONENTS)],
                            )
                        });
                    let response = super::super::explain(ui, response, || tile.explainer());
                    if response.clicked() {
                        picked = Some(tile.pick);
                    }
                }
            });
        }
    }
    picked
}

/// `tile` as an icon tile `width` wide. An added tile shows a check mark and
/// reports itself selected to assistive technology.
fn effect_tile(ui: &mut Ui, tile: &Tile, width: f32) -> egui::Response {
    let mut icon_tile = moduwu_design::IconTile::new(tile.icon, tile.label)
        .size(moduwu_design::TileSize {
            height: if moduwu_design::Metrics::of(ui.ctx()).touch_layout {
                64.0
            } else {
                62.0
            },
            icon: 20.0,
            label: 11.0,
        })
        .wrap()
        .width(width)
        .selected(tile.added);
    if tile.added {
        icon_tile = icon_tile.badge(egui_phosphor::bold::CHECK);
    }
    ui.add_enabled(tile.enabled, icon_tile)
}

/// The effect's icon: Moduwu's, or a Phosphor glyph for Text and Surface,
/// which Moduwu has no icon for.
pub(in crate::ui::sidebar) fn effect_icon(effect: MaskEffect) -> moduwu_design::Glyph<'static> {
    use moduwu_design::Icon;

    let icon = match effect {
        MaskEffect::Text => return moduwu_design::Glyph::Text(egui_phosphor::bold::TEXT_T),
        MaskEffect::Surface => return moduwu_design::Glyph::Text(egui_phosphor::bold::SPHERE),
        MaskEffect::Image => Icon::Image,
        MaskEffect::Adjustment => Icon::Sliders,
        MaskEffect::Blur => Icon::Blur,
        MaskEffect::Defocus | MaskEffect::LensBlur => Icon::Hexagon,
        MaskEffect::MotionBlur => Icon::Motion,
        MaskEffect::RadialBlur => Icon::Rays,
        MaskEffect::Sharpen => Icon::Sharpen,
        MaskEffect::TiltShift => Icon::TiltShift,
        MaskEffect::StyledGlow | MaskEffect::LegacyHighlightGlow => Icon::Sun,
        MaskEffect::Glow => Icon::Glow,
        MaskEffect::LightShafts | MaskEffect::LightRays => Icon::Beams,
        MaskEffect::Neon => Icon::Neon,
        MaskEffect::Relight => Icon::Bulb,
        MaskEffect::EdgeGlow => Icon::EdgeGlow,
        MaskEffect::Pixelate => Icon::Pixelate,
        MaskEffect::ColorFringe => Icon::Fringe,
        MaskEffect::Fog => Icon::Fog,
        MaskEffect::Smoke => Icon::Smoke,
        MaskEffect::Grain => Icon::Grain,
        MaskEffect::Halation => Icon::Radial,
        MaskEffect::Vignette => Icon::Vignette,
    };
    icon.into()
}
