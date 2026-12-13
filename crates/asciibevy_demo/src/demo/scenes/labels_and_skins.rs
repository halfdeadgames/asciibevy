//! Labels and skins as a caller would use them: three alignments, a skin that Space switches for
//! every label at once, one label with its own skin, one label whose drawing the scene does itself,
//! and a row split into a label part and a control part with `labeled_row`.
//!
//! Mocks caller task U5 (a custom widget writer building on the library's pieces: the skin
//! pattern, `CustomDrawn`, and the labeled-row layout) and the label part of caller task U2 (a
//! settings screen whose labels all share one style).
//!
//! Where this differs from the dream code, and why:
//! - There is no compound here. A compound spawns its parts as sibling layers linked with
//!   `PartOf(compound)`; see the `PartOf` docs for the recipe.
//! - Space changes the app-wide `DefaultSkin<LabelSkin>` resource in place, and savestates keep
//!   that. A game would set it once at startup with `app.insert_default_skin(..)`.
//! - The scene's own label drawing runs in `CustomDrawSystems` on `Changed<NeedsRedraw>` only,
//!   which proves that nothing of the library clears a `CustomDrawn` layer in between.
//! - `FitToWindow` scales and centers the terminal, because the demo app owns the camera.

use asciibevy::save_state::SaveStateAppExt;
use asciibevy_ui::prelude::*;
use bevy::{input::common_conditions::input_just_pressed, prelude::*};

use crate::demo::{DemoScene, DemoScreen, DemoScreenContent};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::LabelsAndSkins);
const NAME: &str = "Labels and skins";
const TEXT_FONT: GridFont = GridFont::SAIKSISTT_8X16;
const TERMINAL_CELLS: UVec2 = UVec2::new(80, 24);
const INSTRUCTIONS: CellRectangle = CellRectangle::new(2, 2, 76, 1);
const INSTRUCTIONS_TEXT: &str = "Space: switch the skin of every label   Escape: back";
const DEFAULT_LABEL: CellRectangle = CellRectangle::new(2, 5, 40, 1);
const CENTERED_LABEL: CellRectangle = CellRectangle::new(2, 7, 40, 1);
const RIGHT_LABEL: CellRectangle = CellRectangle::new(2, 9, 40, 1);
const OWN_SKIN_LABEL: CellRectangle = CellRectangle::new(2, 11, 40, 1);
const DRAWN_BY_SCENE_LABEL: CellRectangle = CellRectangle::new(2, 13, 40, 1);
const LABELED_ROW: CellRectangle = CellRectangle::new(2, 16, 40, 1);
const CLIPPED_ROW: CellRectangle = CellRectangle::new(2, 18, 40, 1);
const CLIPPING_CAPTION: CellRectangle = CellRectangle::new(2, 19, 60, 1);
const OWN_SKIN_PAINT: CellPaint = CellPaint::new(Color::BLACK, Color::srgb(0.9, 0.7, 0.2));
const DRAWN_BY_SCENE_PAINT: CellPaint = CellPaint::new(Color::srgb(0.4, 1.0, 0.6), Color::BLACK);

/// Marks the label that the scene draws itself.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct DrawnByScene;

/// Registers the labels and skins scene.
pub fn register(app: &mut App) {
    app.register_saved_component::<DrawnByScene>()
        .add_systems(OnEnter(SCREEN), spawn_labels)
        .add_systems(
            Update,
            switch_default_skin
                .run_if(input_just_pressed(KeyCode::Space))
                .run_if(in_state(SCREEN)),
        )
        .add_systems(
            PostUpdate,
            draw_scene_label
                .in_set(CustomDrawSystems)
                .run_if(in_state(SCREEN)),
        );
}

fn spawn_labels(mut commands: Commands) {
    let row = labeled_row(LABELED_ROW, None);
    let clipped_row = labeled_row(CLIPPED_ROW, None);
    commands.spawn((
        Name::new(NAME),
        Terminal::new(TERMINAL_CELLS, TEXT_FONT),
        FitToWindow::new(TERMINAL_CELLS),
        DemoScreenContent,
        Saved,
        children![
            (GridLabel::new(INSTRUCTIONS_TEXT), Panel::new(INSTRUCTIONS)),
            (
                GridLabel::new("Default skin: [yellow]left[/] aligned"),
                Panel::new(DEFAULT_LABEL),
            ),
            (
                GridLabel::new("Centered by the label").with_alignment(TextAlignment::Center),
                Panel::new(CENTERED_LABEL),
            ),
            (
                GridLabel::new("Right aligned by the label").with_alignment(TextAlignment::Right),
                Panel::new(RIGHT_LABEL),
            ),
            (
                GridLabel::new("This label has its own skin"),
                LabelSkin::default()
                    .with_alignment(TextAlignment::Center)
                    .with_paint(WidgetLook::Normal, OWN_SKIN_PAINT),
                Panel::new(OWN_SKIN_LABEL),
            ),
            (
                GridLabel::new("Drawn by the scene, not the library"),
                CustomDrawn,
                DrawnByScene,
                Panel::new(DRAWN_BY_SCENE_LABEL),
            ),
            (GridLabel::new("Label part"), Panel::new(row.label)),
            (
                GridLabel::new("[green]Control part[/]"),
                Panel::new(row.control),
            ),
            (
                GridLabel::new("A long label is cut at its half"),
                Panel::new(clipped_row.label),
            ),
            (
                GridLabel::new("[green]Control part[/]"),
                Panel::new(clipped_row.control),
            ),
            (
                GridLabel::new("The row above clips its long label on purpose."),
                Panel::new(CLIPPING_CAPTION),
            ),
        ],
    ));
}

/// Flips every label without its own skin between left and right alignment.
fn switch_default_skin(mut skin: ResMut<DefaultSkin<LabelSkin>>) {
    let next = if skin.0.alignment() == TextAlignment::Left {
        TextAlignment::Right
    } else {
        TextAlignment::Left
    };
    skin.0 = LabelSkin::default().with_alignment(next);
}

/// The labels this scene draws itself, when the library says they need a redraw.
type SceneLabelsToRedraw = (With<DrawnByScene>, Changed<NeedsRedraw>);

/// The caller's own drawing of a `CustomDrawn` label: the same text, in capitals, in the scene's
/// colors. It runs in `CustomDrawSystems` and asks for `Changed<NeedsRedraw>`, so the library says
/// when the grid has cells and when the label, its panel, its look, or its skin changed.
fn draw_scene_label(mut labels: Query<(&GridLabel, GridWriter), SceneLabelsToRedraw>) {
    for (label, mut grid) in &mut labels {
        let area = CellRectangle::new(0, 0, grid.width(), 1);
        grid.write_row(area, 0, &label.text().to_uppercase(), DRAWN_BY_SCENE_PAINT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_labeled_row_fits_in_the_terminal() {
        let row = labeled_row(LABELED_ROW, None);
        assert_eq!(row.label.width + row.control.width, LABELED_ROW.width);
        assert!(LABELED_ROW.bottom() < TERMINAL_CELLS.y.cast_signed());
    }
}
