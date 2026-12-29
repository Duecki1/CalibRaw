//! `cargo xtask translations`: finds interface text that some language would
//! show in English.
//!
//! The catalogs in `crates/calibraw-ui/locales/` map the English text to its
//! translation, so a missing entry is silent in the app. The check fails when
//!
//! * the catalogs do not all translate the same texts, or a translation is
//!   blank or has other `{placeholders}` than its English text;
//! * a sentence is copied into a catalog instead of translated;
//! * a literal passed to `tr` or `tr_fmt` is in no catalog;
//! * a text `tr` reads by name is in no catalog. `tr(setting.label)`,
//!   `tr(kind.label())`, `tr(TITLE)` and `tr(phase)` make it look at every
//!   `label:` field, `fn label() -> &str`, `const TITLE` and `phase:` field of
//!   the UI, core and AI crates; [`TEXT_ARGUMENTS`] lists the constructors
//!   that take such a text by position;
//! * the UI crate gives a literal to a call that draws it without `tr`
//!   ([`DISPLAY_CALLS`], [`DESIGN_LIBRARY`]), also through `format!`, `if` or
//!   `match`;
//! * a sentence of the UI crate is in no catalog: [`SENTENCE_WORDS`] words or
//!   more that start with a capital, outside logs and error details
//!   ([`INTERNAL_CALLS`]).
//!
//! It reads names, not types, so it does not see
//!
//! * a short label that reaches the screen another way, such as through a
//!   local variable, an array or a function of the UI crate;
//! * a text that has a translation but is passed on without `tr`: tables of
//!   texts to look up later look the same;
//! * a sentence that starts with a placeholder or in lower case;
//! * errors of other crates and the Java code of the Android app.
//!
//! Text that stays English on purpose is listed with its reason in
//! `xtask/untranslated.json`; an entry that matches nothing any more fails the
//! check too.

use crate::loc::{module_categories, test_item_ranges, Category};
use crate::process::{display_relative, workspace_root};
use crate::rust_source::{is_word_at, RustSource};
use crate::ui_lint::function_bodies;
use crate::{Result, XtaskError};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::ops::Range;
use std::path::Path;

const CATALOGS: &str = "crates/calibraw-ui/locales";
const UNTRANSLATED: &str = "xtask/untranslated.json";
const UI_ROOTS: &[&str] = &[
    "crates/calibraw-ui/src/lib.rs",
    "crates/calibraw-ui/src/main.rs",
];
/// Crates whose names and labels the interface translates.
const NAME_ROOTS: &[&str] = &[
    "crates/calibraw-core/src/lib.rs",
    "crates/calibraw-ai/src/lib.rs",
];

const TRANSLATE_CALLS: &[&str] = &["tr", "tr_fmt"];

/// Constructors and the zero-based arguments the interface shows through
/// `tr`. The title of a `color_param!` and the tooltip of a `float_param!` are
/// not among them: nothing shows them, except a pattern seed's tooltip.
const TEXT_ARGUMENTS: &[(&str, &[usize])] = &[
    ("float_param!", &[1]),
    ("color_param!", &[1, 4]),
    ("details", &[0]),
    ("Setting::new", &[1, 2]),
    ("Setting::view", &[1, 2]),
    ("Setting::form", &[1, 2]),
    ("Setting::switch", &[1, 2]),
    ("Setting::copy", &[1, 2]),
];

/// egui calls that draw a text they are given.
const DISPLAY_CALLS: &[&str] = &[
    "label",
    "colored_label",
    "heading",
    "strong",
    "weak",
    "small",
    "monospace",
    "button",
    "checkbox",
    "selectable_label",
    "hyperlink_to",
    "title",
    "set_title",
    "hint_text",
    "on_hover_text",
    "on_disabled_hover_text",
    "RichText::new",
    "Label::new",
    "Button::new",
    "MenuItem::new",
];

/// The library whose controls draw every capitalised text they are given; the
/// ids they also take are lower case.
const DESIGN_LIBRARY: &str = "moduwu_design::";

/// Calls whose text is for logs, error details, comparisons, assertions or
/// widget ids.
const INTERNAL_CALLS: &[&str] = &[
    "trace!",
    "debug!",
    "info!",
    "warn!",
    "error!",
    "println!",
    "eprintln!",
    "record",
    "record_raw",
    "anyhow!",
    "bail!",
    "ensure!",
    "context",
    "with_context",
    "expect",
    "contains",
    "panic!",
    "unreachable!",
    "assert!",
    "assert_eq!",
    "assert_ne!",
    "debug_assert!",
    "debug_assert_eq!",
    "debug_assert_ne!",
    "id_salt",
    "Id::new",
];

type Catalog = BTreeMap<String, String>;

/// English in another style, so a text may read the same in it.
const ENGLISH_CATALOG: &str = "en-posh.json";
/// A text of this many words is a sentence or a title, not a name or a unit.
const SENTENCE_WORDS: usize = 3;

/// Texts that stay English, and why.
#[derive(Debug, Deserialize)]
struct Exception {
    reason: String,
    texts: Vec<String>,
}

struct SourceFile {
    path: String,
    source: RustSource,
    /// Byte ranges of test-only items.
    tests: Vec<Range<usize>>,
    /// Whether the file is in the UI crate, not in one that only names things.
    ui: bool,
}

/// The names `tr` reads texts by.
#[derive(Default)]
struct TextNames {
    functions: BTreeSet<String>,
    fields: BTreeSet<String>,
    constants: BTreeSet<String>,
}

/// A bracket around a literal, and the commas in it before the literal.
struct Bracket {
    kind: u8,
    /// What is called, for parentheses: `ui.label`, `RichText::new`, `format!`.
    callee: String,
    argument: usize,
    /// Whether it is the block of an `if`, `else`, `match` or match arm, whose
    /// value goes to the expression around it.
    branch: bool,
}

pub(crate) fn run() -> Result<()> {
    let root = workspace_root();
    let mut problems = Vec::new();

    let catalogs = read_catalogs(&root.join(CATALOGS))?;
    let translated = catalogs
        .values()
        .flat_map(|catalog| catalog.keys().map(String::as_str))
        .collect::<BTreeSet<_>>();
    check_catalogs(&catalogs, &translated, &mut problems);

    let exceptions: Vec<Exception> =
        serde_json::from_str(&fs::read_to_string(root.join(UNTRANSLATED))?)
            .map_err(|error| XtaskError::new(format!("{UNTRANSLATED}: {error}")))?;
    let mut unused = BTreeSet::new();
    for exception in &exceptions {
        if exception.reason.trim().is_empty() {
            problems.push(format!(
                "{UNTRANSLATED}: {:?} has no reason",
                exception.texts
            ));
        }
        unused.extend(exception.texts.iter().map(String::as_str));
    }
    let excepted = unused.clone();

    for (name, text) in copied_sentences(&catalogs) {
        if excepted.contains(text) {
            unused.remove(text);
        } else {
            problems.push(format!(
                "{CATALOGS}/{name}: {text:?} is not translated but copied"
            ));
        }
    }

    let files = source_files(&root)?;
    let mut names = TextNames::default();
    for file in files.iter().filter(|file| file.ui) {
        collect_text_names(&file.source, &mut names);
    }
    for file in &files {
        for (offset, text, advice) in untranslated(file, &names, &translated) {
            if excepted.contains(text.as_str()) {
                unused.remove(text.as_str());
                continue;
            }
            let line = file.source.line_of(offset) + 1;
            problems.push(format!("{}:{line}: {text:?} {advice}", file.path));
        }
    }
    for text in unused {
        problems.push(format!(
            "{UNTRANSLATED}: {text:?} is no longer untranslated interface text; remove it"
        ));
    }

    if problems.is_empty() {
        println!(
            "ok    translations: {} texts in {} catalogs, {} stay English ({UNTRANSLATED})",
            translated.len(),
            catalogs.len(),
            excepted.len()
        );
        Ok(())
    } else {
        for problem in &problems {
            println!("FAIL  {problem}");
        }
        Err(XtaskError::new(format!(
            "translations found {} problem(s)",
            problems.len()
        )))
    }
}

/// The catalogs by file name.
fn read_catalogs(directory: &Path) -> Result<BTreeMap<String, Catalog>> {
    let mut catalogs = BTreeMap::new();
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.extension() != Some("json".as_ref()) {
            continue;
        }
        let name = display_relative(directory, &path);
        let failed = |error: XtaskError| XtaskError::new(format!("{CATALOGS}/{name}: {error}"));
        let json = fs::read_to_string(&path).map_err(|error| failed(error.into()))?;
        let catalog = serde_json::from_str(&json).map_err(|error| failed(error.into()))?;
        catalogs.insert(name, catalog);
    }
    Ok(catalogs)
}

fn check_catalogs(
    catalogs: &BTreeMap<String, Catalog>,
    translated: &BTreeSet<&str>,
    problems: &mut Vec<String>,
) {
    for (name, catalog) in catalogs {
        for text in translated {
            match catalog.get(*text) {
                None => problems.push(format!("{CATALOGS}/{name}: {text:?} has no translation")),
                Some(translation) if translation.trim().is_empty() => {
                    problems.push(format!("{CATALOGS}/{name}: {text:?} is blank"));
                }
                Some(translation) if placeholders(translation) != placeholders(text) => {
                    problems.push(format!(
                        "{CATALOGS}/{name}: {text:?} and {translation:?} have different \
                         placeholders"
                    ));
                }
                Some(_) => {}
            }
        }
    }
}

/// The catalog and text of every sentence whose translation is its English text.
fn copied_sentences(
    catalogs: &BTreeMap<String, Catalog>,
) -> impl Iterator<Item = (&str, &str)> + '_ {
    catalogs
        .iter()
        .filter(|(name, _)| *name != ENGLISH_CATALOG)
        .flat_map(|(name, catalog)| {
            catalog
                .iter()
                .filter(|(text, translation)| {
                    text == translation && word_count(text) >= SENTENCE_WORDS
                })
                .map(|(text, _)| (name.as_str(), text.as_str()))
        })
}

/// The distinct `{name}`s of a text; a translation may repeat one.
fn placeholders(text: &str) -> BTreeSet<&str> {
    text.split('{')
        .skip(1)
        .filter_map(|rest| rest.split_once('}'))
        .map(|(name, _)| name)
        .collect()
}

fn source_files(root: &Path) -> Result<Vec<SourceFile>> {
    let mut files = Vec::new();
    for (roots, ui) in [(UI_ROOTS, true), (NAME_ROOTS, false)] {
        let targets = roots
            .iter()
            .map(|path| (Category::Production, root.join(path)))
            .collect::<Vec<_>>();
        for (path, category) in module_categories(&targets) {
            if category != Category::Production {
                continue;
            }
            let source = RustSource::new(fs::read_to_string(&path)?);
            files.push(SourceFile {
                path: display_relative(root, &path),
                tests: test_item_ranges(&source),
                source,
                ui,
            });
        }
    }
    Ok(files)
}

/// Adds the function, field or constant each `tr(..)` without a literal reads
/// its text from.
fn collect_text_names(source: &RustSource, names: &mut TextNames) {
    let structural = source.structural();
    let bytes = structural.as_bytes();
    for call in TRANSLATE_CALLS {
        for (offset, _) in structural.match_indices(call) {
            let open = offset + call.len();
            if !is_word_at(bytes, offset, call.len())
                || bytes.get(open) != Some(&b'(')
                || structural[..offset].ends_with("fn ")
            {
                continue;
            }
            let text = first_argument(structural, open);
            if text.contains('"') {
                continue;
            }
            if let Some(call) = text.strip_suffix(')') {
                let name = last_segment(callee(call, matching_open(call)));
                names.functions.insert(name.to_owned());
            } else if text.contains('.') {
                names.fields.insert(last_segment(text).to_owned());
            } else if last_segment(text).starts_with(|c: char| c.is_ascii_uppercase()) {
                names.constants.insert(last_segment(text).to_owned());
            } else if last_segment(text) != "name" {
                // A variable, which a pattern may have bound from the field of
                // its name. A `name` field holds what a model, font or file is
                // called, in every language.
                names.fields.insert(last_segment(text).to_owned());
            }
        }
    }
}

/// The interface texts of `file` that no catalog has or that are drawn without
/// a lookup: their offset, the text and what to do.
fn untranslated(
    file: &SourceFile,
    names: &TextNames,
    translated: &BTreeSet<&str>,
) -> Vec<(usize, String, &'static str)> {
    const ADD: &str = "is in no catalog; add its translation to every locale";
    const WRAP: &str = "is shown without a translation; pass it through `i18n::tr`";
    const SENTENCE: &str = "reads as interface text but is in no catalog; pass it through \
                            `i18n::tr` and add its translation to every locale";

    let structural = file.source.structural();
    let named_bodies = function_bodies(&file.source)
        .into_iter()
        .filter(|(name, body)| {
            names.functions.contains(name) && returns_str(&structural[..body.start])
        })
        .map(|(_, body)| body)
        .collect::<Vec<_>>();

    let mut found = Vec::new();
    for (offset, text, brackets) in literals_in_brackets(&file.source) {
        if file.tests.iter().any(|range| range.contains(&offset))
            || is_pattern(&structural[offset..])
        {
            continue;
        }
        let known = translated.contains(text.as_str());
        let looked_up = file.ui
            && brackets
                .iter()
                .any(|bracket| bracket.argument == 0 && bracket.calls_any(TRANSLATE_CALLS));
        if looked_up {
            if !known {
                found.push((offset, text, ADD));
            }
            continue;
        }
        // The calls that get the literal: those of its expression, out through
        // the branches that choose between texts, not through closures.
        let calls = brackets
            .iter()
            .take_while(|bracket| bracket.kind != b'{' || bracket.branch)
            .filter(|bracket| bracket.kind != b'{')
            .collect::<Vec<_>>();
        let drawn = file.ui
            && calls
                .iter()
                .find(|bracket| !bracket.calls("format!"))
                .is_some_and(|bracket| bracket.draws(&text));
        if drawn {
            found.push((offset, text, WRAP));
            continue;
        }
        if known || !starts_with_capital(&text) {
            continue;
        }
        let named = named_bodies.iter().any(|body| body.contains(&offset))
            || names.names_literal(&structural[..offset])
            || calls.first().is_some_and(|bracket| {
                TEXT_ARGUMENTS.iter().any(|(call, arguments)| {
                    bracket.calls(call) && arguments.contains(&bracket.argument)
                })
            });
        if named {
            found.push((offset, text, ADD));
        } else if file.ui
            && word_count(&text) >= SENTENCE_WORDS
            && !brackets
                .iter()
                .any(|bracket| bracket.calls_any(INTERNAL_CALLS))
        {
            found.push((offset, text, SENTENCE));
        }
    }
    found
}

impl TextNames {
    /// Whether the literal after `before` is the value of a field or constant
    /// `tr` reads: `label: "..."`, `label: Some("..."`, `const TITLE: &str =
    /// "..."`.
    fn names_literal(&self, before: &str) -> bool {
        let before = before.trim_end();
        if let Some(declaration) = before.strip_suffix('=') {
            return ["const ", "static "].iter().any(|keyword| {
                declaration
                    .rsplit_once(keyword)
                    .and_then(|(_, rest)| rest.split_once(':'))
                    .is_some_and(|(name, kind)| {
                        !kind.contains(';') && self.constants.contains(name.trim())
                    })
            });
        }
        let before = before.strip_suffix("Some(").unwrap_or(before).trim_end();
        before
            .strip_suffix(':')
            .is_some_and(|field| self.fields.contains(last_segment(field)))
    }
}

impl Bracket {
    /// Whether the bracket calls `name`, whatever path or receiver precedes it.
    fn calls(&self, name: &str) -> bool {
        self.callee
            .strip_suffix(name)
            .is_some_and(|path| path.is_empty() || path.ends_with(['.', ':']))
    }

    fn calls_any(&self, names: &[&str]) -> bool {
        names.iter().any(|name| self.calls(name))
    }

    /// Whether the call shows `text`, unless it is only symbols, units or a
    /// link.
    fn draws(&self, text: &str) -> bool {
        let shown = self.calls_any(DISPLAY_CALLS)
            || (self.callee.contains(DESIGN_LIBRARY) && starts_with_capital(text));
        shown && has_word(text) && !text.contains("://")
    }
}

/// Every string literal with the brackets around it, innermost first.
fn literals_in_brackets(source: &RustSource) -> Vec<(usize, String, Vec<Bracket>)> {
    let structural = source.structural();
    let bytes = structural.as_bytes();
    // The offset of each open bracket and the commas in it so far.
    let mut open: Vec<(usize, usize)> = Vec::new();
    let mut cursor = 0;
    let mut literals = Vec::new();
    for (offset, text) in source.string_literals() {
        for (index, byte) in bytes.iter().enumerate().take(offset).skip(cursor) {
            match byte {
                b'(' | b'[' | b'{' => open.push((index, 0)),
                b')' | b']' | b'}' => {
                    open.pop();
                }
                b',' => {
                    if let Some((_, commas)) = open.last_mut() {
                        *commas += 1;
                    }
                }
                _ => {}
            }
        }
        cursor = offset;
        let brackets = open
            .iter()
            .rev()
            .map(|&(start, argument)| Bracket {
                kind: bytes[start],
                callee: match bytes[start] {
                    b'(' => callee(structural, start).to_owned(),
                    _ => String::new(),
                },
                argument,
                branch: bytes[start] == b'{' && is_branch(&structural[..start]),
            })
            .collect();
        literals.push((offset, text, brackets));
    }
    literals
}

/// The path, method or macro called by the parenthesis at `open`.
fn callee(structural: &str, open: usize) -> &str {
    let before = structural[..open].trim_end();
    let start = before
        .rfind(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '.' | '!')))
        .map_or(0, |index| index + 1);
    &before[start..]
}

/// Whether the block after `before` belongs to an `if`, `else`, `match` or
/// match arm, not to a closure, function or other item.
fn is_branch(before: &str) -> bool {
    let start = before.rfind(['{', '}', ';']).map_or(0, |index| index + 1);
    // `||` in a condition is not the start of a closure.
    let header = before[start..].replace("||", "").trim().to_owned();
    header.ends_with("=>")
        || (!header.contains('|')
            && header
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .any(|word| matches!(word, "if" | "else" | "match")))
}

/// Whether the literal that starts `rest` is a pattern of a match arm.
fn is_pattern(rest: &str) -> bool {
    rest[1..]
        .split_once('"')
        .map(|(_, after)| after.trim_start_matches('#').trim_start())
        .is_some_and(|after| {
            after.starts_with("=>") || (after.starts_with('|') && !after.starts_with("||"))
        })
}

/// The text after the last `.`, `::` or other separator of an expression.
fn last_segment(expression: &str) -> &str {
    let expression = expression.trim_end();
    let start = expression
        .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .map_or(0, |index| index + 1);
    &expression[start..]
}

/// The first argument of the call whose parenthesis is at `open`.
fn first_argument(structural: &str, open: usize) -> &str {
    let mut depth = 0usize;
    for (index, byte) in structural.bytes().enumerate().skip(open + 1) {
        match byte {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b',' if depth == 0 => return structural[open + 1..index].trim(),
            b')' | b']' | b'}' => depth -= 1,
            _ => {}
        }
    }
    ""
}

/// Where the parenthesis opens that would close right after `call`.
fn matching_open(call: &str) -> usize {
    let mut depth = 0usize;
    for (index, byte) in call.bytes().enumerate().rev() {
        match byte {
            b')' => depth += 1,
            b'(' if depth == 0 => return index,
            b'(' => depth -= 1,
            _ => {}
        }
    }
    0
}

/// Whether the function whose signature ends `before_body` returns a `str`.
fn returns_str(before_body: &str) -> bool {
    before_body
        .rsplit_once("fn ")
        .and_then(|(_, signature)| signature.rsplit_once("->"))
        .is_some_and(|(_, returned)| returned.contains("str"))
}

/// Interface text starts with a capital; ids, error details and units do not.
fn starts_with_capital(text: &str) -> bool {
    text.trim_start().starts_with(char::is_uppercase)
}

/// How many words a text has besides its placeholders.
fn word_count(text: &str) -> usize {
    without_placeholders(text)
        .split_whitespace()
        .filter(|word| word.contains(char::is_alphabetic))
        .count()
}

/// Whether a text has a word besides its placeholders. A single letter is a
/// unit or a key.
fn has_word(text: &str) -> bool {
    without_placeholders(text)
        .split(|c: char| !c.is_alphabetic())
        .any(|word| word.chars().count() > 1)
}

fn without_placeholders(text: &str) -> String {
    let mut depth = 0usize;
    text.chars()
        .filter(|character| {
            match character {
                '{' => depth += 1,
                '}' => depth = depth.saturating_sub(1),
                _ => return depth == 0,
            }
            false
        })
        .collect()
}
