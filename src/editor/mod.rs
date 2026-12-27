//! Non-destructive screenshot document and editor input/layout.

use std::sync::Arc;

use crate::image::{Bitmap, RectPx};

pub mod export;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoxF {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl BoxF {
    pub fn contains(self, p: Point) -> bool {
        p.x >= self.left && p.x < self.right && p.y >= self.top && p.y < self.bottom
    }
    pub fn width(self) -> f32 {
        self.right - self.left
    }
    pub fn height(self) -> f32 {
        self.bottom - self.top
    }
    fn between(a: Point, b: Point) -> Self {
        Self {
            left: a.x.min(b.x),
            top: a.y.min(b.y),
            right: a.x.max(b.x),
            bottom: a.y.max(b.y),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Pen,
    Highlighter,
    Eraser,
    Crop,
}

pub const COLORS: [(u8, u8, u8); 6] = [
    (239, 68, 68),
    (255, 193, 7),
    (34, 197, 94),
    (59, 130, 246),
    (168, 85, 247),
    (255, 255, 255),
];

#[derive(Debug, Clone)]
pub struct Stroke {
    pub points: Vec<Point>,
    pub color: usize,
    pub width: f32,
    pub highlighter: bool,
}

#[derive(Debug, Clone)]
pub struct DocumentState {
    /// Crop is always in original image coordinates.
    pub crop: RectPx,
    pub turns: u8,
    pub strokes: Vec<Arc<Stroke>>,
}

pub struct Document {
    pub bitmap: Arc<Bitmap>,
    pub revision: u64,
    pub state: DocumentState,
    undo: Vec<DocumentState>,
    redo: Vec<DocumentState>,
}

impl Document {
    pub fn new(bitmap: Bitmap) -> Self {
        let crop = RectPx::new(0, 0, bitmap.width(), bitmap.height());
        Self {
            bitmap: Arc::new(bitmap),
            revision: 0,
            state: DocumentState {
                crop,
                turns: 0,
                strokes: Vec::new(),
            },
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    fn record(&mut self, previous: DocumentState) {
        self.undo.push(previous);
        self.redo.clear();
        self.revision += 1;
    }

    pub fn undo(&mut self) {
        if let Some(previous) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.state, previous));
            self.revision += 1;
        }
    }

    pub fn redo(&mut self) {
        if let Some(next) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.state, next));
            self.revision += 1;
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    fn rotate(&mut self) {
        let old = self.state.clone();
        self.state.turns = (self.state.turns + 1) % 4;
        self.record(old);
    }
}

impl DocumentState {
    pub fn dimensions(&self) -> (f32, f32) {
        let (w, h) = (self.crop.width as f32, self.crop.height as f32);
        if self.turns % 2 == 0 { (w, h) } else { (h, w) }
    }

    /// Maps source coordinates to the rotated, cropped image's local coordinates.
    pub fn to_image(&self, p: Point) -> Point {
        let x = p.x - self.crop.x as f32;
        let y = p.y - self.crop.y as f32;
        let (w, h) = (self.crop.width as f32, self.crop.height as f32);
        match self.turns {
            0 => Point::new(x, y),
            1 => Point::new(h - y, x),
            2 => Point::new(w - x, h - y),
            _ => Point::new(y, w - x),
        }
    }

    pub fn to_source(&self, p: Point) -> Point {
        let (w, h) = (self.crop.width as f32, self.crop.height as f32);
        let (x, y) = match self.turns {
            0 => (p.x, p.y),
            1 => (p.y, h - p.x),
            2 => (w - p.x, h - p.y),
            _ => (w - p.y, p.x),
        };
        Point::new(x + self.crop.x as f32, y + self.crop.y as f32)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct View {
    pub canvas: BoxF,
    pub image: BoxF,
    pub scale: f32,
}

impl View {
    pub fn new(
        state: &DocumentState,
        width: f32,
        height: f32,
        zoom: Option<f32>,
        pan: Point,
    ) -> Self {
        let canvas = BoxF {
            left: 0.0,
            top: 162.0,
            right: width.max(1.0),
            bottom: (height - 26.0).max(163.0),
        };
        let (w, h) = state.dimensions();
        let fit = ((canvas.width() - 24.0).max(1.0) / w).min((canvas.height() - 24.0).max(1.0) / h);
        let scale = zoom.unwrap_or(fit).clamp(0.001, 8.0);
        let left = (canvas.left + canvas.right - w * scale) / 2.0 + pan.x;
        let top = (canvas.top + canvas.bottom - h * scale) / 2.0 + pan.y;
        Self {
            canvas,
            image: BoxF {
                left,
                top,
                right: left + w * scale,
                bottom: top + h * scale,
            },
            scale,
        }
    }

    pub fn screen_to_source(self, state: &DocumentState, p: Point) -> Point {
        let (w, h) = state.dimensions();
        state.to_source(Point::new(
            ((p.x - self.image.left) / self.scale).clamp(0.0, w),
            ((p.y - self.image.top) / self.scale).clamp(0.0, h),
        ))
    }

    pub fn source_to_screen(self, state: &DocumentState, p: Point) -> Point {
        let p = state.to_image(p);
        Point::new(
            self.image.left + p.x * self.scale,
            self.image.top + p.y * self.scale,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Tool(Tool),
    Rotate,
    Undo,
    Redo,
    Color(usize),
    Thinner,
    Thicker,
    Fit,
    ZoomIn,
    ZoomOut,
}

pub fn controls() -> Vec<(Command, &'static str, BoxF)> {
    let mut out = Vec::new();
    let mut x = 10.0;
    for (cmd, label, width) in [
        (Command::Tool(Tool::Pen), "Pen", 62.0),
        (Command::Tool(Tool::Highlighter), "Highlight", 84.0),
        (Command::Tool(Tool::Eraser), "Eraser", 66.0),
        (Command::Tool(Tool::Crop), "Crop", 60.0),
        (Command::Rotate, "Rotate", 66.0),
        (Command::Undo, "Undo", 60.0),
        (Command::Redo, "Redo", 60.0),
    ] {
        out.push((
            cmd,
            label,
            BoxF {
                left: x,
                top: 38.0,
                right: x + width,
                bottom: 70.0,
            },
        ));
        x += width + 5.0;
    }
    x = 10.0;
    for i in 0..COLORS.len() {
        out.push((
            Command::Color(i),
            "",
            BoxF {
                left: x,
                top: 80.0,
                right: x + 27.0,
                bottom: 112.0,
            },
        ));
        x += 29.0;
    }
    x += 6.0 + 45.0;
    for (cmd, label, width) in [(Command::Thinner, "−", 28.0), (Command::Thicker, "+", 28.0)] {
        out.push((
            cmd,
            label,
            BoxF {
                left: x,
                top: 80.0,
                right: x + width,
                bottom: 112.0,
            },
        ));
        x += width + 5.0;
    }
    x += 42.0;
    for (cmd, label, width) in [
        (Command::Fit, "Fit", 38.0),
        (Command::ZoomOut, "−", 28.0),
        (Command::ZoomIn, "+", 28.0),
    ] {
        out.push((
            cmd,
            label,
            BoxF {
                left: x,
                top: 80.0,
                right: x + width,
                bottom: 112.0,
            },
        ));
        x += width + 5.0;
    }
    out
}

pub struct Editor {
    pub doc: Document,
    pub status: String,
    pub tool: Tool,
    pub color: usize,
    pub width: f32,
    pub zoom: Option<f32>,
    pub pan: Point,
    pub pending: Option<Stroke>,
    pub crop_preview: Option<(Point, Point)>,
    erase_before: Option<DocumentState>,
    erase_last: Option<Point>,
    pressed: Option<Command>,
    pan_start: Option<(Point, Point)>,
}

impl Editor {
    pub fn new(bitmap: Bitmap) -> Self {
        Self {
            doc: Document::new(bitmap),
            status: String::new(),
            tool: Tool::Pen,
            color: 0,
            width: 4.0,
            zoom: None,
            pan: Point::new(0.0, 0.0),
            pending: None,
            crop_preview: None,
            erase_before: None,
            erase_last: None,
            pressed: None,
            pan_start: None,
        }
    }

    pub fn view(&self, w: f32, h: f32) -> View {
        View::new(&self.doc.state, w, h, self.zoom, self.pan)
    }

    pub fn gesture_active(&self) -> bool {
        self.pressed.is_some()
            || self.pending.is_some()
            || self.crop_preview.is_some()
            || self.erase_before.is_some()
            || self.pan_start.is_some()
    }

    pub fn start_pan(&mut self, p: Point, view: View) {
        if view.canvas.contains(p) && !self.gesture_active() {
            self.pan_start = Some((p, self.pan));
        }
    }

    pub fn end_pan(&mut self) {
        self.pan_start = None;
    }

    pub fn command(&mut self, cmd: Command, view: View) {
        match cmd {
            Command::Tool(tool) => self.tool = tool,
            Command::Color(color) => self.color = color,
            Command::Thinner => self.width = (self.width - 1.0).max(1.0),
            Command::Thicker => self.width = (self.width + 1.0).min(40.0),
            Command::Rotate => {
                self.doc.rotate();
                self.fit();
            }
            Command::Undo => {
                self.doc.undo();
                self.fit();
            }
            Command::Redo => {
                self.doc.redo();
                self.fit();
            }
            Command::Fit => self.fit(),
            Command::ZoomIn | Command::ZoomOut => {
                let factor = if cmd == Command::ZoomIn { 1.25 } else { 0.8 };
                self.zoom = Some((view.scale * factor).clamp(0.01, 8.0));
                self.pan = Point::new(0.0, 0.0);
            }
        }
    }

    fn fit(&mut self) {
        self.zoom = None;
        self.pan = Point::new(0.0, 0.0);
    }

    pub fn down(&mut self, p: Point, view: View) {
        self.pressed = controls()
            .into_iter()
            .find(|(_, _, r)| r.contains(p))
            .map(|(c, _, _)| c);
        if self.pressed.is_some() || !view.canvas.contains(p) || !view.image.contains(p) {
            return;
        }
        let source = view.screen_to_source(&self.doc.state, p);
        match self.tool {
            Tool::Pen | Tool::Highlighter => {
                self.pending = Some(Stroke {
                    points: vec![source],
                    color: self.color,
                    width: if self.tool == Tool::Highlighter {
                        self.width * 4.0
                    } else {
                        self.width
                    },
                    highlighter: self.tool == Tool::Highlighter,
                })
            }
            Tool::Crop => self.crop_preview = Some((source, source)),
            Tool::Eraser => {
                self.erase_before = Some(self.doc.state.clone());
                self.erase_last = Some(source);
                self.erase_segment(source, source);
            }
        }
    }

    pub fn motion(&mut self, p: Point, view: View) {
        if let Some((start, original)) = self.pan_start {
            self.pan = Point::new(original.x + p.x - start.x, original.y + p.y - start.y);
            return;
        }
        let source = view.screen_to_source(&self.doc.state, p);
        if let Some(stroke) = &mut self.pending {
            if stroke
                .points
                .last()
                .is_none_or(|last| distance(*last, source) >= 0.75)
            {
                stroke.points.push(source);
            }
        }
        if let Some((_, end)) = &mut self.crop_preview {
            *end = source;
        }
        if self.erase_before.is_some() {
            let last = self.erase_last.replace(source).unwrap_or(source);
            self.erase_segment(last, source);
        }
    }

    pub fn up(&mut self, p: Point, view: View) {
        self.motion(p, view);
        if let Some(cmd) = self.pressed.take() {
            if controls()
                .iter()
                .any(|(c, _, r)| *c == cmd && r.contains(p))
            {
                self.command(cmd, view);
            }
        }
        if let Some(stroke) = self.pending.take() {
            let old = self.doc.state.clone();
            self.doc.state.strokes.push(Arc::new(stroke));
            self.doc.record(old);
        }
        if let Some((a, b)) = self.crop_preview.take() {
            let r = BoxF::between(a, b);
            let old_crop = self.doc.state.crop;
            let left = (r.left.floor() as i32).clamp(old_crop.x, old_crop.right() as i32);
            let top = (r.top.floor() as i32).clamp(old_crop.y, old_crop.bottom() as i32);
            let right = (r.right.ceil() as i32).clamp(left, old_crop.right() as i32);
            let bottom = (r.bottom.ceil() as i32).clamp(top, old_crop.bottom() as i32);
            if right - left >= 2 && bottom - top >= 2 {
                let old = self.doc.state.clone();
                self.doc.state.crop =
                    RectPx::new(left, top, (right - left) as u32, (bottom - top) as u32);
                self.doc.record(old);
                self.fit();
            }
        }
        if let Some(old) = self.erase_before.take()
            && old.strokes.len() != self.doc.state.strokes.len()
        {
            self.doc.record(old);
        }
        self.erase_last = None;
    }

    pub fn cancel_gesture(&mut self) {
        self.pending = None;
        self.crop_preview = None;
        self.pressed = None;
        self.pan_start = None;
        self.erase_last = None;
        if let Some(old) = self.erase_before.take() {
            self.doc.state = old;
        }
    }

    fn erase_segment(&mut self, a: Point, b: Point) {
        self.doc.state.strokes.retain(|s| {
            let radius = s.width / 2.0 + self.width.max(4.0);
            !s.points
                .iter()
                .any(|q| segment_distance(*q, a, b) <= radius)
                && !s.points.windows(2).any(|seg| {
                    segments_cross(a, b, seg[0], seg[1])
                        || segment_distance(a, seg[0], seg[1]) <= radius
                        || segment_distance(b, seg[0], seg[1]) <= radius
                })
        });
    }
}

fn distance(a: Point, b: Point) -> f32 {
    (a.x - b.x).hypot(a.y - b.y)
}

fn segment_distance(p: Point, a: Point, b: Point) -> f32 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let len = dx * dx + dy * dy;
    if len <= f32::EPSILON {
        return distance(p, a);
    }
    let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / len).clamp(0.0, 1.0);
    distance(p, Point::new(a.x + t * dx, a.y + t * dy))
}

fn segments_cross(a: Point, b: Point, c: Point, d: Point) -> bool {
    fn side(a: Point, b: Point, p: Point) -> f32 {
        (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)
    }
    side(a, b, c) * side(a, b, d) < 0.0 && side(c, d, a) * side(c, d, b) < 0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor() -> Editor {
        Editor::new(Bitmap::new(100, 80).unwrap())
    }

    fn screen(editor: &Editor, x: f32, y: f32) -> Point {
        editor
            .view(900.0, 600.0)
            .source_to_screen(&editor.doc.state, Point::new(x, y))
    }

    #[test]
    fn rotated_crop_coordinates_round_trip() {
        let mut e = editor();
        e.doc.state.crop = RectPx::new(10, 15, 60, 40);
        for turns in 0..4 {
            e.doc.state.turns = turns;
            let p = Point::new(23.5, 29.0);
            let q = e.doc.state.to_source(e.doc.state.to_image(p));
            assert_eq!(p, q);
        }
    }

    #[test]
    fn strokes_erase_and_history_preserve_original() {
        let mut e = editor();
        let view = e.view(900.0, 600.0);
        e.down(screen(&e, 20.0, 20.0), view);
        e.motion(screen(&e, 60.0, 20.0), view);
        e.up(screen(&e, 60.0, 20.0), view);
        assert_eq!(e.doc.state.strokes.len(), 1);
        e.command(Command::Tool(Tool::Eraser), view);
        e.down(screen(&e, 40.0, 20.0), view);
        e.up(screen(&e, 40.0, 20.0), view);
        assert!(e.doc.state.strokes.is_empty());
        e.doc.undo();
        assert_eq!(e.doc.state.strokes.len(), 1);
        e.doc.redo();
        assert!(e.doc.state.strokes.is_empty());
        e.doc.undo();
        e.doc.undo();
        assert!(e.doc.state.strokes.is_empty());
        assert_eq!(e.doc.bitmap.width(), 100);
    }

    #[test]
    fn fast_eraser_drag_hits_strokes_between_samples() {
        let mut e = editor();
        let view = e.view(900.0, 600.0);
        e.down(screen(&e, 20.0, 40.0), view);
        e.up(screen(&e, 80.0, 40.0), view);
        e.command(Command::Tool(Tool::Eraser), view);
        e.down(screen(&e, 50.0, 15.0), view);
        e.up(screen(&e, 50.0, 65.0), view);
        assert!(e.doc.state.strokes.is_empty());
        e.doc.undo();
        assert_eq!(e.doc.state.strokes.len(), 1);
    }

    #[test]
    fn crop_rotate_undo_and_redo_are_non_destructive() {
        let mut e = editor();
        let view = e.view(900.0, 600.0);
        e.command(Command::Rotate, view);
        e.command(Command::Tool(Tool::Crop), view);
        let view = e.view(900.0, 600.0);
        e.down(screen(&e, 10.0, 10.0), view);
        e.up(screen(&e, 70.0, 60.0), view);
        let crop = e.doc.state.crop;
        assert!(crop.width < 100 && crop.height < 80);
        assert_eq!(e.doc.state.turns, 1);
        e.doc.undo();
        assert_eq!(e.doc.state.crop, RectPx::new(0, 0, 100, 80));
        e.doc.redo();
        assert_eq!(e.doc.state.crop, crop);
        assert_eq!(e.doc.bitmap.height(), 80);
    }

    #[test]
    fn highlight_cancel_zoom_and_pan() {
        let mut e = editor();
        let view = e.view(900.0, 600.0);
        e.command(Command::Tool(Tool::Highlighter), view);
        e.command(Command::Color(1), view);
        e.command(Command::Thicker, view);
        e.down(screen(&e, 20.0, 20.0), view);
        assert!(e.pending.as_ref().unwrap().highlighter);
        assert_eq!(e.pending.as_ref().unwrap().color, 1);
        e.cancel_gesture();
        assert!(e.doc.state.strokes.is_empty());
        e.command(Command::ZoomIn, view);
        let zoomed = e.view(900.0, 600.0);
        assert!(zoomed.scale > view.scale);
        e.start_pan(Point::new(400.0, 300.0), zoomed);
        e.motion(Point::new(430.0, 320.0), zoomed);
        e.end_pan();
        assert_eq!(e.pan, Point::new(30.0, 20.0));
        e.command(Command::Fit, zoomed);
        assert_eq!(e.pan, Point::new(0.0, 0.0));
        assert_eq!(e.view(900.0, 600.0).scale, view.scale);
    }
}
