mod controls;
pub(super) mod fog;
mod generated;
pub(super) mod glow;
mod instances;
pub(super) mod legacy;
pub(super) mod lens_blur;
pub(super) mod light_shafts;
mod picker;
pub(super) mod radial_blur;
pub(super) mod relight;
pub(super) mod tilt_shift;
pub(super) mod vignette;

use crate::i18n::{tr, tr_fmt};
pub(crate) use controls::EffectFrame;
use controls::{
    effect_details, effect_details_with_help, effect_position, pattern_seed, PositionSpace,
};
pub(super) use generated::generated_card;
pub(crate) use instances::InstanceSelection;
pub(crate) use lens_blur::focus_range_adjusting;
pub(super) use picker::{
    add_effect_button, add_effect_controls, effect_picker_popup, EffectPick, PhotoTiles,
};

use super::{egui, MaskEffect, Ui};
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
fn style_control(ui: &mut Ui, effect: MaskEffect, choice: &mut StyleChoice) {
    ui.add_enabled_ui(choice.offered.len() > 1, |ui| {
        moduwu_design::form_combo(
            ui,
            tr("Style"),
            ("effect-style", effect.shader_id()),
            tr(choice.current.label()),
            240.0,
            |ui| {
                for style in &choice.offered {
                    if ui
                        .selectable_label(*style == choice.current, tr(style.label()))
                        .clicked()
                        && *style != choice.current
                    {
                        choice.picked = Some(*style);
                    }
                }
            },
        );
    });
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
/// in the header (in the shared footer on portrait screens), and `body`,
/// collapsible. Returns whether the switch or `body` changed anything.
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
            if ui.ctx().content_rect().height() > ui.ctx().content_rect().width() {
                match super::Sidebar::take_pending_vertical_effect_action(ui.ctx(), effect.label())
                {
                    super::adjustment_cards::EffectCardAction::None => {}
                    super::adjustment_cards::EffectCardAction::Reset => {
                        if let Some(reset) = &mut reset {
                            *reset.requested = true;
                        }
                    }
                    super::adjustment_cards::EffectCardAction::Toggle => {
                        *enabled = !*enabled;
                        changed = true;
                    }
                    super::adjustment_cards::EffectCardAction::Remove => *remove = true,
                }
                if !*remove {
                    ui.add_enabled_ui(*enabled, |ui| changed |= body(ui));
                    super::Sidebar::register_vertical_effect_actions(
                        ui,
                        effect.label(),
                        *enabled,
                        reset.is_some(),
                    );
                }
            } else {
                let mut header_clicked = false;
                let ctx = ui.ctx().clone();
                let header = egui::collapsing_header::CollapsingState::load_with_default_open(
                    ui.ctx(),
                    ui.make_persistent_id("expanded"),
                    true,
                );
                let was_open = header.is_open();
                let mut header = header.show_header(ui, |ui| {
                    let name = effect_card_name(effect);
                    let edited = reset.as_ref().is_some_and(|reset| reset.edited);
                    let row = moduwu_design::section_header_row(ui, name, edited, |ui| {
                        let mut rects = Vec::with_capacity(3);
                        if let Some(reset) = &mut reset {
                            if let Some(button) = moduwu_design::section_reset_button(
                                ui,
                                reset.edited,
                                egui_phosphor::regular::ARROW_COUNTER_CLOCKWISE,
                                &tr_fmt("Reset {title}", &[("title", &name)]),
                            ) {
                                *reset.requested = button.clicked();
                                rects.push(button.rect);
                            }
                        }
                        // Switch and reset line up with the adjustment cards'.
                        let switch = moduwu_design::toggle_switch(ui, enabled, name);
                        changed |= switch.changed();
                        rects.push(switch.rect);
                        let menu = moduwu_design::section_menu_button(
                            ui,
                            egui_phosphor::regular::DOTS_THREE,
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
                        rects.push(menu.rect);
                        rects
                    });
                    if let Some(help) = effect_description(effect) {
                        row.title.on_hover_text(help);
                    }
                    header_clicked = row.background_clicked;
                });
                if header_clicked {
                    header.toggle();
                }
                let open = super::single_open_cards::stays_open(
                    &ctx,
                    effect_card_scroll_target(effect),
                    was_open,
                    revealed,
                    header.is_open(),
                );
                header.set_open(open);
                if open {
                    note_open_effect_card(&ctx, effect);
                }
                header.body_unindented(|ui| {
                    ui.add_enabled_ui(*enabled, |ui| changed |= body(ui));
                });
            }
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
/// ([`super::single_open_cards`]).
pub(super) fn reveal_effect_card(ctx: &egui::Context, effect: MaskEffect) {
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

/// Effects that once were Effects-card sliders. The cards offer them as
/// quick-add buttons ([`add_effect_controls`]).
pub(super) const FINISH_EFFECTS: [MaskEffect; 3] = [
    MaskEffect::StyledGlow,
    MaskEffect::Grain,
    MaskEffect::Vignette,
];

/// One button per effect in `effects`, in a grid of up to two columns, that
/// adds the effect to `components`. Returns the effect whose button was
/// clicked. An effect already in `components`, or any effect once
/// `components` is full, has its button disabled.
fn add_effect_buttons(
    ui: &mut Ui,
    effects: &[MaskEffect],
    components: &[EffectComponent],
) -> Option<MaskEffect> {
    const COLUMNS: usize = 2;
    let full = effect_places(components) >= MAX_EFFECT_COMPONENTS;
    let mut added = None;
    ui.columns(effects.len().clamp(1, COLUMNS), |columns| {
        let column_count = columns.len();
        for (index, &effect) in effects.iter().enumerate() {
            let ui = &mut columns[index % column_count];
            let present = components
                .iter()
                .any(|component| component.effect == effect);
            let label = format!("{}  {}", egui_phosphor::regular::PLUS, tr(effect.label()));
            let response = ui
                .add_enabled_ui(!present && !full, |ui| {
                    moduwu_design::full_width_button(ui, label)
                })
                .inner
                .on_hover_text(if effect.is_experimental() {
                    tr_fmt(
                        "Add {effect} (experimental)",
                        &[("effect", &tr(effect.label()))],
                    )
                } else {
                    tr_fmt("Add {effect}", &[("effect", &tr(effect.label()))])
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
    added
}

/// Tooltip for an effect card's title.
pub(super) fn effect_description(effect: MaskEffect) -> Option<&'static str> {
    effect.description().map(tr)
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

/// Width of the Light color choice where the card is wide enough.
const LIGHT_COLOR_WIDTH: f32 = 160.0;

/// How a light is coloured, Warmth or Custom (Glow and Light Rays), then the
/// control of the one chosen: Warmth's, which `warmth_slider` draws, or the
/// colour picker. A colour never picked starts as `warmth_swatch`, the colour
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
    let switched =
        moduwu_design::form_row(ui, tr("Light color"), LIGHT_COLOR_WIDTH, |ui, width| {
            moduwu_design::segmented_control(ui, mode, &options, width).changed()
        })
        .inner;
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
