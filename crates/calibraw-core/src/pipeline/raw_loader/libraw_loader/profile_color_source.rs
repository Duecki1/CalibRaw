//! What a decode read a photo's colour from, and the colour any camera
//! profile gives it. Decodes resolve their profile here too, so a photo given
//! another profile afterwards gets exactly the colour a decode with that
//! profile would give it.

use super::*;
use crate::pipeline::raw_loader::ProfileColor;

/// The camera profile a DNG holds.
#[derive(Clone, Debug)]
pub(in crate::pipeline::raw_loader) enum EmbeddedProfile {
    /// Not read, because the decode could not choose a profile
    /// ([`CameraProfileMode::MatrixOnly`]).
    Unread,
    Read(Option<Arc<DcpProfile>>),
}

impl EmbeddedProfile {
    /// Reads the profile of the RAW at `path` if `mode` can choose one.
    pub(in crate::pipeline::raw_loader) fn read(
        path: &Path,
        mode: CameraProfileMode,
    ) -> Result<Self> {
        Ok(match mode {
            CameraProfileMode::Automatic | CameraProfileMode::DcpProfiles => {
                Self::Read(read_optional_profile(path)?.map(Arc::new))
            }
            CameraProfileMode::MatrixOnly => Self::Unread,
        })
    }

    pub(in crate::pipeline::raw_loader) fn profile(&self) -> Option<&DcpProfile> {
        match self {
            Self::Unread => None,
            Self::Read(profile) => profile.as_deref(),
        }
    }
}

/// A camera profile a decode applies, and the choice that names it.
#[derive(Clone, Debug)]
pub(in crate::pipeline::raw_loader) struct AppliedProfile {
    pub(in crate::pipeline::raw_loader) dcp: DcpProfile,
    pub(in crate::pipeline::raw_loader) choice: CameraProfileChoice,
}

/// The camera profile a decode applies, and the profiles it could apply.
pub(in crate::pipeline::raw_loader) struct CameraProfileSelection {
    /// `None` for the photo's own matrices.
    pub(in crate::pipeline::raw_loader) applied: Option<AppliedProfile>,
    pub(in crate::pipeline::raw_loader) candidates: Vec<CameraProfileCandidate>,
}

/// What LibRaw read a photo's colour from.
#[derive(Clone, Debug)]
pub(in crate::pipeline::raw_loader) struct LibRawColorInputs {
    pub(super) color: LibRawColor,
    /// As-shot multipliers in the sensor's channel order.
    pub(super) physical_wb: [f32; 4],
    pub(super) cdesc: [u8; 4],
    pub(super) baseline_exposure: Option<f32>,
    pub(super) embedded_icc: Option<Vec<u8>>,
}

/// What Rawler read a photo's colour from.
#[derive(Clone, Debug)]
pub(in crate::pipeline::raw_loader) struct RawlerColorInputs {
    pub(in crate::pipeline::raw_loader) xyz_to_cam: [[f32; 3]; 4],
    /// As-shot multipliers: red, green, blue, green.
    pub(in crate::pipeline::raw_loader) wb_coeffs: [f32; 4],
    pub(in crate::pipeline::raw_loader) embedded: DcpProfile,
    pub(in crate::pipeline::raw_loader) analog_balance: [[f32; 4]; 4],
    pub(in crate::pipeline::raw_loader) baseline_exposure: Option<f32>,
}

#[derive(Clone, Debug)]
pub(in crate::pipeline::raw_loader) enum DecoderColor {
    LibRaw(Box<LibRawColorInputs>),
    Rawler(Box<RawlerColorInputs>),
    /// A sensor without colour filters ([`CfaKind::Monochrome`]), from
    /// either decoder. Its samples are grey in any RGB: the camera matrix is
    /// the identity, there is no white balance and no camera profile applies,
    /// as darktable and RawTherapee read such sensors. Only the DNG
    /// BaselineExposure is kept.
    Monochrome {
        baseline_exposure: Option<f32>,
    },
}

/// What a decode read a sensor RAW's colour from
/// (`crate::pipeline::ProfileColorSource`).
#[derive(Clone, Debug)]
pub struct ProfileColorSource {
    camera_make: String,
    camera_model: String,
    embedded: EmbeddedProfile,
    decoder: DecoderColor,
}

impl ProfileColorSource {
    pub(in crate::pipeline::raw_loader) fn new(
        camera_make: &str,
        camera_model: &str,
        embedded: EmbeddedProfile,
        decoder: DecoderColor,
    ) -> Self {
        Self {
            camera_make: camera_make.to_owned(),
            camera_model: camera_model.to_owned(),
            embedded,
            decoder,
        }
    }

    /// The colour `applied` gives the photo; the photo's own matrices without one.
    pub(in crate::pipeline::raw_loader) fn resolve(
        &self,
        applied: Option<AppliedProfile>,
    ) -> Result<ProfileColor> {
        let (profile, profile_choice) = match applied {
            Some(AppliedProfile { dcp, choice }) => (Some(dcp), choice),
            None => (None, CameraProfileChoice::EmbeddedMatrix),
        };
        let (cam_to_srgb, white_balance_model, camera_profile) = match &self.decoder {
            DecoderColor::LibRaw(inputs) => {
                let LibRawColorInputs {
                    color,
                    physical_wb,
                    cdesc,
                    baseline_exposure,
                    embedded_icc,
                } = &**inputs;
                let calibration_compatible = profile
                    .as_ref()
                    .is_none_or(DcpProfile::calibration_is_compatible);
                let (cam_to_srgb, profile_weight, white_balance_model) = camera_to_working_matrix(
                    color,
                    *physical_wb,
                    *cdesc,
                    profile.as_ref(),
                    calibration_compatible,
                )?;
                let mut camera_profile = profile
                    .map(|profile| CameraProfile::from_dcp(profile, profile_weight))
                    .unwrap_or_default();
                apply_resolved_default_exposure(&mut camera_profile, *baseline_exposure);
                camera_profile.embedded_camera_icc = embedded_icc.clone();
                (cam_to_srgb, white_balance_model, camera_profile)
            }
            DecoderColor::Rawler(inputs) => {
                let RawlerColorInputs {
                    xyz_to_cam,
                    wb_coeffs,
                    embedded,
                    analog_balance,
                    baseline_exposure,
                } = &**inputs;
                // Rawler's Bayer samples keep the second green in channel 3
                // (`wb_coeffs` is red, green, blue, green), so it is described
                // as green: an adjusted white then gives both greens one gain.
                // RGB DNG matrices leave the fourth plane zero, so it adds
                // nothing to the camera-to-working transform.
                let (cam_to_srgb, weight, white_balance_model) =
                    camera_to_working_matrix_from_profiles(
                        *xyz_to_cam,
                        *wb_coeffs,
                        *b"RGBG",
                        Some(embedded),
                        profile.as_ref(),
                        *analog_balance,
                    )?;
                let mut camera_profile = profile
                    .map(|profile| CameraProfile::from_dcp(profile, weight))
                    .unwrap_or_default();
                apply_resolved_default_exposure(&mut camera_profile, *baseline_exposure);
                (cam_to_srgb, white_balance_model, camera_profile)
            }
            DecoderColor::Monochrome { baseline_exposure } => {
                let mut camera_profile = CameraProfile::default();
                apply_resolved_default_exposure(&mut camera_profile, *baseline_exposure);
                let identity = ProfileColor::default().cam_to_srgb;
                return Ok(ProfileColor {
                    cam_to_srgb: identity,
                    camera_profile,
                    profile_choice: CameraProfileChoice::EmbeddedMatrix,
                    white_balance_model: None,
                });
            }
        };
        Ok(ProfileColor {
            cam_to_srgb,
            camera_profile,
            profile_choice,
            white_balance_model,
        })
    }

    /// The colour and profile list a decode with `mode`, `profile_folder`
    /// and `choice` gives the photo. `None` when the decode did not
    /// read what that needs: the embedded profile, unread in
    /// [`CameraProfileMode::MatrixOnly`].
    pub(in crate::pipeline::raw_loader) fn select(
        &self,
        mode: CameraProfileMode,
        profile_folder: Option<&Path>,
        choice: &CameraProfileChoice,
    ) -> Option<Result<(Arc<ProfileColor>, Vec<CameraProfileCandidate>)>> {
        if matches!(self.decoder, DecoderColor::Monochrome { .. }) {
            // No camera profile applies, so every mode gives the same colour.
            return Some(
                self.resolve(None)
                    .map(|color| (Arc::new(color), Vec::new())),
            );
        }
        if mode != CameraProfileMode::MatrixOnly && matches!(self.embedded, EmbeddedProfile::Unread)
        {
            return None;
        }
        let selection = select_camera_profiles(
            mode,
            profile_folder,
            choice,
            &self.camera_make,
            &self.camera_model,
            self.embedded.profile(),
        );
        Some(
            self.resolve(selection.applied)
                .map(|color| (Arc::new(color), selection.candidates)),
        )
    }
}
