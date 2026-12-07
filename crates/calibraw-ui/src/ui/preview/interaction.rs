use super::*;

impl Preview {
    /// Long press on the canvas shows the unedited original until the finger
    /// lifts or moves. Works in every sidebar tab except Crop, whose handles
    /// are often pressed and held before dragging, and presses that started a
    /// mask gesture; the caller cancels the tool gesture the press started
    /// when `original_started` is set.
    pub(crate) fn handle_android_original_hold(
        ui: &Ui,
        app: &mut CalibRawApp,
        preview_rect: Rect,
        touch_navigation: bool,
    ) -> AndroidOriginalHoldUpdate {
        use crate::app::AndroidOriginalHoldPhase;

        const HOLD_TIME: std::time::Duration = std::time::Duration::from_millis(350);
        const MAX_STATIONARY_DISTANCE: f32 = 12.0;

        let (pressed, down, released, pointer, any_touches, multi_touch) = ui.input(|input| {
            (
                input.pointer.primary_pressed(),
                input.pointer.primary_down(),
                input.pointer.primary_released(),
                input.pointer.interact_pos(),
                input.any_touches(),
                input.multi_touch().is_some(),
            )
        });

        // A press that grabbed a mask handle or started a mask stroke stays
        // that gesture: slow, small adjustments rest within the stationary
        // distance and would otherwise turn into the comparison.
        let mask_gesture =
            app.ui.sidebar_tab == SidebarTab::Masks && app.masks.touch_gesture_backup.is_some();
        let allowed = (app.ui.sidebar_tab != SidebarTab::Crop || app.full_screen())
            && !mask_gesture
            && !touch_navigation
            && !multi_touch
            && any_touches;
        if !allowed {
            app.preview.original_hold = None;
            app.refresh_original_preview();
            return AndroidOriginalHoldUpdate::default();
        }

        if pressed {
            if let Some(position) = pointer.filter(|position| {
                preview_rect.contains(*position)
                    && !photo_control_contains(ui.ctx(), *position)
                    && ui.ctx().layer_id_at(*position) == Some(ui.layer_id())
            }) {
                app.preview.original_hold = Some(crate::app::AndroidOriginalHold {
                    start: position,
                    started_at: std::time::Instant::now(),
                    phase: AndroidOriginalHoldPhase::Waiting,
                });
            }
        }

        let Some(mut hold) = app.preview.original_hold else {
            return AndroidOriginalHoldUpdate::default();
        };
        if released || !down {
            app.preview.original_hold = None;
            app.refresh_original_preview();
            return AndroidOriginalHoldUpdate::default();
        }
        if hold.phase == AndroidOriginalHoldPhase::Moved {
            return AndroidOriginalHoldUpdate::default();
        }

        let moved_too_far = pointer
            .map(|position| position.distance(hold.start) > MAX_STATIONARY_DISTANCE)
            .unwrap_or(false);
        if moved_too_far {
            // Before the original showed, the press stays an ordinary tool
            // gesture; afterwards the hold keeps it until the finger lifts.
            app.preview.original_hold = (hold.phase == AndroidOriginalHoldPhase::ShowingOriginal)
                .then_some(crate::app::AndroidOriginalHold {
                    phase: AndroidOriginalHoldPhase::Moved,
                    ..hold
                });
            app.refresh_original_preview();
            return AndroidOriginalHoldUpdate::default();
        }

        let mut original_started = false;
        if hold.phase == AndroidOriginalHoldPhase::Waiting {
            let elapsed = hold.started_at.elapsed();
            if elapsed >= HOLD_TIME {
                hold.phase = AndroidOriginalHoldPhase::ShowingOriginal;
                app.preview.original_hold = Some(hold);
                app.refresh_original_preview();
                original_started = true;
            } else {
                ui.ctx().request_repaint_after(HOLD_TIME - elapsed);
            }
        }

        AndroidOriginalHoldUpdate {
            tracking: true,
            original_started,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct AndroidOriginalHoldUpdate {
    /// The press may still become a hold, so primary-drag panning waits.
    pub(crate) tracking: bool,
    /// The original appeared this frame.
    pub(crate) original_started: bool,
}

pub(super) fn begin_mask_drag(
    geometry: &MaskGeometry,
    uv: [f32; 2],
    pointer: Pos2,
    projection: SourceProjection<'_>,
    path_curve_modifier: bool,
) -> Option<MaskDragState> {
    let (source_width, source_height) = (projection.source_width, projection.source_height);
    match geometry {
        MaskGeometry::Radial {
            center,
            radius,
            rotation,
            initialized,
            ..
        } => {
            if !initialized {
                return Some(MaskDragState::Create(uv));
            }
            let rotation_handle = projection.radial_rotation_handle(*center, *radius, *rotation);
            if rotation_handle.distance(pointer) <= handles::ROTATION_REACH {
                return Some(MaskDragState::RotateRadial {
                    pointer_angle: source_angle_from(*center, uv, source_width, source_height),
                    rotation: *rotation,
                });
            }
            for (index, handle) in projection
                .radial_handles(*center, *radius, *rotation)
                .into_iter()
                .enumerate()
            {
                if handle.distance(pointer) <= handles::POINT_REACH {
                    return Some(MaskDragState::ResizeRadial { axis: index / 2 });
                }
            }

            let dx = (uv[0] - center[0]) * source_width.max(1) as f32;
            let dy = (uv[1] - center[1]) * source_height.max(1) as f32;
            let cos_r = rotation.cos();
            let sin_r = rotation.sin();
            let local_x = (cos_r * dx + sin_r * dy)
                / (radius[0].abs().max(0.005) * source_width.max(1) as f32);
            let local_y = (-sin_r * dx + cos_r * dy)
                / (radius[1].abs().max(0.005) * source_height.max(1) as f32);
            if local_x * local_x + local_y * local_y <= 1.0 {
                Some(MaskDragState::MoveRadial {
                    pointer: uv,
                    center: *center,
                })
            } else {
                None
            }
        }
        MaskGeometry::Linear {
            start,
            end,
            initialized,
            ..
        } => {
            if !initialized {
                return Some(MaskDragState::Create(uv));
            }
            let a = projection.to_screen(*start);
            let b = projection.to_screen(*end);
            let (_, rotation_handle) = projection.linear_rotation_handle(*start, *end);
            if rotation_handle.distance(pointer) <= handles::ROTATION_REACH {
                let midpoint = [(start[0] + end[0]) * 0.5, (start[1] + end[1]) * 0.5];
                Some(MaskDragState::RotateLinear {
                    pointer_angle: source_angle_from(midpoint, uv, source_width, source_height),
                    start: *start,
                    end: *end,
                })
            } else if a.distance(pointer) <= handles::POINT_REACH {
                Some(MaskDragState::LinearStart)
            } else if b.distance(pointer) <= handles::POINT_REACH {
                Some(MaskDragState::LinearEnd)
            } else if distance_to_polyline(
                pointer,
                &projection.linear_isoline(*start, *end, 0.5, 32),
            ) <= handles::GUIDE_REACH
                || distance_to_polyline(pointer, &projection.linear_axis(*start, *end, 32))
                    <= handles::GUIDE_REACH
            {
                Some(MaskDragState::MoveLinear {
                    pointer: uv,
                    start: *start,
                    end: *end,
                })
            } else {
                None
            }
        }
        MaskGeometry::Path { points, .. } => {
            for (index, point) in points.iter().enumerate() {
                for (outgoing, handle) in [(false, point.incoming()), (true, point.outgoing())] {
                    let dx = handle[0] - point.position[0];
                    let dy = handle[1] - point.position[1];
                    if dx * dx + dy * dy <= 1e-10 {
                        continue;
                    }
                    let screen = projection.to_screen(handle);
                    if screen.distance(pointer) <= handles::GUIDE_REACH {
                        return Some(MaskDragState::MovePathHandle { index, outgoing });
                    }
                }
            }
            for (index, point) in points.iter().enumerate() {
                let screen = projection.to_screen(point.position);
                if screen.distance(pointer) <= handles::PATH_POINT_REACH {
                    return Some(if path_curve_modifier {
                        MaskDragState::CreatePathHandles { index }
                    } else {
                        MaskDragState::MovePathPoint { index }
                    });
                }
            }
            (points.len() < crate::pipeline::MAX_PATH_POINTS).then_some(
                MaskDragState::AddPathPoint {
                    index: points.len(),
                    anchor: uv,
                },
            )
        }
        _ => None,
    }
}
