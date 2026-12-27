mod controls;
pub(super) mod fog;
mod generated;
pub(super) mod glow;
pub(super) mod image;
mod instances;
pub(super) mod legacy;
pub(super) mod lens_blur;
pub(super) mod light_shafts;
pub(in crate::ui::sidebar) mod picker;
pub(super) mod radial_blur;
pub(super) mod relight;
pub(super) mod text;
pub(super) mod tilt_shift;
pub(super) mod vignette;

use crate::i18n::{tr, tr_fmt};
use controls::{effect_details, effect_details_with_help, pattern_seed};
pub(super) use generated::generated_card;
pub(crate) use instances::InstanceSelection;
pub(crate) use lens_blur::focus_range_adjusting;
pub(super) use picker::{
    add_effect_button, add_effect_controls, effect_picker_menu, EffectPick, PhotoTiles,
};

use super::{egui, MaskEffect, Sidebar, Ui};
use crate::pipeline::effect_params::{ColorParamSpec, ToggleSpec};
use crate::pipeline::{
    effect_places, EffectComponent, EffectSettings, EffectStyle, LightColorMode,
    MAX_EFFECT_COMPONENTS,
};

/// The Style control of a card whose effect has kin ([`crate::pipeline::EffectFamily`]):
/// the styles it may take, and the one picked this frame.
pub(in crate::ui::sidebar) struct StyleChoice {
    current: EffectStyle,
    /// What the card may switch to, its replacement for a legacy effect.
    offered: Vec<EffectStyle>,
    pub(in crate::ui::sidebar) picked: Option<EffectStyle>,
}

impl StyleChoice {
    /// The choice for `component` in its list `components`; `None` for an
    /// effect without kin. Other effects of its family that the list holds
    /// are not offered, as a list holds each effect at most once. A legacy
    /// effect is offered only its replacement, which its card's Replace with
    /// new picks ([`legacy::show`]).
    pub(in crate::ui::sidebar) fn of(
        component: &EffectComponent,
        components: &[EffectComponent],
    ) -> Option<Self> {
        if let Some(replacement) = component.effect.replacement() {
            let listed = components
                .iter()
                .any(|other| other.effect == replacement.effect());
            return Some(Self {
                current: EffectStyle::of(component),
                offered: (!listed).then_some(replacement).into_iter().collect(),
                picked: None,
            });
        }
        let family = component.effect.family()?;
        family.has_styles().then(|| Self {
            current: EffectStyle::of(component),
            offered: family.styles_for(component, components).collect(),
            picked: None,
        })
    }
}

/// The Style control, disabled while the card's style is the only one left.
/// The style names say what they are, so it has no label above it; the list
/// of a longer choice is titled Style.
fn style_control(ui: &mut Ui, effect: MaskEffect, choice: &mut StyleChoice) {
    ui.add_enabled_ui(choice.offered.len() > 1, |ui| {
        let mut selected = choice.current;
        let width = ui.available_width().max(1.0);
        if choice.offered.len() <= 3 {
            let options: Vec<_> = choice
                .offered
                .iter()
                .map(|style| (*style, tr(style.label())))
                .collect();
            moduwu_design::segmented_control(ui, &mut selected, &options, width);
        } else {
            moduwu_design::combo_box(
                ("effect-style", effect.shader_id()),
                tr(choice.current.label()),
                width,
            )
            .title(tr("Style"))
            .show_ui(ui, |ui| {
                for style in &choice.offered {
                    moduwu_design::combo_value(ui, &mut selected, *style, tr(style.label()));
                }
            });
        }
        if selected != choice.current {
            choice.picked = Some(selected);
        }
    });
    ui.add_space(moduwu_design::SPACE_SM);
}

/// An effect card's title: its family's name.
fn effect_card_name(effect: MaskEffect) -> &'static str {
    tr(effect
        .family()
        .map_or(effect.label(), |family| family.label()))
}

pub(super) use crate::ui::components::adjustment_slider::{float_param_angle, float_param_slider};

fn effect_card<Settings>(
    ui: &mut Ui,
    effect: MaskEffect,
    settings: &mut Settings,
    enabled: &mut bool,
    remove: &mut bool,
    body: impl FnOnce(&mut Ui, &mut Settings) -> bool,
) -> bool
where
    Settings: EffectSettings,
{
    styled_effect_card(ui, effect, settings, enabled, remove, None, body)
}

/// [`effect_card`] with the Style control of `style` leading its body.
fn styled_effect_card<Settings>(
    ui: &mut Ui,
    effect: MaskEffect,
    settings: &mut Settings,
    enabled: &mut bool,
    remove: &mut bool,
    style: Option<&mut StyleChoice>,
    body: impl FnOnce(&mut Ui, &mut Settings) -> bool,
) -> bool
where
    Settings: EffectSettings,
{
    let mut reset = false;
    let reset_request = EffectReset {
        requested: &mut reset,
        edited: *settings != Settings::initial(),
    };
    let changed = effect_card_frame(ui, effect, enabled, remove, Some(reset_request), |ui| {
        if let Some(style) = style {
            style_control(ui, effect, style);
        }
        if effect.is_experimental() {
            ui.weak(tr("Experimental"));
        }
        body(ui, settings)
    });
    changed
        | apply_card_action(
            if reset {
                super::adjustment_cards::CardAction::Reset
            } else {
                super::adjustment_cards::CardAction::None
            },
            settings,
        )
}

/// The reset of an effect card: whether its settings differ from those it
/// starts with, and where a click on Reset is reported.
struct EffectReset<'a> {
    requested: &'a mut bool,
    edited: bool,
}

/// An effect card, a flat section: its title, the edit dot, then its switch,
/// given `reset` a Reset shown while it has edits, and a menu holding Remove,
/// in the header, and `body`, collapsible except in the Portrait sheet. Returns whether the switch or `body` changed anything.
fn effect_card_frame(
    ui: &mut Ui,
    effect: MaskEffect,
    enabled: &mut bool,
    remove: &mut bool,
    mut reset: Option<EffectReset<'_>>,
    body: impl FnOnce(&mut Ui) -> bool,
) -> bool {
    let mut changed = false;
    let revealed = ui
        .ctx()
        .data_mut(|data| data.remove_temp::<bool>(effect_card_reveal_id(effect)))
        .unwrap_or(false);
    let card = moduwu_design::flat_section(ui, |ui| {
        ui.push_id(effect.label(), |ui| {
            ui.spacing_mut().interact_size.y =
                moduwu_design::section_header_height(moduwu_design::Metrics::of(ui.ctx()));
            // The switch, which the header sets and the body reads.
            let on = std::cell::Cell::new(*enabled);
            // Returns whether the row was tapped beside its controls.
            let mut header_row = |ui: &mut Ui| {
                let name = effect_card_name(effect);
                let edited = reset.as_ref().is_some_and(|reset| reset.edited);
                let row = moduwu_design::section_header_row(ui, name, edited, |ui| {
                    // Right to left: the switch in line with the adjustment
                    // cards', the menu, then reset while there are edits.
                    let mut value = on.get();
                    let switch = moduwu_design::toggle_switch(ui, &mut value, name);
                    on.set(value);
                    changed |= switch.changed();
                    let menu = moduwu_design::section_menu_button(
                        ui,
                        moduwu_design::Icon::More,
                        tr("More actions"),
                        |ui| {
                            let label = tr_fmt("Remove {title}", &[("title", &name)]);
                            if ui
                                .add(moduwu_design::MenuItem::new(label).destructive())
                                .clicked()
                            {
                                *remove = true;
                            }
                        },
                    );
                    let mut rects = vec![switch.rect, menu.rect];
                    if let Some(reset) = &mut reset {
                        if let Some(button) = moduwu_design::section_reset_button(
                            ui,
                            reset.edited,
                            &tr_fmt("Reset {title}", &[("title", &name)]),
                        ) {
                            *reset.requested = button.clicked();
                            rects.push(button.rect);
                        }
                    }
                    rects
                });
                super::explain(ui, row.title, || effect_explainer(effect, name));
                row.background_clicked
            };
            // Off greys out the body, and it ends with the same space as an
            // adjustment card's.
            let controls = |ui: &mut Ui| {
                let changed = ui.add_enabled_ui(on.get(), body).inner;
                ui.add_space(crate::ui::layout::panel_padding(ui.ctx()) * 0.5);
                changed
            };
            // The Portrait sheet shows one section at a time: its header
            // does not fold.
            if Sidebar::cards_use_footer(ui.ctx()) {
                ui.horizontal(|ui| header_row(ui));
                if !*remove {
                    changed |= controls(ui);
                }
            } else {
                let mut body_changed = false;
                let open = super::adjustment_cards::foldable_section(
                    ui,
                    true,
                    revealed,
                    Some(effect_card_scroll_target(effect)),
                    |ui, _open| header_row(ui),
                    |ui| body_changed = controls(ui),
                );
                changed |= body_changed;
                if open {
                    note_open_effect_card(ui.ctx(), effect);
                }
            }
            *enabled = on.get();
        });
    });
    super::single_open_cards::keep_in_view(
        ui,
        effect_card_scroll_target(effect),
        card.response.rect,
    );
    moduwu_design::scroll_into_view_on_draw(
        ui,
        effect_card_scroll_target(effect),
        card.response.rect,
    );
    changed
}

/// The scroll-into-view target of `effect`'s card
/// ([`moduwu_design::scroll_into_view_on_draw`]). Each effect has at most one
/// card in the effect list the sidebar shows.
fn effect_card_scroll_target(effect: MaskEffect) -> egui::Id {
    egui::Id::new("calibraw-effect-card-scroll").with(effect.shader_id())
}

fn effect_card_reveal_id(effect: MaskEffect) -> egui::Id {
    egui::Id::new("calibraw-reveal-effect-card").with(effect.shader_id())
}

/// Scrolls to the card of the just added `effect`. It also counts as opening
/// the card, so the others close if the preference asks for it
/// ([`super::single_open_cards`]). Portrait shows the card alone in a scroll
/// area of its own, which starts at the top instead.
pub(super) fn reveal_effect_card(ctx: &egui::Context, effect: MaskEffect) {
    if Sidebar::cards_use_footer(ctx) {
        Sidebar::note_effect_added(ctx);
        return;
    }
    ctx.data_mut(|data| data.insert_temp(effect_card_reveal_id(effect), true));
    moduwu_design::request_scroll_into_view(ctx, effect_card_scroll_target(effect), None);
}

fn open_effect_card_id(effect: MaskEffect) -> egui::Id {
    egui::Id::new("calibraw-open-effect-card").with(effect.shader_id())
}

/// Records that `effect`'s card is drawn expanded in this pass. Each effect
/// has at most one card in the effect list the sidebar shows.
fn note_open_effect_card(ctx: &egui::Context, effect: MaskEffect) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|data| data.insert_temp(open_effect_card_id(effect), pass));
}

/// Whether the sidebar drew `effect`'s card expanded earlier in this pass.
/// The desktop sidebar panel is drawn before the preview, so on-canvas
/// controls can follow the card without a frame of lag.
pub(crate) fn effect_card_open(ctx: &egui::Context, effect: MaskEffect) -> bool {
    ctx.data(|data| data.get_temp::<u64>(open_effect_card_id(effect)))
        == Some(ctx.cumulative_pass_nr())
}

fn apply_card_action<Settings>(
    action: super::adjustment_cards::CardAction,
    settings: &mut Settings,
) -> bool
where
    Settings: EffectSettings,
{
    use super::adjustment_cards::CardAction;

    match action {
        CardAction::None | CardAction::Toggle => false,
        CardAction::Reset => {
            *settings = Settings::initial();
            true
        }
    }
}

/// The effects the photo's Effects card offers as quick-add buttons
/// ([`add_effect_controls`]): those most edits reach for, two to a row.
pub(super) const QUICK_EFFECTS: [MaskEffect; 4] = [
    MaskEffect::Vignette,
    MaskEffect::StyledGlow,
    MaskEffect::Grain,
    MaskEffect::Defocus,
];

/// Columns of [`add_effect_buttons`].
const QUICK_COLUMNS: usize = 2;

/// One button per effect in `effects`, in rows of up to
/// [`QUICK_COLUMNS`] equal buttons with [`moduwu_design::SPACE_SM`] between
/// them, that adds the effect to `components`. Returns the effect whose
/// button was clicked. An effect already in `components`, or any effect once
/// `components` is full, has its button disabled.
fn add_effect_buttons(
    ui: &mut Ui,
    effects: &[MaskEffect],
    components: &[EffectComponent],
) -> Option<MaskEffect> {
    let gap = moduwu_design::SPACE_SM;
    let full = effect_places(components) >= MAX_EFFECT_COMPONENTS;
    let columns = effects.len().clamp(1, QUICK_COLUMNS);
    let width = ((ui.available_width() - gap * (columns - 1) as f32) / columns as f32).max(1.0);
    let mut added = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
        for row in effects.chunks(columns) {
            ui.horizontal(|ui| {
                for &effect in row {
                    let present = components
                        .iter()
                        .any(|component| component.effect == effect);
                    let response = ui
                        .add_enabled_ui(!present && !full, |ui| {
                            moduwu_design::labelled_icon_button(
                                ui,
                                moduwu_design::ButtonKind::Secondary,
                                Some(moduwu_design::Icon::Plus),
                                tr(effect.label()),
                                Some(width),
                            )
                        })
                        .inner;
                    let response = super::explain(ui, response, || {
                        effect_explainer(effect, tr(effect.label()))
                    })
                    .on_disabled_hover_text(if present {
                        tr_fmt(
                            "{effect} is already added",
                            &[("effect", &tr(effect.label()))],
                        )
                    } else {
                        tr_fmt(
                            "At most {max} effects can be added",
                            &[("max", &MAX_EFFECT_COMPONENTS)],
                        )
                    });
                    if response.clicked() {
                        added = Some(effect);
                    }
                }
            });
        }
    });
    added
}

/// Tooltip for an effect card's title.
pub(super) fn effect_description(effect: MaskEffect) -> Option<&'static str> {
    effect.description().map(tr)
}

/// The feature popup of `effect`'s tile, button or card, under `title`.
pub(in crate::ui::sidebar) fn effect_explainer(
    effect: MaskEffect,
    title: &'static str,
) -> super::Explainer {
    super::Explainer::new(title, picker::effect_icon(effect))
        .body(effect_description(effect))
        .note(effect.is_experimental().then(|| tr("Experimental")))
        .image(effect_image(effect))
}

/// A photo with `effect`, for its popup and slide, for those that have one.
fn effect_image(effect: MaskEffect) -> Option<&'static [u8]> {
    match effect {
        MaskEffect::Blur => Some(include_bytes!("../../../../assets/guide/blur.webp")),
        MaskEffect::Fog => Some(include_bytes!("../../../../assets/guide/fog.webp")),
        MaskEffect::StyledGlow => Some(include_bytes!("../../../../assets/guide/glow.webp")),
        _ => None,
    }
}

fn effect_color(
    ui: &mut Ui,
    id_salt: impl egui::AsIdSalt,
    color: &mut [f32; 3],
    spec: ColorParamSpec,
) -> bool {
    crate::ui::components::color_picker::sidebar_color_picker(
        ui,
        id_salt,
        color,
        tr(spec.label),
        tr(spec.tooltip),
    )
}

/// How a light is coloured, Warmth or Custom (Glow and Light Rays), then the
/// control of the one chosen: Warmth's, which `warmth_slider` draws, or the
/// colour picker. The choice needs no label: the control below it names it. A colour never picked starts as `warmth_swatch`, the colour
/// the Warmth gives, so switching to Custom keeps the look.
fn light_color(
    ui: &mut Ui,
    id_salt: impl egui::AsIdSalt,
    mode: &mut LightColorMode,
    color: &mut [f32; 3],
    spec: ColorParamSpec,
    warmth_swatch: [f32; 3],
    warmth_slider: impl FnOnce(&mut Ui) -> bool,
) -> bool {
    let options = LightColorMode::ALL.map(|option| (option, tr(option.label())));
    let width = ui.available_width().max(1.0);
    let switched = moduwu_design::segmented_control(ui, mode, &options, width).changed();
    if switched && *mode == LightColorMode::Custom && *color == spec.default {
        *color = warmth_swatch;
    }
    let edited = match *mode {
        LightColorMode::Warmth => warmth_slider(ui),
        LightColorMode::Custom => effect_color(ui, id_salt, color, spec),
    };
    switched | edited
}

/// A switch with its help as the tooltip.
fn effect_toggle(ui: &mut Ui, value: &mut bool, spec: ToggleSpec) -> bool {
    moduwu_design::toggle_with_help(ui, value, tr(spec.label), tr(spec.help)).changed()
}
