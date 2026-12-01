use super::*;

#[test]
fn a_moved_view_cancels_the_crop_being_prepared_and_waits_for_its_worker() {
    let mut app = CalibRawApp::empty(&egui::Context::default());
    let (_sender, receiver) = std::sync::mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    app.preview.detail_rebuild = Some(DetailRebuild::new(
        receiver,
        Arc::clone(&cancel),
        app.preview.detail_request_view(),
    ));

    app.note_preview_motion();
    assert!(cancel.load(std::sync::atomic::Ordering::Acquire));
    // The worker is kept until it reports, so the next crop is not prepared
    // beside it; its photo going away drops it at once.
    assert!(app.preview.detail_rebuild.is_some());
    app.preview.drop_detail_rebuild();
    assert!(app.preview.detail_rebuild.is_none());
}

#[test]
fn changing_mask_tint_reuses_visible_coverage_while_the_next_raster_is_in_flight() {
    use crate::app::{CoverageKey, OverlayRasterKey};
    use egui::{Color32, ColorImage, ImageData};
    use std::sync::mpsc;

    let context = egui::Context::default();
    let mut app = CalibRawApp::empty(&context);
    let coverage = &mut app.masks.coverage;
    let original = CoverageKey {
        mask_index: 0,
        component_index: None,
        revision: 0,
        region: OverlayRasterKey {
            source_x: 0,
            source_y: 0,
            source_width: 1,
            source_height: 1,
            texture_width: 1,
            texture_height: 1,
        },
        full_size: [1, 1],
        corrected_space: false,
    };
    let latest = CoverageKey {
        revision: 1,
        ..original
    };
    let opacity = 92;
    let auto = Color32::from_rgba_unmultiplied(10, 200, 50, opacity);
    let red = Color32::from_rgba_unmultiplied(255, 0, 0, opacity);
    let blue = Color32::from_rgba_unmultiplied(0, 0, 255, opacity);
    let (resume, wait) = mpsc::channel();
    let mut wait = Some(wait);
    let mut texture = None;

    let before = context.run_ui(egui::RawInput::default(), |_| {
        if let Some(wait) = wait.take() {
            coverage.set(&context, original, ColorImage::filled([1, 1], auto));
            texture = coverage.texture(original, Some(Color32::RED));
            coverage.request(&context, latest, move || {
                wait.recv().unwrap();
                ColorImage::filled([1, 1], auto)
            });
        }
    });
    let (id, shown) = texture.unwrap();
    assert_eq!(shown, original);
    let pixel = |mut output: egui::FullOutput| {
        let value = output.textures_delta.set.get(&id).and_then(|updates| {
            let ImageData::Color(image) = &updates.last()?.image;
            image.pixels.first().copied()
        });
        output.textures_delta.clear();
        value
    };
    assert_eq!(pixel(before), Some(red));

    let during = context.run_ui(egui::RawInput::default(), |_| {
        assert!(coverage.has(latest));
        coverage.poll(&context, latest);
        assert_eq!(
            coverage.texture(latest, Some(Color32::BLUE)),
            Some((id, original)),
        );
    });
    assert_eq!(pixel(during), Some(blue));

    resume.send(()).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        let after = context.run_ui(egui::RawInput::default(), |_| {
            coverage.poll(&context, latest);
            texture = coverage.texture(latest, Some(Color32::BLUE));
        });
        let painted = pixel(after);
        if texture == Some((id, latest)) {
            assert_eq!(painted, Some(blue));
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
}
