use super::*;
use crate::i18n::{tr, tr_fmt};
use calibraw_ai::{AiDownloads, AiFeature, ModelFiles, ModelPresence};

const ARTIFACTS_URL: &str = "https://huggingface.co/Duecki/CalibRaw-Artifacts/tree/main/models";

/// What the consent dialog tells the user about a job's model.
struct AiJobDescription {
    /// Completes "Download … model?" and "Prepare …?".
    label: &'static str,
    /// Model name and download size.
    model: String,
    /// Completes "CalibRaw will … locally."
    purpose: &'static str,
    details_id: &'static str,
    artifact: (&'static str, String),
    details: String,
    /// A license with terms beyond attribution, which the dialog names
    /// outside the collapsed details: its name and where it is published.
    terms: Option<(&'static str, &'static str)>,
    /// Wording for re-running the model behind an edit that is already on.
    restore: Option<AiRestorePrompt>,
}

/// The button pressed in the consent dialog.
#[derive(Clone, Copy)]
enum ConsentChoice {
    Accept,
    /// Run the models' previous files instead of downloading.
    /// migration: remove in v1.9.0, with `AiState::previous_models`.
    UsePrevious,
    Decline,
}

struct AiRestorePrompt {
    title: &'static str,
    explanation: &'static str,
    accept: &'static str,
    decline: &'static str,
}

fn megabytes(bytes: u64) -> f64 {
    bytes as f64 / 1_000_000.0
}

impl CalibRawApp {
    fn describe_ai_job(&self, feature: AiFeature) -> AiJobDescription {
        match feature {
            AiFeature::Subject => {
                let checkpoint = self.subject_model();
                AiJobDescription {
                    label: tr("subject selection"),
                    model: tr_fmt("BiRefNet (~{size} MB)", &[("size", &format!("{:.0}", megabytes(checkpoint.download_bytes)))]),
                    purpose: tr("create subject and background masks"),
                    details_id: "subject-download-details",
                    artifact: (
                        tr("Subject model artifacts"),
                        format!("{ARTIFACTS_URL}/briefnet"),
                    ),
                    details: tr_fmt(
                        "{name} runs locally with a {width} × {height} input. License: MIT.",
                        &[
                            ("name", &checkpoint.name),
                            ("width", &checkpoint.input.edge()),
                            ("height", &checkpoint.input.edge()),
                        ],
                    ),
                    terms: None,
                    restore: None,
                }
            }
            AiFeature::Sky => {
                use calibraw_ai::models::sky::SkyMaskQuality;
                let quality = self.ai.sky_mask_quality;
                let model = quality.model();
                let (folder, license) = match quality {
                    SkyMaskQuality::Low => ("skyseg", "MIT"),
                    SkyMaskQuality::High => ("da3", "Apache-2.0"),
                };
                AiJobDescription {
                    label: tr("sky selection"),
                    model: tr_fmt(
                        "{name} (~{size} MB)",
                        &[
                            ("name", &model.name),
                            ("size", &format!("{:.0}", megabytes(model.download_bytes))),
                        ],
                    ),
                    purpose: tr("create sky masks"),
                    details_id: "sky-download-details",
                    artifact: (
                        tr("Sky model artifact"),
                        format!("{ARTIFACTS_URL}/{folder}"),
                    ),
                    details: tr_fmt(
                        "{name} runs locally on the image scaled to {edge} pixels and produces \
                         a sky probability mask. License: {license}.",
                        &[
                            ("name", &model.name),
                            ("edge", &quality.input_edge()),
                            ("license", &license),
                        ],
                    ),
                    terms: None,
                    restore: None,
                }
            }
            AiFeature::SceneDepth => {
                let depth_model = calibraw_ai::models::depth::MODEL;
                let edge = self.ai.scene_depth_quality.edge();
                AiJobDescription {
                    label: tr("scene depth"),
                    model: tr_fmt(
                        "{name} (~{size} MB)",
                        &[
                            ("name", &depth_model.name),
                            (
                                "size",
                                &format!("{:.0}", megabytes(depth_model.download_bytes)),
                            ),
                        ],
                    ),
                    purpose: tr("estimate scene depth for depth masks and effects"),
                    details_id: "depth-download-details",
                    artifact: (tr("Depth model artifact"), format!("{ARTIFACTS_URL}/da3")),
                    details: tr_fmt(
                        "{name} runs locally on the image scaled to {edge} pixels on its \
                         longer side and produces metric depth, sky and derived surface normals. \
                         License: Apache-2.0.",
                        &[("name", &depth_model.name), ("edge", &edge)],
                    ),
                    terms: None,
                    restore: None,
                }
            }
            AiFeature::Object => {
                use calibraw_ai::models::object::ObjectMaskQuality;
                let quality = self.object_models().quality();
                let size = format!("{:.0}", megabytes(quality.download_bytes()));
                let (model, details) = match quality {
                    ObjectMaskQuality::Low => (
                        tr_fmt("SAM 2.1 (~{size} MB)", &[("size", &size)]),
                        tr("SAM 2.1 Hiera Tiny uses an encoder and decoder with local \
                            edge-aware cleanup. License: Apache-2.0.")
                            .to_owned(),
                    ),
                    ObjectMaskQuality::Medium => (
                        tr_fmt("HQ-SAM 2 (~{size} MB)", &[("size", &size)]),
                        tr("HQ-SAM 2, SAM 2.1 Hiera Large with a decoder for finer edges, \
                            uses an encoder and decoder with local edge-aware cleanup. \
                            License: Apache-2.0.")
                            .to_owned(),
                    ),
                    ObjectMaskQuality::High => (
                        tr_fmt("HQ-SAM 2 and CascadePSP (~{size} MB)", &[("size", &size)]),
                        tr("HQ-SAM 2, SAM 2.1 Hiera Large with a decoder for finer edges, \
                            makes the mask (License: Apache-2.0). CascadePSP then refines its \
                            edges on a crop around the object (License: MIT).")
                            .to_owned(),
                    ),
                };
                AiJobDescription {
                    label: tr("object selection"),
                    model,
                    purpose: tr("create object masks"),
                    details_id: "object-download-details",
                    artifact: (tr("Object model artifacts"), ARTIFACTS_URL.to_owned()),
                    details,
                    terms: None,
                    restore: None,
                }
            }
            AiFeature::People => {
                use calibraw_ai::models::people::{
                    foreground_model, PeopleModels, BODY_PARTS_LICENSE, BODY_PARTS_MODEL,
                    DETECTOR_MODEL,
                };
                let detector = tr_fmt(
                    "{name} finds the people in the photo (License: Apache-2.0).",
                    &[("name", &DETECTOR_MODEL.name)],
                );
                let (models, bytes, details, terms) = match self.people_models() {
                    PeopleModels::Outline { foreground, .. } => {
                        let foreground = foreground_model(foreground.precision);
                        (
                            tr("RF-DETR-Seg and BiRefNet"),
                            DETECTOR_MODEL.download_bytes + foreground.download_bytes,
                            tr_fmt(
                                "{detector} {model} then outlines each person you choose, on a \
                                 crop around them (License: MIT).",
                                &[("detector", &detector), ("model", &foreground.name)],
                            ),
                            None,
                        )
                    }
                    PeopleModels::BodyParts { foreground, .. } => {
                        let foreground = foreground.map(|model| foreground_model(model.precision));
                        let (models, foreground_details) = match foreground {
                            Some(model) => (
                                tr("RF-DETR-Seg, Sapiens2 and BiRefNet"),
                                tr_fmt(
                                    " For high quality, {model} first outlines each person more \
                                     finely (License: MIT).",
                                    &[("model", &model.name)],
                                ),
                            ),
                            None => (tr("RF-DETR-Seg and Sapiens2"), String::new()),
                        };
                        (
                            models,
                            DETECTOR_MODEL.download_bytes
                                + BODY_PARTS_MODEL.download_bytes
                                + foreground.map_or(0, |model| model.download_bytes),
                            tr_fmt(
                                "{detector} {model} then segments the body parts of each person \
                                 you choose, on a crop around them (License: Sapiens2 \
                                 License).{foreground_details}",
                                &[
                                    ("detector", &detector),
                                    ("model", &BODY_PARTS_MODEL.name),
                                    ("foreground_details", &foreground_details),
                                ],
                            ),
                            Some((tr("Sapiens2 License"), BODY_PARTS_LICENSE)),
                        )
                    }
                };
                AiJobDescription {
                    label: tr("people selection"),
                    model: tr_fmt("{models} (~{size} MB)", &[("models", &models), ("size", &format!("{:.0}", megabytes(bytes)))]),
                    purpose: tr("create people masks"),
                    details_id: "people-download-details",
                    artifact: (tr("People model artifacts"), ARTIFACTS_URL.to_owned()),
                    details,
                    terms,
                    restore: None,
                }
            }
            AiFeature::Remove if self.ai.ai_remove_quality == calibraw_ai::models::remove::RemoveQuality::BigLama => AiJobDescription {
                label: tr("Remove"),
                model: tr_fmt(
                    "Big-LaMa (~{size} MB)",
                    &[(
                        "size",
                        &format!(
                            "{:.0}",
                            megabytes(calibraw_ai::models::remove::MODEL.download_bytes)
                        ),
                    )],
                ),
                purpose: tr("remove unwanted content"),
                details_id: "remove-download-details",
                artifact: (tr("Big-LaMa model artifact"), format!("{ARTIFACTS_URL}/lama")),
                details: tr_fmt("Big-LaMa Places2 ONNX repairs a local context crop. License: {model_license}. \
                     Source: {model_provenance}. CalibRaw verifies its pinned size and SHA-256 ({sha}).", &[("model_license", &calibraw_ai::models::remove::MODEL_LICENSE), ("model_provenance", &calibraw_ai::models::remove::MODEL_PROVENANCE), ("sha", &&calibraw_ai::models::remove::MODEL.sha256[..12])]),
                terms: None,
                restore: None,
            },
            AiFeature::Remove => AiJobDescription {
                label: tr("Remove"),
                model: format!("{} (~{:.0} MB)", self.ai.ai_remove_quality.label(), megabytes(self.ai.ai_remove_quality.download_bytes())),
                purpose: tr("remove unwanted content"),
                details_id: "remove-download-details",
                artifact: (tr("FLUX model files"), format!("{ARTIFACTS_URL}/flux-remove-1")),
                details: tr("Both sizes use the same verified FLUX.2 Klein 4B files with fal’s removal adapter (Apache-2.0). Processing runs locally.").to_owned(),
                terms: None,
                restore: None,
            },
            AiFeature::Denoise => AiJobDescription {
                label: tr("AI denoise"),
                model: format!(
                    "{} (~{:.1} MB)",
                    self.ai.ai_denoise_quality.label(),
                    megabytes(self.ai.ai_denoise_quality.download_bytes()),
                ),
                purpose: tr("apply AI denoise"),
                details_id: "denoise-download-details",
                artifact: (tr("Greycard model artifact"), format!("{ARTIFACTS_URL}/greycard")),
                details: tr("Greycard denoises Bayer and X-Trans RAWs locally. Both models are verified and cached under GPL-3.0-or-later.").to_owned(),
                terms: None,
                restore: Some(AiRestorePrompt {
                    title: tr("Re-apply AI denoise?"),
                    explanation: tr("AI denoise is turned on for this image, but there is no saved AI-denoise result for it. Applying it runs Greycard on this device again, which can take a few minutes."),
                    accept: tr("Re-apply"),
                    decline: tr("Turn off AI denoise"),
                }),
            },
            AiFeature::AutoWhiteBalance => {
                let model = calibraw_ai::models::auto_wb::MODEL;
                AiJobDescription {
                    label: tr("Neutralize"),
                    model: tr_fmt(
                        "{name} (~{size} MB)",
                        &[
                            ("name", &model.name),
                            ("size", &format!("{:.1}", megabytes(model.download_bytes))),
                        ],
                    ),
                    purpose: tr("estimate white balance and mixed lighting"),
                    details_id: "auto-wb-download-details",
                    artifact: (
                        tr("Neutralize model artifact"),
                        format!("{ARTIFACTS_URL}/autowb"),
                    ),
                    details: tr_fmt(
                        "{name} runs locally on CPU at {edge} × {edge} pixels. License: {license}.",
                        &[
                            ("name", &model.name),
                            ("edge", &model.input.edge()),
                            ("license", &calibraw_ai::models::auto_wb::MODEL_LICENSE),
                        ],
                    ),
                    terms: None,
                    restore: None,
                }
            }
        }
    }

    /// The one consent dialog for every local-AI job, wherever it was asked
    /// for. The editor's staged job starts or is dropped here; any other
    /// requester gets the answer (`take_ai_consent_answer`) and runs the model
    /// itself.
    pub(in crate::app) fn show_ai_consent_dialog(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
    ) {
        let Some(AiConsent {
            feature,
            model,
            runtime_download_needed,
            origin,
            requester,
        }) = self.ai.consent
        else {
            return;
        };
        let model_download_needed = model != ModelPresence::Current;
        // Without the runtime, the old model does not run either.
        let previous_usable = model == ModelPresence::Previous && !runtime_download_needed;
        let description = self.describe_ai_job(feature);
        let download_needed = model_download_needed || runtime_download_needed;
        let restore = description
            .restore
            .as_ref()
            .filter(|_| origin == AiJobOrigin::Restore);
        let title = match (restore, model_download_needed, runtime_download_needed) {
            (Some(restore), ..) => restore.title.to_owned(),
            (None, true, true) => tr_fmt(
                "Download {label} model and ONNX Runtime?",
                &[("label", &description.label)],
            ),
            (None, true, false) => {
                tr_fmt("Download {label} model?", &[("label", &description.label)])
            }
            (None, false, true) => tr("Download ONNX Runtime?").to_owned(),
            (None, false, false) => tr_fmt("Prepare {label}?", &[("label", &description.label)]),
        };
        // Validated before asking; this only follows a runtime choice the
        // dialog's warning asks for, without probing or reporting every frame.
        let runtime_ready = self.ai_runtime_selected();
        let mut choice = None;
        moduwu_design::Dialog::new("ai-consent", title)
            .size(moduwu_design::DialogSize::Wide)
            .show_with_footer(
                ctx,
                |ui| {
                    if let Some(restore) = restore {
                        ui.label(restore.explanation);
                    }
                    if restore.is_none() || download_needed {
                        Self::show_ai_download_summary(
                            ui,
                            &description.model,
                            description.purpose,
                            model_download_needed,
                            runtime_download_needed,
                        );
                    }
                    if previous_usable {
                        ui.label(tr(
                            "This model was updated to load faster. If you are offline, you can use the old one for now.",
                        ));
                    }
                    if let Some((license, url)) =
                        description.terms.filter(|_| model_download_needed)
                    {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(tr("Downloading accepts the model's"));
                            ui.hyperlink_to(license, url);
                            ui.label(tr("which prohibits some uses, such as surveillance."));
                        });
                    }
                    self.show_ai_download_details(
                        ui,
                        description.details_id,
                        model_download_needed,
                        runtime_download_needed,
                        &[(description.artifact.0, description.artifact.1.as_str())],
                        |ui| {
                            ui.label(&description.details);
                        },
                    );
                    self.show_manual_runtime_warning(ui);
                },
                |ui| {
                    let accept = match restore {
                        _ if download_needed => tr("Accept & download"),
                        Some(restore) => restore.accept,
                        None => tr("Continue"),
                    };
                    let decline = restore.map_or(tr("Cancel"), |restore| restore.decline);
                    let accept = ui.add_enabled_ui(runtime_ready, |ui| {
                        moduwu_design::primary_action_button(ui, accept)
                    });
                    if accept.inner.clicked() {
                        choice = Some(ConsentChoice::Accept);
                    }
                    if previous_usable
                        && moduwu_design::secondary_button_enabled(
                            ui,
                            runtime_ready,
                            tr("Use old model for now"),
                        )
                        .clicked()
                    {
                        choice = Some(ConsentChoice::UsePrevious);
                    }
                    if moduwu_design::secondary_button(ui, decline).clicked()
                        || moduwu_design::dialog_keyboard_action(
                            ui,
                            moduwu_design::DialogKeyboard::CLOSE_ONLY,
                            runtime_ready,
                        ) == moduwu_design::DialogAction::Cancel
                    {
                        choice = Some(ConsentChoice::Decline);
                    }
                },
            );
        let answer = match choice {
            // The job may download exactly what the dialog showed.
            Some(ConsentChoice::Accept) => AiConsentAnswer::Accepted {
                downloads: AiDownloads {
                    models: if model_download_needed {
                        ModelFiles::Download
                    } else {
                        self.installed_models(feature).models
                    },
                    runtime: runtime_download_needed,
                },
            },
            Some(ConsentChoice::UsePrevious) => {
                self.ai.previous_models = self.ai.previous_models.with(feature);
                AiConsentAnswer::Accepted {
                    downloads: self.installed_models(feature),
                }
            }
            Some(ConsentChoice::Decline) => AiConsentAnswer::Declined,
            None => return,
        };
        match (requester, answer) {
            (AiConsentRequester::Editor, AiConsentAnswer::Accepted { downloads }) => {
                self.ai.consent = None;
                self.start_ai_job(feature, downloads, frame);
            }
            (AiConsentRequester::Editor, AiConsentAnswer::Declined) => {
                self.abandon_ai_job(feature);
            }
            (requester, answer) => {
                self.ai.consent = None;
                self.ai.consent_answer = Some((requester, answer));
                self.egui_ctx.request_repaint();
            }
        }
    }
}
