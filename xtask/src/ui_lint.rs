//! `cargo xtask ui-lint`: finds UI code that bypasses an established shared
//! control or re-exports shared primitives.
//!
//! Only production modules of the UI package are scanned; comments, string
//! contents and test-only items are ignored. Each finding is identified by its
//! rule, the function containing it and its normalized source line, never by
//! file or line number: moving code keeps its approval, while replacing one
//! violation with another needs a new one.
//!
//! Approved findings live in `xtask/ui-lint-baseline.json`, each with a
//! reason. An approval that no longer matches anything fails the check too, so
//! the baseline shrinks as areas migrate. `--suggest` prints entries for the
//! current unapproved findings; their reasons must be written before they pass.

use crate::loc::{module_categories, test_item_ranges, Category};
use crate::process::{display_relative, workspace_root};
use crate::rust_source::{is_word_at, RustSource};
use crate::{Result, XtaskError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::ops::Range;
use std::path::Path;

const PACKAGE_ROOTS: &[&str] = &[
    "crates/calibraw-ui/src/lib.rs",
    "crates/calibraw-ui/src/main.rs",
];
const BASELINE: &str = "xtask/ui-lint-baseline.json";
const UNWRITTEN_REASON: &str = "TODO: explain why this cannot use the shared control";

struct Rule {
    id: &'static str,
    /// Code (not comments or strings) that triggers the rule, matched at
    /// identifier boundaries.
    patterns: &'static [&'static str],
    advice: &'static str,
    /// Restrict a rule to these enclosing functions when it is context-specific.
    functions: &'static [&'static str],
}

const RULES: &[Rule] = &[
    Rule {
        id: "number-field",
        functions: &[],
        patterns: &["DragValue"],
        advice: "use moduwu_design::NumberField",
    },
    Rule {
        id: "slider",
        functions: &[],
        patterns: &["egui::Slider"],
        advice: "use moduwu_design::Slider, or AdjustmentSlider for parameter specifications",
    },
    Rule {
        id: "combo-box",
        functions: &[],
        patterns: &["ComboBox"],
        advice: "use moduwu_design::combo_box or form_combo",
    },
    Rule {
        id: "text-field",
        functions: &[],
        patterns: &["TextEdit::singleline"],
        advice: "use moduwu_design::singleline_text_edit or dialog_text_field",
    },
    Rule {
        id: "dialog-window",
        functions: &[],
        patterns: &["Window::new"],
        advice: "use moduwu_design::dialog_window",
    },
    Rule {
        id: "menu",
        functions: &[],
        patterns: &[
            "menu_button",
            "Popup::menu",
            "Popup::context_menu",
            "MenuButton",
            "SubMenuButton",
        ],
        advice: "use moduwu_design::context_menu, dropdown_menu or submenu, which become \
                 bottom sheets on touch layouts",
    },
    Rule {
        id: "disclosure",
        functions: &[],
        patterns: &["CollapsingHeader"],
        advice: "use moduwu_design::disclosure, or section_header_row for a section, \
                 so every disclosure shows the section chevron",
    },
    Rule {
        id: "panel-section",
        functions: &[],
        patterns: &["content_card"],
        advice: "group panel controls with moduwu_design::flat_section or titled_section; \
                 cards are for selectable items and dialogs",
    },
    Rule {
        id: "add-row",
        functions: &[
            "add_effect_button",
            "new_mask",
            "add_component",
            "show_new_preset",
        ],
        patterns: &[
            "full_width_button",
            "Button::new",
            "ui.button",
            "secondary_button",
        ],
        advice: "use moduwu_design::dashed_button_with_height for a full-width add row",
    },
    Rule {
        id: "button",
        functions: &[],
        patterns: &["egui::Button", "ui.button", "ui.small_button"],
        advice: "use moduwu_design's buttons; egui's own are outlined and look unlike them",
    },
    Rule {
        id: "moduwu-reexport",
        functions: &[],
        patterns: &[
            "pub use moduwu_design",
            "pub(crate) use moduwu_design",
            "pub(super) use moduwu_design",
        ],
        advice: "import shared primitives from moduwu_design directly",
    },
];

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct Key {
    rule: String,
    /// The innermost enclosing function, or `<module>`.
    function: String,
    /// The finding's source line with whitespace collapsed.
    code: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct Approval {
    #[serde(flatten)]
    key: Key,
    reason: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Baseline {
    approved: Vec<Approval>,
}

#[derive(Debug)]
struct Finding {
    key: Key,
    file: String,
    line: usize,
}

#[derive(Debug, Default)]
struct Report {
    unapproved: Vec<Finding>,
    stale: Vec<Key>,
    unexplained: Vec<Key>,
    approved: usize,
}

pub(crate) fn run(args: Vec<OsString>) -> Result<()> {
    let suggest = match args.as_slice() {
        [] => false,
        [flag] if flag == "--suggest" => true,
        _ => return Err(XtaskError::usage("usage: cargo xtask ui-lint [--suggest]")),
    };
    let root = workspace_root();
    let baseline_path = root.join(BASELINE);
    let baseline: Baseline = serde_json::from_str(&fs::read_to_string(&baseline_path)?)
        .map_err(|error| XtaskError::new(format!("{BASELINE}: {error}")))?;
    let findings = scan(&root)?;
    let report = check(findings, &baseline);

    for finding in &report.unapproved {
        let advice = RULES
            .iter()
            .find(|rule| rule.id == finding.key.rule)
            .map_or("", |rule| rule.advice);
        println!(
            "FAIL  {}:{} [{}] {}\n      {advice}",
            finding.file, finding.line, finding.key.rule, finding.key.code
        );
    }
    for key in &report.stale {
        println!(
            "STALE [{}] in {}: `{}` no longer occurs; remove it from {BASELINE}",
            key.rule, key.function, key.code
        );
    }
    for key in &report.unexplained {
        println!(
            "FAIL  [{}] in {}: `{}` is approved without a reason",
            key.rule, key.function, key.code
        );
    }
    if suggest && !report.unapproved.is_empty() {
        let suggestions = Baseline {
            approved: report
                .unapproved
                .iter()
                .map(|finding| Approval {
                    key: finding.key.clone(),
                    reason: UNWRITTEN_REASON.to_owned(),
                })
                .collect(),
        };
        println!("{}", serde_json::to_string_pretty(&suggestions)?);
    }

    let failures = report.unapproved.len() + report.stale.len() + report.unexplained.len();
    if failures == 0 {
        println!(
            "ok    ui-lint: no unapproved findings ({} approved in {BASELINE})",
            report.approved
        );
        Ok(())
    } else {
        Err(XtaskError::new(format!(
            "ui-lint found {failures} problem(s)"
        )))
    }
}

fn scan(root: &Path) -> Result<Vec<Finding>> {
    let targets = PACKAGE_ROOTS
        .iter()
        .map(|path| (Category::Production, root.join(path)))
        .collect::<Vec<_>>();
    let mut findings = Vec::new();
    for (file, category) in module_categories(&targets) {
        if category != Category::Production {
            continue;
        }
        let source = RustSource::new(fs::read_to_string(&file)?);
        let relative = display_relative(root, &file);
        findings.extend(scan_source(&source).into_iter().map(|(line, key)| Finding {
            key,
            file: relative.clone(),
            line,
        }));
    }
    findings.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
    Ok(findings)
}

/// `(1-based line, key)` of every finding outside test-only items.
fn scan_source(source: &RustSource) -> Vec<(usize, Key)> {
    let structural = source.structural();
    let bytes = structural.as_bytes();
    let tests = test_item_ranges(source);
    let functions = function_bodies(source);
    let mut findings = BTreeMap::new();
    for rule in RULES {
        for pattern in rule.patterns {
            for (offset, _) in structural.match_indices(pattern) {
                if !is_word_at(bytes, offset, pattern.len())
                    || tests.iter().any(|range| range.contains(&offset))
                {
                    continue;
                }
                let line = source.line_of(offset);
                let function = functions
                    .iter()
                    .filter(|(_, body)| body.contains(&offset))
                    .max_by_key(|(_, body)| body.start)
                    .map_or("<module>", |(name, _)| name.as_str());
                if !rule.functions.is_empty() && !rule.functions.contains(&function) {
                    continue;
                }
                let code = source.text()[source.line_range(line)]
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                // One finding per rule and line, however often it matches.
                findings.entry((line, rule.id)).or_insert(Key {
                    rule: rule.id.to_owned(),
                    function: function.to_owned(),
                    code,
                });
            }
        }
    }
    findings
        .into_iter()
        .map(|((line, _), key)| (line + 1, key))
        .collect()
}

/// Every `fn` with a body: its name and the byte range of the body.
pub(crate) fn function_bodies(source: &RustSource) -> Vec<(String, Range<usize>)> {
    let structural = source.structural();
    let bytes = structural.as_bytes();
    let mut functions = Vec::new();
    for (offset, _) in structural.match_indices("fn") {
        if !is_word_at(bytes, offset, 2) {
            continue;
        }
        let name_start = offset
            + 2
            + bytes[offset + 2..]
                .iter()
                .take_while(|byte| byte.is_ascii_whitespace())
                .count();
        let name_end = name_start
            + bytes[name_start..]
                .iter()
                .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'_')
                .count();
        if name_end == name_start {
            continue; // `fn(..)` pointer types and `Fn` bounds.
        }
        // The body opens at the first `{` outside parentheses, angle brackets
        // and brackets; a `;` there first means a declaration without a body.
        let mut depth = 0isize;
        let mut open = None;
        for (index, byte) in bytes.iter().enumerate().skip(name_end) {
            match byte {
                b'(' | b'[' | b'<' => depth += 1,
                b')' | b']' => depth -= 1,
                b'>' if index > 0 && bytes[index - 1] != b'-' => depth -= 1,
                b'{' if depth == 0 => {
                    open = Some(index);
                    break;
                }
                b';' if depth == 0 => break,
                _ => {}
            }
        }
        if let Some(open) = open {
            if let Some(close) = source.matching_close(open) {
                functions.push((structural[name_start..name_end].to_owned(), open..close));
            }
        }
    }
    functions
}

fn check(findings: Vec<Finding>, baseline: &Baseline) -> Report {
    let mut remaining: BTreeMap<&Key, usize> = BTreeMap::new();
    let mut report = Report::default();
    for approval in &baseline.approved {
        *remaining.entry(&approval.key).or_default() += 1;
        let reason = approval.reason.trim();
        if reason.is_empty() || reason == UNWRITTEN_REASON {
            report.unexplained.push(approval.key.clone());
        }
    }
    for finding in findings {
        match remaining.get_mut(&finding.key) {
            Some(count) if *count > 0 => {
                *count -= 1;
                report.approved += 1;
            }
            _ => report.unapproved.push(finding),
        }
    }
    report.stale = remaining
        .into_iter()
        .flat_map(|(key, count)| std::iter::repeat_n(key.clone(), count))
        .collect();
    report
}
