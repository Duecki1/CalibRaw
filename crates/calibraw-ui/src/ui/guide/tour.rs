//! What each tutorial says: its pages, and on each page the things it points
//! at with a title and a sentence or two about each. Every gesture named here
//! is the one the view it points at handles.

use super::anchors::Anchor;
use crate::i18n::tr;

/// A screen's tutorial.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tour {
    Library,
    Edit,
    Presets,
    Crop,
    /// The Masks panel of a photo without masks, which offers every kind.
    Masks,
    /// The Masks panel with a mask selected.
    MaskEdit,
    Retouch,
    Export,
}

/// What a tutorial's wording and pages depend on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Device {
    /// Touch is the main input: taps and long presses, and nothing to rest a
    /// pointer on.
    pub(crate) touch: bool,
    /// Develop's tools are drawn over the photo
    /// (`DevelopArrangement::Overlay`).
    pub(crate) overlay: bool,
    /// Portrait's sheet, whose Edit sections are tabs.
    pub(crate) sheet: bool,
    /// A phone or a narrow window: each page points at one thing, as two
    /// and their cards do not fit beside each other.
    pub(crate) narrow: bool,
}

/// One thing a page points at, and what it says about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Spot {
    pub(crate) anchor: Anchor,
    pub(crate) title: &'static str,
    pub(crate) body: &'static str,
}

/// The most a page points at; a narrow screen's pages point at one.
pub(crate) const MAX_SPOTS: usize = 3;

pub(crate) type Page = Vec<Spot>;

const fn spot(anchor: Anchor, title: &'static str, body: &'static str) -> Spot {
    Spot {
        anchor,
        title,
        body,
    }
}

impl Tour {
    /// Saved in settings once the tutorial was shown; never change an
    /// existing key.
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::Library => "library",
            Self::Edit => "edit",
            Self::Presets => "presets",
            Self::Crop => "crop",
            Self::Masks => "masks",
            Self::MaskEdit => "mask_edit",
            Self::Retouch => "retouch",
            Self::Export => "export",
        }
    }

    /// What a view must show for the tutorial to start: the grid's photos,
    /// the mask kinds or the selected mask's controls, which the tutorial is
    /// mostly about. Others start once anything they point at shows.
    pub(crate) const fn needs(self) -> Option<Anchor> {
        match self {
            Self::Library => Some(Anchor::LibraryGrid),
            Self::Masks => Some(Anchor::MaskKinds),
            Self::MaskEdit => Some(Anchor::MaskAdjustments),
            _ => None,
        }
    }

    /// The tutorial's pages on `device`: up to [`MAX_SPOTS`] things each,
    /// or one each on a narrow screen.
    pub(crate) fn pages(self, device: Device) -> Vec<Page> {
        let pages = self.full_pages(device);
        if device.narrow {
            pages.into_iter().flatten().map(|spot| vec![spot]).collect()
        } else {
            pages
        }
    }

    fn full_pages(self, device: Device) -> Vec<Page> {
        let Device {
            touch,
            overlay,
            sheet,
            ..
        } = device;
        // Clicks with a pointer, taps on touch.
        let pick = |pointer: &'static str, touch_text: &'static str| {
            if touch {
                touch_text
            } else {
                pointer
            }
        };
        match self {
            Self::Library => vec![
                vec![
                    spot(
                        Anchor::LibraryFolders,
                        tr("Folders"),
                        tr("Pick a folder here to show its photos."),
                    ),
                    spot(
                        Anchor::LibraryGrid,
                        tr("Photos"),
                        pick(
                            tr("Click a photo to open it in Develop. Shift-click selects a run of photos, Ctrl-click (Command-click on macOS) adds or removes one."),
                            tr("Tap a photo to open it in Develop. Touch and hold one to start selecting."),
                        ),
                    ),
                ],
                vec![
                    spot(
                        Anchor::LibraryFind,
                        tr("Find and sort"),
                        tr("Search by filename, and sort or filter your photos by rating, flag or edits."),
                    ),
                    spot(
                        Anchor::AppTabs,
                        tr("Library and Develop"),
                        tr("Switch between browsing your photos and editing one."),
                    ),
                ],
                // The library shows one of the two.
                vec![
                    spot(
                        Anchor::LibraryQuickPreview,
                        tr("Quick preview"),
                        pick(
                            tr("See one photo at a time with its details, and check its sharpness: a box marks where the camera focused. Click the photo to see it at 100%."),
                            tr("See one photo at a time with its details, and check its sharpness: a box marks where the camera focused. Swipe for the next photo, or tap one to see it at 100%."),
                        ),
                    ),
                    spot(
                        Anchor::LibraryQuickPreviewMenu,
                        tr("Quick preview"),
                        tr("Pick Quick preview in this menu to see one photo at a time with its details, and check its sharpness: a box marks where the camera focused. Swipe for the next photo, or tap one to see it at 100%."),
                    ),
                ],
            ],
            Self::Edit => vec![
                vec![
                    spot(
                        Anchor::ToolNavigation,
                        tr("Tools"),
                        tr("Switch between Edit, Presets, Crop, Masks and Retouch."),
                    ),
                    spot(
                        Anchor::Photo,
                        tr("Your photo"),
                        pick(
                            tr("Turn the mouse wheel or pinch to zoom, and drag to pan. Double-click switches between fit and 100%."),
                            tr("Pinch to zoom and drag to pan. Touch and hold to see the original."),
                        ),
                    ),
                ],
                vec![
                    spot(
                        Anchor::Histogram,
                        tr("Histogram"),
                        // Portrait screens give the plot's corners up to its
                        // menu.
                        if touch || sheet {
                            tr("Shows how your photo's tones spread from dark to bright.")
                        } else {
                            tr("Shows how your photo's tones spread from dark to bright. Click its top corners to mark clipped shadows and highlights.")
                        },
                    ),
                    spot(
                        Anchor::Adjustments,
                        tr("Adjustments"),
                        match (sheet, touch) {
                            (true, true) => tr("Pick a section here to show its sliders. Double-tap a slider to reset it."),
                            (true, false) => tr("Pick a section here to show its sliders. Double-click a slider to reset it."),
                            (false, true) => tr("Tap a section's title to open it, then drag its sliders. Double-tap a slider to reset it."),
                            (false, false) => tr("Click a section's title to open it, then drag its sliders. Double-click a slider to reset it."),
                        },
                    ),
                ],
                vec![
                    spot(
                        Anchor::AddEffect,
                        tr("Effects"),
                        tr("Add effects such as Glow or Grain to the whole photo."),
                    ),
                    spot(
                        Anchor::History,
                        tr("Undo and redo"),
                        tr("Step back and forward through your edits."),
                    ),
                ],
                vec![
                    spot(
                        Anchor::Compare,
                        tr("Compare"),
                        match (overlay, touch) {
                            (true, true) => tr("Tap to compare your edit with the original. Touch and hold to pick Full view, Split view or Side by side."),
                            (true, false) => tr("Click to compare your edit with the original. Right-click to pick Full view, Split view or Side by side."),
                            (false, true) => tr("Tap to compare your edit with the original. The arrow beside it picks Full view, Split view or Side by side."),
                            (false, false) => tr("Click to compare your edit with the original. The arrow beside it picks Full view, Split view or Side by side."),
                        },
                    ),
                    spot(
                        Anchor::ExportButton,
                        tr("Export"),
                        tr("Opens the Export panel, where you save the finished photo."),
                    ),
                ],
            ],
            Self::Presets => vec![vec![spot(
                Anchor::Presets,
                tr("Presets"),
                pick(
                    tr("Rest the pointer on a preset to preview it, and click it to apply it. New preset saves your current edit as one."),
                    tr("Tap a preset to apply it. New preset saves your current edit as one."),
                ),
            )]],
            Self::Crop => vec![
                vec![
                    spot(
                        Anchor::Photo,
                        tr("Crop frame"),
                        tr("Drag its corners or edges to crop, or drag inside it to move it. To turn the photo, drag outside the frame or drag the angle wheel."),
                    ),
                    spot(
                        Anchor::CropAspect,
                        tr("Aspect ratio"),
                        tr("Pick a ratio to keep the crop's shape while you drag."),
                    ),
                ],
                vec![
                    spot(
                        Anchor::CropStraighten,
                        tr("Straighten"),
                        tr("Auto levels the horizon. With Draw line, drag along an edge that should be level or upright."),
                    ),
                    spot(
                        Anchor::CropTransform,
                        tr("Transform"),
                        tr("Auto makes vertical lines parallel. Guided lets you draw up to four lines along edges that should be straight."),
                    ),
                ],
            ],
            Self::Masks => vec![vec![
                spot(
                    Anchor::MaskKinds,
                    tr("Choose what to select"),
                    tr("Select finds a subject, the sky or people for you. Draw and Range let you shape the area yourself."),
                ),
                spot(
                    Anchor::MaskList,
                    tr("Mask list"),
                    tr("Each mask you make shows here. Select one to adjust its area."),
                ),
            ]],
            Self::MaskEdit => vec![
                vec![spot(
                    Anchor::MaskCombine,
                    tr("Add, Subtract and Intersect"),
                    tr("Add extends the selected mask with another area, Subtract cuts an area out of it, and Intersect keeps only where both overlap. The plus starts a separate mask."),
                )],
                vec![
                    spot(
                        Anchor::MaskMenu,
                        tr("Mask menu"),
                        pick(
                            tr("Right-click a mask to rename, duplicate, copy, export or delete it. The three dots by its name in the panel open the same menu."),
                            tr("Touch and hold a mask to rename, duplicate, copy, export or delete it. The three dots by its name in the panel open the same menu."),
                        ),
                    ),
                    spot(
                        Anchor::MaskAdjustments,
                        tr("Adjust only that area"),
                        tr("These controls change only the selected mask's area."),
                    ),
                ],
            ],
            Self::Retouch => vec![vec![
                spot(
                    Anchor::RetouchTools,
                    tr("Remove, Clone and Heal"),
                    tr("Remove fills what you select from its surroundings. Clone copies another area over it; Heal also matches its color and light."),
                ),
                spot(
                    Anchor::RetouchBrush,
                    tr("Brush"),
                    tr("Paint over what should go on the photo. Size and opacity apply to the strokes you paint next."),
                ),
            ]],
            Self::Export => vec![
                vec![
                    spot(
                        Anchor::ExportFile,
                        tr("File"),
                        tr("Choose the file format and its quality."),
                    ),
                    spot(
                        Anchor::ExportExtras,
                        tr("Extras"),
                        tr("Add a watermark or a frame, or split the photo into carousel slides."),
                    ),
                ],
                vec![spot(
                    Anchor::ExportAction,
                    tr("Export"),
                    tr("Saves your photo with these settings."),
                )],
            ],
        }
    }
}
