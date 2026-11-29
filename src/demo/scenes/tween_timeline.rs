//! Tweens and timelines: a glyph that eases across a row, a color that fades in Oklab, a staggered
//! row of ramps, and a child timeline that fills a bar. One looping clock drives all of them.
//!
//! Space pauses, Left and Right seek by half a second (backward too), and R restarts. Only the
//! clock and the pause flag are saved; the timeline is rebuilt when the clock entity appears, so a
//! savestate load seeks it to the saved time. Words go on the text layer, which has twice as many
//! columns as the art layer under it.

use std::fmt;

use bevy::{
    ecs::{lifecycle::Add, reflect::ReflectComponent},
    input::common_conditions::input_just_pressed,
    prelude::*,
};
use bevy_save_state::{SaveStateAppExt, Saved};

use crate::{
    demo::{
        DRAWING_FONT, DemoError, DemoScene, DemoScreen, DemoScreenContent, OverlayFont, TextLayer,
        spawn_grid_pair,
    },
    terminal::{
        Cell, CellRectangle, ColorTrack, DrawTarget, GlyphFonts, GridCanvas, GridWriter,
        StaggeredTrack, TextLine, TextStyle, Timeline, Tween, TweenClock, TweenError,
        TweenSequence,
    },
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::TweenTimeline);
const NAME: &str = "Tween timeline";
const TEXT_NAME: &str = "Tween timeline text";
const ART_COLUMNS: u32 = 40;
const ROWS: u32 = 16;
const ART_BACKGROUND: Color = Color::srgb(0.07, 0.07, 0.12);
const ART_FILL: Cell = Cell::new(' ', Color::WHITE, ART_BACKGROUND);
const STYLE: TextStyle = TextStyle::new(Color::WHITE, Color::BLACK);
const LINE_COLUMN: i32 = 1;
const LINE_WIDTH: u32 = 78;

const GLYPH_ROW: i32 = 3;
const FADE_ROW: i32 = 6;
const STAGGER_ROW: i32 = 9;
const PULSE_ROW: i32 = 12;
const STATUS_TEXT_ROW: i32 = 0;
const GLYPH_TEXT_ROW: i32 = 2;
const FADE_TEXT_ROW: i32 = 5;
const STAGGER_TEXT_ROW: i32 = 8;
const PULSE_TEXT_ROW: i32 = 11;
const WRITES_TEXT_ROW: i32 = 13;
const HELP_TEXT_ROW: i32 = 14;

const LOOP_SECONDS: f32 = 8.0;
const MAXIMUM_DELTA_SECONDS: f32 = 0.1;
const SEEK_STEP_SECONDS: f32 = 0.5;

const GLYPH: char = '@';
const GLYPH_TRACK: char = '.';
const GLYPH_FROM: f32 = 2.0;
const GLYPH_TO: f32 = 36.0;
const GLYPH_SECONDS: f32 = 4.0;
const GLYPH_COLOR: Color = Color::srgb(1.0, 0.85, 0.3);

const FADE_START_SECONDS: f32 = 0.5;
const FADE_SECONDS: f32 = 3.0;
const FADE_FROM: Color = Color::srgb(0.1, 0.2, 0.9);
const FADE_TO: Color = Color::srgb(1.0, 0.85, 0.1);
const FADE_FIRST_COLUMN: i32 = 2;
const FADE_CELLS: i32 = 36;

const STAGGER_COUNT: usize = 12;
const STAGGER_START_SECONDS: f32 = 0.5;
const STAGGER_SECONDS: f32 = 1.0;
const STAGGER_STEP_SECONDS: f32 = 0.1;
const STAGGER_FIRST_COLUMN: i32 = 2;
const RAMP: [char; 10] = [' ', '.', ':', '-', '=', '+', '*', '#', '%', '@'];

const PULSE_START_SECONDS: f32 = 1.0;
const PULSE_RISE_SECONDS: f32 = 2.0;
const PULSE_HOLD_SECONDS: f32 = 1.0;
const PULSE_FALL_SECONDS: f32 = 1.0;
const PULSE_FIRST_COLUMN: i32 = 2;
const PULSE_CELLS: i32 = 20;
const PULSE_FILLED: char = '=';
const PULSE_COLOR: Color = Color::srgb(0.4, 0.9, 0.5);

const HELP_TEXT: &str = "Space pauses, Left and Right seek 0.5 s, R restarts";

/// What went wrong while drawing the scene.
#[derive(Debug)]
enum TweenSceneError {
    GridMissing(&'static str),
}

impl fmt::Display for TweenSceneError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GridMissing(name) => write!(formatter, "the {name} grid is not spawned"),
        }
    }
}

impl std::error::Error for TweenSceneError {}

/// Whether the clock stands still. Saved with the clock, so a load restores both.
#[derive(Component, Reflect, Default, Debug, PartialEq)]
#[reflect(Component, Default)]
struct TweenPlayback {
    paused: bool,
}

/// The values the timeline writes and the scene draws. Derived from the clock, so not saved.
#[derive(Default)]
struct AnimatedValues {
    glyph_x: f32,
    fade: Color,
    /// One slot per staggered item, so the staggered closure can index it with its item index.
    stagger: [f32; STAGGER_COUNT],
    pulse: f32,
    writes: u32,
}

/// The timeline and the values it writes. Rebuilt whenever a clock appears, which covers both
/// entering the scene and loading a savestate.
#[derive(Resource)]
struct TweenAnimation {
    timeline: Timeline<AnimatedValues>,
    values: AnimatedValues,
}

impl TweenAnimation {
    fn build() -> Result<Self, TweenError> {
        let mut timeline = Timeline::new();
        bind_glyph(&mut timeline)?;
        bind_fade(&mut timeline)?;
        bind_stagger(&mut timeline)?;
        add_pulse(&mut timeline)?;
        Ok(Self {
            timeline,
            values: AnimatedValues::default(),
        })
    }
}

fn bind_glyph(timeline: &mut Timeline<AnimatedValues>) -> Result<(), TweenError> {
    let track = Tween::new(
        0.0,
        GLYPH_SECONDS,
        GLYPH_FROM,
        GLYPH_TO,
        EaseFunction::CubicInOut,
    )?;
    timeline.bind_number(track, |values, value| {
        values.glyph_x = value;
        values.writes += 1;
    });
    Ok(())
}

fn bind_fade(timeline: &mut Timeline<AnimatedValues>) -> Result<(), TweenError> {
    let amount = Tween::new(
        FADE_START_SECONDS,
        FADE_SECONDS,
        0.0,
        1.0,
        EaseFunction::SineInOut,
    )?;
    timeline.bind_color(
        ColorTrack::new(amount, FADE_FROM, FADE_TO),
        |values, color| {
            values.fade = color;
            values.writes += 1;
        },
    );
    Ok(())
}

fn bind_stagger(timeline: &mut Timeline<AnimatedValues>) -> Result<(), TweenError> {
    let rise = Tween::linear(STAGGER_START_SECONDS, STAGGER_SECONDS, 0.0, 1.0)?;
    let track = StaggeredTrack::new(rise, STAGGER_STEP_SECONDS)?;
    timeline.bind_staggered(track, STAGGER_COUNT, |values, index, value| {
        values.stagger[index] = value;
        values.writes += 1;
    })
}

/// The child runs on its own local time, which starts when the parent reaches
/// `PULSE_START_SECONDS`: a rise, a hold, and a fall joined in one sequence.
fn add_pulse(timeline: &mut Timeline<AnimatedValues>) -> Result<(), TweenError> {
    let envelope = TweenSequence::starting_at(0.0, 0.0)
        .to(1.0, PULSE_RISE_SECONDS)
        .hold(PULSE_HOLD_SECONDS)
        .to(0.0, PULSE_FALL_SECONDS)
        .build()?;
    let mut child: Timeline<AnimatedValues> = Timeline::new();
    child.bind_number(envelope, |values, value| {
        values.pulse = value;
        values.writes += 1;
    });
    timeline.add_child(child, PULSE_START_SECONDS)
}

fn remove_animation(mut commands: Commands) {
    commands.remove_resource::<TweenAnimation>();
}

/// Registers the tween timeline scene.
pub fn register(app: &mut App) {
    app.register_saved_component::<TweenClock>()
        .register_saved_component::<TweenPlayback>()
        .add_observer(rebuild_animation)
        .add_systems(OnEnter(SCREEN), start_animation)
        .add_systems(OnExit(SCREEN), remove_animation)
        .add_systems(FixedUpdate, advance_clock.run_if(in_state(SCREEN)))
        .add_systems(
            Update,
            (
                toggle_pause.run_if(input_just_pressed(KeyCode::Space)),
                restart.run_if(input_just_pressed(KeyCode::KeyR)),
                seek_backward.run_if(input_just_pressed(KeyCode::ArrowLeft)),
                seek_forward.run_if(input_just_pressed(KeyCode::ArrowRight)),
                apply_timeline,
                draw_art_grid,
                draw_text_grid,
            )
                .chain()
                .run_if(in_state(SCREEN)),
        );
}

fn start_animation(mut commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    let overlay_font = OverlayFont::resolve(&fonts, &DRAWING_FONT)?;
    let text = TextLayer::new(&overlay_font, ART_COLUMNS, ROWS);
    let art = GridCanvas::new(ART_COLUMNS, ROWS, ART_FILL);
    commands.spawn((
        Name::new("Tween clock"),
        TweenClock::looping(LOOP_SECONDS, MAXIMUM_DELTA_SECONDS)?,
        TweenPlayback::default(),
        DemoScreenContent,
        Saved,
    ));
    spawn_grid_pair(commands, NAME, DRAWING_FONT, art, text);
    Ok(())
}

/// Observers cannot return a `Result`, so the fallible build runs in a command whose error goes to
/// Bevy's error handler. It watches the scene's own `TweenPlayback`, which no other clock has, and
/// not `TweenClock`, which any code may add.
fn rebuild_animation(_added: On<Add<TweenPlayback>>, mut commands: Commands) {
    commands.queue(|world: &mut World| -> Result {
        world.insert_resource(TweenAnimation::build()?);
        Ok(())
    });
}

fn advance_clock(time: Res<Time>, mut clocks: Query<(&mut TweenClock, &TweenPlayback)>) {
    for (mut clock, playback) in &mut clocks {
        if !playback.paused {
            clock.advance(time.delta_secs());
        }
    }
}

fn toggle_pause(mut playbacks: Query<&mut TweenPlayback>) -> Result {
    let mut playback = playbacks.single_mut()?;
    playback.paused = !playback.paused;
    Ok(())
}

fn restart(mut clocks: Query<&mut TweenClock>) -> Result {
    clocks.single_mut()?.seek(0.0)?;
    Ok(())
}

fn seek_by(mut clock: Mut<TweenClock>, step_seconds: f32) -> Result {
    let target = clock.elapsed_seconds() + step_seconds;
    clock.seek(target)?;
    Ok(())
}

fn seek_backward(mut clocks: Query<&mut TweenClock>) -> Result {
    seek_by(clocks.single_mut()?, -SEEK_STEP_SECONDS)
}

fn seek_forward(mut clocks: Query<&mut TweenClock>) -> Result {
    seek_by(clocks.single_mut()?, SEEK_STEP_SECONDS)
}

fn apply_timeline(clocks: Query<&TweenClock>, mut animation: ResMut<TweenAnimation>) -> Result {
    let clock = clocks.single()?;
    let TweenAnimation { timeline, values } = &mut *animation;
    timeline.apply(values, clock.elapsed_seconds())?;
    Ok(())
}

fn draw_art_grid(animation: Res<TweenAnimation>, mut grids: Query<(&Name, GridWriter)>) -> Result {
    let (_, mut art) = grids
        .iter_mut()
        .find(|(name, _)| name.as_str() == NAME)
        .ok_or(TweenSceneError::GridMissing(NAME))?;
    draw_art(&mut art, &animation.values)?;
    Ok(())
}

fn draw_text_grid(
    clocks: Query<(&TweenClock, &TweenPlayback)>,
    animation: Res<TweenAnimation>,
    mut grids: Query<(&Name, GridWriter)>,
) -> Result {
    let (clock, playback) = clocks.single()?;
    let (_, mut text) = grids
        .iter_mut()
        .find(|(name, _)| name.as_str() == TEXT_NAME)
        .ok_or(TweenSceneError::GridMissing(TEXT_NAME))?;
    draw_text(&mut text, clock, playback, &animation.values);
    Ok(())
}

fn put(target: &mut impl DrawTarget, position: IVec2, cell: Cell) -> Result<(), DemoError> {
    if target.set(position, cell) {
        Ok(())
    } else {
        Err(DemoError::CellOutsideGrid { position })
    }
}

fn glyph_column(glyph_x: f32) -> i32 {
    glyph_x.round().clamp(GLYPH_FROM, GLYPH_TO) as i32
}

/// The ramp glyph for a value from 0 to 1, rounded down so each glyph covers an equal range.
fn ramp_glyph(value: f32) -> char {
    let top = RAMP.len() - 1;
    let index = (value.clamp(0.0, 1.0) * top as f32).floor() as usize;
    RAMP[index.min(top)]
}

fn pulse_cells(pulse: f32) -> i32 {
    (pulse.clamp(0.0, 1.0) * PULSE_CELLS as f32).floor() as i32
}

fn draw_art(target: &mut impl DrawTarget, values: &AnimatedValues) -> Result<(), DemoError> {
    target.fill_rectangle(CellRectangle::new(0, 0, ART_COLUMNS, ROWS), ART_FILL);
    draw_glyph_row(target, values.glyph_x)?;
    draw_fade_row(target, values.fade)?;
    draw_stagger_row(target, &values.stagger)?;
    draw_pulse_row(target, values.pulse)
}

fn draw_glyph_row(target: &mut impl DrawTarget, glyph_x: f32) -> Result<(), DemoError> {
    let track = Cell::new(GLYPH_TRACK, Color::srgb(0.3, 0.3, 0.4), ART_BACKGROUND);
    let (first_column, last_column) = (GLYPH_FROM as i32, GLYPH_TO as i32);
    for column in first_column..=last_column {
        put(target, IVec2::new(column, GLYPH_ROW), track)?;
    }
    let glyph = Cell::new(GLYPH, GLYPH_COLOR, ART_BACKGROUND);
    put(target, IVec2::new(glyph_column(glyph_x), GLYPH_ROW), glyph)
}

fn draw_fade_row(target: &mut impl DrawTarget, fade: Color) -> Result<(), DemoError> {
    let cell = Cell::new(' ', Color::WHITE, fade);
    for column in FADE_FIRST_COLUMN..FADE_FIRST_COLUMN + FADE_CELLS {
        put(target, IVec2::new(column, FADE_ROW), cell)?;
    }
    Ok(())
}

fn draw_stagger_row(
    target: &mut impl DrawTarget,
    stagger: &[f32; STAGGER_COUNT],
) -> Result<(), DemoError> {
    for (column, value) in (STAGGER_FIRST_COLUMN..).zip(stagger) {
        let cell = Cell::new(ramp_glyph(*value), Color::WHITE, ART_BACKGROUND);
        put(target, IVec2::new(column, STAGGER_ROW), cell)?;
    }
    Ok(())
}

fn draw_pulse_row(target: &mut impl DrawTarget, pulse: f32) -> Result<(), DemoError> {
    let filled = pulse_cells(pulse);
    for offset in 0..PULSE_CELLS {
        let glyph = if offset < filled { PULSE_FILLED } else { ' ' };
        let cell = Cell::new(glyph, PULSE_COLOR, ART_BACKGROUND);
        put(
            target,
            IVec2::new(PULSE_FIRST_COLUMN + offset, PULSE_ROW),
            cell,
        )?;
    }
    Ok(())
}

/// Writes one line of the text layer, padded so it covers what the last frame wrote there.
fn write_line(target: &mut impl DrawTarget, y: i32, text: &str) {
    let padded = format!("{text:<width$}", width = LINE_WIDTH as usize);
    let line = TextLine {
        x: LINE_COLUMN,
        y,
        width_cells: LINE_WIDTH,
    };
    target.write_truncated_text(line, &padded, STYLE);
}

fn draw_text(
    target: &mut impl DrawTarget,
    clock: &TweenClock,
    playback: &TweenPlayback,
    values: &AnimatedValues,
) {
    let state = if playback.paused { "paused" } else { "playing" };
    let status = format!("Time {:.1} s, {state}", clock.elapsed_seconds());
    write_line(target, STATUS_TEXT_ROW, &status);
    let glyph = format!("Column {}, cubic in and out", glyph_column(values.glyph_x));
    write_line(target, GLYPH_TEXT_ROW, &glyph);
    write_line(
        target,
        FADE_TEXT_ROW,
        "Color fade in Oklab, sine in and out",
    );
    write_line(target, STAGGER_TEXT_ROW, "Staggered row, 0.1 s apart");
    let pulse = format!("Child timeline bar {}", pulse_cells(values.pulse));
    write_line(target, PULSE_TEXT_ROW, &pulse);
    let writes = format!("Callback writes {}", values.writes);
    write_line(target, WRITES_TEXT_ROW, &writes);
    write_line(target, HELP_TEXT_ROW, HELP_TEXT);
}
