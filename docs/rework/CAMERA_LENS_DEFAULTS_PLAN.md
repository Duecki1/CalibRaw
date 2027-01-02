# Camera and lens defaults: remembered lens corrections and presets per camera

Status: planned, January 2027. Nothing is implemented.

Some lenses have no Lensfun profile, and others have one that is not
recognized. Today the user corrects each of their photos by hand. This plan adds
two things:

1. **Always use for this lens** in the Lens Corrections card: new photos from
   the same camera and lens open with the correction shown.
2. **A preset for new photos per camera**, or per camera and lens, in place of
   the single preset for all photos.

The first closes the roadmap item "Lens profile saving for unrecognized lenses".

## Decisions

1. A remembered correction belongs to a **camera and lens together**. Manual
   amounts are relative to the frame, so they do not carry over to another
   sensor size, and a lens without a name is only known by its camera.
2. It can be a chosen profile, hand-set amounts, the photo's built-in correction,
   or no correction (for example for a fisheye). The chromatic aberration amount
   is not part of it; a preset for the camera and lens can hold that.
3. Defaults apply to photos without saved edits. They are saved with the photo's
   first edit, as the automatic correction is today. Until then the photo follows
   the current defaults; afterwards it never changes. The sidecar format stays
   the same.
4. Settings > Develop > Apply lens correction stays the main switch: off means
   no automatic correction, remembered ones included. A sidecar the Library
   writes before the first open does not say whether the setting or Batch edit
   switched the correction off, so the two cannot be treated differently.
5. One preset is applied, the most specific: camera and lens, then camera, then
   the general one. Presets are not combined.
6. A remembered lens correction wins over one inside a new-photo preset.
   Applying a preset by hand works as today.
7. Both defaults apply to camera RAWs only. Exports keep the camera and lens in
   their EXIF and would otherwise be corrected twice. Other files keep the
   general preset, as today.

Open, for the owner:

- **Library export of photos never opened.** It skips the new-photo preset
  today, although it applies the automatic lens correction and Camera match.
  Proposal: leave it, and change it separately for the general and the
  per-camera preset together.

## What others offer

| Editor | Lens correction | Preset for new photos |
| --- | --- | --- |
| Lightroom Classic | "Save New Lens Profile Defaults" ([forum](https://community.adobe.com/t5/lightroom-classic-discussions/lens-profile-samyang-af-85-f1-4-rf-doesn-t-apply-automatically/td-p/13717157)) | One main default, replaced per camera model or serial number ([Adobe](https://helpx.adobe.com/lightroom-classic/help/raw-defaults.html)) |
| darktable | Through an auto-applied preset of the module | Presets matched by camera, lens, ISO and more; every match applies ([manual](https://docs.darktable.org/usermanual/5.8/en/darkroom/processing-modules/presets/)) |
| RawTherapee | Through a dynamic profile | Rules on metadata; all matches are combined in order ([RawPedia](https://rawpedia.rawtherapee.com/Dynamic_processing_profiles)) |

Decision 5 follows Lightroom: one preset per photo is easier to predict.

## What exists already

| Part | Where | Use |
| --- | --- | --- |
| Chosen profile, hand-set and built-in corrections | `LensEditState`, `LensSource` (`calibraw-core/src/sidecar.rs`) | The value that is remembered |
| Lens correction left to the first open | `LensSource::Automatic`, `lens_to_open` | Where a remembered correction is filled in |
| Dialog when no profile matches | `calibraw-ui/src/app/manual_lens.rs` | Leads to the new button |
| One preset for new photos | `new_photo_preset`, `apply_new_photo_preset` (`calibraw-ui/src/app/presets.rs`) | Becomes the general preset |
| Camera and lens names | `equipment_name` (`calibraw-ui/src/ui/capture_format.rs`) | The key, and the lists in Settings |

## How it works

### Recognizing camera and lens

The key is the camera name and the lens name as the Info panel shows them,
compared without regard to case or repeated spaces. `equipment_name` moves to
calibraw-core for this. The Lens Corrections card and the missing-profile dialog
each build the lens name on their own today and then use it too.

| The photo has | The key is |
| --- | --- |
| A lens name | Camera and lens name |
| No lens name, but a focal length (some phones, lenses set up in the camera) | Camera and focal length, to 0.1 mm |
| Neither (adapted manual lenses) | Camera, for photos without lens data |

- The second row keeps a phone's wide and tele cameras apart. The price: a
  compact camera with a zoom that names no lens needs a correction saved at each
  focal length. A missing correction is better than a wrong one.
- In the third row all manual lenses on a camera share one correction, because
  nothing in the file tells them apart. The confirmation says so.

### Manual corrections: focal length and frame

A hand-set correction is stored with its focal length and the frame size in
pixels.

- **Focal length.** Distortion changes as a lens zooms. Saving again at another
  focal length adds a second correction. Between two, both amounts follow a
  straight line; beyond them, the nearest is used. Lensfun does the same with two
  calibrations (`lfLens::InterpolateDistortion`, `_lf_interpolate`). A single
  correction applies at every focal length.
- **Frame size.** The amounts are relative to the image corner. A RAW shot in a
  crop mode shows only the middle of the lens, so the correction applies only to
  frames of the size it was made for.
- **Aperture.** Vignetting also depends on it. This is ignored.

### One place that decides

Three places decide today what the automatic correction is:
`LensCorrectionState::automatic_edit` in the UI, the `Automatic` case of
`LensEditState::requested_correction` in core, and `SourceDeveloper` for merges.
The first two become one function in core, in this order:

1. The remembered correction, exactly as saved. If its profile is missing from
   the Lensfun database, for example after an update, continue and log it.
2. The photo's built-in correction, when geometry is corrected.
3. The matching Lensfun profile.

Without a remembered correction the result is the same as today.

| Caller | Change |
| --- | --- |
| Opening a photo, and preparing its neighbours (`document_load.rs`) | Takes the defaults. No missing-profile dialog when something is remembered, even "no correction" |
| Paste or preset onto the open photo (`LensCorrectionState::settled`) | Takes the defaults |
| Card reset and its edited dot (`differs_from_automatic`) | Reset returns to the remembered correction |
| New-photo preset (`apply_new_photo_preset`, and `LibraryEditReader` for Batch edit) | Leaves out the preset's lens correction when one is remembered for the photo |
| Library export on desktop (`batch.rs`) | Settles the lens first. It must still export a photo whose automatic correction fails, which it recognizes by `LensSource::Automatic` today |
| Reference photo in Compare (`saved_edits.rs`) | Settles the lens before rendering |
| HDR, focus stack and panorama (`raw_merge.rs`) | Uses the reference photo's remembered correction; today an unrecognized lens is merged uncorrected |
| Command line, render parity | None: they have no app settings |

### Storage

Both lists go into `equipment-defaults.json` beside the settings file, owned by a
new core module, `equipment_defaults.rs`. They do not go into the settings file:

- It is ignored above 64 KiB (`MAX_SETTINGS_BYTES`), which would reset every
  setting.
- An older CalibRaw drops fields it does not know when it saves.

The file has a version number and is read at start-up with the settings. A
worker writes it, one write at a time and always the newest state; on exit it
shares the limited wait that unsaved edits have. A file that cannot be read is
reported and renamed before a new one is written.

A preset is stored by file name, as today, so renaming it in CalibRaw keeps the
assignment. Deleting a preset removes its assignments, and those cameras return
to the general preset. All of them use the Presets panel's amount, as the general
preset does today.

## Interface

**Lens Corrections card.** One row below the correction:

- The button **Always use for this lens**, when the correction shown, including
  its switch, differs from the one the photo would open with. It is disabled, with
  a tooltip, while Apply lens correction is off.
- **Remembered for this lens** with a Forget button, when a remembered
  correction is in use.

A notice confirms what it covers, such as "Used for new photos from SONY
ILCE-7M3 with Samyang AF 35mm F1.8."

**Missing-profile dialog.** "Correct manually" becomes **Choose correction**. It
opens the card, where the user picks a profile or sets the amounts and then finds
the button above.

**Settings > Develop > New photos.**

- Apply preset stays as the general preset. Below it is one row per camera, or
  camera and lens, with its preset ("None" is allowed) and Remove. **Add camera**
  offers the cameras and lenses of the open photo and of the current library.
- Below Apply lens correction, a folded **Remembered lenses** list shows lens,
  camera and correction, with Remove.
- The help of Apply lens correction, and of Lens correction in Batch edit, now
  mentions remembered corrections.

**Presets panel.** A preset's menu gets **Use for new photos**, with All cameras,
this camera, and this camera and lens. The last two need an open photo.

### Photos that are already edited

The existing tools cover most cases:

| The photo's saved lens correction | How it gets the remembered one |
| --- | --- |
| No profile chosen (the usual case for an unrecognized lens) | Batch edit > Lens correction > On, with two or more photos; applied when next opened |
| A wrong profile, or other manual amounts | Copy edits with Lens correction ticked (off by default), from a photo whose edits are saved |
| Any, in the open photo | Reset the card |

## Order of work

Each step is a change of its own. Steps 3 and 4 do not depend on each other.

1. **One decision in core.** Move `equipment_name`, merge the two automatic
   decisions. No visible change; render parity stays bit-identical.
2. **Remembered lens corrections.** The core module with its file, the callers
   above except merges, the card, the dialog and the Settings list.
3. **Merges.** `SourceDeveloper` takes any `LensCorrection` instead of a
   Lensfun profile alone.
4. **Presets per camera and lens.** Lookup, Settings rows and the preset menu.
   Batch edit applies the new-photo preset to photos that were never opened, so
   its worker needs their camera and lens: from the library's metadata, or read
   from the file.

## Checks

- A fixture of `equipment-defaults.json` in `data/formats/`, read and written by
  `formats.rs`. Nothing new is rendered, so render parity needs no new case.
- In the app, with real RAWs:
  - an unrecognized lens, first with a profile and then by hand
  - a zoom at two focal lengths and one between them
  - an adapted manual lens, and a phone DNG from two of its cameras
  - a full-frame body in its crop mode
  - a DNG with a built-in correction
  - the same photo opened directly, from a prefetched neighbour and through
    Library export: the correction must match
  - a photo whose automatic correction fails: Library export still exports it
- New review states for the card row and the Settings lists, in Modern, Compact
  and Portrait.
- On a slow Android device: saving a default and opening a photo, without
  `UI thread held for` in the diagnostics.
- Translations in all 16 catalogs, a row for the file writer in the
  [background-job table](../ARCHITECTURE.md#background-jobs), and the full checks.

Find out first, with sample files:

- What bodies write for a lens without contacts. A placeholder name works as a
  key, but the card and the notice should not show it as a lens.
- Whether RAWs from a crop mode open at a smaller frame size in CalibRaw.

## Not in this plan

- **Importing lens profiles** (Lensfun XML, Adobe LCP). For a lens without any
  profile it would be more exact than two sliders.
- **Choosing the sensor size for a camera Lensfun does not know.** CalibRaw then
  takes the size the profile was measured on, which can be wrong.
- **Lens profiles without a name.** An imported Lightroom preset can switch on
  lens correction without naming a profile. Reading the code, Library export then
  applies the matching profile and the editor applies none. This needs its own
  fix.
- Defaults by serial number or ISO. CalibRaw does not read the serial number, and
  noise reduction already follows camera and ISO.
- Sharing defaults between devices.
