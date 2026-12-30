//! Matching the camera and lens of a RAW against the Lensfun database.

use super::*;
use rawler::lens::{get_lenses, LensDescription};
use std::collections::HashMap;

pub(super) fn find_camera(database: &Database, make: &str, model: &str) -> Option<*const lfCamera> {
    if model.trim().is_empty() {
        return None;
    }
    let make = CString::new(make).ok()?;
    let model = CString::new(model).ok()?;
    let exact = OwnedPointerList {
        pointer: unsafe { lf_db_find_cameras(database.0, make.as_ptr(), model.as_ptr()) },
    };
    if let Some(camera) = exact.first() {
        return Some(camera);
    }
    let loose = OwnedPointerList {
        pointer: unsafe {
            lf_db_find_cameras_ext(
                database.0,
                make.as_ptr(),
                model.as_ptr(),
                LF_SEARCH_LOOSE | LF_SEARCH_SORT_AND_UNIQUIFY,
            )
        },
    };
    loose.first()
}

pub(super) fn compatible_lenses(database: &Database, camera: *const lfCamera) -> Vec<LensfunLens> {
    let empty = CString::new("").expect("an empty string contains no NUL byte");
    let list = OwnedPointerList {
        pointer: unsafe {
            lf_db_find_lenses(
                database.0,
                camera,
                ptr::null(),
                empty.as_ptr(),
                LF_SEARCH_SORT_AND_UNIQUIFY,
            )
        },
    };
    let values = list
        .values()
        .into_iter()
        .filter_map(lens_name)
        .collect::<Vec<_>>();
    if !values.is_empty() {
        return values;
    }

    pointer_list(unsafe { lf_db_get_lenses(database.0) })
        .into_iter()
        .filter_map(lens_name)
        .filter(|lens| find_lens(database, Some(camera), lens).is_some())
        .collect()
}

pub(super) fn all_lenses(database: &Database) -> Vec<LensfunLens> {
    pointer_list(unsafe { lf_db_get_lenses(database.0) })
        .into_iter()
        .filter_map(lens_name)
        .collect()
}

pub(super) fn sort_and_deduplicate_lenses(lenses: &mut Vec<LensfunLens>) {
    lenses.sort_by(|left, right| {
        left.maker
            .to_lowercase()
            .cmp(&right.maker.to_lowercase())
            .then_with(|| left.model.to_lowercase().cmp(&right.model.to_lowercase()))
    });
    lenses.dedup_by(|left, right| {
        left.maker.eq_ignore_ascii_case(&right.maker)
            && left.model.eq_ignore_ascii_case(&right.model)
    });
}

/// The lens name a match is looked up by, with the capture's focal length.
struct LensQuery<'a> {
    make: &'a str,
    model: &'a str,
    focal_length: f32,
    /// The lens maker when a Nikon or Canon lens ID names the lens
    /// ([`nikon_id_lens`], [`canon_id_lens`]): a profile that is not the name itself then has to
    /// agree with it ([`ProfileNames::agrees_with_table`]).
    table_make: Option<&'a str>,
}

/// Whether an automatic match may use Lensfun's camera-filtered name search or
/// must rank the supplied catalog itself. The latter also covers adapted lenses
/// that Lensfun does not list as compatible with the camera's mount.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AutoMatchScope {
    Compatible,
    All,
}

/// Picks the profile for the RAW's lens: by its EXIF name, which a Nikon lens
/// ID replaces ([`nikon_id_lens`]), then by the full name its maker note's
/// lens ID gives, then, for a camera with a built-in lens that names none, by
/// the camera. `catalog` lists the profiles to consider.
pub(super) fn find_auto_lens(
    database: &Database,
    camera: Option<*const lfCamera>,
    raw: &LoadedRaw,
    catalog: &[LensfunLens],
    scope: AutoMatchScope,
) -> Option<LensfunLens> {
    let table_lens = nikon_id_lens(raw);
    let (make, model) = table_lens.map_or((&raw.lens_make, &raw.lens_model), |lens| {
        (&lens.lens_make, &lens.lens_model)
    });
    let table_make = table_lens.map(|lens| lens.lens_make.as_str());
    let named = LensQuery {
        make,
        model,
        focal_length: raw.focal_length,
        table_make,
    };
    if let Some(found) = find_named_lens(database, camera, &named, catalog, scope) {
        return Some(found);
    }
    let makernote = raw.makernote_lens_model.trim();
    if !makernote.is_empty() && makernote != model.trim() {
        let query = LensQuery {
            make: "",
            model: makernote,
            focal_length: raw.focal_length,
            table_make: table_make
                .or_else(|| canon_id_lens(raw).map(|lens| lens.lens_make.as_str())),
        };
        if let Some(found) = find_named_lens(database, camera, &query, catalog, scope) {
            return Some(found);
        }
    }
    let camera = camera?;
    if scope == AutoMatchScope::Compatible
        && raw.lens_model.trim().is_empty()
        && makernote.is_empty()
        && is_own_body(camera, raw)
    {
        return built_in_lens(database, camera, &named, catalog);
    }
    None
}

/// The entry of Rawler's table for the F-mount lens a Nikon body's maker note
/// identifies (`raw_loader::makernote_lens`). Its name replaces the EXIF one:
/// DSLRs such as the D5600 write none, and a Z 9 names an adapted lens only by
/// its optics, as `35mm f/2D`, which fits lenses of any maker and version.
fn nikon_id_lens(raw: &LoadedRaw) -> Option<&'static LensDescription> {
    if !raw.camera_make.to_ascii_lowercase().contains("nikon") {
        return None;
    }
    get_lenses().iter().find(|lens| {
        lens.identifiers.nikon_id.is_some() && lens.lens_name == raw.makernote_lens_model
    })
}

/// The entry of Rawler's table for the EF-mount lens a Canon body's maker note
/// identifies. It only names a lens the EXIF data gives by its focal range, so
/// its maker and optics have to agree with the profile: the search otherwise
/// takes a Canon EF 28mm f/1.8 for `Sigma 28mm f/1.8`.
fn canon_id_lens(raw: &LoadedRaw) -> Option<&'static LensDescription> {
    if !raw.camera_make.to_ascii_lowercase().contains("canon") {
        return None;
    }
    get_lenses()
        .iter()
        .find(|lens| lens.mount == "ef-mount" && lens.lens_name == raw.makernote_lens_model)
}

/// Whether `camera` is the RAW's body rather than a loose match to another of
/// its series, such as a Galaxy S7 for a Galaxy S24 Ultra. Makers are left
/// out, since Lensfun files a Minolta DiMAGE A200 under Konica Minolta.
fn is_own_body(camera: *const lfCamera, raw: &LoadedRaw) -> bool {
    let Some((maker, model)) = camera_name(camera) else {
        return false;
    };
    let without_maker =
        |model: &str| canonical_lens_model(model, &[maker.as_str(), raw.camera_make.as_str()]);
    without_maker(&model) == without_maker(&raw.camera_model)
}

/// The standard profile of a camera with a built-in lens. Lensfun gives such
/// a camera a mount of its own, with the lens alone (`X100V & compatibles
/// (Standard)`) and with each converter (`…, with WCL-X100`); a camera whose
/// mount fits several lenses names none.
fn built_in_lens(
    database: &Database,
    camera: *const lfCamera,
    query: &LensQuery<'_>,
    catalog: &[LensfunLens],
) -> Option<LensfunLens> {
    let names = ProfileNames::load(database);
    let mut standard = catalog.iter().filter(|candidate| {
        !names
            .models(candidate)
            .into_iter()
            .any(|model| model.to_lowercase().contains(", with "))
    });
    let first = standard.next()?;
    if standard.any(|other| !same_lens(first, other))
        || !profile_supports_capture(database, Some(camera), query, first)
    {
        return None;
    }
    Some(first.clone())
}

/// Picks the profile for the lens `raw` names; `catalog` and `scope` as for
/// [`find_auto_lens`].
fn find_named_lens(
    database: &Database,
    camera: Option<*const lfCamera>,
    raw: &LensQuery<'_>,
    catalog: &[LensfunLens],
    scope: AutoMatchScope,
) -> Option<LensfunLens> {
    if raw.model.trim().is_empty() {
        return None;
    }

    let mut candidates = if let (AutoMatchScope::Compatible, Some(camera)) = (scope, camera) {
        let maker = if raw.make.trim().is_empty() {
            None
        } else {
            CString::new(raw.make.trim()).ok()
        };
        let model = CString::new(raw.model.trim()).ok()?;
        let list = OwnedPointerList {
            pointer: unsafe {
                lf_db_find_lenses(
                    database.0,
                    camera,
                    maker.as_ref().map_or(ptr::null(), |value| value.as_ptr()),
                    model.as_ptr(),
                    LF_SEARCH_LOOSE | LF_SEARCH_SORT_AND_UNIQUIFY,
                )
            },
        };
        list.values()
            .into_iter()
            .filter_map(lens_name)
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };

    if candidates.is_empty() {
        candidates = catalog.to_vec();
    }
    sort_and_deduplicate_lenses(&mut candidates);

    let names = ProfileNames::load(database);
    let exact = candidates
        .iter()
        .filter(|candidate| {
            names
                .models(candidate)
                .into_iter()
                .any(|model| lens_metadata_is_exact(raw, &candidate.maker, model))
        })
        .collect::<Vec<_>>();
    if let Some(&first) = exact.first() {
        if exact.iter().all(|other| same_lens(first, other)) {
            return Some(first.clone());
        }
    }

    let best = if scope == AutoMatchScope::Compatible
        && camera.is_some()
        && candidates.len() == 1
        && profile_supports_capture(database, camera, raw, &candidates[0])
    {
        candidates.into_iter().next()
    } else {
        ranked_match(database, camera, raw, &names, candidates)
    };
    let agrees = |found: &LensfunLens| names.agrees_with_table(raw, found);
    best.filter(agrees)
        .or_else(|| optics_match(database, camera, raw, &names, catalog).filter(agrees))
}

/// Every model name of each profile, by the name `lens_name` shows. Lensfun
/// master shows many profiles by an `en` manufacturer name, while EXIF often
/// reports the default one: `E 70-300mm F4.5-6.3 A047` is shown as
/// `Tamron 70-300mm F4.5-6.3 Di III RXD`.
struct ProfileNames(HashMap<(String, String), Vec<String>>);

impl ProfileNames {
    fn load(database: &Database) -> Self {
        let mut names = HashMap::<_, Vec<String>>::new();
        for pointer in pointer_list(unsafe { lf_db_get_lenses(database.0) }) {
            let Some(lens) = lens_name(pointer) else {
                continue;
            };
            // SAFETY: `pointer_list` returns only non-null lenses the database owns.
            let mut variants = multilingual_variants(unsafe { (*pointer).Model });
            let alternatives = variants
                .iter()
                .flat_map(|variant| suffix_alternatives(variant))
                .collect::<Vec<_>>();
            variants.extend(alternatives);
            let models = names.entry(profile_key(&lens)).or_default();
            for variant in variants {
                if !models.contains(&variant) {
                    models.push(variant);
                }
            }
        }
        Self(names)
    }

    /// The model names of `candidate`'s profile, its shown name first.
    fn models<'a>(&'a self, candidate: &'a LensfunLens) -> Vec<&'a str> {
        let mut models = vec![candidate.model.as_str()];
        if let Some(variants) = self.0.get(&profile_key(candidate)) {
            models.extend(
                variants
                    .iter()
                    .map(String::as_str)
                    .filter(|variant| *variant != candidate.model),
            );
        }
        models
    }

    /// Whether `found` can be the lens `raw` names: always, unless the name is
    /// from Rawler's table ([`LensQuery::table_make`]). That one is in
    /// ExifTool's words, such as `Tokina AT-X 287 AF (AF 28-70mm f/2.8)`,
    /// which the loose search and the ranking take for lenses of other makers,
    /// optics or types, so all three have to agree.
    fn agrees_with_table(&self, raw: &LensQuery<'_>, found: &LensfunLens) -> bool {
        let Some(make) = raw.table_make else {
            return true;
        };
        let Some(optics) = lens_optics(raw.model) else {
            return false;
        };
        let letter = nikon_type_letter(raw.model);
        maker_is_compatible(make, raw.model, &found.maker)
            && self.models(found).into_iter().any(|model| {
                lens_optics(model) == Some(optics)
                    && nikon_type_letter(model)
                        .zip(letter)
                        .is_none_or(|(found, wanted)| found == wanted)
            })
    }
}

/// The names a profile covering several versions stands for when its last
/// word lists them: `smc Pentax-DA 18-55mm f/3.5-5.6 AL II/L/WR` gives
/// `… AL II`, `… AL L` and `… AL WR`. Only words of letters are read so, which
/// leaves apertures (`f/2.8`) and model codes (`A047Z/E`) alone.
fn suffix_alternatives(model: &str) -> Vec<String> {
    let Some((prefix, last)) = model.trim_end().rsplit_once(' ') else {
        return Vec::new();
    };
    let parts = last.split('/').collect::<Vec<_>>();
    if parts.len() < 2
        || !parts.iter().all(|part| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|character| character.is_ascii_alphabetic())
        })
    {
        return Vec::new();
    }
    parts
        .into_iter()
        .map(|part| format!("{prefix} {part}"))
        .collect()
}

fn profile_key(lens: &LensfunLens) -> (String, String) {
    (lens.maker.to_lowercase(), lens.model.to_lowercase())
}

/// Whether two profiles name the same lens. Lensfun lists some lenses twice,
/// such as `Tamron 70-300mm F4.5-6.3 Di III RXD` and `… F/4.5-6.3 …`; the
/// matchers then take the first instead of treating them as rivals.
fn same_lens(left: &LensfunLens, right: &LensfunLens) -> bool {
    canonical_text(&left.maker) == canonical_text(&right.maker)
        && canonical_text(&left.model) == canonical_text(&right.model)
}

fn ranked_match(
    database: &Database,
    camera: Option<*const lfCamera>,
    raw: &LensQuery<'_>,
    names: &ProfileNames,
    candidates: Vec<LensfunLens>,
) -> Option<LensfunLens> {
    let mut ranked = candidates
        .into_iter()
        .filter_map(|candidate| {
            if !maker_is_compatible(raw.make, raw.model, &candidate.maker)
                || !profile_supports_capture(database, camera, raw, &candidate)
            {
                return None;
            }
            let score = names
                .models(&candidate)
                .into_iter()
                .filter_map(|model| automatic_match_score(raw, &candidate.maker, model))
                .max_by(f32::total_cmp)?;
            Some((score, candidate))
        })
        .collect::<Vec<_>>();
    // A stable sort keeps catalog order among equal scores.
    ranked.sort_by(|left, right| {
        right
            .0
            .partial_cmp(&left.0)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let (best_score, best) = ranked.first()?;
    if *best_score < 0.90 {
        return None;
    }
    let rival = ranked
        .iter()
        .skip(1)
        .find(|(_, other)| !same_lens(best, other));
    if let Some((runner_up, _)) = rival {
        if *best_score - *runner_up < 0.08 {
            return None;
        }
    }
    Some(best.clone())
}

/// Matches EXIF names that abbreviate the Lensfun name, such as
/// `OLYMPUS M.12-40mm F2.8` for `Olympus M.Zuiko Digital ED 12-40mm f/2.8 Pro`
/// or `LEICA DG SUMMILUX 25/F1.4` for `Leica DG Summilux 25mm f/1.4 Asph.`.
/// Focal range, aperture and version numeral must agree, and every other word
/// of the EXIF name must appear in the profile's maker or model. Of the
/// profiles left, the one adding the fewest words wins, so a plain
/// `M.14-42mm F3.5-5.6` does not pick the `EZ` or `L` variant; a tie between
/// different lenses matches nothing. Every name of a profile is tried.
fn optics_match(
    database: &Database,
    camera: Option<*const lfCamera>,
    raw: &LensQuery<'_>,
    names: &ProfileNames,
    catalog: &[LensfunLens],
) -> Option<LensfunLens> {
    let optics = lens_optics(raw.model)?;
    let raw_maker_words = tokenized(raw.make);
    let raw_words = lens_words(raw.model)
        .into_iter()
        .filter(|word| !raw_maker_words.contains(word))
        .collect::<Vec<_>>();
    let raw_versions = version_numerals(&raw_words);
    let raw_names = raw_words
        .iter()
        .filter(|word| !is_version_numeral(word))
        .collect::<Vec<_>>();
    // Optics and a version numeral alone do not identify a lens.
    if raw_names.is_empty() {
        return None;
    }

    // The words `model` adds to the EXIF name, when it names the same optics.
    let added_words = |maker: &str, model: &str| {
        if lens_optics(model) != Some(optics) {
            return None;
        }
        let words = lens_words(model);
        if version_numerals(&words) != raw_versions {
            return None;
        }
        let maker_words = lens_maker_words(maker);
        if !raw_names
            .iter()
            .all(|name| words.contains(name) || maker_words.contains(name))
        {
            return None;
        }
        Some(
            words
                .iter()
                .filter(|word| !raw_names.contains(word) && !is_version_numeral(word))
                .count(),
        )
    };

    let mut best: Option<(usize, &LensfunLens)> = None;
    let mut tied = false;
    for candidate in catalog {
        if !maker_is_compatible(raw.make, raw.model, &candidate.maker) {
            continue;
        }
        let Some(added) = names
            .models(candidate)
            .into_iter()
            .filter_map(|model| added_words(&candidate.maker, model))
            .min()
        else {
            continue;
        };
        if !profile_supports_capture(database, camera, raw, candidate) {
            continue;
        }
        match best {
            Some((fewest, _)) if added > fewest => {}
            Some((fewest, first)) if added == fewest => {
                tied |= !same_lens(first, candidate);
            }
            _ => {
                best = Some((added, candidate));
                tied = false;
            }
        }
    }
    if tied {
        return None;
    }
    best.map(|(_, candidate)| candidate.clone())
}

/// Focal range in millimetres and maximum aperture as f-numbers, read from a
/// lens name; a prime or a constant-aperture zoom repeats its single value.
#[derive(Clone, Copy, PartialEq)]
struct LensOptics {
    focal: [f32; 2],
    aperture: [f32; 2],
}

/// Reads `12-40mm f/2.8`, `12-40mm F2.8` and Panasonic's `25/F1.4`. Names
/// without both values, such as `Summilux-TL 1:1.4/35`, give `None`.
fn lens_optics(model: &str) -> Option<LensOptics> {
    let text = model.to_ascii_lowercase();
    let bytes = text.as_bytes();
    let mut focal = None;
    let mut aperture = None;
    let mut index = 0;
    while index < bytes.len() {
        let starts_word = index == 0 || !bytes[index - 1].is_ascii_alphabetic();
        if aperture.is_none() && bytes[index] == b'f' && starts_word {
            let start = index + 1 + usize::from(bytes.get(index + 1) == Some(&b'/'));
            if let Some((range, end)) = number_range(bytes, start) {
                aperture = Some(range);
                index = end;
                continue;
            }
        }
        if focal.is_none() {
            if let Some((range, end)) = number_range(bytes, index) {
                if bytes[end..].starts_with(b"mm") || bytes[end..].starts_with(b"/f") {
                    focal = Some(range);
                }
                index = end;
                continue;
            }
        }
        index += 1;
    }
    Some(LensOptics {
        focal: focal?,
        aperture: aperture?,
    })
}

/// The lens type Nikon writes after the aperture: `d`, `g` or `e`, as in
/// `28mm f/1.4E`. Lenses of the same focal range and aperture but another type
/// are different lenses: G lenses have no aperture ring, and E lenses an
/// electromagnetic diaphragm
/// (<https://www.nikonusa.com/en/learn-and-explore/a/tips-and-techniques/which-nikkor-lens-type-is-right-for-your-dslr.html>).
/// Older lenses have none, and names may leave it out.
fn nikon_type_letter(model: &str) -> Option<char> {
    let model = model.to_ascii_lowercase();
    let (_, aperture) = model.split_once("f/")?;
    let mut suffix = aperture
        .trim_start_matches(|character: char| {
            character.is_ascii_digit() || matches!(character, '.' | '-')
        })
        .chars();
    let letter = suffix
        .next()
        .filter(|letter| matches!(letter, 'd' | 'g' | 'e'))?;
    (!suffix.next().is_some_and(char::is_alphanumeric)).then_some(letter)
}

/// A decimal number or a `low-high` range starting at `start`, and the index
/// after it.
fn number_range(bytes: &[u8], start: usize) -> Option<([f32; 2], usize)> {
    let (low, end) = decimal(bytes, start)?;
    if bytes.get(end) == Some(&b'-') {
        if let Some((high, end)) = decimal(bytes, end + 1) {
            return Some(([low, high], end));
        }
    }
    Some(([low, low], end))
}

fn decimal(bytes: &[u8], start: usize) -> Option<(f32, usize)> {
    let digits_from = |from: usize| {
        from + bytes[from.min(bytes.len())..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count()
    };
    let mut end = digits_from(start);
    if end == start {
        return None;
    }
    if bytes.get(end) == Some(&b'.') && bytes.get(end + 1).is_some_and(u8::is_ascii_digit) {
        end = digits_from(end + 1);
    }
    let value = std::str::from_utf8(&bytes[start..end]).ok()?.parse().ok()?;
    Some((value, end))
}

/// The words of a lens name without numbers, so `M.12-40mm F2.8 Pro` gives
/// `m` and `pro`.
fn lens_words(model: &str) -> Vec<String> {
    tokenized(model)
        .into_iter()
        .filter(|token| !token.chars().any(|character| character.is_ascii_digit()))
        .filter(|token| !matches!(token.as_str(), "f" | "mm" | "lens"))
        .collect()
}

/// Lensfun files lenses that OM Digital Solutions names `OM …` in EXIF under
/// Olympus, and its own lenses under OM Digital Solutions.
fn lens_maker_words(maker: &str) -> Vec<String> {
    let mut words = tokenized(maker);
    if words.iter().any(|word| word == "olympus" || word == "om") {
        words.extend(["olympus".to_owned(), "om".to_owned()]);
    }
    words
}

fn is_version_numeral(word: &str) -> bool {
    matches!(word, "ii" | "iii" | "iv")
}

fn version_numerals(words: &[String]) -> Vec<&str> {
    let mut numerals = words
        .iter()
        .map(String::as_str)
        .filter(|word| is_version_numeral(word))
        .collect::<Vec<_>>();
    numerals.sort_unstable();
    numerals.dedup();
    numerals
}

/// Whether `model`, one name of a profile by `maker`, is the RAW's lens name.
fn lens_metadata_is_exact(raw: &LensQuery<'_>, maker: &str, model: &str) -> bool {
    if !maker_is_compatible(raw.make, raw.model, maker) {
        return false;
    }
    canonical_lens_model(raw.model, &[raw.make, maker])
        == canonical_lens_model(model, &[maker, raw.make])
}

/// How well `model`, one name of a profile by `maker`, matches the RAW's lens
/// name, from 0.78 to 1; `None` when it does not.
fn automatic_match_score(raw: &LensQuery<'_>, maker: &str, model: &str) -> Option<f32> {
    let raw_model = canonical_lens_model(raw.model, &[raw.make, maker]);
    let candidate_model = canonical_lens_model(model, &[maker, raw.make]);
    if raw_model.is_empty() || candidate_model.is_empty() {
        return None;
    }
    if raw_model == candidate_model {
        return Some(1.0);
    }

    let raw_codes = lens_model_codes(raw.model);
    let candidate_codes = lens_model_codes(model);
    if raw_codes
        .iter()
        .any(|code| candidate_codes.iter().any(|other| other == code))
    {
        return Some(0.995);
    }

    if raw_model.len().min(candidate_model.len()) >= 8
        && (raw_model.contains(&candidate_model) || candidate_model.contains(&raw_model))
    {
        return Some(0.96);
    }

    let raw_tokens = lens_tokens(raw.model, raw.make, maker);
    let candidate_tokens = lens_tokens(model, maker, raw.make);
    if raw_tokens.is_empty() || candidate_tokens.is_empty() {
        return None;
    }
    let numeric_tokens = raw_tokens
        .iter()
        .filter(|token| token.chars().any(|character| character.is_ascii_digit()))
        .collect::<Vec<_>>();
    if !numeric_tokens.is_empty()
        && !numeric_tokens
            .iter()
            .all(|token| candidate_tokens.iter().any(|other| other == *token))
    {
        return None;
    }
    let shared = raw_tokens
        .iter()
        .filter(|token| candidate_tokens.iter().any(|other| other == *token))
        .count();
    let similarity = shared as f32 / raw_tokens.len().max(candidate_tokens.len()) as f32;
    (similarity >= 0.75).then_some(0.78 + similarity * 0.18)
}

fn profile_supports_capture(
    database: &Database,
    camera: Option<*const lfCamera>,
    raw: &LensQuery<'_>,
    candidate: &LensfunLens,
) -> bool {
    if camera.is_none() {
        return true;
    }
    let Some(focal) = positive(raw.focal_length) else {
        return true;
    };
    let Some(lens) = find_lens(database, camera, candidate) else {
        return true;
    };
    let Some(fields) = lens_fields(lens) else {
        return true;
    };
    let (min_focal, max_focal) = (fields.min_focal, fields.max_focal);
    if !min_focal.is_finite() || !max_focal.is_finite() || min_focal <= 0.0 || max_focal < min_focal
    {
        return true;
    }
    let tolerance = (0.03 * max_focal).max(0.75);
    focal >= min_focal - tolerance && focal <= max_focal + tolerance
}

fn maker_is_compatible(raw_maker: &str, raw_model: &str, candidate_maker: &str) -> bool {
    let raw = canonical_text(raw_maker);
    if raw.is_empty() {
        return true;
    }
    let candidate = canonical_text(candidate_maker);
    if candidate.is_empty() {
        return true;
    }
    raw == candidate
        || raw.contains(&candidate)
        || candidate.contains(&raw)
        || canonical_text(raw_model).starts_with(&candidate)
}

fn canonical_lens_model(model: &str, makers: &[&str]) -> String {
    let mut canonical = canonical_text(model);
    for maker in makers {
        let maker = canonical_text(maker);
        if !maker.is_empty() && canonical.starts_with(&maker) && canonical.len() > maker.len() {
            canonical = canonical[maker.len()..].to_owned();
        }
    }
    canonical
}

fn canonical_text(value: &str) -> String {
    value
        .chars()
        .flat_map(char::to_lowercase)
        .filter(|character| character.is_alphanumeric())
        .collect()
}

fn lens_model_codes(model: &str) -> Vec<String> {
    let mut codes = tokenized(model)
        .into_iter()
        .filter(|token| token.len() >= 3)
        .filter(|token| {
            token
                .chars()
                .any(|character| character.is_ascii_alphabetic())
        })
        .filter(|token| token.chars().any(|character| character.is_ascii_digit()))
        .filter(|token| !token.ends_with("mm"))
        .filter(|token| {
            !token.strip_prefix('f').is_some_and(|suffix| {
                !suffix.is_empty() && suffix.chars().all(|character| character.is_ascii_digit())
            })
        })
        .collect::<Vec<_>>();
    codes.sort();
    codes.dedup();
    codes
}

fn lens_tokens(model: &str, primary_maker: &str, alternate_maker: &str) -> Vec<String> {
    let maker_tokens = tokenized(primary_maker)
        .into_iter()
        .chain(tokenized(alternate_maker))
        .collect::<Vec<_>>();
    let mut tokens = tokenized(model)
        .into_iter()
        .filter(|token| token != "lens")
        .filter(|token| !maker_tokens.iter().any(|maker| maker == token))
        .collect::<Vec<_>>();
    tokens.sort();
    tokens.dedup();
    tokens
}

fn tokenized(value: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut token = String::new();
    for character in value.chars().flat_map(char::to_lowercase) {
        if character.is_alphanumeric() {
            token.push(character);
        } else if !token.is_empty() {
            result.push(std::mem::take(&mut token));
        }
    }
    if !token.is_empty() {
        result.push(token);
    }
    result
}

pub(super) fn find_lens(
    database: &Database,
    camera: Option<*const lfCamera>,
    selection: &LensfunLens,
) -> Option<*const lfLens> {
    if let Some(camera) = camera {
        let maker = CString::new(selection.maker.as_str()).ok()?;
        let model = CString::new(selection.model.as_str()).ok()?;
        let list = OwnedPointerList {
            pointer: unsafe {
                lf_db_find_lenses(
                    database.0,
                    camera,
                    maker.as_ptr(),
                    model.as_ptr(),
                    LF_SEARCH_SORT_AND_UNIQUIFY,
                )
            },
        };
        if let Some(lens) = list.first() {
            return Some(lens);
        }
    }

    find_lens_in_database(database, selection)
}

/// Every profile named by `selection`, in Lensfun's preference order.
/// Lensfun keeps separate profiles with the same name for different sensor
/// crop factors; later ones can carry calibrations the camera-matched profile
/// lacks. Without a camera match the database order is kept.
pub(super) fn find_selected_lenses(
    database: &Database,
    camera: Option<*const lfCamera>,
    selection: &LensfunLens,
) -> Vec<*const lfLens> {
    if let Some(camera) = camera {
        if let (Ok(maker), Ok(model)) = (
            CString::new(selection.maker.as_str()),
            CString::new(selection.model.as_str()),
        ) {
            let list = OwnedPointerList {
                pointer: unsafe {
                    lf_db_find_lenses(database.0, camera, maker.as_ptr(), model.as_ptr(), 0)
                },
            };
            let lenses = list
                .values()
                .into_iter()
                .filter(|&pointer| {
                    // SAFETY: `OwnedPointerList` returns only non-null lenses
                    // the database owns.
                    let lens = unsafe { &*pointer };
                    lens_matches_selection(lens, selection)
                })
                .collect::<Vec<_>>();
            if !lenses.is_empty() {
                return lenses;
            }
        }
    }

    find_lenses_in_database(database, selection)
}

/// Compares every name a profile has, so a selection saved before the profile
/// gained a translated name still finds it: Lensfun master gives many lenses
/// an `en` manufacturer name, which `lens_name` now returns.
fn find_lens_in_database(database: &Database, selection: &LensfunLens) -> Option<*const lfLens> {
    find_lenses_in_database(database, selection)
        .into_iter()
        .next()
}

fn find_lenses_in_database(database: &Database, selection: &LensfunLens) -> Vec<*const lfLens> {
    pointer_list(unsafe { lf_db_get_lenses(database.0) })
        .into_iter()
        .filter(|&pointer| {
            // SAFETY: `pointer_list` returns only non-null lenses the database owns.
            let lens = unsafe { &*pointer };
            lens_matches_selection(lens, selection)
        })
        .collect()
}

fn lens_matches_selection(lens: &lfLens, selection: &LensfunLens) -> bool {
    has_lens_name(lens.Model, &selection.model)
        && (selection.maker.trim().is_empty() || has_lens_name(lens.Maker, &selection.maker))
}

fn has_lens_name(names: *mut c_char, wanted: &str) -> bool {
    multilingual_variants(names)
        .iter()
        .any(|name| name.eq_ignore_ascii_case(wanted))
}

#[derive(Clone, Copy)]
pub(super) struct LensFields {
    pub(super) crop_factor: f32,
    pub(super) min_focal: f32,
    pub(super) max_focal: f32,
}

pub(super) fn camera_name(pointer: *const lfCamera) -> Option<(String, String)> {
    if pointer.is_null() {
        return None;
    }
    let camera = unsafe { &*pointer };
    Some((
        multilingual_string(camera.Maker),
        multilingual_string(camera.Model),
    ))
}

pub(super) fn camera_crop_factor(pointer: *const lfCamera) -> Option<f32> {
    if pointer.is_null() {
        return None;
    }
    Some(unsafe { (*pointer).CropFactor })
}

pub(super) fn lens_fields(pointer: *const lfLens) -> Option<LensFields> {
    if pointer.is_null() {
        return None;
    }
    let lens = unsafe { &*pointer };
    Some(LensFields {
        crop_factor: lens.CropFactor,
        min_focal: lens.MinFocal,
        max_focal: lens.MaxFocal,
    })
}

pub(super) fn lens_name(pointer: *const lfLens) -> Option<LensfunLens> {
    if pointer.is_null() {
        return None;
    }
    let lens = unsafe { &*pointer };
    let maker = multilingual_string(lens.Maker);
    let model = multilingual_string(lens.Model);
    if maker.is_empty() && model.is_empty() {
        None
    } else {
        Some(LensfunLens {
            maker,
            model,
            ..LensfunLens::default()
        })
    }
}

pub(super) fn pointer_list<T>(pointer: *const *const T) -> Vec<*const T> {
    if pointer.is_null() {
        return Vec::new();
    }
    let mut result = Vec::new();
    let mut index = 0usize;
    loop {
        let value = unsafe { *pointer.add(index) };
        if value.is_null() {
            break;
        }
        result.push(value);
        index += 1;
    }
    result
}

/// The default string and every translation of a Lensfun multi-language
/// string, trimmed.
fn multilingual_variants(pointer: *mut c_char) -> Vec<String> {
    if pointer.is_null() {
        return Vec::new();
    }
    let mut variants = Vec::new();
    // SAFETY: a Lensfun multi-language string is its default string followed
    // by `language`, `translation` string pairs and ends with an empty string;
    // the walk stops there as `lf_mlstr_get` does, so it stays inside it.
    unsafe {
        let default = CStr::from_ptr(pointer);
        variants.push(default);
        let mut cursor = pointer.add(default.to_bytes_with_nul().len());
        while *cursor != 0 {
            let language = CStr::from_ptr(cursor);
            let translation = CStr::from_ptr(cursor.add(language.to_bytes_with_nul().len()));
            if translation.is_empty() {
                break;
            }
            variants.push(translation);
            cursor = translation
                .as_ptr()
                .add(translation.to_bytes_with_nul().len())
                .cast_mut();
        }
    }
    variants
        .into_iter()
        .map(|variant| variant.to_string_lossy().trim().to_owned())
        .collect()
}

fn multilingual_string(pointer: *mut c_char) -> String {
    if pointer.is_null() {
        return String::new();
    }
    let localized = unsafe { lf_mlstr_get(pointer) };
    if localized.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(localized) }
            .to_string_lossy()
            .trim()
            .to_owned()
    }
}

pub(super) fn positive(value: f32) -> Option<f32> {
    (value.is_finite() && value > 0.0).then_some(value)
}
