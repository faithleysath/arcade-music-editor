use crate::model::NoteColor;
use gpui::*;

pub(super) fn ink(hex: u32, alpha: f32) -> Hsla {
    Hsla::from(rgb(hex)).opacity(alpha)
}
pub(super) fn note_color(keys: u8, color: NoteColor) -> u32 {
    match (keys, color) {
        (6, NoteColor::Blue) => 0x41DCFF,
        (6, NoteColor::Yellow) => 0xFFAD43,
        (_, NoteColor::Blue) => 0xFF58AD,
        (_, NoteColor::Yellow) => 0xFFDA45,
    }
}
pub(super) struct Painter<'a> {
    origin: Point<Pixels>,
    window: &'a mut Window,
    cx: &'a mut App,
}
impl<'a> Painter<'a> {
    pub fn new(bounds: Bounds<Pixels>, window: &'a mut Window, cx: &'a mut App) -> Self {
        Self {
            origin: bounds.origin,
            window,
            cx,
        }
    }
    fn point(&self, [x, y]: [f32; 2]) -> Point<Pixels> {
        self.origin + point(px(x), px(y))
    }
    pub fn rect(
        &mut self,
        [x, y, w, h]: [f32; 4],
        radius: f32,
        fill: Hsla,
        stroke_width: f32,
        stroke: Hsla,
    ) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        self.window.paint_quad(quad(
            Bounds::new(self.point([x, y]), size(px(w), px(h))),
            px(radius),
            fill,
            px(stroke_width),
            stroke,
            BorderStyle::Solid,
        ));
    }
    pub fn circle(
        &mut self,
        [x, y]: [f32; 2],
        r: f32,
        fill: Hsla,
        stroke_width: f32,
        stroke: Hsla,
    ) {
        self.rect(
            [x - r, y - r, 2.0 * r, 2.0 * r],
            r,
            fill,
            stroke_width,
            stroke,
        )
    }
    pub fn segment(&mut self, start: [f32; 2], end: [f32; 2], width: f32, color: Hsla) {
        self.polyline(&[start, end], width, color, false);
    }
    pub fn polyline(&mut self, points: &[[f32; 2]], width: f32, color: Hsla, closed: bool) {
        let Some((first, rest)) = points.split_first() else {
            return;
        };
        let mut path = PathBuilder::stroke(px(width));
        path.move_to(self.point(*first));
        for &point in rest {
            path.line_to(self.point(point));
        }
        if closed {
            path.close();
        }
        if let Ok(path) = path.build() {
            self.window.paint_path(path, color);
        }
    }
    pub fn polygon(&mut self, points: &[[f32; 2]], color: Hsla) {
        if let Some((first, rest)) = points.split_first() {
            let mut path = PathBuilder::fill();
            path.move_to(self.point(*first));
            for &p in rest {
                path.line_to(self.point(p));
            }
            path.close();
            if let Ok(path) = path.build() {
                self.window.paint_path(path, color);
            }
        }
    }
    pub fn label(&mut self, at: [f32; 2], text: impl Into<SharedString>, size: f32, color: Hsla) {
        let text = text.into();
        let run = TextRun {
            len: text.len(),
            font: font("Menlo"),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = self
            .window
            .text_system()
            .shape_line(text, px(size), &[run], None);
        let height = px(size * 1.25);
        let origin = self.point(at) - point(line.width * 0.5, height * 0.5);
        let _ = line.paint(origin, height, self.window, self.cx);
    }
    pub fn text_left(
        &mut self,
        at: [f32; 2],
        text: impl Into<SharedString>,
        size: f32,
        color: Hsla,
        mono: bool,
    ) -> f32 {
        let text = text.into();
        let run = TextRun {
            len: text.len(),
            font: if mono {
                font("Menlo")
            } else {
                font(".SystemUIFont")
            },
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = self
            .window
            .text_system()
            .shape_line(text, px(size), &[run], None);
        let height = px(size * 1.25);
        let origin = self.point(at);
        let _ = line.paint(origin, height, self.window, self.cx);
        f32::from(line.width)
    }
    pub fn text_right(
        &mut self,
        right_at: [f32; 2],
        text: impl Into<SharedString>,
        size: f32,
        color: Hsla,
        mono: bool,
    ) -> f32 {
        let text = text.into();
        let run = TextRun {
            len: text.len(),
            font: if mono {
                font("Menlo")
            } else {
                font(".SystemUIFont")
            },
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = self
            .window
            .text_system()
            .shape_line(text, px(size), &[run], None);
        let height = px(size * 1.25);
        let origin = self.point(right_at) - point(line.width, px(0.0));
        let _ = line.paint(origin, height, self.window, self.cx);
        f32::from(line.width)
    }
}
