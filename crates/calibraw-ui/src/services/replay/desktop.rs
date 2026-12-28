//! Desktop replay encoding through an FFmpeg child process (H.264, MP4).

use super::video::REPLAY_FPS;
use crate::i18n::{tr, tr_fmt};
use std::ffi::OsString;
use std::io::Write as _;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

pub(super) struct ReplayFrameWriter {
    child: Option<std::process::Child>,
    stdin: Option<std::process::ChildStdin>,
}

impl ReplayFrameWriter {
    /// `for_upload` is as in [`super::video::FrameSink::start`].
    pub(super) fn start(
        path: &Path,
        width: u32,
        height: u32,
        for_upload: bool,
    ) -> Result<Self, String> {
        let ffmpeg = ffmpeg_program();
        let size = format!("{width}x{height}");
        let fps = REPLAY_FPS.to_string();
        let mut command = Command::new(&ffmpeg);
        command
            .arg("-hide_banner")
            .arg("-loglevel")
            .arg("error")
            .arg("-y")
            .arg("-f")
            .arg("rawvideo")
            .arg("-pix_fmt")
            .arg("rgb24")
            .arg("-s")
            .arg(size)
            .arg("-r")
            .arg(&fps)
            .arg("-i")
            .arg("pipe:0")
            .arg("-an");
        if for_upload {
            command.args(UPLOAD_COLOUR);
        }
        command
            .arg("-c:v")
            .arg("libx264")
            .arg("-preset")
            .arg("medium")
            .arg("-crf")
            .arg(if for_upload { "18" } else { "23" })
            .arg("-pix_fmt")
            .arg("yuv420p")
            .arg("-movflags")
            .arg("+faststart")
            .arg("-f")
            .arg("mp4")
            .arg(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        command.creation_flags(0x08000000);

        let mut child = command.spawn().map_err(|error| {
            tr_fmt("Could not start FFmpeg ({ffmpeg}). Install FFmpeg with H.264/libx264 support or set CALIBRAW_FFMPEG: {error}", &[("ffmpeg", &format!("{:?}", ffmpeg)), ("error", &error)])
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| tr("FFmpeg did not provide a video input pipe").to_owned())?;
        Ok(Self {
            child: Some(child),
            stdin: Some(stdin),
        })
    }

    /// `rgb` as the next `count` frames.
    pub(super) fn write_frames(&mut self, rgb: &[u8], count: u32) -> Result<(), String> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| tr("FFmpeg video input pipe is closed").to_owned())?;
        (0..count)
            .try_for_each(|_| stdin.write_all(rgb))
            .map_err(|error| {
                tr_fmt(
                    "Could not send replay frame to FFmpeg: {error}",
                    &[("error", &error)],
                )
            })
    }

    pub(super) fn finish(mut self) -> Result<(), String> {
        drop(self.stdin.take());
        let output = self
            .child
            .take()
            .ok_or_else(|| tr("FFmpeg encoder is closed").to_owned())?
            .wait_with_output()
            .map_err(|error| {
                tr_fmt(
                    "Could not finish FFmpeg replay encoding: {error}",
                    &[("error", &error)],
                )
            })?;
        if output.status.success() {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim();
        if detail.is_empty() {
            Err(tr_fmt(
                "FFmpeg exited with {status}",
                &[("status", &output.status)],
            ))
        } else {
            Err(tr_fmt("FFmpeg failed: {detail}", &[("detail", &detail)]))
        }
    }
}

/// Stops an encoder that was not finished.
impl Drop for ReplayFrameWriter {
    fn drop(&mut self) {
        self.stdin.take();
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Converts to BT.709 and says so in the file: players take untagged video of
/// this size for BT.709, while FFmpeg converts RGB to BT.601 unless told. The
/// tags are set on the frames, since recent versions of FFmpeg take them from
/// there rather than from the encoder's options.
const UPLOAD_COLOUR: [&str; 2] = [
    "-vf",
    "scale=out_color_matrix=bt709:out_range=tv,setparams=range=tv:colorspace=bt709:color_primaries=bt709:color_trc=bt709",
];

fn ffmpeg_program() -> OsString {
    std::env::var_os("CALIBRAW_FFMPEG")
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| OsString::from("ffmpeg"))
}

pub(super) fn ensure_ffmpeg_available() -> Result<(), String> {
    let ffmpeg = ffmpeg_program();
    let output = Command::new(&ffmpeg)
        .arg("-hide_banner")
        .arg("-encoders")
        .output()
        .map_err(|error| {
            tr_fmt("Could not start FFmpeg ({ffmpeg}). Install FFmpeg with H.264/libx264 support or set CALIBRAW_FFMPEG: {error}", &[("ffmpeg", &format!("{:?}", ffmpeg)), ("error", &error)])
        })?;
    if !output.status.success() {
        return Err(tr_fmt(
            "FFmpeg encoder probe exited with {status}",
            &[("status", &output.status)],
        ));
    }
    let encoders = String::from_utf8_lossy(&output.stdout);
    if !encoders.contains("libx264") {
        return Err(
            tr("FFmpeg is available but does not provide the libx264 H.264 encoder").to_owned(),
        );
    }
    Ok(())
}
