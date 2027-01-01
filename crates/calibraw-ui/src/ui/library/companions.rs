//! RAW+JPEG pairing. Cameras that shoot RAW+JPEG save a
//! rendered copy next to every RAW. The library shows each pair once, as the
//! RAW, unless the viewer chooses to see the rendered copies as separate photos.

use super::*;
use crate::pipeline::{is_camera_raw_path, RenderedImageFormat};

/// Rendered formats cameras record beside a RAW. A PNG with a RAW's name is
/// an export or screenshot the photographer made, so it is never stacked.
const IN_CAMERA_FORMATS: [RenderedImageFormat; 1] = [RenderedImageFormat::Jpeg];

/// In-camera JPEG copies that share a folder and base name with a RAW. The
/// photo files pair up; a virtual copy is a photo of its own, never hidden.
#[derive(Debug, Default)]
pub(super) struct RawCompanions {
    companions: HashSet<LibraryAssetId>,
    paired_formats: HashMap<LibraryAssetId, Vec<RenderedImageFormat>>,
}

impl RawCompanions {
    pub(super) fn index<'a>(assets: impl IntoIterator<Item = &'a LibraryAsset>) -> Self {
        let mut raws = HashMap::new();
        let mut rendered = Vec::new();
        for asset in assets
            .into_iter()
            .filter(|asset| asset.virtual_copy().is_none())
        {
            let name = Path::new(&asset.display_name);
            if let Some(format) = RenderedImageFormat::from_path(name) {
                if IN_CAMERA_FORMATS.contains(&format) {
                    rendered.push((pair_key(asset), &asset.id, format));
                }
            } else if is_camera_raw_path(name) {
                raws.insert(pair_key(asset), &asset.id);
            }
        }

        let mut index = Self::default();
        for (key, companion, format) in rendered {
            let Some(raw) = raws.get(&key) else {
                continue;
            };
            index.companions.insert(companion.clone());
            let formats = index.paired_formats.entry((*raw).clone()).or_default();
            if !formats.contains(&format) {
                formats.push(format);
            }
        }
        index
    }

    /// Whether `asset` is the rendered copy of a RAW in the same folder.
    pub(super) fn is_companion(&self, asset: &LibraryAssetId) -> bool {
        self.companions.contains(asset)
    }

    /// Rendered formats saved alongside the RAW `asset`, e.g. `[Jpeg]`.
    pub(super) fn paired_formats(&self, asset: &LibraryAssetId) -> &[RenderedImageFormat] {
        self.paired_formats.get(asset).map_or(&[], Vec::as_slice)
    }
}

/// Folder and case-insensitive base name: `DSC_0001.NEF` pairs with
/// `DSC_0001.JPG` in the same folder only.
pub(super) fn pair_key(asset: &LibraryAsset) -> (String, String) {
    let folder = Path::new(&asset.display_path)
        .parent()
        .map(|parent| parent.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stem = Path::new(&asset.display_name)
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    (folder, stem)
}

/// The short format name shown on library and filmstrip tiles of rendered
/// photos, so a JPEG is never mistaken for its RAW.
pub(crate) fn rendered_format_label(display_name: &str) -> Option<&'static str> {
    RenderedImageFormat::from_path(Path::new(display_name)).map(RenderedImageFormat::label)
}

/// Paints a small format pill (e.g. "JPEG") in a thumbnail's top-right
/// corner, beside its edit mark, unless the tile has no room for it.
pub(crate) fn paint_format_badge(ui: &Ui, badges: &mut BadgeSlots, label: &str) {
    let painter = ui.painter();
    let text = painter.layout_no_wrap(label.to_owned(), FontId::proportional(10.0), Color32::WHITE);
    if let Some(slot) = badges.place(Corner::TopRight, text.size().x + 10.0) {
        let badge = paint_badge_box(painter, slot);
        painter.galley(badge.center() - text.size() * 0.5, text, Color32::WHITE);
    }
}

/// Stands for virtual copies on their thumbnails and in menus.
pub(super) const VIRTUAL_COPY_ICON: &str = egui_phosphor::bold::CARDS;

/// Marks a virtual copy in a thumbnail's top-right corner with its number,
/// unless the tile has no room for it.
pub(crate) fn paint_copy_badge(ui: &Ui, badges: &mut BadgeSlots, copy: Option<VirtualCopy>) {
    if let Some(copy) = copy {
        let label = format!("{VIRTUAL_COPY_ICON} {}", copy.number());
        paint_format_badge(ui, badges, &label);
    }
}

/// What a thumbnail's edit mark tells.
#[derive(Clone, Copy)]
pub(crate) struct EditBadge {
    /// The photo's saved edits differ from its start.
    pub(crate) edited: bool,
    /// The thumbnail does not show the saved edits yet.
    pub(crate) stale: bool,
}

/// Paints the edit mark in the top-right corner of a thumbnail: a pill with
/// a refresh arrow while the thumbnail is out of date, otherwise a small dot
/// for an edited photo, quiet enough to sit on every tile of a grid.
pub(crate) fn paint_edit_badge(ui: &Ui, badges: &mut BadgeSlots, badge: EditBadge) {
    /// Radius of the edited dot and width of its ring, in points.
    const DOT_RADIUS: f32 = 4.0;
    const DOT_RING: f32 = 1.5;
    /// From the dot's left ring edge to the tile's inset, so a format pill
    /// beside it keeps the badge gap from the ring.
    const DOT_SLOT: f32 = BADGE_EDGE / 2.0 + DOT_RADIUS + DOT_RING;

    // Fixed size on every tile; left out only where the tile has no room (see badges.rs).
    if badge.stale {
        if let Some(slot) = badges.place(Corner::TopRight, BADGE_EDGE) {
            paint_glyph_badge(ui.painter(), slot, egui_phosphor::bold::ARROWS_CLOCKWISE);
        }
    } else if badge.edited {
        if let Some(slot) = badges.place(Corner::TopRight, DOT_SLOT) {
            // Centred where a square badge's centre would be, so it lines up
            // with the format pill.
            let center = egui::pos2(slot.right() - BADGE_EDGE / 2.0, slot.center().y);
            ui.painter().circle(
                center,
                DOT_RADIUS,
                Color32::WHITE,
                egui::Stroke::new(DOT_RING, BADGE_FILL),
            );
        }
    }
}
