use super::sheet_header::HeaderRow;
use super::*;
use crate::i18n::{tr, tr_fmt};
use crate::pipeline::CardSwitch;

/// What a card's header asked of its handler.
#[derive(Clone, Copy, Default)]
pub(super) enum CardAction {
    #[default]
    None,
    /// Flip the card's switch.
    Toggle,
    /// Reset the card's settings and switch it on.
    Reset,
}

struct CardActionLayout {
    action: CardAction,
    buttons: [egui::Rect; 3],
    button_count: usize,
}

impl CardActionLayout {
    fn button_rects(&self) -> &[egui::Rect] {
        &self.buttons[..self.button_count]
    }
}

#[derive(Clone, Copy)]
struct CardHeaderControls {
    /// The card's switch and edits.
    state: CardState,
    /// Takes part in closing other cards when one opens ([`single_open_cards`]).
    single_open: bool,
}

/// A section's switch and whether it has edits, which its header shows.
#[derive(Clone, Copy)]
pub(super) struct CardState {
    pub(super) on: bool,
    /// Whether the section's reset would change anything: its header shows a
    /// dot and offers reset only then. `None` where the edits are not tracked,
    /// so reset is always offered and no dot shows.
    pub(super) edited: Option<bool>,
}

impl CardState {
    pub(super) const fn new(on: bool, edited: bool) -> Self {
        Self {
            on,
            edited: Some(edited),
        }
    }

    /// A section whose edits are not tracked.
    pub(super) const fn untracked(on: bool) -> Self {
        Self { on, edited: None }
    }

    fn edited(self) -> bool {
        self.edited.unwrap_or(false)
    }

    fn offers_reset(self) -> bool {
        self.edited.unwrap_or(true)
    }

    /// Whether the header shows the switch: while the section is `open`,
    /// and on a folded section only when switching it would change the
    /// photo (it has edits, or is off), so untouched folded sections show
    /// just their title.
    fn shows_switch(self, open: bool) -> bool {
        open || self.offers_reset() || !self.on
    }
}

/// A photo-wide card: its switch and what its reset sets. One description
/// gives both the header's state ([`Self::state`]) and the effect of its
/// actions ([`Self::apply`]), so the two cannot disagree.
pub(super) struct PhotoCard<Reset: Fn(&mut ExposureParams)> {
    switch: CardSwitch,
    reset: Reset,
}

impl PhotoCard<fn(&mut ExposureParams)> {
    /// The card of `group`, reset to the defaults.
    pub(super) fn group(group: AdjustmentGroup) -> PhotoCard<impl Fn(&mut ExposureParams)> {
        PhotoCard::new(
            CardSwitch::of_group(group),
            move |exposure: &mut ExposureParams| exposure.reset_group(group),
        )
    }

    /// The card of `group`, reset to the photo-specific starting values in
    /// `defaults`.
    pub(super) fn group_from(
        group: AdjustmentGroup,
        defaults: &ExposureParams,
    ) -> PhotoCard<impl Fn(&mut ExposureParams) + '_> {
        PhotoCard::new(
            CardSwitch::of_group(group),
            move |exposure: &mut ExposureParams| exposure.copy_group_from(defaults, group),
        )
    }
}

impl<Reset: Fn(&mut ExposureParams)> PhotoCard<Reset> {
    /// The card switched by `switch` whose reset runs `reset`.
    pub(super) fn new(switch: CardSwitch, reset: Reset) -> Self {
        Self { switch, reset }
    }

    /// The card's switch, and whether its reset would change `exposure`.
    pub(super) fn state(&self, exposure: &ExposureParams) -> CardState {
        // `ExposureParams` is `Copy`; one probe per card and frame.
        let mut probe = *exposure;
        (self.reset)(&mut probe);
        CardState::new(exposure.card_on(self.switch), probe != *exposure)
    }

    /// Applies `action` from the card's header. Returns whether the edit changed.
    pub(super) fn apply(&self, action: CardAction, exposure: &mut ExposureParams) -> bool {
        match action {
            CardAction::None => false,
            CardAction::Toggle => exposure.set_card_on(self.switch, !exposure.card_on(self.switch)),
            CardAction::Reset => {
                (self.reset)(exposure);
                exposure.set_card_on(self.switch, true);
                true
            }
        }
    }
}

fn card_reveal_id(title: &str) -> egui::Id {
    egui::Id::new("calibraw-reveal-adjustment-card").with(title)
}

/// Unfolds the adjustment card titled `title` and scrolls it into view. Call
/// it in the pass that draws the card, before drawing it.
pub(super) fn reveal_adjustment_card(ctx: &egui::Context, title: &'static str) {
    let target = card_reveal_id(title);
    ctx.data_mut(|data| data.insert_temp(target, true));
    moduwu_design::request_scroll_into_view(ctx, target, Some(egui::Align::TOP));
}

/// The name an adjustment card shows. `title` stays the card's key (fold
/// state, reveal and pending footer actions use it), so only the name is
/// translated, and a card may show another name for the same key
/// ([`Sidebar::adjustment_card_named`]). Names listed here are literals so
/// the catalog extraction finds them; any other title, such as a mask effect
/// name from `calibraw-core`, is looked up by its English text.
pub(super) fn card_title_text(title: &'static str) -> &'static str {
    match title {
        "Light" => tr("Light"),
        "Tone Curve" => tr("Tone curve"),
        "Color" => tr("Color"),
        "Color Grading" => tr("Color grading"),
        "Detail" => tr("Detail"),
        "Effects" => tr("Effects"),
        "Color Mixer" => tr("Color mixer"),
        "Calibration" => tr("Calibration"),
        "Mask" => tr("Mask"),
        "Sub-mask" => tr("Component"),
        "Subject refinement" => tr("Subject refinement"),
        "Lens Corrections" => tr("Lens corrections"),
        "Film negative" => tr("Film negative"),
        "Camera match" => tr("Camera match"),
        "LUT" => tr("LUT"),
        _ => tr(title),
    }
}

/// A card's switch, showing `on`. Its title names it for assistive
/// technology; on a header the title shows beside it. A click on the returned
/// response asks to flip it.
/// The header and body of a foldable sidebar section, shared by adjustment
/// and effect cards: the disclosure chevron, then the row `header` draws given
/// whether the section is open, returning whether that row was clicked
/// outside its controls, which folds the section like the chevron. `reveal`
/// opens it; with `single_open` it takes part, under that key, in closing the
/// other sections when one opens ([`single_open_cards`]). Returns whether the
/// section is open.
pub(super) fn foldable_section(
    ui: &mut Ui,
    default_open: bool,
    reveal: bool,
    single_open: Option<egui::Id>,
    header: impl FnOnce(&mut Ui, bool) -> bool,
    body: impl FnOnce(&mut Ui),
) -> bool {
    let ctx = ui.ctx().clone();
    let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
        &ctx,
        ui.make_persistent_id("expanded"),
        default_open,
    );
    let was_open = state.is_open();
    if reveal {
        state.set_open(true);
    }
    let header_clicked = ui
        .horizontal(|ui| {
            // The chevron's place, which toggles by itself.
            let spacing = ui.spacing().item_spacing.x;
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.spacing_mut().indent = moduwu_design::SECTION_DISCLOSURE_WIDTH;
            state.show_toggle_button(ui, moduwu_design::section_disclosure_icon);
            ui.spacing_mut().item_spacing.x = spacing;
            header(ui, state.is_open())
        })
        .inner;
    if header_clicked {
        state.toggle(ui);
    }
    if let Some(card) = single_open {
        let open = single_open_cards::stays_open(&ctx, card, was_open, reveal, state.is_open());
        state.set_open(open);
    }
    let open = state.is_open();
    state.show_body_unindented(ui, body);
    open
}

pub(super) fn card_switch(ui: &mut Ui, on: bool, title: &str) -> egui::Response {
    let mut on = on;
    moduwu_design::toggle_switch(ui, &mut on, title)
}

impl Sidebar {
    /// The header row of the card keyed `title`, showing `name`: while
    /// `titled` its title and the edit dot, then its controls, given whether
    /// the card is `open`. Returns the action asked for and what the row
    /// reported.
    fn card_header_row(
        ui: &mut Ui,
        title: &'static str,
        name: &'static str,
        titled: bool,
        open: bool,
        state: CardState,
    ) -> (CardAction, HeaderRow) {
        let mut action = CardAction::None;
        let mut controls = Vec::new();
        let shown = if titled { name } else { "" };
        let row = moduwu_design::section_header_row(ui, shown, titled && state.edited(), |ui| {
            let card_actions = Self::card_actions(ui, name, open, state);
            action = card_actions.action;
            controls = card_actions.button_rects().to_vec();
            controls.clone()
        });
        if let Some(help) = MaskEffect::ALL
            .iter()
            .find(|effect| effect.label() == title)
            .and_then(|effect| mask_effects::effect_description(*effect))
        {
            row.title.on_hover_text(help);
        }
        (
            action,
            HeaderRow {
                tapped: row.background_clicked,
                controls,
            },
        )
    }

    /// The header buttons of the card named `name`, right to left: the
    /// switch ([`CardState::shows_switch`] given whether it is `open`), then
    /// reset while there is something to reset.
    fn card_actions(
        ui: &mut Ui,
        name: &'static str,
        open: bool,
        state: CardState,
    ) -> CardActionLayout {
        let mut action = CardAction::None;
        let switch = state
            .shows_switch(open)
            .then(|| card_switch(ui, state.on, name));
        if switch.as_ref().is_some_and(egui::Response::clicked) {
            action = CardAction::Toggle;
        }
        let reset = moduwu_design::section_reset_button(
            ui,
            state.offers_reset(),
            &tr_fmt("Reset {title}", &[("title", &name)]),
        );
        if reset.as_ref().is_some_and(egui::Response::clicked) {
            action = CardAction::Reset;
        }
        let mut buttons = [egui::Rect::NOTHING; 3];
        let mut button_count = 0;
        for rect in [switch, reset]
            .into_iter()
            .flatten()
            .map(|response| response.rect)
        {
            buttons[button_count] = rect;
            button_count += 1;
        }
        CardActionLayout {
            action,
            buttons,
            button_count,
        }
    }

    /// A card with a switch in its header, set from `state`; off greys out
    /// its body. Its handler applies the returned action, flipping the switch
    /// and resetting.
    pub(super) fn adjustment_card(
        ui: &mut Ui,
        title: &'static str,
        default_open: bool,
        foldable: bool,
        state: CardState,
        contents: impl FnOnce(&mut Ui),
    ) -> CardAction {
        Self::adjustment_card_named(
            ui,
            title,
            card_title_text(title),
            default_open,
            foldable,
            state,
            contents,
        )
    }

    /// [`Self::adjustment_card`] showing `name`, already translated, in place
    /// of its title's name: one card, keyed by `title`, that a state of the
    /// edit gives another name keeps its fold state and reveal.
    pub(super) fn adjustment_card_named(
        ui: &mut Ui,
        title: &'static str,
        name: &'static str,
        default_open: bool,
        foldable: bool,
        state: CardState,
        contents: impl FnOnce(&mut Ui),
    ) -> CardAction {
        Self::adjustment_card_controls(
            ui,
            title,
            name,
            default_open,
            foldable,
            CardHeaderControls {
                state,
                single_open: true,
            },
            contents,
        )
    }

    /// Whether cards drop their header and put their actions in the shared
    /// footer: on portrait screens.
    pub(super) fn cards_use_footer(ctx: &egui::Context) -> bool {
        let viewport = ctx.content_rect();
        viewport.height() > viewport.width()
    }

    /// A flat section ([`moduwu_design::flat_section`]). The switch only greys
    /// out its body; the header (fold, reset, switch) stays interactive so a
    /// section that is off can be switched on again.
    fn adjustment_card_controls(
        ui: &mut Ui,
        title: &'static str,
        name: &'static str,
        default_open: bool,
        foldable: bool,
        header_controls: CardHeaderControls,
        contents: impl FnOnce(&mut Ui),
    ) -> CardAction {
        let CardHeaderControls { state, single_open } = header_controls;
        let reveal = ui
            .ctx()
            .data_mut(|data| data.remove_temp::<bool>(card_reveal_id(title)))
            .unwrap_or(false);
        let mut action = CardAction::None;
        let card = moduwu_design::flat_section(ui, |ui| {
            ui.push_id(title, |ui| {
                ui.spacing_mut().interact_size.y =
                    moduwu_design::section_header_height(moduwu_design::Metrics::of(ui.ctx()));
                let body = |ui: &mut Ui| {
                    ui.add_enabled_ui(state.on, contents);
                    ui.add_space(crate::ui::layout::panel_padding(ui.ctx()) * 0.5);
                };
                if foldable && !Self::cards_use_footer(ui.ctx()) {
                    foldable_section(
                        ui,
                        default_open,
                        reveal,
                        single_open.then(|| card_reveal_id(title)),
                        |ui, open| {
                            let row;
                            (action, row) =
                                Self::card_header_row(ui, title, name, true, open, state);
                            row.tapped
                        },
                        body,
                    );
                } else {
                    action = Self::section_header(ui, |ui, titled| {
                        // Reset and the switch.
                        let titled = titled || Self::header_title_fits(ui, name, 2);
                        Self::card_header_row(ui, title, name, titled, true, state)
                    });
                    body(ui);
                }
            });
        });
        single_open_cards::keep_in_view(ui, card_reveal_id(title), card.response.rect);
        moduwu_design::scroll_into_view_on_draw(ui, card_reveal_id(title), card.response.rect);
        action
    }
}
