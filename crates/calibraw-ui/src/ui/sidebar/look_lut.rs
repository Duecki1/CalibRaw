//! The Develop card that chooses the photo's LUT and its amount.

use super::adjustment_cards::{CardAction, CardState};
use super::*;
use crate::app::{LutChoice, LOOK_LUT_CARD_TITLE};
use crate::i18n::{tr, tr_fmt};
use crate::luts::LookLut;
use crate::ui::components::lut_browser::{LutBrowser, LutCatalog, LutSelection};
use crate::ui::components::preview_list::{ListHeight, ROW_PITCH};

/// Rows the list shows before it scrolls in the docked panel; the half row
/// shows that it scrolls.
const VISIBLE_LUT_ROWS: f32 = 6.5;
/// Rows the list keeps in the portrait panel, where it fills the panel.
const MIN_PORTRAIT_LUT_ROWS: f32 = 5.0;

/// What the LUT card asks for.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum LookLutAction {
    Select(LutChoice),
    /// 0–1.
    Amount(f32),
    Import,
    /// Look for the photo's missing LUT in every file of the linked folder.
    Search,
    CancelSearch,
    /// Flip the card's switch.
    Toggle,
    /// No LUT, switched on.
    Reset,
}

pub(super) struct LookLutResponse {
    pub(super) action: Option<LookLutAction>,
    /// The row a hovering pointer rests on; `Some(None)` is the None row.
    pub(super) hovered: Option<LutChoice>,
}

/// The search for a missing LUT in the linked folder.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum MissingLutSearch {
    Unavailable,
    Offered,
    /// 0–1 of the files are read.
    Running(f32),
}

/// What the card's Import button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct LutImportButton<'a> {
    pub(super) enabled: bool,
    pub(super) running: bool,
    /// The folder the files are copied into, when it is not the library.
    pub(super) folder: Option<&'a str>,
}

/// What the LUT card shows.
pub(super) struct LookLutView<'a> {
    pub(super) look: Option<&'a LookLut>,
    /// The card's switch.
    pub(super) on: bool,
    pub(super) catalog: LutCatalog<'a>,
    pub(super) selection: LutSelection<'a>,
    pub(super) search: MissingLutSearch,
    /// `None` without a library to import into.
    pub(super) import: Option<LutImportButton<'a>>,
    /// Docked, the card folds and its list is a few rows high. In portrait
    /// it shows alone, and its list fills the panel so the card fits whole.
    pub(super) layout: ScreenLayout,
}

impl Sidebar {
    /// The LUT card: the LUTs to choose from, then the amount of the chosen
    /// one and Import….
    pub(super) fn show_look_lut(
        ui: &mut Ui,
        browser: &mut LutBrowser,
        view: &LookLutView<'_>,
    ) -> LookLutResponse {
        let mut response = LookLutResponse {
            action: None,
            hovered: None,
        };
        let foldable = view.layout == ScreenLayout::Horizontal;
        // Reset chooses no LUT.
        let state = CardState::new(view.on, view.look.is_some());
        let card = Self::adjustment_card(ui, LOOK_LUT_CARD_TITLE, false, foldable, state, |ui| {
            browser.show_search(ui, view.catalog);
            let list_id = "develop-look-lut-list";
            let mut show_list = |ui: &mut Ui, height| {
                browser.show_list(ui, list_id, height, view.catalog, view.selection)
            };
            let list = match view.layout {
                ScreenLayout::Horizontal => show_list(ui, ListHeight::Rows(VISIBLE_LUT_ROWS)),
                ScreenLayout::Vertical => {
                    let min_height = ROW_PITCH * MIN_PORTRAIT_LUT_ROWS;
                    Self::portrait_fill(ui, list_id, min_height, |ui, height| {
                        show_list(ui, ListHeight::Points(height))
                    })
                }
            };
            if let Some(choice) = list.chosen {
                response.action = Some(LookLutAction::Select(choice));
            }
            response.hovered = list.hovered;
            match view.search {
                MissingLutSearch::Unavailable => {}
                MissingLutSearch::Offered => {
                    if moduwu_design::full_width_button(ui, tr("Search LUT folder"))
                        .on_hover_text(tr("Read the files of the LUT folder to find this photo's LUT under another name."))
                        .clicked()
                    {
                        response.action = Some(LookLutAction::Search);
                    }
                }
                MissingLutSearch::Running(fraction) => {
                    moduwu_design::progress_bar(ui, Some(fraction), tr("Search LUT folder"));
                    if moduwu_design::full_width_button(ui, tr("Cancel")).clicked() {
                        response.action = Some(LookLutAction::CancelSearch);
                    }
                }
            }
            if let Some(look) = view.look {
                let mut percent = look.amount * 100.0;
                if AdjustmentSlider::new(tr("Amount"), &mut percent, 0.0..=100.0)
                    .decimals(0)
                    .step(1.0)
                    .reset_to(LookLut::DEFAULT_AMOUNT * 100.0)
                    .show(ui)
                {
                    response.action = Some(LookLutAction::Amount(percent / 100.0));
                }
            }
            if let Some(import) = view.import {
                let label = if import.running {
                    tr("Importing…")
                } else {
                    tr("Import…")
                };
                let button = ui
                    .add_enabled_ui(import.enabled, |ui| {
                        moduwu_design::full_width_button(ui, label)
                    })
                    .inner;
                let button = match import.folder {
                    Some(folder) => button.on_hover_text(tr_fmt(
                        "Copy .cube files into {folder}",
                        &[("folder", &folder)],
                    )),
                    None => button,
                };
                if button.clicked() {
                    response.action = Some(LookLutAction::Import);
                }
            }
        });
        match card {
            CardAction::None => {}
            CardAction::Toggle => response.action = Some(LookLutAction::Toggle),
            CardAction::Reset => response.action = Some(LookLutAction::Reset),
        }
        response
    }
}
