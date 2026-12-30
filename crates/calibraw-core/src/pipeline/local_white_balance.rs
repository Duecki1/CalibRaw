//! Smooth spatial white-balance residual map for mixed-lighting scenes.
//!
//! Each grid cell stores residual log-chroma `(u, v) = (ln(L_R / L_G), ln(L_B / L_G))`
//! in linear sRGB relative to the photo's global white balance. Neutral cells
//! hold `(0, 0)`. The GPU pipeline bilinearly interpolates `(u, v)` over
//! full-image normalized coordinates in `scene_source.wgsl` and applies a
//! luminance-preserving diagonal correction in linear sRGB inside the
//! linear Rec.2020 working space.

use base64::Engine as _;
use serde::{de, Deserialize, Deserializer, Serialize, Serializer};

/// Maximum grid resolution along either axis (`32 × 32 = 1024` cells, 16 KiB
/// in the GPU profile buffer and ~5.5 KiB base64 in a sidecar).
pub const LOCAL_WHITE_BALANCE_MAX_EDGE: u32 = 32;

/// Maximum number of `vec4<f32>` words uploaded to the GPU buffer.
pub const LOCAL_WHITE_BALANCE_MAX_WORDS: usize =
    (LOCAL_WHITE_BALANCE_MAX_EDGE as usize) * (LOCAL_WHITE_BALANCE_MAX_EDGE as usize);

/// Magnitude limit on residual log-chroma `(u, v)` per cell (`exp(1.5) ≈ 4.48×`).
pub const LOCAL_WHITE_BALANCE_MAX_LOG_CHROMA: f32 = 1.5;

/// Fixed-point quantization scale for sidecar storage: `1e-4` log-chroma
/// precision (`~0.004°`), fitting `[-1.5, 1.5]` well within `i16`.
const QUANTIZE_SCALE: f32 = 10_000.0;

/// Residual spatial illuminant map applied on top of global white balance.
#[derive(Clone, Debug, PartialEq)]
pub struct LocalWhiteBalanceMap {
    width: u32,
    height: u32,
    /// Row-major `width * height` residual `(u, v)` log-chroma values in
    /// linear sRGB, each clamped to `[-LOCAL_WHITE_BALANCE_MAX_LOG_CHROMA,
    /// LOCAL_WHITE_BALANCE_MAX_LOG_CHROMA]`.
    uv: Vec<[f32; 2]>,
}

impl LocalWhiteBalanceMap {
    /// Builds a validated map with sanitized, quantized values so in-memory
    /// maps round-trip identically through sidecar serialization.
    pub fn new(width: u32, height: u32, uv: Vec<[f32; 2]>) -> Option<Self> {
        if !(1..=LOCAL_WHITE_BALANCE_MAX_EDGE).contains(&width)
            || !(1..=LOCAL_WHITE_BALANCE_MAX_EDGE).contains(&height)
        {
            return None;
        }
        let expected = usize::try_from(width)
            .ok()?
            .checked_mul(usize::try_from(height).ok()?)?;
        if uv.len() != expected {
            return None;
        }
        let mut sanitized = Vec::with_capacity(expected);
        for [u, v] in uv {
            if !u.is_finite() || !v.is_finite() {
                return None;
            }
            sanitized.push([quantize_roundtrip(u), quantize_roundtrip(v)]);
        }
        Some(Self {
            width,
            height,
            uv: sanitized,
        })
    }

    pub const fn width(&self) -> u32 {
        self.width
    }

    pub const fn height(&self) -> u32 {
        self.height
    }

    pub fn uv(&self) -> &[[f32; 2]] {
        &self.uv
    }

    pub fn word_count(&self) -> usize {
        self.uv.len()
    }

    /// Whether every cell is effectively zero.
    pub fn is_neutral(&self) -> bool {
        self.uv
            .iter()
            .all(|[u, v]| u.abs() < 1e-4 && v.abs() < 1e-4)
    }

    /// Packs the grid as `vec4<f32>` words `[u, v, 0, 0]` for the GPU storage
    /// buffer (`profile_data`).
    pub fn gpu_words(&self) -> Vec<[f32; 4]> {
        self.uv.iter().map(|&[u, v]| [u, v, 0.0, 0.0]).collect()
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if !(1..=LOCAL_WHITE_BALANCE_MAX_EDGE).contains(&self.width)
            || !(1..=LOCAL_WHITE_BALANCE_MAX_EDGE).contains(&self.height)
        {
            return Err("local white balance map dimensions are out of range");
        }
        let expected = (self.width as usize).saturating_mul(self.height as usize);
        if self.uv.len() != expected {
            return Err("local white balance map cell count does not match its dimensions");
        }
        for &[u, v] in &self.uv {
            if !u.is_finite()
                || !v.is_finite()
                || u.abs() > LOCAL_WHITE_BALANCE_MAX_LOG_CHROMA + 1e-3
                || v.abs() > LOCAL_WHITE_BALANCE_MAX_LOG_CHROMA + 1e-3
            {
                return Err("local white balance map contains invalid chromaticity values");
            }
        }
        Ok(())
    }
}

fn quantize_i16(value: f32) -> i16 {
    let clamped = value.clamp(
        -LOCAL_WHITE_BALANCE_MAX_LOG_CHROMA,
        LOCAL_WHITE_BALANCE_MAX_LOG_CHROMA,
    );
    (clamped * QUANTIZE_SCALE).round() as i16
}

fn dequantize_i16(value: i16) -> f32 {
    f32::from(value) / QUANTIZE_SCALE
}

fn quantize_roundtrip(value: f32) -> f32 {
    dequantize_i16(quantize_i16(value))
}

#[derive(Serialize, Deserialize)]
struct SerializedLocalWhiteBalanceMap {
    width: u32,
    height: u32,
    uv: String,
}

impl Serialize for LocalWhiteBalanceMap {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut bytes = Vec::with_capacity(self.uv.len() * 4);
        for &[u, v] in &self.uv {
            bytes.extend_from_slice(&quantize_i16(u).to_le_bytes());
            bytes.extend_from_slice(&quantize_i16(v).to_le_bytes());
        }
        SerializedLocalWhiteBalanceMap {
            width: self.width,
            height: self.height,
            uv: base64::engine::general_purpose::STANDARD.encode(bytes),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for LocalWhiteBalanceMap {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = SerializedLocalWhiteBalanceMap::deserialize(deserializer)?;
        if !(1..=LOCAL_WHITE_BALANCE_MAX_EDGE).contains(&raw.width)
            || !(1..=LOCAL_WHITE_BALANCE_MAX_EDGE).contains(&raw.height)
        {
            return Err(de::Error::custom(
                "local white balance map dimensions are out of range",
            ));
        }
        let expected_cells = (raw.width as usize) * (raw.height as usize);
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(raw.uv)
            .map_err(de::Error::custom)?;
        if bytes.len() != expected_cells * 4 {
            return Err(de::Error::custom(
                "local white balance map byte length does not match its dimensions",
            ));
        }
        let mut uv = Vec::with_capacity(expected_cells);
        for chunk in bytes.chunks_exact(4) {
            let u = i16::from_le_bytes([chunk[0], chunk[1]]);
            let v = i16::from_le_bytes([chunk[2], chunk[3]]);
            let u_f = dequantize_i16(u);
            let v_f = dequantize_i16(v);
            if u_f.abs() > LOCAL_WHITE_BALANCE_MAX_LOG_CHROMA + 1e-3
                || v_f.abs() > LOCAL_WHITE_BALANCE_MAX_LOG_CHROMA + 1e-3
            {
                return Err(de::Error::custom(
                    "local white balance map value exceeds allowed range",
                ));
            }
            uv.push([u_f, v_f]);
        }
        Ok(Self {
            width: raw.width,
            height: raw.height,
            uv,
        })
    }
}
