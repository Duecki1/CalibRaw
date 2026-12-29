//! The open document's develop state and the develop view's interaction state.

use super::*;
use crate::i18n::tr;
use crate::sidecar::{LensEditState, LensSource, SidecarTarget};

type DevelopThumbnailResult = Result<Option<RawThumbnail>, String>;

#[derive(Default)]
pub(crate) struct DevelopLoadingThumbnailState {
    /// The photo the thumbnail shows.
    pub(crate) photo: Option<SidecarTarget>,
    pub(crate) texture: Option<egui::TextureHandle>,
    pub(crate) texture_size: Option<[u32; 2]>,
    pub(crate) receiver: Option<mpsc::Receiver<DevelopThumbnailResult>>,
}

impl DevelopLoadingThumbnailState {
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum SidebarTab {
    #[default]
    Adjustments,
    Presets,
    Crop,
    Masks,
    Inpainting,
    Export,
    Info,
    History,
}

impl SidebarTab {
    /// The editing tools of the tool rail and Portrait's navigation. Export
    /// opens from the top bar, and Info from the docked top bar's capture
    /// summary or Portrait's ⋯ menu.
    pub(crate) const EDITING_TOOLS: [Self; 5] = [
        Self::Adjustments,
        Self::Presets,
        Self::Crop,
        Self::Masks,
        Self::Inpainting,
    ];

    /// Whether the tool shows the whole photo zoomed out: clear of the canvas
    /// edges by half a crop handle and, in the overlay layouts, fitted
    /// between the bars and the tool's own sheet, above Compare. Crop, whose
    /// handles sit on the photo's edges, and Export, which shows the photo as
    /// it is exported.
    pub(crate) fn fits_whole_photo(self) -> bool {
        matches!(self, Self::Crop | Self::Export)
    }

    /// The sidebar header title.
    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Adjustments => tr("Edit"),
            Self::Presets => tr("Presets"),
            Self::Crop => tr("Crop"),
            Self::Masks => tr("Masks"),
            Self::Inpainting => tr("Retouch"),
            Self::Export => tr("Export"),
            Self::Info => tr("Photo info"),
            Self::History => tr("History"),
        }
    }

    /// The label under the icon in compact navigation.
    pub(crate) fn short_label(self) -> &'static str {
        match self {
            Self::Adjustments => tr("Edit"),
            Self::Presets => tr("Presets"),
            Self::Crop => tr("Crop"),
            Self::Masks => tr("Masks"),
            Self::Inpainting => tr("Retouch"),
            Self::Export => tr("Export"),
            Self::Info => tr("Info"),
            Self::History => tr("History"),
        }
    }

    pub(crate) fn tooltip(self) -> &'static str {
        match self {
            Self::Adjustments => tr("Edit adjustments"),
            Self::Presets => tr("Presets"),
            Self::Crop => tr("Crop"),
            Self::Masks => tr("Masks"),
            Self::Inpainting => tr("Remove unwanted objects"),
            Self::Export => tr("Export"),
            Self::Info => tr("Image information"),
            Self::History => tr("Edit history"),
        }
    }

    /// The shortcut that opens this tool, for the editing tools.
    pub(crate) const fn shortcut(self) -> Option<super::ShortcutAction> {
        use super::ShortcutAction;
        match self {
            Self::Adjustments => Some(ShortcutAction::EditTool),
            Self::Presets => Some(ShortcutAction::PresetsTool),
            Self::Crop => Some(ShortcutAction::CropTool),
            Self::Masks => Some(ShortcutAction::MasksTool),
            Self::Inpainting => Some(ShortcutAction::RetouchTool),
            Self::Export | Self::Info | Self::History => None,
        }
    }

    pub(crate) const fn glyph(self) -> moduwu_design::Icon {
        use moduwu_design::Icon;
        match self {
            Self::Adjustments => Icon::Sliders,
            Self::Presets => Icon::Palette,
            Self::Crop => Icon::Crop,
            Self::Masks => Icon::Mask,
            Self::Inpainting => Icon::Retouch,
            Self::Export => Icon::Export,
            Self::Info => Icon::Info,
            Self::History => Icon::Undo,
        }
    }
}

/// The tabs of the docked Develop layout's left panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SidePanelTab {
    /// The edit history, whose states a click returns to.
    #[default]
    History,
    /// The open photo's metadata.
    Info,
}

impl SidePanelTab {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::History => tr("History"),
            Self::Info => tr("Info"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum InpaintTool {
    #[default]
    Remove,
    Clone,
    Heal,
}

impl InpaintTool {
    pub(crate) const ALL: [Self; 3] = [Self::Remove, Self::Clone, Self::Heal];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Remove => tr("Remove"),
            Self::Clone => tr("Clone"),
            Self::Heal => tr("Heal"),
        }
    }

    pub(crate) const fn retouch(self) -> Option<RetouchTool> {
        match self {
            Self::Remove => None,
            Self::Clone => Some(RetouchTool::Clone),
            Self::Heal => Some(RetouchTool::Heal),
        }
    }

    pub(crate) const fn matches_stroke_tool(self, retouch: Option<RetouchTool>) -> bool {
        matches!(
            (self, retouch),
            (Self::Remove, None)
                | (Self::Clone, Some(RetouchTool::Clone))
                | (Self::Heal, Some(RetouchTool::Heal))
        )
    }
}

/// How a Clone or Heal stroke gets its source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum RetouchSourceMode {
    /// Each stroke copies from the best match the retouch job finds near it.
    #[default]
    Auto,
    /// Strokes copy from the source the user places, as its alignment says.
    Manual,
}

impl RetouchSourceMode {
    pub(crate) const ALL: [Self; 2] = [Self::Auto, Self::Manual];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Auto => tr("Auto"),
            Self::Manual => tr("Manual"),
        }
    }
}

/// What a drag over the photo does in the Crop tab.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum CropTool {
    /// Moves and resizes the crop.
    #[default]
    Crop,
    /// Draws a line along a horizon or vertical edge to level the photo.
    Straighten,
    /// Draws and reshapes perspective guides.
    Guides,
}

/// The composition guide drawn in the crop while the Crop tab is open.
/// An app preference, saved by name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CropOverlay {
    /// Only the crop border.
    None,
    /// The rule of thirds.
    #[default]
    Thirds,
    /// A square grid for checking lines.
    Grid,
    /// 45° lines from every corner (the diagonal method).
    Diagonals,
    /// One diagonal and the perpendiculars to it from the other corners.
    Triangles,
    /// Lines at the golden sections of each side (the phi grid).
    GoldenRatio,
    /// The whirling-squares golden spiral with its square divisions.
    GoldenSpiral,
}

impl CropOverlay {
    /// The menu order, which the next-overlay shortcut also cycles through.
    pub(crate) const ALL: [Self; 7] = [
        Self::None,
        Self::Thirds,
        Self::Grid,
        Self::Diagonals,
        Self::Triangles,
        Self::GoldenRatio,
        Self::GoldenSpiral,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::None => tr("None"),
            Self::Thirds => tr("Thirds"),
            Self::Grid => tr("Grid"),
            Self::Diagonals => tr("Diagonals"),
            Self::Triangles => tr("Triangles"),
            Self::GoldenRatio => tr("Golden ratio"),
            Self::GoldenSpiral => tr("Golden spiral"),
        }
    }

    /// Whether the overlay is asymmetric, so `CropOverlayFlip` turns it.
    pub(crate) fn turns(self) -> bool {
        matches!(self, Self::Triangles | Self::GoldenSpiral)
    }

    /// The next entry of `ALL`, wrapping around.
    pub(crate) fn next(self) -> Self {
        let index = Self::ALL
            .iter()
            .position(|overlay| *overlay == self)
            .unwrap_or_default();
        Self::ALL[(index + 1) % Self::ALL.len()]
    }
}

/// Which way an asymmetric crop overlay faces: its mirror images about the
/// crop's vertical and horizontal centre lines. Saved by name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CropOverlayFlip {
    #[default]
    None,
    Horizontal,
    Both,
    Vertical,
}

impl CropOverlayFlip {
    /// The next orientation in declaration order, wrapping around. Each step
    /// mirrors about one axis, so a spiral's eye moves to the next quadrant.
    pub(crate) fn next(self) -> Self {
        match self {
            Self::None => Self::Horizontal,
            Self::Horizontal => Self::Both,
            Self::Both => Self::Vertical,
            Self::Vertical => Self::None,
        }
    }

    /// Whether the overlay is mirrored (horizontally, vertically).
    pub(crate) fn mirrors(self) -> (bool, bool) {
        match self {
            Self::None => (false, false),
            Self::Horizontal => (true, false),
            Self::Both => (true, true),
            Self::Vertical => (false, true),
        }
    }
}

/// What a drag over the photo samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AreaPicker {
    /// A neutral area, for the white balance.
    WhiteBalance,
    /// Unexposed film, for the base of a film negative.
    FilmBase,
}

impl AreaPicker {
    /// The vertical layout's section that holds the picker's card.
    pub(crate) const fn section(self) -> AdjustmentSection {
        match self {
            Self::WhiteBalance => AdjustmentSection::Color,
            // The Film negative card leads the Light section.
            Self::FilmBase => AdjustmentSection::Light,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum AdjustmentSection {
    #[default]
    Light,
    ToneCurve,
    /// Shown only when the LUT card is (`Sidebar::look_lut_card_shown`).
    Lut,
    Color,
    ColorGrading,
    Detail,
    Effects,
    ColorMixer,
    Optics,
    Calibration,
}

impl AdjustmentSection {
    /// The section that shows `card` in the vertical layout, which orders its
    /// sections as the cards are ordered. The camera profile has none: the
    /// Light section shows it.
    pub(crate) const fn of_card(card: DevelopCard) -> Option<Self> {
        match card {
            DevelopCard::CameraProfile => None,
            DevelopCard::Light => Some(Self::Light),
            DevelopCard::ToneCurve => Some(Self::ToneCurve),
            DevelopCard::Lut => Some(Self::Lut),
            DevelopCard::Color => Some(Self::Color),
            DevelopCard::ColorGrading => Some(Self::ColorGrading),
            DevelopCard::Detail => Some(Self::Detail),
            DevelopCard::Effects => Some(Self::Effects),
            DevelopCard::ColorMixer => Some(Self::ColorMixer),
            DevelopCard::LensCorrections => Some(Self::Optics),
            DevelopCard::Calibration => Some(Self::Calibration),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum MaskSection {
    #[default]
    Properties,
    Light,
    ToneCurve,
    Color,
    ColorGrading,
    Detail,
    Effects,
    ColorMixer,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ToneCurveTab {
    #[default]
    Rgb,
    Red,
    Green,
    Blue,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ColorGradeTab {
    Shadows,
    #[default]
    Midtones,
    Highlights,
    Global,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum HslMixerColor {
    #[default]
    Red,
    Orange,
    Yellow,
    Green,
    Aqua,
    Blue,
    Purple,
    Magenta,
}

impl HslMixerColor {
    pub(crate) const ALL: [Self; 8] = [
        Self::Red,
        Self::Orange,
        Self::Yellow,
        Self::Green,
        Self::Aqua,
        Self::Blue,
        Self::Purple,
        Self::Magenta,
    ];

    pub(crate) const fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct LensCorrectionState {
    pub enabled: bool,
    /// The correction the installed source has, which stays while another is
    /// prepared ([`Self::note_applied`]).
    applied: Option<LensCorrection>,
    /// The edit the photo shows with `applied` ([`Self::restore_applied`]).
    applied_edit: LensEditState,
    pub corrections: LensfunCorrections,
    pub catalog: LensfunCatalog,
    pub selected_maker: String,
    pub selected_model: String,
    /// A brand chosen in the Lens Corrections card whose lens is not picked
    /// yet ([`Self::choose_maker`]). It is no part of the edit.
    browsed: Option<BrowsedMaker>,
    /// What is applied: the selected profile, or instead of it hand-set or
    /// built-in corrections. Never [`LensSource::Automatic`], which an open
    /// photo has settled ([`Self::settled`]).
    pub source: LensSource,
    /// Whether the photo carries a built-in lens correction
    /// (`LoadedRaw::embedded_lens_warp`).
    pub built_in_available: bool,
}

/// A brand whose lenses the Lens Corrections card lists while the selected
/// profile, of another brand or none, stays the photo's.
#[derive(Clone, Debug)]
struct BrowsedMaker {
    maker: String,
    /// The selected maker and model when the brand was chosen. The brand is
    /// forgotten once they change otherwise: by an undo, a paste or a preset.
    selected: (String, String),
}

/// The modes of the Lens Corrections card's selector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LensMode {
    /// The photo's built-in correction ([`LensSource::Embedded`]).
    BuiltIn,
    Profile,
    Manual,
}

/// The Settings choice for lens correction on photos with no saved edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AutomaticLensCorrection {
    /// Apply the profile matched from the RAW metadata when a photo opens.
    pub enabled: bool,
    /// Which parts of that profile the automatic correction (and a card
    /// reset) uses.
    pub corrections: LensfunCorrections,
}

/// Matches the Settings defaults: geometry on, vignetting off.
impl Default for AutomaticLensCorrection {
    fn default() -> Self {
        Self {
            enabled: true,
            corrections: LensfunCorrections {
                geometry: true,
                vignetting: false,
            },
        }
    }
}

impl AutomaticLensCorrection {
    /// The lens edit of a photo that has not been opened, which its first
    /// open settles ([`LensSource::Automatic`]).
    pub(crate) fn unopened_edit(self) -> LensEditState {
        LensEditState::automatic(self.enabled, self.corrections)
    }

    /// The choice an edit left automatic holds ([`Self::unopened_edit`]);
    /// `None` for any other edit.
    pub(crate) fn of_unopened_edit(lens: &LensEditState) -> Option<Self> {
        (lens.source == LensSource::Automatic).then(|| Self {
            enabled: lens.enabled,
            corrections: lens.corrections(),
        })
    }
}

impl LensCorrectionState {
    /// The state of a photo with no saved lens edits: its built-in
    /// correction when it has one (`built_in_available`) and `automatic`
    /// corrects geometry, otherwise the auto-matched profile; applied only
    /// when `automatic` allows it. The match is still selected when it is not
    /// applied so the user can enable it from the card.
    pub(crate) fn automatic(
        catalog: LensfunCatalog,
        automatic: AutomaticLensCorrection,
        built_in_available: bool,
    ) -> Self {
        let lens = Self::automatic_edit(&catalog, automatic, built_in_available);
        Self {
            enabled: lens.enabled,
            applied: None,
            applied_edit: LensEditState::default(),
            corrections: automatic.corrections,
            selected_maker: lens.maker,
            selected_model: lens.model,
            browsed: None,
            catalog,
            source: lens.source,
            built_in_available,
        }
    }

    /// Resets the edit to what [`Self::automatic`] gives the photo, which
    /// shows its previous correction until it is corrected again.
    pub(crate) fn reset(&mut self, automatic: AutomaticLensCorrection) {
        *self = Self {
            applied: self.applied.take(),
            applied_edit: std::mem::take(&mut self.applied_edit),
            ..Self::automatic(
                std::mem::take(&mut self.catalog),
                automatic,
                self.built_in_available,
            )
        };
    }

    /// The lens edit, as sidecars store it.
    pub(crate) fn edit(&self) -> LensEditState {
        LensEditState {
            enabled: self.enabled,
            maker: self.selected_maker.clone(),
            model: self.selected_model.clone(),
            geometry: self.corrections.geometry,
            vignetting: self.corrections.vignetting,
            source: self.source,
        }
    }

    /// The correction the installed source has, whatever the edit asks for.
    pub(crate) fn applied(&self) -> Option<&LensCorrection> {
        self.applied.as_ref()
    }

    /// Records that the photo shows the edit: its source has `correction`.
    pub(crate) fn note_applied(&mut self, correction: Option<LensCorrection>) {
        self.applied = correction;
        self.applied_edit = self.edit();
    }

    /// The edit the photo shows, whatever the card asks for.
    pub(crate) fn applied_edit(&self) -> &LensEditState {
        &self.applied_edit
    }

    /// Returns the edit to the one the photo shows, after a newer one's
    /// correction failed or was cancelled.
    pub(crate) fn restore_applied(&mut self) {
        self.enabled = self.applied_edit.enabled;
        self.corrections = self.applied_edit.corrections();
        self.selected_maker.clone_from(&self.applied_edit.maker);
        self.selected_model.clone_from(&self.applied_edit.model);
        self.source = self.applied_edit.source;
        self.browsed = None;
    }

    /// The lens edit [`Self::automatic`] gives a photo with `catalog`.
    fn automatic_edit(
        catalog: &LensfunCatalog,
        automatic: AutomaticLensCorrection,
        built_in_available: bool,
    ) -> LensEditState {
        let source = Self::automatic_source(automatic, built_in_available);
        let selected = catalog.auto_match.as_ref();
        let correctable =
            source == LensSource::Embedded || (catalog.available && selected.is_some());
        let (maker, model) = selected.map_or_else(Default::default, |lens| {
            (lens.maker.clone(), lens.model.clone())
        });
        LensEditState {
            enabled: automatic.enabled && correctable,
            maker,
            model,
            geometry: automatic.corrections.geometry,
            vignetting: automatic.corrections.vignetting,
            source,
        }
    }

    /// `lens` as this photo takes it: an edit copied from a photo that was
    /// not opened yet ([`LensSource::Automatic`]) becomes this photo's own
    /// automatic correction.
    pub(crate) fn settled(&self, lens: LensEditState) -> LensEditState {
        match AutomaticLensCorrection::of_unopened_edit(&lens) {
            Some(automatic) => {
                Self::automatic_edit(&self.catalog, automatic, self.built_in_available)
            }
            None => lens,
        }
    }

    /// What [`Self::automatic`] applies: the built-in correction, which
    /// corrects only geometry, when the photo has one and `automatic` corrects
    /// geometry, otherwise the profile.
    fn automatic_source(
        automatic: AutomaticLensCorrection,
        built_in_available: bool,
    ) -> LensSource {
        if built_in_available && automatic.corrections.geometry {
            LensSource::Embedded
        } else {
            LensSource::Profile
        }
    }

    /// Whether the profile, its corrections or the source differ from what
    /// [`Self::automatic`] would set, which the Lens Corrections card's reset
    /// restores. The switch is not compared.
    pub(crate) fn differs_from_automatic(&self, automatic: AutomaticLensCorrection) -> bool {
        let (maker, model) = self
            .catalog
            .auto_match
            .as_ref()
            .map_or(("", ""), |lens| (lens.maker.as_str(), lens.model.as_str()));
        self.source != Self::automatic_source(automatic, self.built_in_available)
            || self.corrections != automatic.corrections
            || self.selected_maker != maker
            || self.selected_model != model
    }

    /// The selector's mode. A built-in source on a photo without a built-in
    /// correction, such as one an edit was pasted to, shows the profile it
    /// applies instead.
    pub(crate) fn mode(&self) -> LensMode {
        match self.source {
            LensSource::Manual(_) => LensMode::Manual,
            LensSource::Embedded if self.built_in_available => LensMode::BuiltIn,
            LensSource::Embedded | LensSource::Profile | LensSource::Automatic => LensMode::Profile,
        }
    }

    /// Switches to `mode`: manual corrections start neutral, and the selected
    /// profile stays selected. `enabled` is the card's switch, which also
    /// gates its chromatic aberration removal, so no mode changes it.
    pub(crate) fn set_mode(&mut self, mode: LensMode) {
        if mode == self.mode() {
            return;
        }
        self.source = match mode {
            LensMode::BuiltIn => LensSource::Embedded,
            LensMode::Profile => LensSource::Profile,
            LensMode::Manual => LensSource::Manual(ManualLensCorrection::default()),
        };
    }

    /// The hand-set corrections, in manual mode.
    pub(crate) fn manual(&self) -> Option<ManualLensCorrection> {
        match self.source {
            LensSource::Manual(manual) => Some(manual),
            LensSource::Profile | LensSource::Embedded | LensSource::Automatic => None,
        }
    }

    /// The correction the photo should show; `None` shows the original
    /// geometry. Manual mode at its neutral values corrects nothing, and a
    /// profile needs the Lensfun catalog; a built-in source on a photo
    /// without a built-in correction takes the profile
    /// (`LensEditState::requested_correction`).
    pub(crate) fn requested_correction(&self) -> Option<LensCorrection> {
        if !self.enabled {
            return None;
        }
        match self.source {
            LensSource::Manual(manual) => {
                (!manual.is_identity()).then_some(LensCorrection::Manual(manual))
            }
            LensSource::Embedded if self.built_in_available => Some(LensCorrection::Embedded),
            LensSource::Embedded | LensSource::Profile | LensSource::Automatic => self
                .selected_lens()
                .filter(|_| self.catalog.available)
                .map(LensCorrection::Profile),
        }
    }

    pub(crate) fn selected_lens(&self) -> Option<LensfunLens> {
        (!self.selected_model.trim().is_empty()).then(|| LensfunLens {
            maker: self.selected_maker.clone(),
            model: self.selected_model.clone(),
            corrections: self.corrections,
        })
    }

    /// The brand the card shows and lists the lenses of: the one being
    /// browsed, otherwise the selected profile's.
    pub(crate) fn shown_maker(&self) -> &str {
        self.browsed_maker().unwrap_or(&self.selected_maker)
    }

    /// The lens the card shows: the selected profile's, or none while
    /// another brand is browsed.
    pub(crate) fn shown_model(&self) -> &str {
        if self.browsed_maker().is_some() {
            ""
        } else {
            &self.selected_model
        }
    }

    fn browsed_maker(&self) -> Option<&str> {
        self.browsed
            .as_ref()
            .filter(|browsed| {
                browsed.selected.0 == self.selected_maker
                    && browsed.selected.1 == self.selected_model
            })
            .map(|browsed| browsed.maker.as_str())
    }

    /// Shows `maker`'s lenses in the card and returns whether the selected
    /// profile changed. A brand names no profile, and its first lens need not
    /// fit the camera, so the selected profile stays until a lens is chosen
    /// ([`Self::choose_model`]); only the brand of the automatic match
    /// selects that match.
    pub(crate) fn choose_maker(&mut self, maker: String) -> bool {
        self.browsed = None;
        if maker.eq_ignore_ascii_case(&self.selected_maker) {
            return false;
        }
        let automatic = self
            .catalog
            .auto_match
            .as_ref()
            .filter(|lens| lens.maker.eq_ignore_ascii_case(&maker));
        if let Some(lens) = automatic {
            self.selected_maker.clone_from(&lens.maker);
            self.selected_model.clone_from(&lens.model);
            return true;
        }
        self.browsed = Some(BrowsedMaker {
            maker,
            selected: (self.selected_maker.clone(), self.selected_model.clone()),
        });
        false
    }

    /// Selects the lens `model` of the shown brand.
    pub(crate) fn choose_model(&mut self, model: String) {
        self.selected_maker = self.shown_maker().to_owned();
        self.selected_model = model;
        self.browsed = None;
    }

    pub(crate) fn makers(&self) -> Vec<String> {
        let mut makers = self
            .catalog
            .lenses
            .iter()
            .map(|lens| lens.maker.clone())
            .collect::<Vec<_>>();
        makers.sort_by_key(|maker| maker.to_lowercase());
        makers.dedup_by(|left, right| left.eq_ignore_ascii_case(right));
        makers
    }

    pub(crate) fn models_for_maker(&self, maker: &str) -> Vec<String> {
        let mut models = self
            .catalog
            .lenses
            .iter()
            .filter(|lens| lens.maker.eq_ignore_ascii_case(maker))
            .map(|lens| lens.model.clone())
            .collect::<Vec<_>>();
        models.sort_by_key(|model| model.to_lowercase());
        models.dedup_by(|left, right| left.eq_ignore_ascii_case(right));
        models
    }
}

pub(crate) struct LoadFailure {
    pub(super) label: String,
    pub(super) message: String,
    /// Set when the decoders refused the file's format.
    pub(super) unsupported: Option<UnsupportedFormat>,
}

/// Why the decoders refused a file's format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UnsupportedFormat {
    /// No decoder in CalibRaw reads it.
    Unknown,
    /// A Nikon HE or HE* RAW, which CalibRaw never decodes.
    NikonHighEfficiency,
}

impl UnsupportedFormat {
    pub(crate) fn of(error: &anyhow::Error) -> Option<Self> {
        match crate::pipeline::refused_format(error) {
            Some(crate::pipeline::RefusedFormat::NikonHighEfficiency) => {
                Some(Self::NikonHighEfficiency)
            }
            None => crate::pipeline::is_unsupported_raw_error(error).then_some(Self::Unknown),
        }
    }
}

pub(crate) enum LoadEvent {
    Finished(Result<LoadedPreview, LoadFailure>),
}

/// The document load in flight. Dropping it cancels the worker, which stops
/// at its next check (`run_document_load`); its result, if it still sends
/// one, is dropped with the receiver.
pub(crate) struct RunningLoad {
    receiver: mpsc::Receiver<LoadEvent>,
    cancelled: Arc<AtomicBool>,
    /// The document being opened.
    target: SidecarTarget,
    /// Opened for a batch export or a library AI-mask refresh, which wait
    /// for it, so a user's open does not replace it.
    background: bool,
}

impl RunningLoad {
    /// The load and the flag its worker checks.
    pub(super) fn new(
        receiver: mpsc::Receiver<LoadEvent>,
        target: SidecarTarget,
        background: bool,
    ) -> (Self, Arc<AtomicBool>) {
        let cancelled = Arc::new(AtomicBool::new(false));
        let load = Self {
            receiver,
            cancelled: Arc::clone(&cancelled),
            target,
            background,
        };
        (load, cancelled)
    }

    pub(super) fn try_recv(&self) -> Result<LoadEvent, mpsc::TryRecvError> {
        self.receiver.try_recv()
    }

    pub(crate) fn target(&self) -> &SidecarTarget {
        &self.target
    }

    pub(super) fn background(&self) -> bool {
        self.background
    }
}

impl Drop for RunningLoad {
    fn drop(&mut self) {
        self.cancelled
            .store(true, std::sync::atomic::Ordering::Release);
    }
}

/// Whether hot pixel removal applies to `raw`: a raster has no photosites to
/// repair.
pub(super) fn hot_pixel_removal_applies(raw: &LoadedRaw) -> bool {
    raw.pixel_layout() == crate::pipeline::PixelLayout::Mosaic
}

/// Whether the source `exposure` develops from `raw` has its hot pixels
/// repaired.
pub(super) fn source_removes_hot_pixels(exposure: &ExposureParams, raw: &LoadedRaw) -> bool {
    exposure.removes_hot_pixels() && hot_pixel_removal_applies(raw)
}

pub(super) struct PreparedLensCorrection {
    pub(super) full_raw: Arc<LoadedRaw>,
    pub(super) preview_raw: Arc<LoadedRaw>,
    pub(super) corrections: SourceCorrections,
    pub(super) preview_quality: PreviewQuality,
}

pub(super) enum LensCorrectionEvent {
    Progress(String),
    Finished(Result<PreparedLensCorrection, String>),
}

pub(crate) const MAX_DESKTOP_RAW_CACHE_FILES: usize = 8;
pub(crate) const MAX_ANDROID_RAW_CACHE_FILES: usize = 3;

/// Desktop keeps the open photo and both prefetched neighbours.
pub(crate) const fn default_raw_cache_limit() -> usize {
    if PlatformCaps::CURRENT.constrained_memory() {
        1
    } else {
        3
    }
}

pub(crate) const fn maximum_raw_cache_limit() -> usize {
    if PlatformCaps::CURRENT.constrained_memory() {
        MAX_ANDROID_RAW_CACHE_FILES
    } else {
        MAX_DESKTOP_RAW_CACHE_FILES
    }
}

pub(crate) struct DevelopState {
    /// The file the open photo can be read from later, which for a
    /// media-library photo is at most a copy. Which photo is open is
    /// [`PersistenceState::sidecar_target`].
    pub(crate) current_path: Option<PathBuf>,
    pub(crate) review: crate::sidecar::PhotoReview,
    pub(crate) original_raw: Option<Arc<LoadedRaw>>,
    pub(crate) loaded_raw: Option<Arc<LoadedRaw>>,
    pub(crate) preview_raw: Option<Arc<LoadedRaw>>,
    pub(crate) exposure: ExposureParams,
    pub(crate) target_exposure: ExposureParams,
    pub(crate) geometry: GeometryTransform,
    pub(crate) geometry_revision: u64,
    pub(crate) lens_correction: LensCorrectionState,
    pub(crate) lens_correction_dirty: bool,
    /// `loaded_raw` has its hot pixels repaired: the removal it was prepared
    /// for, which the edit may since have changed until the lens-correction
    /// task prepares it again (`hot_pixel_removal_stale`).
    pub(crate) hot_pixels_removed: bool,
    /// A hot pixel removal the source could not be prepared for, which is not
    /// tried again until the edit asks for the other.
    pub(crate) hot_pixels_failed: Option<bool>,
    pub(crate) selected_camera_profile: CameraProfileChoice,
    /// The edit's LUT.
    pub(crate) look_lut: Option<crate::luts::LookLut>,
    /// The table of `look_lut` once read; `None` while it is read or when
    /// neither CalibRaw nor the linked LUT folder has it (`luts.rs`).
    pub(crate) look_lut_table: Option<Arc<crate::luts::CubeLut>>,
    /// Camera match: off, or on with the look fitted to this photo's own
    /// embedded preview or an image chosen for it, or waiting for the fit
    /// (`camera_match.rs`).
    pub(crate) camera_match: crate::pipeline::camera_look::CameraMatch,
    /// The Custom image tab of the open photo's Camera match card.
    pub(crate) custom_match: crate::app::camera_match::CustomMatch,
    /// The open photo's embedded preview, kept when its file is not readable
    /// later (an Android import), so a Camera match by hand can compare
    /// with it.
    pub(crate) camera_preview: Option<Arc<crate::pipeline::RawThumbnail>>,
    /// A Camera match waiting for the next frame to start.
    pub(crate) camera_match_requested: Option<crate::app::camera_match::CameraMatchRequest>,
    /// The LUT the previews render, kept like `target_exposure`.
    pub(crate) target_look: Option<crate::luts::ResolvedLook>,
    /// Another camera profile's colour the shown previews render instead of
    /// the photo's own: a previewed profile.
    pub(crate) target_profile_color: Option<Arc<crate::pipeline::ProfileColor>>,
    pub(crate) profile_preview: crate::app::lifecycle::CameraProfilePreview,
    pub(crate) running_load: Option<RunningLoad>,
    /// Held by the document-load worker from before its first step until
    /// after it sends its result, so at most one worker runs: a replacing
    /// load waits for the replaced one to reach its next check, and two
    /// decoded photos or preview graphs never coexist.
    pub(crate) load_slot: Arc<std::sync::Mutex<()>>,
    pub(crate) loading_label: Option<String>,
    /// The view the loading document opens at; `None` fits it.
    pub(crate) loading_view: Option<crate::app::KeptView>,
    pub(crate) image_status: String,
    pub(crate) current_label: Option<String>,
    pub(crate) decoded_raws: DecodedRawCache,
    pub(crate) neighbour_prefetch: crate::app::lifecycle::NeighbourPrefetch,
}

/// Whether the tone curve is drawn over the preview instead of in the panel,
/// chosen per layout.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct ToneCurveOverlay {
    /// The portrait layout, whose panel covers much of the photo.
    pub(crate) vertical: bool,
    /// The sidebar layout.
    pub(crate) sidebar: bool,
}

pub(crate) struct DevelopUiState {
    pub(crate) histogram_open: bool,
    pub(crate) histogram_overlay: bool,
    pub(crate) tone_curve_overlay: ToneCurveOverlay,
    pub(crate) loading_thumbnail: DevelopLoadingThumbnailState,
    pub(crate) filmstrip_open: bool,
    /// The photo the filmstrip last scrolled to, so it centres each newly
    /// opened photo once, and again when a rescan of the folder moves it.
    pub(crate) filmstrip_centered: Option<crate::ui::library::LibraryAssetId>,
    /// The filmstrip was scrolled since then; a rescan leaves it alone.
    pub(crate) filmstrip_scrolled: bool,
    /// Whether the Develop tool surface is shown. Selecting the active sidebar
    /// tab again toggles it; selecting another tab opens it.
    pub(crate) sidebar_open: bool,
    /// Whether the Info popover of the docked top bar is open.
    pub(crate) info_open: bool,
    /// Whether the docked layout's left panel (History and Info) is shown.
    pub(crate) side_panel_open: bool,
    pub(crate) side_panel_tab: SidePanelTab,
    pub(crate) crop_constraint_reference: Option<[f32; 4]>,
    pub(crate) crop_drag: Option<CropDragState>,
    pub(crate) crop_turn: Option<CropTurn>,
    pub(crate) crop_tool: CropTool,
    pub(crate) straighten_drag: Option<StraightenDragState>,
    /// The guided perspective correction's lines on the open photo. They are not saved, and are
    /// kept until another photo opens or the transform is reset.
    pub(crate) perspective_guides: Vec<PerspectiveGuide>,
    pub(crate) guide_drag: Option<GuideDrag>,
    /// The value a drag over the photo samples, while one is being picked.
    pub(crate) area_picker: Option<AreaPicker>,
    /// The area dragged so far, in normalized source coordinates.
    pub(crate) area_picker_drag: Option<[[f32; 2]; 2]>,
    pub(crate) adjustment_section: AdjustmentSection,
    /// Unfold and scroll to the Lens Corrections card when the sidebar next
    /// draws it.
    pub(crate) reveal_lens_card: bool,
    /// Unfold and scroll to the Color Mixer card when the sidebar next draws
    /// it.
    pub(crate) reveal_color_mixer_card: bool,
    /// Unfold and scroll to the Camera match card, which a fit by hand added,
    /// when the sidebar next draws it.
    pub(crate) reveal_camera_match_card: bool,
    pub(crate) manual_lens_dialog: Option<ManualLensDialog>,
    pub(crate) mask_section: MaskSection,
    pub(crate) effect_component: Option<crate::pipeline::MaskEffect>,
    pub(crate) mask_effect_component: Option<crate::pipeline::MaskEffect>,
    pub(crate) mask_effect_mask: Option<usize>,
    /// The light or ray source each effect card with several shows, and
    /// whose canvas handle is active.
    pub(crate) effect_instances: crate::app::SelectedInstances,
    /// The Text or Image file, or the image to match the photo to, being
    /// picked or read.
    pub(crate) effect_graphics: crate::app::EffectGraphicsState,
    /// The edit file being exported or imported.
    pub(crate) edit_packages: crate::app::EditPackageState,
    pub(crate) tone_curve_tab: ToneCurveTab,
    /// The curve Copy in the Tone Curve card's ⋯ menu took, which Paste puts
    /// on any channel of the photo's or a mask's curves. It belongs to the
    /// session, not to a photo, so it stays while other photos open.
    pub(crate) copied_tone_curve: Option<crate::pipeline::PointCurve>,
    pub(crate) color_grade_tab: ColorGradeTab,
    pub(crate) hsl_mixer_color: HslMixerColor,
    pub(crate) point_color: crate::ui::components::point_color::PointColorUiState,
    pub(crate) point_color_tab: bool,
    pub(crate) mask_point_color: crate::ui::components::point_color::PointColorUiState,
    pub(crate) mask_point_color_tab: bool,
    pub(crate) mask_point_color_mask: Option<usize>,
    /// The Full screen view, while it is on ([`crate::app::FullScreenView`]).
    pub(crate) full_screen: Option<crate::app::FullScreenView>,
}

/// The open manual lens-correction dialog.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ManualLensDialog {
    /// The values being adjusted; nothing is corrected until they are applied.
    pub(crate) draft: ManualLensCorrection,
    /// The manual correction already in the preview pixels. The live preview
    /// shows the draft relative to it.
    pub(crate) shown: ManualLensCorrection,
}

impl DevelopUiState {
    /// Ends any drag of the crop, the photo's angle, the straighten line or a guide.
    pub(crate) fn cancel_crop_drags(&mut self) {
        self.crop_drag = None;
        self.crop_turn = None;
        self.straighten_drag = None;
        self.guide_drag = None;
    }

    /// Switches the Crop tab's preview to `tool`, ending any drag.
    pub(crate) fn set_crop_tool(&mut self, tool: CropTool) {
        self.crop_tool = tool;
        self.cancel_crop_drags();
    }

    pub(crate) fn cancel_area_picker(&mut self) {
        self.area_picker = None;
        self.area_picker_drag = None;
    }

    /// Starts or stops picking `picker`. Starting one ends any other.
    pub(crate) fn set_area_picker(&mut self, picker: AreaPicker, active: bool) {
        if active && self.area_picker != Some(picker) {
            self.area_picker = Some(picker);
            self.area_picker_drag = None;
        } else if !active && self.area_picker == Some(picker) {
            self.cancel_area_picker();
        }
    }

    /// Stops picking global point colors and hides their range overlay.
    pub(crate) fn cancel_point_color_preview(&mut self) {
        self.point_color.picker_active = false;
        self.point_color.visualize_range = false;
    }
}
