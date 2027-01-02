# Burst merges: long exposure, star trails, burst denoise and more

Status: release 1 is implemented, January 2027. Releases 2 and 3 are planned.

CalibRaw merged RAW files into an HDR, a focus stack or a panorama. This plan
adds the merges that take a burst or a tripod sequence. Long exposure, Star
trails and Burst denoise came first. Remove moving objects and Action shot
follow, and need all frames at once.

## Decisions

1. Long exposure and Star trails share one streaming accumulator. They differ
   only in how it finishes.
2. Burst denoise is HDR merge for equal exposures, with the noise of the photos
   instead of fixed constants. HDR merge output stays bit-identical.
3. Star trails keep the **brightest** value everywhere, not only on the trails
   (see [Long exposure and Star trails](#long-exposure-and-star-trails)).
4. Streaming merges have no limit on the number of frames: memory does not grow
   with the count. Storage must not either (see [Groundwork](#groundwork)).
5. AI denoise is not offered for Long exposure and Star trails. It runs on
   every source, and these sequences can have hundreds.
   The dialog keeps the choices of each merge apart, with their own defaults.
6. Handheld super-resolution is out: Google holds an active US patent on it
   (US12182967B2).
7. The selection bar has one Merge button that opens the menu of merges.
8. The merge preview waits until Action shot, which needs one to pick frames.
9. `render_parity.rs` has cases of several photos, one per merge.

## What others offer

| Merge | Offered by |
| --- | --- |
| Burst denoise | RapidRAW (up to 64 photos), Sony Imaging Edge (4–32 frames), Burst Photo |
| Long exposure | RapidRAW (with motion fill), Zoner Studio, Affinity (mean stack) |
| Star trails | StarStaX (gap filling, comet trails, streak removal), Sequator |
| Remove moving objects | Zoner Studio, Affinity (median stack) |
| Action shot | No RAW editor found |
| Milky Way stack | Sequator ("Freeze ground"); RapidRAW has it in its source, not in its release notes up to v1.7.5 |
| HDR panorama in one step | Lightroom. CalibRaw needs two merges: HDR masters can be panorama sources |
| Pixel shift | RawTherapee (Pentax, Sony), Sony Imaging Edge, Fujifilm Pixel Shift Combiner |

## What exists already

| Part | Where | Use |
| --- | --- | --- |
| Develop, register and hand over one frame at a time | `merge_sources`, `SourceDeveloper` (`calibraw-gpu/src/pipeline/raw_merge.rs`) | All streaming merges |
| Global homography alignment | `calibraw-core/src/pipeline/alignment.rs` | Handheld long exposure, burst denoise |
| Exposure ratio, motion rejection, light weighting | `HdrAccumulator` (`calibraw-core/src/pipeline/hdr.rs`) | Burst denoise |
| Measured shot and read noise | `NoiseProfile` (`calibraw-core/src/pipeline/noise.rs`) | Burst denoise |
| Frames kept in RAM or a mapped file | `StagedFrames` (`calibraw-gpu/src/pipeline/panorama_merge.rs`) | Remove moving objects, Action shot |
| Burst grouping and sharpness at the focus point | `calibraw-ui/src/ui/library/focus/bursts.rs` | Base frame of a burst (release 2) |
| Sky and subject masks | `calibraw-ai/src/models/` | Star trails, Action shot |

## Release 1

Done as follows.

### Groundwork

- `calibraw-merge` runs every merge without the app. It replaces
  `calibraw-panorama`.
- A merge opens its photos through `MergePhotos`, one at a time, so a
  media-library photo is copied, merged and deleted before the next. HDR merge and
  Panorama read each photo more than once and keep all open.
- Photos are merged in the order of their original file names. Before, Focus stack
  and Panorama sorted the random names of Android's copies, so any photo could
  become the reference.
- A setting that either of two photos lacks (shutter, ISO, aperture) counts as equal,
  for Long exposure, Star trails and Burst denoise. HDR merge still refuses such
  photos.
- Long exposure and Star trails accept JPEG and TIFF, counted as equal. Burst denoise
  takes RAW only, like HDR merge.
- A photo that cannot be aligned to the reference is left out of Long exposure and Burst
  denoise, and the status says how many were. When the reference itself is the bad photo,
  none aligns to it and the merge fails; choosing a better one belongs to release 2.

### Long exposure and Star trails

`ExposureStack` in `calibraw-core/src/pipeline/stack.rs` keeps the light-weighted sum
and, for Light trails and Star trails, the RGB of the frame with the highest
green-weighted luminance: 28 bytes per pixel besides the current frame. Choosing per
channel would mix frames and shift colours. Frames that need no warp are read in place.

- **Long exposure, Smooth** (default) is the average: what one exposure as long as all
  frames together records, at the brightness of one frame.
- **Long exposure, Light trails** keeps the brightest value, for traffic, fireworks and
  light painting. Auto-align is available and off by default. Deghost is not offered.
- **Star trails** keeps the brightest value over the whole image, so the house in the
  Three Bridges set stays as bright as the photographer lit it in one of ten frames.
  Aligning would cancel the trails, so it is not offered.
- **Noise.** The brightest of N noisy samples is too bright: by 1.5 σ on average for 10
  frames and 2.5 σ for 100. Where the brightest value exceeds the average by no more than
  noise explains for that N, the average is kept; above that it is let in gradually (firm
  shrinkage). One pixel does not decide alone: the third highest excess of its 3×3
  pixels limits its own. Per-pixel decisions left salt on the phone set, and steeper
  ones blotches along cloud edges.
- **Measuring the noise.** σ comes from the differences between consecutive frames, by
  brightness, not from `NoiseProfile`: that one falls back to a guess from the ISO on
  dark photos and does not know what demosaicing and noise reduction leave. The sampled
  places take turns on all photosite colours, because each keeps its own noise after
  demosaicing.
- **Hot pixels.** `HotPixelSurvey` looks at 5 frames spread over the sequence and repairs
  what is hot in more than half of them, above 1% of white instead of 5%. On by default
  for Star trails.
- Passing clouds spread over the sky, because each is kept at its brightest. Release 2
  treats that.

### Burst denoise

HDR merge with two differences (`FrameSet::Burst`):

- The noise that tells motion from noise is each photo's `NoiseProfile`, not the fixed
  constants: the variance of the green-weighted luminance is the green-weighted mean of
  the channels' variances. It does not include vignetting correction or noise reduction.
- Weights are equal up to the middle of the sensor's range. The HDR envelope would favour
  samples that noise made brighter on sensors without colour filters, by 8 to 15% in deep
  shadows.

The middle frame is the reference. Moving areas keep its noise until release 2.

Measured against the plain average of the same frames, in flat areas: noise is 0.99 to
1.02 times the average's for five frames at ISO 6400 (A7C II) and for the nine HDR+
frames. People walking through the HDR+ set stay sharp, without ghosts.

### Time

On an RTX 4070 Ti, without the app's shader cache: 30 DNG of 12 MP as star trails take
90 s, 10 NEF of 24 MP 69 s, a burst of five 33 MP ARW 46 s. No slow tablet was measured.

## Release 2: quality

- **Burst denoise:** local alignment, so moving areas are averaged too. Start
  from the tile alignment of hdr-plus; compare OpenCV's DIS optical flow. Use the
  sharpest frame as base, measured in the merge worker: the Library compares
  sharpness only while focus crops, Quick preview or the soft-photo filter is on.
- **Star trails:** gap filling, comet trails, and separate treatment of sky and
  ground with the sky mask. In the sky, try the average for clouds and the
  brightest value for what stands out from its surroundings. Gaps are visible
  even in the Three Bridges set, which pauses 1.6 s between 183 s exposures.
  StarStaX is closed source, so gap filling is our own design.
- **Frame order** matters for gap filling and comet trails. Sort by capture date, then
  file name in natural order: numbering wraps from 9999 to 0001, and dates have whole
  seconds only.
- **Long exposure:** fill the motion between frames with optical flow, so lights
  form continuous lines.

## Release 3: merges that need all frames

- Move `StagedFrames` out of `panorama_merge.rs`. Reason: a second real caller.
- **Remove moving objects:** a robust average around the median, in tiles. 20
  frames of 24 MP take 5.8 GB as `f32` and 2.9 GB as `f16`. Normalize brightness
  first, as `relative_gain` does.
- **Action shot:** take the clean background from Remove moving objects, find
  where each frame differs from it by more than noise, and place the chosen
  frames' subjects on it. Suggest frames whose subjects do not overlap. Refine
  edges with the subject mask. Needs a preview to choose frames.

## Later

- **Milky Way stack:** align on stars, keep the ground from the unaligned stack.
  Hot pixels are found across frames, as for Star trails.
- **HDR panorama** in one step.
- **Pixel shift**, from RawTherapee's `pixelshift.cc`.

## Code that can be reused

| Project | Licence | For |
| --- | --- | --- |
| [hdr-plus](https://github.com/timothybrooks/hdr-plus) | MIT | Tile alignment, robust merge |
| [OpenCV `dis_flow.cpp`](https://github.com/opencv/opencv/blob/4.x/modules/video/src/dis_flow.cpp) | Apache-2.0 | Optical flow |
| [Siril](https://gitlab.com/free-astro/siril) | GPL-3.0-or-later | Outlier rejection, star registration |
| [DeepSkyStacker](https://github.com/deepskystacker/DSS) | BSD-3-Clause | Star matching |
| [astroalign](https://github.com/quatrope/astroalign) | MIT | Star matching |
| [RawTherapee `pixelshift.cc`](https://github.com/RawTherapee/RawTherapee/blob/dev/rtengine/pixelshift.cc) | GPL-3.0-or-later | Pixel shift |

Read for ideas, do not copy:

- [RapidRAW](https://github.com/CyberTimon/RapidRAW) is AGPL-3.0. Copied parts
  would stay under the AGPL.
- [hdr-plus-swift](https://github.com/martin-marek/hdr-plus-swift) is GPL-3.0
  with no "or later" found. Copying could tie CalibRaw to version 3 only.

Anything copied or ported goes into THIRD_PARTY_NOTICES.md.

## Risks

- **Memory.** HDR merge holds about 81 bytes per pixel (counted from its
  structs): 1.9 GB at 24 MP, 4.9 GB at 61 MP. Burst denoise uses the same
  accumulator.
- **Patents.** No search was made. Known: US12182967B2 (Google, handheld
  super-resolution), and two on long exposures from several frames, US11477391B1
  (Lux Optics) and US9077913B2 (Google). Claim 1 of the first covers a live video
  stream with feedback to the user; claim 1 of the second covers capturing and
  then brightening a short exposure. Neither reads like merging existing files,
  but this is not legal advice.

## Test photos

Searched and checked on 1 January 2027. Keep them outside the repository.

"Opened" means CalibRaw's release build developed a frame. "Viewed" means
frames were looked at. "Listed" means only the file list or a header was read.

### Own photos

Taken by the owner. Camera movement was measured on the camera JPEGs, or on
developed frames for the phone.

| Merge | Photos | Contents |
| --- | --- | --- |
| Star trails, Long exposure | `2026-12-03_*.dng` | 30 DNG, phone, 15 s every 15.3 s, ISO 800, 12 MP, fixed camera. Stars, drifting clouds, wind in the trees. All opened and stacked |
| Burst denoise | `UWU05064`–`05068` and `UWU05069`–`05073` | 5 ARW each, A7C II, 6 s, ISO 3200 and 6400, same view, tripod. Town lights; the stars move and the ground does not |
| Burst denoise | `UWU05084`–`05088` | 5 ARW, 6 s, ISO 6400, tripod, moves under 1 pixel. Trees and stars |
| Burst denoise, needs alignment | `UWU05089`–`05093` | 5 ARW, 6 s, ISO 6400, tripod, the view moves by 14 pixels |
| Burst denoise, one bad frame | `UWU05079`–`05083` | 5 ARW, 6 s, ISO 6400. The last is smeared: the camera was moved during the exposure |
| Burst denoise, handheld | `UWU05107`–`05109` | 3 ARW, 1/10 s, ISO 400, moves up to 20 pixels |
| Burst denoise, moving subject | `UWU05114`–`05117` | 4 ARW, 1/10 s, ISO 400, handheld, figure held in the hand |

### Online

| Merge | Set | Contents | Licence | Checked |
| --- | --- | --- | --- | --- |
| Star trails | [Three Bridges](https://www.nightscapeimages.com.au/workshops---online.html) (Star Trails 1-5 and 6-10) | 10 NEF, D750, 183 s each, 260 MB | Free for practice, no open licence | Opened; embedded previews stacked |
| Star trails, large gaps | [Glazarda Stars](https://archive.org/details/justin-hoot-kurdistan-timelapse-2022-09-18-glazarda-stars) | 126 ARW, A7S III, 4 s every 8.6 s, 2.1 GB | CC0 | Viewed |
| Star trails, X-Trans | [Pirka Stars](https://archive.org/details/justin-hoot-kurdistan-timelapse-2022-05-12-pirka-stars) | 117 RAF, X-T4, 15 s about every 30 s, few stars, 2.2 GB; also 500 ARW, 7.3 GB | CC0 | RAF viewed |
| Long exposure, Smooth | [Pirka Valley](https://archive.org/details/justin-hoot-kurdistan-timelapse-2022-05-07-pirka-valley) | 257 ARW, A7S III, 0.4 s every 3 s, drifting clouds, 4.2 GB | CC0 | Viewed |
| Long exposure, Smooth | [Eastside Cloud](https://archive.org/details/justin-hoot-kurdistan-timelapse-2022-05-08-eastside-cloud) | 300 ARW, 0.4 s every 2 s, clouds over a windy field, 4.2 GB | CC0 | Viewed |
| Long exposure, Light trails | [Chamchamal Lightning](https://archive.org/details/justin-hoot-kurdistan-timelapse-2023-03-09-chamchamal-lightning) | 105 ARW, A7 IV, 1.3 s every 2 s, 3.9 GB | CC0 | Viewed 6 frames: night scene, no flash in them |
| Burst denoise | [HDR+ subset](https://hdrplusdata.org/dataset.html), `0127_20161107_171749_524` | 9 DNG, Pixel, dusk, people walking, 74 MB | CC BY-SA | Opened |
| Burst denoise, darker | HDR+ subset, `0047_20160609_133132_746` | 7 DNG, night, river, ISO 755, 54 MB | CC BY-SA | Viewed result |
| Remove moving objects, Action shot | [ICE-LAPSE](https://doi.org/10.5281/zenodo.7318531) | CR2, EOS 600D, fixed underwater camera, starfish and fish, 25 MB each | CC BY 4.0 | Viewed |
| Milky Way stack | [Small Tree](https://www.nightscapeimages.com.au/workshops---online.html) | 10 NEF and a lit foreground, 460 MB | Free for practice, no open licence | Listed |
| HDR merge | [HDR test data](https://zenodo.org/records/8169091) | 6 CR2, 5D Mark II, 1 s to 1/1250 s, tripod, 150 MB | CC BY 4.0 | Opened |
| HDR merge | [Car at sunrise](https://discuss.pixls.us/t/21441) | 5 NEF, D750, 1/100 s to 1/1600 s | CC BY-SA | Listed |
| Focus stack | [X-H2S stack](https://discuss.pixls.us/t/46102) (post 3) | 5 RAF | CC BY-NC-SA 4.0 | Listed |
| Focus stack | [Fern](https://discuss.pixls.us/t/57350), [easy picture](https://discuss.pixls.us/t/61868) | Brackets on Proton Drive | CC0 | Page only |
| Panorama | [Tree, vertical](https://www.nightscapeimages.com.au/workshops---online.html) | 4 NEF, Z6, 138 MB | Free for practice, no open licence | Listed |
| HDR panorama | [Pizza express](https://discuss.pixls.us/t/43746) | 9 CR2 | CC BY-NC-SA 4.0 | Listed |
| Pixel shift | [PixelShift200](https://huggingface.co/datasets/guochengqian/PixelShift200), `PixelShift200_RawFiles/ARW` | 109 scenes of 4 ARW, A7R III, one file at a time | CC BY 4.0 | Listed |

Notes:

- **ICE-LAPSE** frames alternate between flash and daylight and differ in
  exposure. Pick frames with the same light first; the mix is a good hard case.
- **archive.org** was slow (70 kB/s). The zips are stored uncompressed, so single
  frames can be read with HTTP range requests. Each item also has a torrent.
- **Not usable:** "Pirka Road" and "Sitak" in the same collection say RAW but
  hold only JPEGs.

Still missing, best shot ourselves from a tripod:

- running water, 20 frames or more;
- traffic at night, 20 frames or more;
- a person or a bike crossing the frame, about 10 frames, for Action shot;
- a handheld burst at ISO 6400 or higher, 8 to 16 frames.
