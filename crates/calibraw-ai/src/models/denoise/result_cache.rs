//! Saved denoise results: the cache file, its manifest and source fingerprints.

use super::*;

pub fn load_saved_result(path: &Path, raw: &LoadedRaw) -> Result<Option<AiDenoisedImage>> {
    // AI denoise never runs on a monochrome sensor, so nothing is saved.
    if raw.is_monochrome_sensor() {
        return Ok(None);
    }
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("open {}", path.display())),
    };
    let mut archive = ZipArchive::new(file)
        .with_context(|| format!("read AI-denoise result archive {}", path.display()))?;
    let header = {
        let mut entry = archive
            .by_name(RESULT_FILE_MANIFEST)
            .context("AI-denoise result has no manifest")?;
        anyhow::ensure!(
            entry.size() == RESULT_FILE_HEADER_BYTES as u64,
            "AI-denoise result manifest has an unexpected size"
        );
        let mut header = [0u8; RESULT_FILE_HEADER_BYTES];
        entry
            .read_exact(&mut header)
            .context("read AI-denoise result manifest")?;
        header
    };
    let manifest = ResultCacheManifest::decode(&header)?;
    anyhow::ensure!(
        manifest.width == raw.width && manifest.height == raw.height,
        "AI-denoise result dimensions do not match the RAW"
    );
    anyhow::ensure!(
        manifest.cfa_kind == cfa_cache_code(raw.cfa_kind),
        "AI-denoise result CFA type does not match the RAW"
    );
    let channels = match raw.cfa_kind {
        CfaKind::Bayer => 1,
        CfaKind::XTrans => 3,
        CfaKind::Monochrome => anyhow::bail!("AI denoise has no results for monochrome sensors"),
    };
    let expected_elements = u64::from(raw.width)
        .checked_mul(u64::from(raw.height))
        .and_then(|pixels| pixels.checked_mul(channels))
        .and_then(|elements| usize::try_from(elements).ok())
        .context("AI-denoise result dimensions overflow")?;
    let expected_bytes = expected_elements
        .checked_mul(std::mem::size_of::<u16>())
        .context("AI-denoise result byte count overflow")?;
    anyhow::ensure!(
        manifest.payload_bytes == expected_bytes as u64,
        "AI-denoise result payload size does not match the RAW"
    );
    anyhow::ensure!(
        manifest.source_sha256 == source_fingerprint(raw, None)?,
        "AI-denoise result belongs to a different RAW reconstruction"
    );

    let mut payload = vec![0u16; expected_elements];
    {
        let mut entry = archive
            .by_name(RESULT_FILE_PAYLOAD)
            .context("AI-denoise result has no scene payload")?;
        anyhow::ensure!(
            entry.size() == expected_bytes as u64,
            "AI-denoise result scene payload has an unexpected size"
        );
        entry
            .read_exact(bytemuck::cast_slice_mut(&mut payload))
            .context("read AI-denoise result scene payload")?;
        let mut trailing = [0u8; 1];
        anyhow::ensure!(
            entry.read(&mut trailing)? == 0,
            "AI-denoise result scene payload contains trailing data"
        );
    }
    let actual_payload = ring::digest::digest(&SHA256, bytemuck::cast_slice(&payload));
    anyhow::ensure!(
        actual_payload.as_ref() == manifest.payload_sha256,
        "AI-denoise result scene checksum does not match"
    );
    if manifest.version == SATURATION_LIMITED_VERSION && raw.cfa_kind == CfaKind::Bayer {
        restore_samples_above_white(raw, &mut payload);
    }
    match raw.cfa_kind {
        CfaKind::Bayer => AiDenoisedImage::new_bayer_cfa(raw.width, raw.height, payload),
        CfaKind::XTrans => AiDenoisedImage::new(raw.width, raw.height, payload),
        CfaKind::Monochrome => anyhow::bail!("AI denoise has no results for monochrome sensors"),
    }
    .map(Some)
}

/// The model that made the result saved at `path`, without reading its
/// pixels. `None` when there is no readable result, or it predates version 4,
/// which began recording the model. It does not check that the result belongs
/// to the open RAW; [`load_saved_result`] does.
pub fn saved_result_quality(path: &Path) -> Option<AiDenoiseQuality> {
    let mut archive = ZipArchive::new(File::open(path).ok()?).ok()?;
    let mut header = [0u8; RESULT_FILE_HEADER_BYTES];
    archive
        .by_name(RESULT_FILE_MANIFEST)
        .ok()?
        .read_exact(&mut header)
        .ok()?;
    if ResultCacheManifest::decode(&header).ok()?.version != RESULT_FILE_VERSION {
        return None;
    }
    let entry = archive.by_name(RESULT_FILE_MODEL).ok()?;
    let mut id = String::new();
    // An id is a few bytes; anything longer is not one.
    entry.take(64).read_to_string(&mut id).ok()?;
    AiDenoiseQuality::ALL
        .into_iter()
        .find(|quality| quality.result_id() == id)
}

pub fn save_result(
    path: &Path,
    raw: &LoadedRaw,
    image: &AiDenoisedImage,
    quality: AiDenoiseQuality,
    cancellation: &AtomicBool,
) -> Result<()> {
    anyhow::ensure!(
        image.is_valid_for(raw.width, raw.height),
        "cannot save an AI-denoise result with mismatched dimensions"
    );
    ensure_not_cancelled(cancellation)?;
    anyhow::ensure!(
        !raw.is_monochrome_sensor(),
        "AI denoise has no results for monochrome sensors"
    );
    let source_sha256 = source_fingerprint(raw, Some(cancellation))?;
    anyhow::ensure!(
        matches!(raw.cfa_kind, CfaKind::Bayer) == image.bayer_cfa().is_some(),
        "cannot save an AI-denoise payload for a different CFA type"
    );
    let payload = bytemuck::cast_slice(image.payload());
    let payload_sha256 = digest_cancelable(payload, Some(cancellation))?;
    let manifest = ResultCacheManifest {
        version: RESULT_FILE_VERSION,
        width: raw.width,
        height: raw.height,
        cfa_kind: cfa_cache_code(raw.cfa_kind),
        payload_bytes: payload.len() as u64,
        source_sha256,
        payload_sha256,
    }
    .encode();

    let parent = path
        .parent()
        .context("AI-denoise result path has no parent directory")?;
    fs::create_dir_all(parent)
        .with_context(|| format!("create AI-denoise result directory {}", parent.display()))?;
    write_atomically(path, |file| -> Result<()> {
        let mut archive = ZipWriter::new(file);
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        archive
            .start_file(RESULT_FILE_MANIFEST, stored)
            .context("start AI-denoise result manifest")?;
        archive
            .write_all(&manifest)
            .context("write AI-denoise result manifest")?;
        archive
            .start_file(RESULT_FILE_MODEL, stored)
            .context("start AI-denoise result model record")?;
        archive
            .write_all(quality.result_id().as_bytes())
            .context("write AI-denoise result model record")?;
        let compressed = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .compression_level(Some(3));
        archive
            .start_file(RESULT_FILE_PAYLOAD, compressed)
            .context("start AI-denoise result scene payload")?;
        for chunk in payload.chunks(RESULT_FILE_IO_CHUNK) {
            ensure_not_cancelled(cancellation)?;
            archive
                .write_all(chunk)
                .context("write AI-denoise result scene payload")?;
        }
        archive.finish().context("finalize AI-denoise result")?;
        ensure_not_cancelled(cancellation)
    })
    .with_context(|| format!("write AI-denoise result {}", path.display()))
}

/// The result version before results recorded their model. It is read like
/// the current version, and its model counts as unknown, so switching AI
/// denoise back on runs the selected model again.
///
/// migration: remove in v2.0.0; version 3 results are then rejected as stale and denoised again.
/// Listed in `calibraw_core`'s `migrations`.
const MODEL_UNRECORDED_VERSION: u32 = 3;

/// The result version that limited Bayer samples to the white level.
///
/// migration: remove in v2.0.0, with `restore_samples_above_white`; version 2 results are then
/// rejected as stale and denoised again. Listed in `calibraw_core`'s `migrations`.
const SATURATION_LIMITED_VERSION: u32 = 2;

/// Gives a version 2 Bayer result back the samples it limited to the white level.
///
/// `finish_bayer` keeps a sample's recorded code wherever it lies above `CLIP_THRESHOLD` of the
/// white level, so a recorded code above the white level is exactly what the current writer
/// stores there; version 2 stored the white level instead, which hid samples of sensors that
/// saturate above it from highlight reconstruction. Every other sample is unchanged.
fn restore_samples_above_white(raw: &LoadedRaw, payload: &mut [u16]) {
    for (index, stored) in payload.iter_mut().enumerate() {
        let recorded = raw.raw_pixels[index];
        let white = raw.white_levels[raw.color_indices[index] as usize]
            .max(raw.black_levels_per_pixel[index] + 1.0);
        if f32::from(recorded) > white {
            *stored = recorded;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ResultCacheManifest {
    version: u32,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) cfa_kind: u32,
    payload_bytes: u64,
    source_sha256: [u8; 32],
    payload_sha256: [u8; 32],
}

impl ResultCacheManifest {
    fn encode(self) -> [u8; RESULT_FILE_HEADER_BYTES] {
        let mut bytes = [0u8; RESULT_FILE_HEADER_BYTES];
        bytes[0..8].copy_from_slice(&RESULT_FILE_MAGIC);
        bytes[8..12].copy_from_slice(&self.version.to_le_bytes());
        bytes[12..16].copy_from_slice(&self.width.to_le_bytes());
        bytes[16..20].copy_from_slice(&self.height.to_le_bytes());
        bytes[20..24].copy_from_slice(&self.cfa_kind.to_le_bytes());
        bytes[24..32].copy_from_slice(&self.payload_bytes.to_le_bytes());
        bytes[32..64].copy_from_slice(&self.source_sha256);
        bytes[64..96].copy_from_slice(&self.payload_sha256);
        bytes
    }

    fn decode(bytes: &[u8; RESULT_FILE_HEADER_BYTES]) -> Result<Self> {
        anyhow::ensure!(
            bytes[0..8] == RESULT_FILE_MAGIC,
            "invalid AI-denoise result magic"
        );
        let read_u32 = |offset: usize| {
            u32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("fixed header"))
        };
        let version = read_u32(8);
        anyhow::ensure!(
            [
                RESULT_FILE_VERSION,
                MODEL_UNRECORDED_VERSION,
                SATURATION_LIMITED_VERSION
            ]
            .contains(&version),
            "AI-denoise result format version {version} is stale"
        );
        Ok(Self {
            version,
            width: read_u32(12),
            height: read_u32(16),
            cfa_kind: read_u32(20),
            payload_bytes: u64::from_le_bytes(bytes[24..32].try_into().expect("fixed header")),
            source_sha256: bytes[32..64].try_into().expect("fixed header"),
            payload_sha256: bytes[64..96].try_into().expect("fixed header"),
        })
    }
}

fn cfa_cache_code(kind: CfaKind) -> u32 {
    match kind {
        CfaKind::Bayer => 1,
        CfaKind::XTrans => 2,
        CfaKind::Monochrome => 3,
    }
}

fn source_fingerprint(raw: &LoadedRaw, cancellation: Option<&AtomicBool>) -> Result<[u8; 32]> {
    let mut digest = Sha256Context::new(&SHA256);
    // This domain separator is part of the persisted format, including older results.
    digest.update(b"CalibRaw RawNIND source fingerprint v1\0");
    digest.update(&raw.width.to_le_bytes());
    digest.update(&raw.height.to_le_bytes());
    digest.update(&cfa_cache_code(raw.cfa_kind).to_le_bytes());
    update_digest_cancelable(
        &mut digest,
        bytemuck::cast_slice(&raw.raw_pixels),
        cancellation,
    )?;
    let (color_width, color_height, colors) = raw.color_indices.storage_parts();
    digest.update(&color_width.to_le_bytes());
    digest.update(&color_height.to_le_bytes());
    update_digest_cancelable(&mut digest, colors, cancellation)?;
    let (black_width, black_height, blacks) = raw.black_levels_per_pixel.storage_parts();
    digest.update(&black_width.to_le_bytes());
    digest.update(&black_height.to_le_bytes());
    update_digest_cancelable(&mut digest, bytemuck::cast_slice(blacks), cancellation)?;
    digest.update(bytemuck::bytes_of(&raw.wb_coeffs));
    digest.update(bytemuck::bytes_of(&raw.profile_color.cam_to_srgb));
    digest.update(bytemuck::bytes_of(&raw.black_levels));
    digest.update(bytemuck::bytes_of(&raw.white_levels));
    // The X-Trans result stores demosaiced camera RGB
    // with the lens shading gains; the Bayer model denoises the mosaic before
    // them. Photos without lens shading keep their fingerprint. X-Trans has no
    // second green, so only the red, green and blue gains are hashed.
    if raw.cfa_kind == CfaKind::XTrans {
        if let Some(shading) = &raw.lens_shading {
            digest.update(b"lens shading\0");
            for gains in shading.gains() {
                digest.update(bytemuck::cast_slice(&gains[..3]));
            }
        }
    }
    Ok(digest
        .finish()
        .as_ref()
        .try_into()
        .expect("SHA-256 is always 32 bytes"))
}

fn digest_cancelable(bytes: &[u8], cancellation: Option<&AtomicBool>) -> Result<[u8; 32]> {
    let mut digest = Sha256Context::new(&SHA256);
    update_digest_cancelable(&mut digest, bytes, cancellation)?;
    Ok(digest
        .finish()
        .as_ref()
        .try_into()
        .expect("SHA-256 is always 32 bytes"))
}

fn update_digest_cancelable(
    digest: &mut Sha256Context,
    bytes: &[u8],
    cancellation: Option<&AtomicBool>,
) -> Result<()> {
    for chunk in bytes.chunks(RESULT_FILE_IO_CHUNK) {
        if let Some(cancellation) = cancellation {
            ensure_not_cancelled(cancellation)?;
        }
        digest.update(chunk);
    }
    Ok(())
}
