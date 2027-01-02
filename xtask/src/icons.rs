//! Application icon generation for desktop packaging and the stores.

use crate::process::workspace_root;
use crate::{Result, XtaskError};
use image::{imageops::FilterType, DynamicImage, ImageFormat, RgbaImage};
use std::fs::File;
use std::io::{Cursor, Write};
use std::path::Path;

/// Corner radius of the desktop tile as a share of its edge.
const CORNER_RADIUS: f32 = 0.225;
/// Up to this edge, in pixels, an icon is drawn from the bolder small artwork.
const SMALL_EDGE: u32 = 32;

/// The square, opaque tiles that `packaging/icons/render_icon.py` renders.
struct IconSources {
    regular: RgbaImage,
    small: RgbaImage,
}

/// `cargo xtask icons`: makes the desktop icons and the store icon from the
/// rendered tiles. macOS and Android use the renderer's layers directly.
pub(crate) fn command_icons() -> Result<()> {
    let output = workspace_root().join("packaging/icons");
    let sources = IconSources {
        regular: load_icon_source(&output.join("CalibRawIcon.png"))?,
        small: load_icon_source(&output.join("CalibRawIconSmall.png"))?,
    };
    for (name, edge) in [("calibraw-1024.png", 1024), ("calibraw-256.png", 256)] {
        save_png(&output.join(name), render_icon(&sources, edge))?;
    }
    write_ico(&output.join("calibraw.ico"), &sources)?;
    // Stores and iOS round the corners themselves and want an opaque square.
    save_png(
        &workspace_root().join("fastlane/metadata/android/en-US/images/icon.png"),
        sources.regular,
    )
}

fn load_icon_source(path: &Path) -> Result<RgbaImage> {
    let image = image::open(path)
        .map_err(|error| XtaskError::new(format!("cannot open {}: {error}", path.display())))?
        .into_rgba8();
    let (width, height) = image.dimensions();
    if width == 0 || width != height {
        return Err(XtaskError::new(format!(
            "icon source must be a non-empty square PNG: {} is {width}x{height}",
            path.display()
        )));
    }
    Ok(image)
}

fn save_png(path: &Path, image: RgbaImage) -> Result<()> {
    DynamicImage::ImageRgba8(image)
        .save_with_format(path, ImageFormat::Png)
        .map_err(|error| XtaskError::new(format!("cannot write {}: {error}", path.display())))
}

/// The tile at `edge` pixels with rounded, transparent corners. They are cut
/// after scaling, so the corners stay sharp and take no colour from outside.
fn render_icon(sources: &IconSources, edge: u32) -> RgbaImage {
    let source = if edge <= SMALL_EDGE {
        &sources.small
    } else {
        &sources.regular
    };
    let mut icon = image::imageops::resize(source, edge, edge, FilterType::Lanczos3);
    let half = edge as f32 / 2.0;
    let radius = edge as f32 * CORNER_RADIUS;
    for (x, y, pixel) in icon.enumerate_pixels_mut() {
        // Distance from the pixel's centre to the centre of the nearest corner arc.
        let dx = ((x as f32 + 0.5 - half).abs() - (half - radius)).max(0.0);
        let dy = ((y as f32 + 0.5 - half).abs() - (half - radius)).max(0.0);
        let coverage = (radius - dx.hypot(dy) + 0.5).clamp(0.0, 1.0);
        pixel[3] = (coverage * 255.0).round() as u8;
    }
    icon
}

fn encode_png(image: RgbaImage) -> Result<Vec<u8>> {
    let mut bytes = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(image)
        .write_to(&mut bytes, ImageFormat::Png)
        .map_err(|error| XtaskError::new(format!("cannot encode icon PNG: {error}")))?;
    Ok(bytes.into_inner())
}

fn write_ico(path: &Path, sources: &IconSources) -> Result<()> {
    let sizes = [16_u32, 24, 32, 48, 64, 128, 256];
    let images: Vec<Vec<u8>> = sizes
        .iter()
        .map(|edge| encode_png(render_icon(sources, *edge)))
        .collect::<Result<_>>()?;
    let mut file = File::create(path)
        .map_err(|error| XtaskError::new(format!("cannot create {}: {error}", path.display())))?;
    file.write_all(&0_u16.to_le_bytes())?;
    file.write_all(&1_u16.to_le_bytes())?;
    file.write_all(&(sizes.len() as u16).to_le_bytes())?;
    let mut offset = 6_u32 + 16_u32 * sizes.len() as u32;
    for (edge, bytes) in sizes.iter().zip(&images) {
        file.write_all(&[if *edge == 256 { 0 } else { *edge as u8 }])?;
        file.write_all(&[if *edge == 256 { 0 } else { *edge as u8 }])?;
        file.write_all(&[0, 0])?;
        file.write_all(&1_u16.to_le_bytes())?;
        file.write_all(&32_u16.to_le_bytes())?;
        file.write_all(&(bytes.len() as u32).to_le_bytes())?;
        file.write_all(&offset.to_le_bytes())?;
        offset += bytes.len() as u32;
    }
    for bytes in images {
        file.write_all(&bytes)?;
    }
    Ok(())
}
