//! The shared layout of a labeled widget: a label part on the left, the control on the right.

use asciibevy::CellRectangle;

/// The two parts of a one-row labeled widget, as [`labeled_row`] splits them. Only the library
/// creates it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LabeledRow {
    /// The cells of the label, on the left.
    pub label: CellRectangle,
    /// The cells of the control, on the right: where a slider draws its track, or a text field its
    /// text.
    pub control: CellRectangle,
}

/// Splits `area` (a widget's panel rectangle, or a layer-local one) into the label part and the
/// control part.
///
/// The label takes `label_width` columns, or half the width (rounded down) when it is `None`. A
/// width wider than `area` is cut to `area`. You resolve the width first: the widget's own
/// `.with_label_width(cells)` wins over the skin's label width, which wins over the half-width
/// default.
///
/// ```ignore
/// // A custom widget laid out like the library's: half label, half control.
/// let row = labeled_row(panel.rectangle(), my_widget.label_width().or(skin.label_width()));
/// // Draw the label in `row.label` and the control in `row.control`.
/// ```
#[must_use]
pub fn labeled_row(area: CellRectangle, label_width: Option<u32>) -> LabeledRow {
    let (label, control) = area.split_columns(label_width.unwrap_or(area.width / 2));
    LabeledRow { label, control }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: CellRectangle = CellRectangle::new(4, 2, 20, 1);

    #[test]
    fn the_label_takes_half_the_row_by_default() {
        let row = labeled_row(AREA, None);
        assert_eq!(row.label, CellRectangle::new(4, 2, 10, 1));
        assert_eq!(row.control, CellRectangle::new(14, 2, 10, 1));
    }

    #[test]
    fn an_odd_width_gives_the_extra_cell_to_the_control() {
        let row = labeled_row(CellRectangle::new(0, 0, 11, 1), None);
        assert_eq!((row.label.width, row.control.width), (5, 6));
    }

    #[test]
    fn a_given_width_replaces_the_default() {
        let row = labeled_row(AREA, Some(6));
        assert_eq!((row.label.width, row.control.width), (6, 14));
    }

    #[test]
    fn a_width_wider_than_the_row_is_cut_to_it() {
        let row = labeled_row(AREA, Some(99));
        assert_eq!(row.label.width, 20);
        assert_eq!(row.control.width, 0);
    }
}
