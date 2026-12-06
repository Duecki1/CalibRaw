//! The picker of the tools that select an area, shared by Remove and
//! Refine.

use crate::app::AreaTool;
use eframe::egui::Ui;

/// `tools` as a row of labelled icons across the width, `current`
/// selected. Returns the tool picked, if it is another.
pub(crate) fn area_tool_picker(
    ui: &mut Ui,
    tools: &[AreaTool],
    current: AreaTool,
) -> Option<AreaTool> {
    let mut picked = None;
    ui.columns(tools.len().max(1), |columns| {
        for (column, &tool) in columns.iter_mut().zip(tools) {
            let label = tool.label();
            if moduwu_design::rail_item(column, tool.icon(), Some(label), label, tool == current)
                .clicked()
                && tool != current
            {
                picked = Some(tool);
            }
        }
    });
    picked
}
