//! Grid text for automated tests: the `grid_text` driver check and the `game/grid_text` BRP
//! method. Built only with the `input_driver` feature.
//!
//! A drive script checks text with
//! `{"cmd":"expect","check":"grid_text","args":{"grid":"Test card","row":0,"column":0,"length":9},"equals":"Saiksistt"}`.
//! `column` defaults to 0 and `length` to the rest of the row. Grids are found by their `Name`.

use bevy::{
    prelude::*,
    remote::{BrpError, BrpResult, error_codes},
};
use bevy_input_driver::InputDriverAppExt as _;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::terminal::TerminalGrid;

/// Registers the grid text check and BRP method with the input driver.
pub struct DriveChecksPlugin;

impl Plugin for DriveChecksPlugin {
    fn build(&self, app: &mut App) {
        app.add_driver_check("grid_text", grid_text_check)
            .add_driver_remote_method("game/grid_text", grid_text_method);
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GridTextArguments {
    grid: String,
    row: u32,
    #[serde(default)]
    column: u32,
    length: Option<u32>,
}

fn grid_text_check(
    In(arguments): In<Value>,
    grids: Query<(&TerminalGrid, &Name)>,
) -> Result<Value, String> {
    let arguments: GridTextArguments = serde_json::from_value(arguments).map_err(|problem| {
        format!(
            "bad arguments ({problem}); expected {{\"grid\", \"row\", \"column\"?, \"length\"?}}"
        )
    })?;
    let grid = find_grid_by_name(&grids, &arguments.grid)?;
    let row = row_text(grid, arguments.row).ok_or_else(|| {
        format!(
            "row {} is outside grid \"{}\" (height {}) or the grid is inconsistent",
            arguments.row,
            arguments.grid,
            grid.height()
        )
    })?;
    let row_width = grid.width();
    let length = arguments
        .length
        .unwrap_or_else(|| row_width.saturating_sub(arguments.column));
    let end = arguments
        .column
        .checked_add(length)
        .filter(|end| *end <= row_width);
    let Some(end) = end else {
        return Err(format!(
            "column {} with length {length} goes past the row (width {row_width})",
            arguments.column
        ));
    };
    let text: String = row[arguments.column as usize..end as usize]
        .iter()
        .collect();
    Ok(Value::String(text))
}

fn find_grid_by_name<'grid>(
    grids: &'grid Query<(&TerminalGrid, &Name)>,
    wanted: &str,
) -> Result<&'grid TerminalGrid, String> {
    let mut matches = grids.iter().filter(|(_, name)| name.as_str() == wanted);
    match (matches.next(), matches.next()) {
        (Some((grid, _)), None) => Ok(grid),
        (found, _) => {
            let mut names: Vec<&str> = grids.iter().map(|(_, name)| name.as_str()).collect();
            names.sort_unstable();
            let count = if found.is_some() { "several" } else { "no" };
            Err(format!(
                "{count} grids named \"{wanted}\"; grids are: {}",
                names.join(", ")
            ))
        }
    }
}

/// The glyphs of one row, or `None` when the row is outside the grid or the cell count is wrong.
fn row_text(grid: &TerminalGrid, row: u32) -> Option<Vec<char>> {
    if !grid.is_consistent() || row >= grid.height() {
        return None;
    }
    let width = grid.width() as usize;
    let start = row as usize * width;
    let cells = grid.cells().get(start..start + width)?;
    Some(cells.iter().map(|cell| cell.glyph).collect())
}

/// Every grid as `{name, width, height, rows}`, with each row as one string.
fn grid_text_method(
    In(_parameters): In<Option<Value>>,
    grids: Query<(&TerminalGrid, Option<&Name>)>,
) -> BrpResult {
    grids
        .iter()
        .map(|(grid, name)| grid_as_json(grid, name.map(Name::as_str)))
        .collect::<Result<Vec<Value>, BrpError>>()
        .map(Value::Array)
}

fn grid_as_json(grid: &TerminalGrid, name: Option<&str>) -> Result<Value, BrpError> {
    let rows = (0..grid.height())
        .map(|row| row_text(grid, row).map(|glyphs| glyphs.into_iter().collect::<String>()))
        .collect::<Option<Vec<String>>>()
        .ok_or_else(|| BrpError {
            code: error_codes::INTERNAL_ERROR,
            message: format!(
                "grid {name:?} has {} cells, expected {} x {}",
                grid.cells().len(),
                grid.width(),
                grid.height()
            ),
            data: None,
        })?;
    Ok(json!({
        "name": name,
        "width": grid.width(),
        "height": grid.height(),
        "rows": rows,
    }))
}
