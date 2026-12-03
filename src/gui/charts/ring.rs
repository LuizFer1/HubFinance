//! Anel de percentual da reserva de emergencia (o numero fica por cima, em texto).

use gpui::{
    App, ElementId, Hsla, IntoElement, ParentElement, PathBuilder, RenderOnce, Role, SharedString,
    Styled, Window, canvas, div, prelude::*, px,
};

use super::donut::arc;
use super::geometry::{self, Pt, Slice};
use super::paint;

/// Espessura do anel do design (Reservas: 104 de lado, miolo de 82).
const THICKNESS: f32 = 11.0;

#[derive(IntoElement)]
pub struct Ring {
    id: ElementId,
    label: SharedString,
    fraction: f64,
    size: f32,
    fill: Hsla,
    track: Hsla,
}

impl Ring {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        fraction: f64,
        size: f32,
        fill: Hsla,
        track: Hsla,
    ) -> Ring {
        Ring {
            id: id.into(),
            label: label.into(),
            fraction,
            size,
            fill,
            track,
        }
    }
}

impl RenderOnce for Ring {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let (size, thick, fill, track) = (self.size, THICKNESS, self.fill, self.track);
        let sweep = geometry::ring_sweep(self.fraction);
        let layer = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let c = Pt {
                    x: size / 2.0,
                    y: size / 2.0,
                };
                let r = (size - thick) / 2.0;
                let mut t = PathBuilder::stroke(px(thick));
                arc(
                    &mut t,
                    bounds.origin,
                    c,
                    r,
                    Slice {
                        start: 0.0,
                        end: 360.0,
                    },
                );
                paint(window, t, track);
                if sweep > 0.0 {
                    let mut f = PathBuilder::stroke(px(thick));
                    arc(
                        &mut f,
                        bounds.origin,
                        c,
                        r,
                        Slice {
                            start: 0.0,
                            end: sweep,
                        },
                    );
                    paint(window, f, fill);
                }
            },
        )
        .size_full();
        div()
            .id(self.id)
            .role(Role::Image)
            .aria_label(self.label)
            .w(px(self.size))
            .h(px(self.size))
            .child(layer)
    }
}
