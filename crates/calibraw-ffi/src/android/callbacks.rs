//! JNI entry points called by `CalibRawActivity`. They only record results
//! and request a repaint; the UI thread consumes them.

use super::*;

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_CalibRawActivity_nativeOnBackRequested<'local>(
    _unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
) -> jni::sys::jboolean {
    if !BACK_NAVIGATION_ACTIVE.load(Ordering::Acquire) {
        return false;
    }
    BACK_REQUESTED.store(true, Ordering::Release);
    request_repaint();
    true
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_CalibRawActivity_nativeOnSystemInsetsChanged<
    'local,
>(
    _unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    left: jni::sys::jint,
    top: jni::sys::jint,
    right: jni::sys::jint,
    bottom: jni::sys::jint,
) {
    SYSTEM_INSET_LEFT_PX.store(left.max(0), Ordering::Release);
    SYSTEM_INSET_TOP_PX.store(top.max(0), Ordering::Release);
    SYSTEM_INSET_RIGHT_PX.store(right.max(0), Ordering::Release);
    SYSTEM_INSET_BOTTOM_PX.store(bottom.max(0), Ordering::Release);
    request_repaint();
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_CalibRawActivity_nativeOnKeyboardInsetChanged<
    'local,
>(
    _unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    bottom: jni::sys::jint,
) {
    KEYBOARD_INSET_BOTTOM_PX.store(bottom.max(0), Ordering::Release);
    request_repaint();
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_CalibRawActivity_nativeOnDensityChanged<'local>(
    _unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    density_dpi: jni::sys::jint,
) {
    DENSITY_DPI.store(density_dpi, Ordering::Release);
    request_repaint();
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_HardwareKeyboard_nativeOnChanged<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    attached: jni::sys::jboolean,
    layout: JIntArray<'local>,
) {
    unowned_env
        .with_env(|env| -> jni::errors::Result<()> {
            let layout = if layout.as_raw().is_null() {
                None
            } else {
                let mut chars = vec![0; layout.len(env)?];
                layout.get_region(env, 0, &mut chars)?;
                Some(
                    chars
                        .into_iter()
                        .map(HardwareKeyChar::from_reported)
                        .collect(),
                )
            };
            *hardware_keyboard_state() = HardwareKeyboard { attached, layout };
            request_repaint();
            Ok(())
        })
        .resolve_with::<LogContextErrorAndDefault, _>(|| {
            "HardwareKeyboard.nativeOnChanged".to_owned()
        });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_CalibRawActivity_nativeOnFilePicked<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    path: JString<'local>,
    display_name: JString<'local>,
    library_uri: JString<'local>,
    error: JString<'local>,
    temporary: jni::sys::jboolean,
) {
    unowned_env
        .with_env(|_env| -> jni::errors::Result<()> {
            let path = path.to_string();
            let display_name = display_name.to_string();
            let library_uri = library_uri.to_string();
            let error = error.to_string();

            let result = if !error.is_empty() {
                PickerResult::Failed(error)
            } else if path.is_empty() {
                PickerResult::Cancelled
            } else {
                PickerResult::Picked(PickedDocument {
                    path: PathBuf::from(path),
                    display_name,
                    library_uri,
                    delete_after_decode: temporary,
                    raw_fd_guard: None,
                })
            };

            if let Ok(mut queue) = results().lock() {
                queue.push_back(result);
            }
            request_repaint();
            Ok(())
        })
        .resolve_with::<LogContextErrorAndDefault, _>(|| {
            "CalibRawActivity.nativeOnFilePicked".to_owned()
        });
}

/// Converts a library file descriptor handed over by Java. Takes ownership of
/// `fd` whenever it is non-negative, including on error.
fn picked_fd_result(
    fd: jni::sys::jint,
    display_name: String,
    library_uri: String,
    error: String,
) -> PickerResult {
    if !error.is_empty() {
        if fd >= 0 {
            // SAFETY: Java transferred ownership of this descriptor and does not close it.
            drop(unsafe { File::from_raw_fd(fd) });
        }
        PickerResult::Failed(error)
    } else if fd < 0 {
        PickerResult::Failed("Android returned an invalid RAW file descriptor".to_owned())
    } else {
        // SAFETY: Java transferred ownership of this descriptor and does not close it.
        let guard = unsafe { File::from_raw_fd(fd) };
        PickerResult::Picked(PickedDocument {
            path: PathBuf::from(format!("/proc/self/fd/{fd}")),
            display_name,
            library_uri,
            delete_after_decode: false,
            raw_fd_guard: Some(guard),
        })
    }
}

fn queue_result(queue: &Mutex<VecDeque<PickerResult>>, result: PickerResult) {
    if let Ok(mut queue) = queue.lock() {
        queue.push_back(result);
    }
    request_repaint();
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_CalibRawActivity_nativeOnFilePickedFd<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    fd: jni::sys::jint,
    display_name: JString<'local>,
    library_uri: JString<'local>,
    error: JString<'local>,
) {
    unowned_env
        .with_env(|_env| -> jni::errors::Result<()> {
            let result = picked_fd_result(
                fd,
                display_name.to_string(),
                library_uri.to_string(),
                error.to_string(),
            );
            queue_result(results(), result);
            Ok(())
        })
        .resolve_with::<LogContextErrorAndDefault, _>(|| {
            "CalibRawActivity.nativeOnFilePickedFd".to_owned()
        });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_CalibRawActivity_nativeOnExternalFilePickedFd<
    'local,
>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    fd: jni::sys::jint,
    display_name: JString<'local>,
    library_uri: JString<'local>,
    error: JString<'local>,
) {
    unowned_env
        .with_env(|_env| -> jni::errors::Result<()> {
            let result = picked_fd_result(
                fd,
                display_name.to_string(),
                library_uri.to_string(),
                error.to_string(),
            );
            queue_result(external_open_results(), result);
            Ok(())
        })
        .resolve_with::<LogContextErrorAndDefault, _>(|| {
            "CalibRawActivity.nativeOnExternalFilePickedFd".to_owned()
        });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_CalibRawActivity_nativeOnFolderLinked<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    key: JString<'local>,
    error: JString<'local>,
) {
    unowned_env
        .with_env(|_env| -> jni::errors::Result<()> {
            let key = key.to_string();
            let error = error.to_string();
            let result = if !error.is_empty() {
                LinkFolderResult::Failed(error)
            } else if key.is_empty() {
                LinkFolderResult::Cancelled
            } else {
                LinkFolderResult::Linked { key }
            };
            if let Ok(mut queue) = link_folder_results().lock() {
                queue.push_back(result);
            }
            request_repaint();
            Ok(())
        })
        .resolve_with::<LogContextErrorAndDefault, _>(|| {
            "CalibRawActivity.nativeOnFolderLinked".to_owned()
        });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_CalibRawActivity_nativeOnExportFolderPicked<
    'local,
>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    tree_uri: JString<'local>,
    label: JString<'local>,
    error: JString<'local>,
) {
    unowned_env
        .with_env(|_env| -> jni::errors::Result<()> {
            queue_folder_pick(export_folder_picks(), &tree_uri, &label, &error);
            Ok(())
        })
        .resolve_with::<LogContextErrorAndDefault, _>(|| {
            "CalibRawActivity.nativeOnExportFolderPicked".to_owned()
        });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_CalibRawActivity_nativeOnLutFolderPicked<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    tree_uri: JString<'local>,
    label: JString<'local>,
    error: JString<'local>,
) {
    unowned_env
        .with_env(|_env| -> jni::errors::Result<()> {
            queue_folder_pick(lut_folder_picks(), &tree_uri, &label, &error);
            Ok(())
        })
        .resolve_with::<LogContextErrorAndDefault, _>(|| {
            "CalibRawActivity.nativeOnLutFolderPicked".to_owned()
        });
}

/// Queues a folder picker's answer: an error, a cancelled picker (no error
/// and no tree) or the picked tree.
fn queue_folder_pick(
    queue: &Mutex<VecDeque<FolderPick>>,
    tree_uri: &JString<'_>,
    label: &JString<'_>,
    error: &JString<'_>,
) {
    let tree_uri = tree_uri.to_string();
    let error = error.to_string();
    let pick = if !error.is_empty() {
        FolderPick::Failed(error)
    } else if tree_uri.is_empty() {
        FolderPick::Cancelled
    } else {
        FolderPick::Picked {
            tree_uri,
            label: label.to_string(),
        }
    };
    if let Ok(mut queue) = queue.lock() {
        queue.push_back(pick);
    }
    request_repaint();
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_CalibRawActivity_nativeOnLibraryChanged<'local>(
    _unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
) {
    LIBRARY_CHANGED.store(true, Ordering::Release);
    request_repaint();
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_CalibRawActivity_nativeOnRedrawNeeded<'local>(
    _unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
) {
    FRAME_REPORT_REQUESTED.store(true, Ordering::Release);
    request_repaint();
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_CalibRawActivity_nativeOnCameraProfileFolderImportStarted<
    'local,
>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    label: JString<'local>,
) {
    unowned_env
        .with_env(|_env| -> jni::errors::Result<()> {
            let label = label.to_string();
            if let Ok(mut queue) = camera_profile_folder_results().lock() {
                queue.push_back(CameraProfileFolderResult::ImportStarted { label });
            }
            request_repaint();
            Ok(())
        })
        .resolve_with::<LogContextErrorAndDefault, _>(|| {
            "CalibRawActivity.nativeOnCameraProfileFolderImportStarted".to_owned()
        });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_CalibRawActivity_nativeOnCameraProfileFolderPicked<
    'local,
>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    path: JString<'local>,
    label: JString<'local>,
    profile_count: jni::sys::jint,
    error: JString<'local>,
) {
    unowned_env
        .with_env(|_env| -> jni::errors::Result<()> {
            let path = path.to_string();
            let label = label.to_string();
            let error = error.to_string();
            let result = if !error.is_empty() {
                CameraProfileFolderResult::Failed(error)
            } else if path.is_empty() {
                CameraProfileFolderResult::Cancelled
            } else {
                CameraProfileFolderResult::Picked {
                    path: PathBuf::from(path),
                    label,
                    profiles: usize::try_from(profile_count.max(0)).unwrap_or(0),
                }
            };
            if let Ok(mut queue) = camera_profile_folder_results().lock() {
                queue.push_back(result);
            }
            request_repaint();
            Ok(())
        })
        .resolve_with::<LogContextErrorAndDefault, _>(|| {
            "CalibRawActivity.nativeOnCameraProfileFolderPicked".to_owned()
        });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_CalibRawActivity_nativeOnLutFilesPicked<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    staging_directory: JString<'local>,
    left_out: jni::sys::jint,
    error: JString<'local>,
) {
    unowned_env
        .with_env(|_env| -> jni::errors::Result<()> {
            queue_staged_files(lut_files_results(), &staging_directory, left_out, &error);
            Ok(())
        })
        .resolve_with::<LogContextErrorAndDefault, _>(|| {
            "CalibRawActivity.nativeOnLutFilesPicked".to_owned()
        });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_CalibRawActivity_nativeOnPresetFilesPicked<
    'local,
>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    staging_directory: JString<'local>,
    left_out: jni::sys::jint,
    error: JString<'local>,
) {
    unowned_env
        .with_env(|_env| -> jni::errors::Result<()> {
            queue_staged_files(preset_files_results(), &staging_directory, left_out, &error);
            Ok(())
        })
        .resolve_with::<LogContextErrorAndDefault, _>(|| {
            "CalibRawActivity.nativeOnPresetFilesPicked".to_owned()
        });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_CalibRawActivity_nativeOnWatermarkImagePicked<
    'local,
>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    staging_directory: JString<'local>,
    left_out: jni::sys::jint,
    error: JString<'local>,
) {
    unowned_env
        .with_env(|_env| -> jni::errors::Result<()> {
            queue_staged_files(
                watermark_image_results(),
                &staging_directory,
                left_out,
                &error,
            );
            Ok(())
        })
        .resolve_with::<LogContextErrorAndDefault, _>(|| {
            "CalibRawActivity.nativeOnWatermarkImagePicked".to_owned()
        });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_CalibRawActivity_nativeOnEffectGraphicPicked<
    'local,
>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    staging_directory: JString<'local>,
    left_out: jni::sys::jint,
    error: JString<'local>,
) {
    unowned_env
        .with_env(|_env| -> jni::errors::Result<()> {
            queue_staged_files(
                effect_graphic_results(),
                &staging_directory,
                left_out,
                &error,
            );
            Ok(())
        })
        .resolve_with::<LogContextErrorAndDefault, _>(|| {
            "CalibRawActivity.nativeOnEffectGraphicPicked".to_owned()
        });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_CalibRawActivity_nativeOnEditPackagePicked<
    'local,
>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    staging_directory: JString<'local>,
    left_out: jni::sys::jint,
    error: JString<'local>,
) {
    unowned_env
        .with_env(|_env| -> jni::errors::Result<()> {
            queue_staged_files(edit_package_results(), &staging_directory, left_out, &error);
            Ok(())
        })
        .resolve_with::<LogContextErrorAndDefault, _>(|| {
            "CalibRawActivity.nativeOnEditPackagePicked".to_owned()
        });
}

/// `DocumentSaver`'s answer: an error, a cancelled dialog (both empty) or
/// where the file was saved.
#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_CalibRawActivity_nativeOnDocumentSaved<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    location: JString<'local>,
    error: JString<'local>,
) {
    unowned_env
        .with_env(|_env| -> jni::errors::Result<()> {
            let location = location.to_string();
            let error = error.to_string();
            let result = if !error.is_empty() {
                DocumentSaveResult::Failed(error)
            } else if location.is_empty() {
                DocumentSaveResult::Cancelled
            } else {
                DocumentSaveResult::Saved(location)
            };
            if let Ok(mut queue) = document_save_results().lock() {
                queue.push_back(result);
            }
            request_repaint();
            Ok(())
        })
        .resolve_with::<LogContextErrorAndDefault, _>(|| {
            "CalibRawActivity.nativeOnDocumentSaved".to_owned()
        });
}

/// Queues a staging importer's result: an error, a cancelled picker (an
/// empty folder) or the folder the picked files were copied into.
fn queue_staged_files(
    queue: &Mutex<VecDeque<StagedFilesResult>>,
    staging_directory: &JString<'_>,
    left_out: jni::sys::jint,
    error: &JString<'_>,
) {
    let staging_directory = staging_directory.to_string();
    let error = error.to_string();
    let result = if !error.is_empty() {
        StagedFilesResult::Failed(error)
    } else if staging_directory.is_empty() {
        StagedFilesResult::Cancelled
    } else {
        StagedFilesResult::Staged {
            folder: PathBuf::from(staging_directory),
            left_out: usize::try_from(left_out).unwrap_or(0),
        }
    };
    if let Ok(mut queue) = queue.lock() {
        queue.push_back(result);
    }
    request_repaint();
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_CalibRawActivity_nativeOnImportProgress<'local>(
    _unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    completed_count: jni::sys::jint,
    total_count: jni::sys::jint,
) {
    let progress = ImportProgress {
        completed: usize::try_from(completed_count.max(0)).unwrap_or(0),
        total: usize::try_from(total_count.max(0)).unwrap_or(0),
    };
    if let Ok(mut slot) = IMPORT_PROGRESS.lock() {
        *slot = Some(progress);
    }
    request_repaint();
}

fn batch_imported_result(
    imported_count: jni::sys::jint,
    failed_count: jni::sys::jint,
    errors: String,
) -> PickerResult {
    PickerResult::BatchImported {
        imported: usize::try_from(imported_count.max(0)).unwrap_or(0),
        failed: usize::try_from(failed_count.max(0)).unwrap_or(0),
        errors,
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_CalibRawActivity_nativeOnImportBatchFinished<
    'local,
>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    imported_count: jni::sys::jint,
    failed_count: jni::sys::jint,
    errors: JString<'local>,
) {
    unowned_env
        .with_env(|_env| -> jni::errors::Result<()> {
            let result = batch_imported_result(imported_count, failed_count, errors.to_string());
            queue_result(results(), result);
            Ok(())
        })
        .resolve_with::<LogContextErrorAndDefault, _>(|| {
            "CalibRawActivity.nativeOnImportBatchFinished".to_owned()
        });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_CalibRawActivity_nativeOnExternalImportBatchFinished<
    'local,
>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    imported_count: jni::sys::jint,
    failed_count: jni::sys::jint,
    errors: JString<'local>,
) {
    unowned_env
        .with_env(|_env| -> jni::errors::Result<()> {
            let result = batch_imported_result(imported_count, failed_count, errors.to_string());
            queue_result(external_open_results(), result);
            Ok(())
        })
        .resolve_with::<LogContextErrorAndDefault, _>(|| {
            "CalibRawActivity.nativeOnExternalImportBatchFinished".to_owned()
        });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_CalibRawActivity_nativeOnExportPublished<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    location: JString<'local>,
    uri: JString<'local>,
    error: JString<'local>,
    fallback_reason: JString<'local>,
) {
    unowned_env
        .with_env(|_env| -> jni::errors::Result<()> {
            let location = location.to_string();
            let uri = uri.to_string();
            let error = error.to_string();
            let reason = fallback_reason.to_string();
            let result = if !error.is_empty() {
                ExportPublishResult::Failed(error)
            } else if reason.is_empty() {
                ExportPublishResult::Published(PublishedExport { location, uri })
            } else {
                ExportPublishResult::PublishedInstead {
                    published: PublishedExport { location, uri },
                    reason,
                }
            };
            if let Ok(mut queue) = export_results().lock() {
                queue.push_back(result);
            }
            request_repaint();
            Ok(())
        })
        .resolve_with::<LogContextErrorAndDefault, _>(|| {
            "CalibRawActivity.nativeOnExportPublished".to_owned()
        });
}
