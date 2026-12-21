use super::*;

/// Owns a codec on the replay worker; dropping it releases unfinished exports too.
pub struct ReplayVideoEncoder {
    app: AndroidApp,
    encoder: Global<JObject<'static>>,
}

impl ReplayVideoEncoder {
    pub fn start(
        app: &AndroidApp,
        path: &Path,
        width: u32,
        height: u32,
        fps: u32,
    ) -> Result<Self, String> {
        let encoder = with_activity(app, |env, activity| {
            let path = env.new_string(path.to_string_lossy())?;
            let encoder = env.call_method(
                activity,
                jni::jni_str!("createReplayEncoder"),
                jni::jni_sig!((JString, i32, i32, i32) -> de.duecki.calibraw.ReplayVideoEncoder),
                &[JValue::Object(&path), JValue::Int(width as i32), JValue::Int(height as i32), JValue::Int(fps as i32)],
            )?.l()?;
            env.new_global_ref(encoder)
        }).map_err(|error| format!("Could not start Android replay encoder: {error:#}"))?;
        Ok(Self {
            app: app.clone(),
            encoder,
        })
    }

    /// The size to encode for a canvas of at most `width` x `height`: the request
    /// rounded down to the first H.264 encoder's alignment that it accepts, or the
    /// request itself when no encoder does.
    pub fn supported_size(
        app: &AndroidApp,
        width: u32,
        height: u32,
        fps: u32,
    ) -> Result<(u32, u32), String> {
        let packed = with_activity(app, |env, activity| {
            env.call_method(
                activity,
                jni::jni_str!("supportedReplaySize"),
                jni::jni_sig!((i32, i32, i32) -> i64),
                &[
                    JValue::Int(width as i32),
                    JValue::Int(height as i32),
                    JValue::Int(fps as i32),
                ],
            )?
            .j()
        })
        .map_err(|error| format!("Could not query Android replay encoder sizes: {error:#}"))?;
        // Packed by `ReplayVideoEncoder.supportedSize` as (width << 32) | height.
        let (supported_width, supported_height) = ((packed >> 32) as u32, packed as u32);
        let valid = |value: u32, limit: u32| value > 0 && value <= limit && value.is_multiple_of(2);
        if valid(supported_width, width) && valid(supported_height, height) {
            Ok((supported_width, supported_height))
        } else {
            Err(format!(
                "Android returned an invalid replay size {supported_width}x{supported_height}"
            ))
        }
    }

    /// Encodes `yuv`, a planar YUV 4:2:0 frame (Y, U, V) of the encoder's
    /// size, as the next `count` frames.
    pub fn write_frames(&mut self, yuv: &[u8], count: u32) -> Result<(), String> {
        with_activity(&self.app, |env, _| {
            let bytes = env.byte_array_from_slice(yuv)?;
            env.call_method(
                &self.encoder,
                jni::jni_str!("writeFrames"),
                jni::jni_sig!((byte[], i32) -> void),
                &[JValue::Object(&bytes), JValue::Int(count as i32)],
            )?;
            Ok(())
        })
        .map_err(|error| format!("Could not encode Android replay frame: {error:#}"))
    }

    pub fn finish(self) -> Result<(), String> {
        with_activity(&self.app, |env, _| {
            env.call_method(
                &self.encoder,
                jni::jni_str!("finish"),
                jni::jni_sig!(() -> void),
                &[],
            )?;
            Ok(())
        })
        .map_err(|error| format!("Could not finish Android replay: {error:#}"))
    }
}

impl Drop for ReplayVideoEncoder {
    fn drop(&mut self) {
        let result = with_activity(&self.app, |env, _| {
            env.call_method(
                &self.encoder,
                jni::jni_str!("close"),
                jni::jni_sig!(() -> void),
                &[],
            )?;
            Ok(())
        });
        if let Err(error) = result {
            log::warn!("Could not release Android replay encoder: {error:#}");
        }
    }
}

/// Copies one plane of a planar frame into a plane of the codec's input image:
/// `height` rows of `width` samples of `samples` from `offset`, to `buffer`
/// from `position`, `row_stride` bytes between rows and `pixel_stride` between
/// samples. Codecs interleave the chroma planes, so their samples are copied
/// one by one, which from Java takes 5 ns each: 5 ms for a 1920 x 1080 frame.
#[unsafe(no_mangle)]
pub extern "system" fn Java_de_duecki_calibraw_ReplayVideoEncoder_nativeCopyPlane<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    samples: JByteArray<'local>,
    offset: jni::sys::jint,
    width: jni::sys::jint,
    height: jni::sys::jint,
    buffer: JByteBuffer<'local>,
    position: jni::sys::jint,
    row_stride: jni::sys::jint,
    pixel_stride: jni::sys::jint,
) {
    unowned_env
        .with_env(|env| -> jni::errors::Result<()> {
            let invalid = || jni::errors::Error::JniCall(jni::errors::JniError::InvalidArguments);
            let size = |value: jni::sys::jint| usize::try_from(value).map_err(|_| invalid());
            let (offset, width, height) = (size(offset)?, size(width)?, size(height)?);
            let (position, row_stride) = (size(position)?, size(row_stride)?);
            let pixel_stride = size(pixel_stride)?.max(1);
            if width == 0 || height == 0 {
                return Ok(());
            }
            let capacity = env.get_direct_buffer_capacity(&buffer)?;
            let address = env.get_direct_buffer_address(&buffer)?;
            // SAFETY: the address and capacity are those of a live direct buffer, which `buffer`
            // keeps alive for this call. It is an input image the codec has handed to the app,
            // so nothing else reads or writes it until the app queues it.
            let plane = unsafe { std::slice::from_raw_parts_mut(address, capacity) };
            let row_span = (width - 1)
                .checked_mul(pixel_stride)
                .and_then(|span| span.checked_add(1))
                .ok_or_else(invalid)?;
            let mut row = vec![0i8; width];
            for index in 0..height {
                let source = index
                    .checked_mul(width)
                    .and_then(|bytes| offset.checked_add(bytes))
                    .and_then(|source| jni::sys::jsize::try_from(source).ok())
                    .ok_or_else(invalid)?;
                samples.get_region(env, source, &mut row)?;
                let start = index
                    .checked_mul(row_stride)
                    .and_then(|bytes| position.checked_add(bytes))
                    .ok_or_else(invalid)?;
                let end = start.checked_add(row_span).ok_or_else(invalid)?;
                let targets = plane.get_mut(start..end).ok_or_else(invalid)?;
                if pixel_stride == 1 {
                    for (target, &sample) in targets.iter_mut().zip(&row) {
                        *target = sample as u8;
                    }
                } else {
                    for (target, &sample) in targets.iter_mut().step_by(pixel_stride).zip(&row) {
                        *target = sample as u8;
                    }
                }
            }
            Ok(())
        })
        .resolve::<ThrowRuntimeExAndDefault>();
}
