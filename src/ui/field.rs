use gpui::{
    Action, App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, DispatchPhase,
    ElementInputHandler, EntityInputHandler, FocusHandle, Focusable, IntoElement, KeyBinding,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, ShapedLine,
    TextRun, UTF16Selection, Window, canvas, div, fill, font, point, prelude::*, px, rgb, size,
};
use std::{borrow::Cow, ops::Range};
use unicode_segmentation::UnicodeSegmentation;

const KEY_CONTEXT: &str = "ArcadeField";
const CARET_WIDTH: f32 = 1.5;
const LINE_BREAKS: [char; 8] = [
    '\r', '\n', '\t', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}',
];

fn single_line(text: &str) -> Cow<'_, str> {
    if text.contains(LINE_BREAKS) {
        Cow::Owned(text.replace("\r\n", " ").replace(LINE_BREAKS, " "))
    } else {
        Cow::Borrowed(text)
    }
}

// Platform ranges count UTF-16 code units. Widen a partial surrogate pair to a full scalar.
fn byte_offset(text: &str, offset: usize, round_up: bool) -> usize {
    let mut units = 0;
    for (byte, ch) in text.char_indices() {
        if offset == units {
            return byte;
        }
        units += ch.len_utf16();
        if offset < units {
            return if round_up { byte + ch.len_utf8() } else { byte };
        }
    }
    text.len()
}

fn byte_range(text: &str, utf16: Range<usize>) -> Range<usize> {
    let start = byte_offset(text, utf16.start, false);
    if utf16.is_empty() {
        start..start
    } else {
        start..byte_offset(text, utf16.end, true)
    }
}

fn utf16_range(text: &str, bytes: Range<usize>) -> Range<usize> {
    let start = text[..bytes.start].encode_utf16().count();
    start..start + text[bytes].encode_utf16().count()
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Destination {
    Left,
    Right,
    Start,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Action)]
#[action(namespace = arcade, no_json)]
enum FieldAction {
    Move { to: Destination, extend: bool },
    Backspace,
    Delete,
    SelectAll,
    Copy,
    Cut,
    Paste,
}

pub(super) fn register_field_keys(cx: &mut App) {
    let context = Some(KEY_CONTEXT);
    for (key, to) in [
        ("left", Destination::Left),
        ("right", Destination::Right),
        ("home", Destination::Start),
        ("end", Destination::End),
    ] {
        cx.bind_keys([
            KeyBinding::new(key, FieldAction::Move { to, extend: false }, context),
            KeyBinding::new(
                &format!("shift-{key}"),
                FieldAction::Move { to, extend: true },
                context,
            ),
        ]);
    }
    cx.bind_keys(
        [
            ("backspace", FieldAction::Backspace),
            ("delete", FieldAction::Delete),
            ("secondary-a", FieldAction::SelectAll),
            ("secondary-c", FieldAction::Copy),
            ("secondary-x", FieldAction::Cut),
            ("secondary-v", FieldAction::Paste),
        ]
        .map(|(key, action)| KeyBinding::new(key, action, context)),
    );
}

pub(super) struct Field {
    focus: FocusHandle,
    text: String,
    // All internal offsets are UTF-8 byte boundaries. The anchor stays put during selection.
    anchor: usize,
    caret: usize,
    marked: Option<Range<usize>>,
    dragging: bool,
    line: Option<ShapedLine>,
    bounds: Option<Bounds<Pixels>>,
    scroll: Pixels,
}

impl Field {
    pub(super) fn new(value: impl Into<String>, cx: &mut Context<Self>) -> Self {
        let value = value.into();
        let text = match single_line(&value) {
            Cow::Borrowed(_) => value,
            Cow::Owned(clean) => clean,
        };
        Self {
            focus: cx.focus_handle().tab_stop(true),
            anchor: text.len(),
            caret: text.len(),
            text,
            marked: None,
            dragging: false,
            line: None,
            bounds: None,
            scroll: px(0.0),
        }
    }

    pub(super) fn value(&self) -> &str {
        &self.text
    }

    pub(super) fn set_value(&mut self, value: impl Into<String>, cx: &mut Context<Self>) {
        let value = value.into();
        let text = match single_line(&value) {
            Cow::Borrowed(_) => value,
            Cow::Owned(clean) => clean,
        };
        let end = text.len();
        self.text = text;
        self.anchor = end;
        self.caret = end;
        self.marked = None;
        self.dragging = false;
        self.scroll = px(0.0);
        cx.notify();
    }

    fn selection(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    fn set_caret(&mut self, at: usize, extend: bool) {
        self.marked = None;
        self.caret = at;
        if !extend {
            self.anchor = at;
        }
    }

    fn move_caret(&mut self, to: Destination, extend: bool) {
        let selected = self.selection();
        let at = match to {
            Destination::Start => 0,
            Destination::End => self.text.len(),
            Destination::Left if !extend && !selected.is_empty() => selected.start,
            Destination::Right if !extend && !selected.is_empty() => selected.end,
            Destination::Left => self
                .text
                .grapheme_indices(true)
                .rev()
                .find(|(i, _)| *i < self.caret)
                .map_or(0, |(i, _)| i),
            Destination::Right => self
                .text
                .grapheme_indices(true)
                .find(|(i, _)| *i > self.caret)
                .map_or(self.text.len(), |(i, _)| i),
        };
        self.set_caret(at, extend);
    }

    fn replace(&mut self, range: Range<usize>, text: &str) -> Range<usize> {
        let clean = single_line(text);
        let inserted = range.start..range.start + clean.len();
        self.text.replace_range(range, &clean);
        // An edit can join the following accent or emoji into the newly inserted grapheme.
        let caret = if inserted.end == self.text.len() {
            inserted.end
        } else {
            self.text
                .grapheme_indices(true)
                .find(|(i, _)| *i >= inserted.end)
                .map_or(self.text.len(), |(i, _)| i)
        };
        self.set_caret(caret, false);
        self.line = None;
        inserted
    }

    fn replacement_range(&self, explicit: Option<Range<usize>>) -> Range<usize> {
        explicit
            .map(|r| byte_range(&self.text, r))
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selection())
    }

    fn on_action(&mut self, action: &FieldAction, _: &mut Window, cx: &mut Context<Self>) {
        match *action {
            FieldAction::Move { to, extend } => self.move_caret(to, extend),
            FieldAction::SelectAll => {
                self.anchor = 0;
                self.set_caret(self.text.len(), true);
            }
            FieldAction::Backspace | FieldAction::Delete => {
                if self.selection().is_empty() {
                    let to = if *action == FieldAction::Backspace {
                        Destination::Left
                    } else {
                        Destination::Right
                    };
                    self.move_caret(to, true);
                }
                self.replace(self.selection(), "");
            }
            FieldAction::Copy | FieldAction::Cut => {
                let range = self.selection();
                if !range.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        self.text[range.clone()].to_owned(),
                    ));
                    if *action == FieldAction::Cut {
                        self.replace(range, "");
                    }
                }
            }
            FieldAction::Paste => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.replace(self.replacement_range(None), &text);
                }
            }
        }
        cx.notify();
    }

    fn shaped_line(&mut self, window: &Window) -> &ShapedLine {
        self.line.get_or_insert_with(|| {
            let run = TextRun {
                len: self.text.len(),
                font: font(".SystemUIFont"),
                color: rgb(0xE5E9F0).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            window
                .text_system()
                .shape_line(self.text.clone().into(), px(13.0), &[run], None)
        })
    }

    fn layout(&mut self, bounds: Bounds<Pixels>, window: &Window) -> ShapedLine {
        let line = self.shaped_line(window).clone();
        self.bounds = Some(bounds);
        let usable = (bounds.size.width - px(CARET_WIDTH)).max(px(0.0));
        let cursor_x = line.x_for_index(self.caret);
        self.scroll = if self.focus.is_focused(window) {
            self.scroll
                .max(cursor_x - usable)
                .min(cursor_x)
                .clamp(px(0.0), (line.width - usable).max(px(0.0)))
        } else {
            px(0.0)
        };
        line
    }

    fn index_at_x(&mut self, x: Pixels, window: &Window) -> usize {
        let Some(bounds) = self.bounds else {
            return self.caret;
        };
        let x = x - bounds.left() + self.scroll;
        let line = self.shaped_line(window);
        if x <= px(0.0) {
            return 0;
        }
        let Some(index) = line.index_for_x(x) else {
            return line.len();
        };
        let Some((start, cluster)) = line
            .text
            .grapheme_indices(true)
            .take_while(|(i, _)| *i <= index)
            .last()
        else {
            return 0;
        };
        let end = start + cluster.len();
        if x < (line.x_for_index(start) + line.x_for_index(end)) / 2.0 {
            start
        } else {
            end
        }
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.index_at_x(event.position.x, window);
        self.focus.focus(window);
        self.set_caret(at, event.modifiers.shift);
        self.dragging = true;
        cx.stop_propagation();
        cx.notify();
    }

    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.dragging = false;
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.focus.is_focused(window);
        if !focused {
            self.dragging = false;
            self.marked = None;
        }
        let line = self.layout(bounds, window);
        window.handle_input(
            &self.focus,
            ElementInputHandler::new(bounds, cx.entity()),
            cx,
        );
        if focused && self.dragging {
            let field = cx.entity();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && field.read(cx).dragging {
                    field.update(cx, |field, cx| {
                        if event.pressed_button == Some(MouseButton::Left) {
                            let at = field.index_at_x(event.position.x, window);
                            field.set_caret(at, true);
                            cx.notify();
                        } else {
                            field.dragging = false;
                        }
                    });
                }
            });
        }
        let origin = bounds.origin - point(self.scroll, px(0.0));
        let x_for = |i| origin.x + line.x_for_index(i);
        let selected = self.selection();
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if focused && !selected.is_empty() {
                let a = x_for(selected.start);
                let b = x_for(selected.end);
                window.paint_quad(fill(
                    Bounds::from_corners(
                        point(a.min(b), bounds.top()),
                        point(a.max(b), bounds.bottom()),
                    ),
                    rgb(0x30576F),
                ));
            }
            let _ = line.paint(origin, bounds.size.height, window, cx);
            if let Some(marked) = &self.marked {
                let a = x_for(marked.start);
                let b = x_for(marked.end);
                window.paint_quad(fill(
                    Bounds::new(
                        point(a.min(b), bounds.bottom() - px(2.0)),
                        size((b - a).abs(), px(1.0)),
                    ),
                    rgb(0x9BDDFF),
                ));
            }
            if focused && selected.is_empty() {
                window.paint_quad(fill(
                    Bounds::new(
                        point(x_for(self.caret), bounds.top()),
                        size(px(CARET_WIDTH), bounds.size.height),
                    ),
                    rgb(0xC5E8FF),
                ));
            }
        });
    }
}

impl Focusable for Field {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Field {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        div()
            .id(("field", cx.entity_id()))
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .w_full()
            .min_w_0()
            .h(px(30.0))
            .px(px(7.0))
            .py(px(4.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(rgb(0x3A4154))
            .bg(rgb(0x151922))
            .overflow_hidden()
            .cursor(CursorStyle::IBeam)
            .focus(|s| s.border_color(rgb(0x7DD3FC)))
            .on_action(cx.listener(Self::on_action))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| {
                        entity.update(cx, |field, cx| field.paint(bounds, window, cx));
                    },
                )
                .size_full(),
            )
    }
}

impl EntityInputHandler for Field {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = byte_range(&self.text, range);
        *actual = Some(utf16_range(&self.text, range.clone()));
        Some(self.text[range].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: utf16_range(&self.text, self.selection()),
            reversed: self.caret < self.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.clone().map(|r| utf16_range(&self.text, r))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(text, "\r" | "\n" | "\r\n" | "\t") {
            self.replace(self.replacement_range(range), text);
            cx.notify();
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let inserted = self.replace(self.replacement_range(range), text);
        if let Some(relative) = selection {
            // The IME selection is relative to its new composition, including after a replacement.
            let bytes = byte_range(text, relative);
            self.anchor = inserted.start + single_line(&text[..bytes.start]).len();
            self.caret = inserted.start + single_line(&text[..bytes.end]).len();
        } else {
            self.anchor = inserted.end;
            self.caret = inserted.end;
        }
        self.marked = (!inserted.is_empty()).then_some(inserted);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let bytes = byte_range(&self.text, range);
        let line = self.layout(bounds, window);
        let x_for = |i| {
            (bounds.left() + line.x_for_index(i) - self.scroll).clamp(bounds.left(), bounds.right())
        };
        let a = x_for(bytes.start);
        let b = x_for(bytes.end);
        Some(Bounds::from_corners(
            point(a.min(b), bounds.top()),
            point(a.max(b), bounds.bottom()),
        ))
    }

    fn character_index_for_point(
        &mut self,
        at: Point<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let bounds = self.bounds?;
        if !bounds.contains(&at) {
            return None;
        }
        let line = self.layout(bounds, window);
        let index = line.index_for_x(at.x - bounds.left() + self.scroll)?;
        Some(self.text[..index].encode_utf16().count())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};

    fn open<'a>(
        text: &str,
        cx: &'a mut TestAppContext,
    ) -> (Entity<Field>, &'a mut VisualTestContext) {
        cx.update(register_field_keys);
        cx.add_window_view(|window, cx| {
            let field = Field::new(text, cx);
            field.focus.focus(window);
            field
        })
    }

    #[gpui::test]
    fn typing_navigation_and_clipboard_keep_whole_graphemes(cx: &mut TestAppContext) {
        let (field, cx) = open("x👩‍🎤e\u{301}末", cx);
        cx.simulate_keystrokes("left backspace shift-left secondary-c");
        cx.update(|_, cx| {
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().as_deref(),
                Some("👩‍🎤")
            )
        });
        cx.simulate_keystrokes("left delete end secondary-v");
        field.read_with(cx, |f, _| assert_eq!(f.value(), "x末👩‍🎤"));
        cx.simulate_keystrokes("secondary-a secondary-x");
        field.read_with(cx, |f, _| assert!(f.value().is_empty()));
        cx.simulate_keystrokes("- 1 2 3 space 4 enter");
        field.read_with(cx, |f, _| assert_eq!(f.value(), "-123 4"));
        cx.update(|_, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string("上\r\n下\u{2028}谱".into()))
        });
        cx.simulate_keystrokes("secondary-a secondary-v");
        field.read_with(cx, |f, _| assert_eq!(f.value(), "上 下 谱"));
        cx.update(|window, app| {
            field.update(app, |f, cx| {
                f.replace_text_in_range(Some(0..usize::MAX), "\u{301}尾", window, cx);
            })
        });
        cx.simulate_keystrokes("home e backspace");
        field.read_with(cx, |f, _| assert_eq!(f.value(), "尾"));
    }

    #[gpui::test]
    fn ime_replaces_a_composition_and_reports_utf16_ranges(cx: &mut TestAppContext) {
        let (field, cx) = open("曲🎵尾", cx);
        cx.update(|window, app| {
            field.update(app, |f, cx| {
                f.replace_and_mark_text_in_range(Some(3..4), "ni", Some(2..2), window, cx);
                assert_eq!(f.value(), "曲🎵ni");
                assert_eq!(f.marked_text_range(window, cx), Some(3..5));
                assert_eq!(
                    f.selected_text_range(false, window, cx).unwrap().range,
                    5..5
                );
                f.replace_and_mark_text_in_range(None, "你好🎶", Some(2..4), window, cx);
                assert_eq!(f.marked_text_range(window, cx), Some(3..7));
                assert_eq!(
                    f.selected_text_range(false, window, cx).unwrap().range,
                    5..7
                );
                let mut actual = None;
                assert_eq!(
                    f.text_for_range(1..2, &mut actual, window, cx).as_deref(),
                    Some("🎵")
                );
                assert_eq!(actual, Some(1..3));
                f.replace_text_in_range(None, "你好", window, cx);
                assert_eq!(f.value(), "曲🎵你好");
                assert_eq!(f.marked_text_range(window, cx), None);
                assert_eq!(
                    f.selected_text_range(false, window, cx).unwrap().range,
                    5..5
                );
                f.replace_and_mark_text_in_range(Some(3..5), "中文", Some(1..1), window, cx);
                f.unmark_text(window, cx);
                assert_eq!(f.value(), "曲🎵中文");
                assert_eq!(f.marked_text_range(window, cx), None);
            })
        });
    }

    #[gpui::test]
    fn scrolling_mouse_selection_and_ime_bounds_use_the_same_line(cx: &mut TestAppContext) {
        let prefix = "谱".repeat(120);
        let (field, cx) = open(&format!("{prefix}🎵尾"), cx);
        cx.simulate_resize(size(px(145.0), px(72.0)));
        cx.run_until_parked();
        let at = |cx: &mut VisualTestContext, utf16: usize| {
            cx.update(|window, app| {
                field.update(app, |f, cx| {
                    let bounds = f.bounds.unwrap();
                    let rect = f
                        .bounds_for_range(utf16..utf16, bounds, window, cx)
                        .unwrap();
                    assert!(bounds.contains(&rect.center()));
                    assert_eq!(
                        f.character_index_for_point(rect.center(), window, cx),
                        Some(utf16)
                    );
                    rect.center()
                })
            })
        };
        field.read_with(cx, |f, _| assert!(f.scroll > px(0.0)));
        let before_emoji = at(cx, 120);
        cx.simulate_click(before_emoji, Modifiers::none());
        field.read_with(cx, |f, _| assert_eq!(f.caret, prefix.len()));
        cx.simulate_keystrokes("home");
        field.read_with(cx, |f, _| assert_eq!(f.scroll, px(0.0)));
        let from = at(cx, 1);
        let next = at(cx, 2);
        let right_half = from + (next - from) * 0.75;
        cx.update(|window, app| {
            field.update(app, |f, cx| {
                assert_eq!(f.character_index_for_point(right_half, window, cx), Some(1));
            })
        });
        cx.simulate_click(right_half, Modifiers::none());
        field.read_with(cx, |f, _| {
            assert_eq!(utf16_range(f.value(), f.selection()), 2..2)
        });
        let to = at(cx, 4);
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        field.read_with(cx, |f, _| assert_eq!(&f.text[f.selection()], "谱谱谱"));
        cx.simulate_keystrokes("end");
        field.read_with(cx, |f, _| assert!(f.scroll > px(0.0)));
    }
}
