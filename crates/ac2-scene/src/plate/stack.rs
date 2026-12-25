//! The plates over one plot in the order the scene places them: the legend, the cursor
//! values, the mark, the peak list. Each stands clear of every one placed before it, so none
//! can be left out of what the next avoids.

use super::{PlateBox, PlateKind};
use crate::canvas::Canvas;
use crate::legend::LegendBox;
use crate::primitives::{Color, Layer, Rect};
use crate::theme::Theme;
use crate::view::ViewState;

/// The plates placed so far. It draws plates only: the cursor's and the mark's lines are the
/// pane's, on the layer it wants them.
pub(crate) struct PlateStack<'a> {
    placed: Vec<PlateBox>,
    view: &'a ViewState,
    theme: &'a Theme,
}

impl<'a> PlateStack<'a> {
    /// Over the pane's `legend` as placed (`None`: hidden or empty).
    pub fn new(legend: Option<&LegendBox>, view: &'a ViewState, theme: &'a Theme) -> Self {
        Self {
            placed: legend.map(|b| b.plate).into_iter().collect(),
            view,
            theme,
        }
    }

    /// The plates placed so far, in that order.
    pub fn placed(&self) -> &[PlateBox] {
        &self.placed
    }

    /// Where they are.
    pub fn rects(&self) -> Vec<Rect> {
        self.placed.iter().map(|b| b.rect).collect()
    }

    fn push(&mut self, b: PlateBox) -> PlateBox {
        self.placed.push(b);
        b
    }

    /// The cursor values ([`super::readout`]).
    pub fn readout(
        &mut self,
        layer: &mut Layer,
        lines: &[(String, Color)],
        area: Rect,
    ) -> PlateBox {
        let (place, hover) = (&self.view.plates.readout, self.view.plate_hover);
        let b = super::readout(layer, lines, area, &self.rects(), place, hover, self.theme);
        self.push(b)
    }

    /// The mark's readout ([`super::mark`]), under the cursor values.
    pub fn mark(&mut self, layer: &mut Layer, lines: &[String], area: Rect) -> PlateBox {
        let plates = &self.view.plates;
        let values = self.placed.iter().find(|b| b.kind == PlateKind::Readout);
        let b = super::mark(
            layer,
            lines,
            area,
            values.map(|b| (b, &plates.readout)),
            &self.rects(),
            &plates.mark,
            self.view.plate_hover,
            self.theme,
        );
        self.push(b)
    }

    /// The peak list ([`crate::peak_marks::list_plate`]).
    pub fn peaks(&mut self, c: &mut Canvas, list: &str, plot: Rect) -> PlateBox {
        let avoid = self.rects();
        let b = crate::peak_marks::list_plate(c, list, plot, &avoid, self.view, self.theme);
        self.push(b)
    }
}
