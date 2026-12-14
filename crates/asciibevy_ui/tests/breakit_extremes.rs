//! Break-it probe: slider and drop-down setters with extreme values.

use asciibevy_ui::prelude::*;

#[test]
fn a_slider_over_the_full_float_range_keeps_a_finite_value() {
    let mut slider = GridSlider::new("A", -f32::MAX..=f32::MAX, 0.0).with_step(1.0);
    slider.set_value(1e30);
    assert!(slider.value().is_finite(), "value {}", slider.value());
    let readout = slider.readout();
    assert!(readout.len() < 100, "readout len {}", readout.len());
}

#[test]
fn a_slider_with_a_tiny_step_and_a_huge_value_stays_finite() {
    let mut slider = GridSlider::new("A", 0.0..=1.0e30, 0.0).with_step(1.0e-30);
    slider.set_value(5.0e29);
    assert!(slider.value().is_finite());
    assert!(slider.value() <= 1.0e30);
    let _ = slider.readout();
}

#[test]
fn an_emptied_drop_down_has_no_selected_text() {
    let mut drop_down = GridDropDown::new("D", ["a", "b"], usize::MAX);
    drop_down.set_options(Vec::<String>::new());
    assert_eq!(drop_down.selected_text(), None);
}
