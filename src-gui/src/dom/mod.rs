mod nodes;
mod text;
mod controls;

pub mod layout;
pub mod markup;
pub mod paint;
pub mod spec;
pub mod wrap;

use std::cell::RefCell;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat};
use egui::{pos2, Align, Color32, CursorIcon, FontFamily, FontId, Rect, Response, Sense, Stroke, Vec2};
use egui_taffy::{taffy, tid, LeafMeasure, MeasureWidth, Tui, TuiBuilderLogic};

use crate::html;
use crate::icons::{Icon, IconDef};
use crate::style::selector::{Chain, ACTIVE, DISABLED, EMPTY, FIRST_CHILD, FIRST_OF_TYPE, FOCUS, FOCUS_VISIBLE, HOVER, LAST_CHILD, ROOT};
use crate::style::{Computed, Cursor, Display, Env, Family, Len, NodeInfo, Position, PseudoElement, Sheet, TextAlign, WhiteSpace};
use paint::{ease, paint_box, paint_native_control, paint_outline, Visual};

pub use spec::{el, el_dyn, El};

#[derive(Clone, Debug)]
pub struct Record {
    pub path: String,
    pub rect: Rect,
    pub text: Option<String>,
    pub clips: bool,
    pub sticky: bool,
}

pub struct DomCx {
    pub images: crate::images::Images,
    pub sheet: Arc<Sheet>,
    pub env: Env,
    pub time: f64,
    pub frame: u64,
    pub record: Option<RefCell<Vec<Record>>>,
    pub rects: RefCell<std::collections::HashMap<&'static str, Rect>>,
    pub focused: std::cell::Cell<Option<&'static str>>,
    pub focus_first: std::cell::Cell<bool>,
}

#[derive(Clone)]
struct Memory {
    rect: Rect,
    children: usize,
    flow: bool,
    tight: bool,
    baseline: Option<f32>,
    height: f32,
    overflows: bool,
    drop: f32,
    from: Option<Visual>,
    to: Option<Visual>,
    started: f64,
    born: f64,
    seen: u64,
}

impl Memory {
    fn new(cx: &DomCx) -> Self {
        Self { rect: Rect::NOTHING, children: 0, flow: false, tight: false, baseline: None, height: 0.0, overflows: false, drop: 0.0, from: None, to: None, started: 0.0, born: cx.time, seen: cx.frame }
    }
}

struct Frame {
    node: NodeInfo,
    style: Arc<Computed>,
    signature: u64,
    id: egui::Id,
    children: usize,
    previous_children: Option<usize>,
    last_child: Option<NodeInfo>,
    tags_seen: Vec<&'static str>,
    color: Color32,
    path: String,
    inline_elements: usize,
    block_children: usize,
    text_children: usize,
    flow: bool,
    tight: bool,
    pending_space: bool,
    baselines: Baselines,
    prefix: Option<Prefix>,
    inline_box: bool,
    drop: f32,
}

#[derive(Clone, Default)]
struct Baselines(std::rc::Rc<std::cell::Cell<Option<(f32, f32)>>>);

impl Baselines {
    fn note(&self, first: f32, last: f32) {
        let seen = self.0.get();
        self.0.set(Some((seen.map_or(first, |(first, _)| first), last)));
    }
}

struct Prefix {
    text: String,
    format: egui::TextFormat,
    before: f32,
    after: f32,
}

pub struct Dom<'a> {
    pub tui: &'a mut Tui,
    pub cx: &'a DomCx,
    stack: Vec<Frame>,
    nodes: Vec<NodeInfo>,
    previous: Vec<Option<NodeInfo>>,
}

pub struct Out<R> {
    pub response: Option<Response>,
    pub inner: R,
    pub rect: Rect,
}

fn hash_of(parent: u64, node: &NodeInfo, previous: Option<&NodeInfo>) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    parent.hash(&mut hasher);
    node.hash(&mut hasher);
    previous.hash(&mut hasher);
    hasher.finish()
}

fn cursor_icon(cursor: Cursor) -> Option<CursorIcon> {
    Some(match cursor {
        Cursor::Pointer => CursorIcon::PointingHand,
        Cursor::Text => CursorIcon::Text,
        Cursor::NotAllowed => CursorIcon::NotAllowed,
        Cursor::Default | Cursor::Auto => return None,
    })
}

const LINK_MARK: f32 = 0.001;

const BOX_MARK: f32 = 0.0004;

fn marks_of(format: &TextFormat) -> (Option<usize>, bool) {
    let value = (format.expand_bg - 1.0) / LINK_MARK;
    let link = (value + 0.2).floor().max(0.0);
    ((link >= 1.0).then(|| link as usize - 1), value - link > 0.2)
}

fn marked_rects(galley: &egui::Galley, origin: egui::Pos2, pick: impl Fn((Option<usize>, bool)) -> Option<usize>) -> Vec<(usize, Rect)> {
    let mut marks: Vec<Option<usize>> = Vec::new();
    for section in &galley.job.sections {
        let mark = pick(marks_of(&section.format));
        let count = galley.job.text[section.byte_range.start.0..section.byte_range.end.0].chars().count();
        marks.extend(std::iter::repeat(mark).take(count));
    }
    let mut out: Vec<(usize, Rect)> = Vec::new();
    let mut index = 0usize;
    for row in &galley.rows {
        let mut current: Option<(usize, Rect)> = None;
        for glyph in &row.glyphs {
            let mark = marks.get(index).copied().flatten();
            index += 1;
            let left = origin.x + row.pos.x + glyph.pos.x;
            let area = Rect::from_min_max(pos2(left, origin.y + row.pos.y), pos2(left + glyph.advance_width, origin.y + row.pos.y + row.height()));
            match (&mut current, mark) {
                (Some((open, rect)), Some(mark)) if *open == mark => *rect = rect.union(area),
                (_, mark) => {
                    out.extend(current.take());
                    current = mark.map(|mark| (mark, area));
                }
            }
        }
        out.extend(current.take());
        if row.ends_with_newline {
            index += 1;
        }
    }
    out
}

fn link_rects(galley: &egui::Galley, origin: egui::Pos2) -> Vec<(usize, Rect)> {
    marked_rects(galley, origin, |(link, _)| link)
}

#[derive(Clone)]
struct InlineBox {
    color: Color32,
    radius: f32,
    half_height: f32,
}

pub fn text_format(style: &Computed, color: Color32) -> TextFormat {
    let mut format = TextFormat {
        font_id: FontId::new(style.font_size, if style.family == Family::Mono { FontFamily::Monospace } else { FontFamily::Proportional }),
        color,
        line_height: Some(style.line_height_px()),
        extra_letter_spacing: style.letter_spacing,
        italics: style.italic,
        ..Default::default()
    };
    if style.underline {
        format.underline = Stroke::new((style.font_size / 14.0).max(1.0), color);
    }
    if style.family == Family::Sans {
        format.coords.push("wght", style.font_weight);
    }
    format
}

fn shape_text(text: &str, style: &Computed) -> String {
    let collapsed = match style.white_space {
        WhiteSpace::Normal | WhiteSpace::Nowrap => text.split_whitespace().collect::<Vec<_>>().join(" "),
        WhiteSpace::PreLine => text.lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join("\n"),
        WhiteSpace::Pre | WhiteSpace::PreWrap => text.to_string(),
    };
    if style.uppercase {
        collapsed.to_uppercase()
    } else {
        collapsed
    }
}

const WRAP_SLACK: f32 = 1.0;
struct LineBox {
    above: f32,
    content: f32,
    ascent: f32,
    shift: f32,
    paint_shift: f32,
}

impl LineBox {
    fn of(style: &Computed) -> Self {
        let metrics = style.font_metrics();
        let size = style.font_size;
        let height = style.line_height_px();
        let ascent = (metrics.ascent * size).round();
        let descent = (metrics.descent * size).round();
        let half = ((height - (ascent + descent)) / 2.0).floor();
        let exact = (height - (metrics.ascent + metrics.descent) * size) / 2.0 + metrics.ascent * size;
        let grid = |value: f32| (value * 32.0).round() / 32.0;
        let (face_ascent, face_descent) = (grid(metrics.ascent * size), grid(metrics.descent * size));
        let painted = (face_ascent + height.round() - height + 0.5 * (height - face_ascent - face_descent)).round();
        Self { above: half + ascent, content: ascent + descent, ascent, shift: half + ascent - exact, paint_shift: half + ascent - painted }
    }
}

fn place_rows(galley: Arc<egui::Galley>, first: f32, line_height: f32) -> (Arc<egui::Galley>, f32) {
    let baseline = |row: &egui::epaint::text::PlacedRow| row.row.glyphs.first().map(|glyph| glyph.pos.y);
    let Some(usual) = galley.rows.iter().find_map(baseline) else {
        return (galley, first.round());
    };
    let wanted: Vec<f32> = galley.rows.iter().enumerate().map(|(index, row)| (first + index as f32 * line_height).round() - baseline(row).unwrap_or(usual)).collect();
    let origin = wanted[0] - galley.rows[0].pos.y;
    if galley.rows.iter().zip(&wanted).all(|(row, top)| (row.pos.y + origin - top).abs() < 0.01) {
        return (galley, origin);
    }
    let mut placed = (*galley).clone();
    for (row, top) in placed.rows.iter_mut().zip(&wanted) {
        row.pos.y = top - origin;
    }
    if let Some(last) = placed.rows.last() {
        placed.rect.max.y = placed.rect.max.y.max(last.pos.y + last.row.size.y);
    }
    placed.mesh_bounds = placed.mesh_bounds.expand(placed.rows.len() as f32 + 2.0);
    (Arc::new(placed), origin)
}

type InkKey = (char, [u16; 2], [u16; 2], [usize; 2]);

fn glyph_ink(ctx: &egui::Context, glyph: &egui::epaint::text::Glyph) -> Option<Rect> {
    static KNOWN: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<InkKey, Option<Rect>>>> = std::sync::OnceLock::new();
    let uv = glyph.uv_rect;
    if uv.is_nothing() {
        return None;
    }
    let key = (glyph.chr, uv.min, uv.max, ctx.fonts(|fonts| fonts.font_image_resolution()));
    let mut known = KNOWN.get_or_init(Default::default).lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    *known.entry(key).or_insert_with(|| covered(&ctx.fonts(|fonts| fonts.image()), uv.min, uv.max))
}

fn covered(image: &egui::ColorImage, min: [u16; 2], max: [u16; 2]) -> Option<Rect> {
    let [width, height] = image.resolution();
    let (left, top) = (usize::from(min[0]), usize::from(min[1]));
    let (right, bottom) = (usize::from(max[0]).min(width), usize::from(max[1]).min(height));
    let cover = |x: usize, y: usize| f32::from(image.pixels()[y * width + x].a()) / 255.0;
    let column = |x: usize| (top..bottom).map(|y| cover(x, y)).fold(0.0, f32::max);
    let line = |y: usize| (left..right).map(|x| cover(x, y)).fold(0.0, f32::max);
    let first_column = (left..right).find(|x| column(*x) > 0.05)?;
    let last_column = (left..right).rev().find(|x| column(*x) > 0.05)?;
    let first_line = (top..bottom).find(|y| line(*y) > 0.05)?;
    let last_line = (top..bottom).rev().find(|y| line(*y) > 0.05)?;
    Some(Rect::from_min_max(
        pos2((first_column - left) as f32 + 1.0 - column(first_column), (first_line - top) as f32 + 1.0 - line(first_line)),
        pos2((last_column - left) as f32 + column(last_column), (last_line - top) as f32 + line(last_line)),
    ))
}

fn ink_rect(ctx: &egui::Context, galley: &egui::Galley) -> Option<Rect> {
    let scale = ctx.pixels_per_point();
    let snap = |value: f32| (value * scale).round() / scale;
    let mut ink: Option<Rect> = None;
    for row in &galley.rows {
        for glyph in &row.row.glyphs {
            let Some(texels) = glyph_ink(ctx, glyph) else { continue };
            let corner = glyph.pos + glyph.uv_rect.offset;
            let corner = pos2(snap(corner.x), snap(corner.y)) + row.pos.to_vec2();
            let part = Rect::from_min_max(corner + texels.min.to_vec2() / scale, corner + texels.max.to_vec2() / scale);
            ink = Some(ink.map_or(part, |all| all.union(part)));
        }
    }
    ink
}

fn ink_centered(ctx: &egui::Context, galley: &egui::Galley, at: egui::Pos2, target: egui::Pos2) -> egui::Pos2 {
    let scale = ctx.pixels_per_point();
    let snap = |value: f32| (value * scale).round() / scale;
    let Some(ink) = ink_rect(ctx, galley) else { return at };
    let at = pos2(snap(at.x), snap(at.y));
    let shown = at + ink.center().to_vec2();
    pos2(at.x + snap(target.x - shown.x), at.y + snap(target.y - shown.y))
}

fn paint_surface(ui: &egui::Ui, painter: &egui::Painter, rect: Rect, style: &Computed, visual: &Visual) {
    if let Some(mask) = &style.mask_svg {
        paint::paint_svg(ui, rect, mask, visual.background.gamma_multiply(visual.opacity));
        return;
    }
    paint_box(painter, rect, style, visual);
    if let Some(svg) = &style.background_svg {
        let size = style.background_svg_size.map(|[w, h]| egui::vec2(w, h)).unwrap_or(rect.size());
        paint::paint_svg(ui, Rect::from_center_size(rect.center(), size), svg, Color32::WHITE.gamma_multiply(visual.opacity));
    }
}

fn inline_content_box(rect: Rect, style: &Computed) -> Rect {
    let line = LineBox::of(style);
    let slack = style.line_height_px() - line.content;
    if slack <= 0.0 || rect.height() <= slack {
        return rect;
    }
    let top = rect.top() + line.above - line.ascent;
    Rect::from_min_max(pos2(rect.left(), top), pos2(rect.right(), top + rect.height() - slack))
}

fn prepared(job: &LayoutJob, style: &Computed, max_width: f32) -> LayoutJob {
    let mut job = job.clone();
    let wraps = !matches!(style.white_space, WhiteSpace::Nowrap | WhiteSpace::Pre);
    job.wrap.max_width = if wraps { max_width } else { f32::INFINITY };
    job.halign = match style.text_align {
        TextAlign::Left => Align::Min,
        TextAlign::Center => Align::Center,
        TextAlign::Right => Align::Max,
    };
    if style.ellipsis && !wraps {
        job.wrap.max_width = max_width;
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
    }
    if let Some(rows) = style.line_clamp {
        job.wrap.max_rows = rows;
    }
    if style.break_anywhere {
        job.wrap.break_anywhere = true;
    }
    job
}

fn longest_word(ctx: &egui::Context, job: &LayoutJob) -> f32 {
    let mut widest = 0.0f32;
    for section in &job.sections {
        let text = &job.text[section.byte_range.start.0..section.byte_range.end.0];
        for word in text.split_whitespace() {
            let mut single = LayoutJob::default();
            single.append(word, 0.0, section.format.clone());
            widest = widest.max(ctx.fonts_mut(|f| f.layout_job(single)).size().x);
        }
    }
    widest
}

fn wraps_by_words(style: &Computed) -> bool {
    !matches!(style.white_space, WhiteSpace::Nowrap | WhiteSpace::Pre) && style.line_clamp.is_none() && !style.break_anywhere && !style.ellipsis
}

fn aligned(mut job: LayoutJob, style: &Computed) -> LayoutJob {
    job.halign = match style.text_align {
        TextAlign::Left => Align::Min,
        TextAlign::Center => Align::Center,
        TextAlign::Right => Align::Max,
    };
    job
}

fn measure_text(ctx: &egui::Context, job: &LayoutJob, style: &Computed, constraint: MeasureWidth) -> Vec2 {
    let size = measure_text_exact(ctx, job, style, constraint);
    if matches!(constraint, MeasureWidth::Exact(_)) {
        size
    } else {
        egui::vec2(layout::snap_up(size.x), size.y)
    }
}

fn measure_text_exact(ctx: &egui::Context, job: &LayoutJob, style: &Computed, constraint: MeasureWidth) -> Vec2 {
    if wraps_by_words(style) {
        let line = style.line_height_px();
        return match constraint {
            MeasureWidth::Exact(width) => egui::vec2(width, wrap::wrap(ctx, job, width).lines as f32 * line),
            MeasureWidth::AtMost(width) => {
                let wrapped = wrap::wrap(ctx, job, width);
                egui::vec2(wrapped.width.min(width), wrapped.lines as f32 * line)
            }
            MeasureWidth::MaxContent => {
                let wrapped = wrap::wrap(ctx, job, f32::INFINITY);
                egui::vec2(wrapped.width, wrapped.lines as f32 * line)
            }
            MeasureWidth::MinContent => {
                let narrow = wrap::wrap(ctx, job, 0.0);
                egui::vec2(narrow.min_content, narrow.lines as f32 * line)
            }
        };
    }
    let layout = |max_width: f32| {
        let mut measured = prepared(job, style, max_width);
        measured.halign = Align::Min;
        let galley = ctx.fonts_mut(|f| f.layout_job(measured));
        let size = galley.size();
        if size.y <= 0.0 {
            return size;
        }
        egui::vec2(size.x, galley.rows.len().max(1) as f32 * style.line_height_px())
    };
    let natural = |size: Vec2| size;
    let shrinkable = style.ellipsis || style.break_anywhere;
    match constraint {
        MeasureWidth::Exact(width) => egui::vec2(width, layout(width + WRAP_SLACK).y),
        MeasureWidth::AtMost(width) => {
            let size = natural(layout(width + WRAP_SLACK));
            egui::vec2(size.x.min(width), size.y)
        }
        MeasureWidth::MaxContent => natural(layout(f32::INFINITY)),
        MeasureWidth::MinContent => {
            if shrinkable {
                return egui::vec2(0.0, layout(f32::INFINITY).y);
            }
            if matches!(style.white_space, WhiteSpace::Nowrap | WhiteSpace::Pre) {
                return natural(layout(f32::INFINITY));
            }
            let width = longest_word(ctx, job).ceil();
            egui::vec2(width, layout(width + WRAP_SLACK).y)
        }
    }
}

impl<'a> Dom<'a> {
    pub fn root(tui: &'a mut Tui, cx: &'a DomCx, salt: &str) -> Self {
        let mut dom = Self { tui, cx, stack: Vec::new(), nodes: Vec::new(), previous: Vec::new() };
        let theme = if cx.env.light { "light" } else { "dark" };
        let html = NodeInfo { tag: "html", attrs: vec![("data-theme", theme)], state: ROOT, ..Default::default() };
        let body = NodeInfo { tag: "body", ..Default::default() };
        let base = Arc::new(Computed::root());
        let mut parent = base;
        let mut signature = 0u64;
        let mut path = String::new();
        for node in [html, body] {
            if !path.is_empty() {
                path.push_str(" > ");
            }
            path.push_str(node.tag);
            signature = hash_of(signature, &node, None);
            dom.nodes.push(node.clone());
            dom.previous.push(None);
            let chain = Chain { nodes: &dom.nodes, previous: &dom.previous };
            let style = cx.sheet.compute(&chain, None, &parent, signature, cx.env);
            parent = style.clone();
            dom.stack.push(Frame {
                id: egui::Id::unique(("dom", salt, node.tag)),
                path: path.clone(),
                color: style.color,
                node,
                style,
                signature,
                children: 0,
                previous_children: None,
                last_child: None,
                tags_seen: Vec::new(),
                inline_elements: 0,
                block_children: 0,
                text_children: 0,
                flow: false,
                tight: false,
                pending_space: false,
                baselines: Baselines::default(),
                prefix: None,
                inline_box: false,
                drop: 0.0,
            });
        }
        dom
    }

    pub fn virtual_parent(&mut self, element: impl Into<El>) {
        let element: El = element.into();
        let (frame, _) = self.enter(&element, 0);
        self.stack.push(frame);
    }

    pub fn ctx(&self) -> egui::Context {
        self.tui.egui_ctx().clone()
    }

    pub fn style(&self) -> &Computed {
        &self.stack[self.stack.len() - 1].style
    }

    fn memory(&self, id: egui::Id) -> Option<Memory> {
        let frame = self.cx.frame;
        self.tui.egui_ctx().data(|d| d.get_temp::<Memory>(id)).filter(|m| m.seen + 1 >= frame).map(|mut m| {
            m.seen = frame;
            m
        })
    }

    fn remember(ctx: &egui::Context, id: egui::Id, memory: Memory) {
        ctx.data_mut(|d| d.insert_temp(id, memory));
    }

    fn take_space(&mut self) -> f32 {
        let top = self.stack.len() - 1;
        if !self.stack[top].pending_space {
            return 0.0;
        }
        self.stack[top].pending_space = false;
        if !matches!(self.stack[top].style.display, Display::Block | Display::Inline | Display::InlineBlock) {
            return 0.0;
        }
        let format = text_format(&self.stack[top].style, Color32::WHITE);
        layout::snap(wrap::space_width(self.tui.egui_ctx(), &format))
    }

    fn enter(&mut self, element: &El, extra_state: u16) -> (Frame, Option<Memory>) {
        self.flush_prefix();
        let parent_index = self.stack.len() - 1;
        let (id, index, previous_sibling, first_of_type, parent_previous, parent_signature, parent_path) = {
            let parent = &mut self.stack[parent_index];
            let index = parent.children;
            parent.children += 1;
            let first_of_type = !parent.tags_seen.contains(&element.node.tag);
            if first_of_type {
                parent.tags_seen.push(element.node.tag);
            }
            let id = match element.key {
                Some(key) => parent.id.with(("k", key)),
                None => parent.id.with(index),
            };
            let path = if self.cx.record.is_some() { parent.path.clone() } else { String::new() };
            (id, index, parent.last_child.clone(), first_of_type, parent.previous_children, parent.signature, path)
        };
        let memory = self.memory(id);
        let mut node = element.node.clone();
        node.state |= extra_state;
        if index == 0 {
            node.state |= FIRST_CHILD;
        }
        if first_of_type {
            node.state |= FIRST_OF_TYPE;
        }
        if parent_previous.is_some_and(|count| count == index + 1) {
            node.state |= LAST_CHILD;
        }
        if self.cx.sheet.hover_sensitive(&node) {
            if let Some(memory) = &memory {
                if self.tui.egui_ui().rect_contains_pointer(memory.rect) {
                    node.state |= HOVER;
                }
            }
        }
        self.stack[parent_index].last_child = Some(node.clone());
        let signature = hash_of(parent_signature, &node, previous_sibling.as_ref());
        self.nodes.push(node.clone());
        self.previous.push(previous_sibling);
        let mut signature = signature;
        let style = {
            let chain = Chain { nodes: &self.nodes, previous: &self.previous };
            self.cx.sheet.compute(&chain, None, &self.stack[parent_index].style, signature, self.cx.env)
        };
        let style = if element.inline.is_empty() {
            style
        } else {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            signature.hash(&mut hasher);
            element.inline.hash(&mut hasher);
            signature = hasher.finish();
            let mut own = (*style).clone();
            let cx = crate::style::computed::ApplyCx { parent: &self.stack[parent_index].style, viewport: self.cx.env.viewport };
            for (property, value) in &element.inline {
                own.apply(property, value, &cx);
            }
            Arc::new(own)
        };
        let mut path = parent_path;
        if self.cx.record.is_some() {
            path.push_str(" > ");
            path.push_str(node.tag);
            if let Some(id) = node.id {
                path.push('#');
                path.push_str(id);
            }
            let mut classes = node.classes.clone();
            classes.sort_unstable();
            for class in classes {
                path.push('.');
                path.push_str(class);
            }
        }
        let frame = Frame {
            color: style.color,
            previous_children: memory.as_ref().map(|m| m.children),
            node,
            style,
            signature,
            id,
            children: 0,
            last_child: None,
            tags_seen: Vec::new(),
            path,
            inline_elements: 0,
            block_children: 0,
            text_children: 0,
            flow: false,
            tight: false,
            pending_space: false,
            baselines: Baselines::default(),
            prefix: None,
            inline_box: false,
            drop: 0.0,
        };
        if frame.style.display != Display::None && !matches!(frame.style.position, Position::Absolute | Position::Fixed) {
            let parent = &mut self.stack[parent_index];
            if frame.style.display.is_inline_level() {
                parent.inline_elements += 1;
            } else {
                parent.block_children += 1;
            }
        }
        (frame, memory)
    }

    fn leave(&mut self) {
        self.nodes.pop();
        self.previous.pop();
    }

    fn animate(&self, id: egui::Id, memory: &mut Memory, target: Visual, duration: f32) -> Visual {
        let now = self.cx.time;
        if duration <= 0.0 {
            memory.from = None;
            memory.to = Some(target.clone());
            return target;
        }
        let current = match (&memory.from, &memory.to) {
            (Some(from), Some(to)) => {
                let t = (((now - memory.started) as f32) / duration).clamp(0.0, 1.0);
                from.lerp(to, ease(t))
            }
            (None, Some(to)) => to.clone(),
            _ => target.clone(),
        };
        if memory.to.as_ref() != Some(&target) {
            memory.from = Some(current.clone());
            memory.to = Some(target);
            memory.started = now;
        }
        let running = memory.from.is_some() && ((now - memory.started) as f32) < duration;
        if running {
            self.tui.egui_ctx().request_repaint();
        } else {
            memory.from = None;
        }
        let _ = id;
        current
    }

    fn flush_prefix(&mut self) {
        let top = self.stack.len() - 1;
        if self.stack[top].prefix.take().is_some() {
            self.pseudo_as(PseudoElement::Before, true);
        }
    }

    fn pseudo(&mut self, which: PseudoElement) {
        self.pseudo_as(which, false);
    }

    fn pseudo_as(&mut self, which: PseudoElement, boxed: bool) {
        let frame = &self.stack[self.stack.len() - 1];
        if !self.cx.sheet.may_have(which, &frame.node) {
            return;
        }
        let style = {
            let chain = Chain { nodes: &self.nodes, previous: &self.previous };
            let signature = frame.signature ^ 0x5bd1_e995;
            self.cx.sheet.compute(&chain, Some(which), &frame.style, signature, self.cx.env)
        };
        if style.content.is_none() || style.display == Display::None {
            return;
        }
        let inline_text = which == PseudoElement::Before
            && !boxed
            && style.display == Display::Inline
            && style.position == Position::Static
            && style.width == Len::Auto
            && style.background_color.a() == 0
            && matches!(frame.style.display, Display::Block | Display::Inline | Display::InlineBlock);
        if inline_text {
            let px = |len: Len| if let Len::Px(value) = len { value } else { 0.0 };
            let prefix = Prefix { text: style.content.clone().unwrap_or_default(), format: text_format(&style, style.color), before: px(style.margin[3]), after: px(style.margin[1]) };
            let top = self.stack.len() - 1;
            self.stack[top].prefix = Some(prefix);
            return;
        }
        let id = frame.id.with(("pseudo", which as u8));
        let mut taffy_style = layout::to_taffy(&style, self.cx.env.viewport);
        if style.display.is_inline_level() && style.position == Position::Static {
            taffy_style.display = taffy::Display::Block;
        }
        let mut memory = self.memory(id).unwrap_or_else(|| Memory::new(self.cx));
        let target = Visual::of(&style);
        let visual = self.animate(id, &mut memory, target, style.max_transition());
        apply_layout_animation(&mut taffy_style, &visual);
        let content = style.content.clone().unwrap_or_default();
        let ctx = self.tui.egui_ctx().clone();
        let color = visual.color;
        let text_style = style.clone();
        self.tui.id(tid(id)).style(taffy_style).add_with_background_ui(
            |ui, container| {
                let rect = container.full_container();
                memory.rect = rect;
                memory.height = container.exact_container().height();
                if !style.visible || container.first_frame() {
                    Self::remember(&ctx, id, memory.clone());
                    return;
                }
                let rect = rect.translate(visual.translation(rect.size()));
                let mut painter = ui.painter().clone();
                painter.multiply_opacity(visual.opacity);
                if style.blur > 0.0 {
                    let glow = visual.gradient.as_ref().map(|g| g.stops[0].0).unwrap_or(visual.background);
                    let shadow = paint::ShadowPx { inset: false, offset: Vec2::ZERO, blur: style.blur * 2.0, spread: 0.0, color: glow };
                    let glow_visual = Visual { background: Color32::TRANSPARENT, gradient: None, shadows: vec![shadow], ..visual.clone() };
                    paint_box(&painter, rect, &style, &glow_visual);
                } else {
                    paint_surface(ui, &painter, rect, &style, &visual);
                }
                if !content.is_empty() {
                    let mut job = LayoutJob::default();
                    job.append(&content, 0.0, text_format(&text_style, color));
                    let galley = painter.layout_job(job);
                    let pos = rect.center() - galley.size() / 2.0;
                    painter.galley(pos, galley, color);
                }
                Self::remember(&ctx, id, memory.clone());
            },
            |_, _| (),
        );
    }

    fn inline_in_block(&self, style: &Computed) -> Option<TextAlign> {
        let frame = &self.stack[self.stack.len() - 1];
        let parent = &frame.style;
        (!frame.flow && parent.display == Display::Block && style.display.is_inline_level() && style.position == Position::Static)
            .then_some(parent.text_align)
    }

    fn line_strut(&self, child: &Computed, memory: Option<&Memory>) -> (f32, f32) {
        let parent = &self.stack[self.stack.len() - 1].style;
        if child.display == Display::Inline {
            let exact = |style: &Computed| {
                let line = LineBox::of(style);
                line.above - line.shift
            };
            let (above, own) = (exact(parent), exact(child));
            let (line, own_line) = (parent.line_height_px(), child.line_height_px());
            return ((above - own).max(0.0), above.max(own) + (line - above).max(own_line - own));
        }
        let strut = LineBox::of(parent);
        let below = parent.line_height_px() - strut.above;
        let measured = memory.filter(|m| m.rect.is_finite() && m.height > 0.0).map(|m| (m.baseline.unwrap_or(m.height), m.height));
        let (baseline, height) = match measured {
            Some(measured) => measured,
            None if child.display == Display::InlineBlock => {
                let px = |len: Len| if let Len::Px(value) = len { value } else { 0.0 };
                let baseline = child.border(0) + px(child.padding[0]) + LineBox::of(child).above;
                (baseline, baseline)
            }
            None => return (0.0, 0.0),
        };
        ((strut.above - baseline).max(0.0), strut.above.max(baseline) + below.max(height - baseline))
    }

    fn strut_below(&self) -> f32 {
        let parent = &self.stack[self.stack.len() - 1].style;
        let line = LineBox::of(parent);
        parent.line_height_px() - line.above
    }
}

#[derive(Clone, Copy)]
struct Scrollbar {
    width: f32,
    thumb: Color32,
    thumb_hover: Option<Color32>,
    track: Color32,
    radius: f32,
}

impl Scrollbar {
    fn apply(&self, style: &mut egui::Style, inset: f32) {
        let mut scroll = egui::style::ScrollStyle::solid();
        scroll.bar_width = self.width;
        scroll.bar_inner_margin = 0.0;
        scroll.bar_outer_margin = inset;
        scroll.handle_min_length = 24.0;
        scroll.fade.strength = 0.0;
        scroll.kinetic.rubber_band = false;
        style.spacing.scroll = scroll;
        let hover = self.thumb_hover.unwrap_or(self.thumb);
        let radius = egui::CornerRadius::from(self.radius);
        style.visuals.extreme_bg_color = self.track;
        for (widget, color) in [
            (&mut style.visuals.widgets.inactive, self.thumb),
            (&mut style.visuals.widgets.hovered, hover),
            (&mut style.visuals.widgets.active, hover),
        ] {
            widget.bg_fill = color;
            widget.weak_bg_fill = color;
            widget.fg_stroke.color = color;
            widget.corner_radius = radius;
        }
    }
}

fn apply_layout_animation(taffy_style: &mut taffy::Style, visual: &Visual) {
    if let Some(left) = visual.left {
        taffy_style.inset.left = taffy::prelude::length(left);
    }
    if let Some([px, percent]) = visual.width {
        taffy_style.size.width = if percent != 0.0 { taffy::prelude::percent(percent) } else { taffy::prelude::length(px) };
    }
}

fn align_in_block(taffy_style: &mut taffy::Style, style: &Computed, align: TextAlign) {
    let free = |len: Len| matches!(len, Len::Px(v) if v == 0.0);
    let auto = taffy::LengthPercentageAuto::auto;
    match align {
        TextAlign::Left => {}
        TextAlign::Center => {
            if free(style.margin[3]) {
                taffy_style.margin.left = auto();
            }
            if free(style.margin[1]) {
                taffy_style.margin.right = auto();
            }
        }
        TextAlign::Right => {
            if free(style.margin[3]) {
                taffy_style.margin.left = auto();
            }
        }
    }
}

fn shape_text_keep_edges(text: &str, style: &Computed) -> String {
    let shaped = shape_text(text, style);
    if matches!(style.white_space, WhiteSpace::Pre | WhiteSpace::PreWrap | WhiteSpace::PreLine) {
        return shaped;
    }
    let leading = text.starts_with(char::is_whitespace);
    let trailing = text.ends_with(char::is_whitespace);
    let mut out = String::with_capacity(shaped.len() + 2);
    if leading {
        out.push(' ');
    }
    out.push_str(&shaped);
    if trailing && !shaped.is_empty() {
        out.push(' ');
    }
    out
}

pub fn layer<R>(ctx: &egui::Context, cx: &DomCx, name: &str, order: egui::Order, modal: bool, f: impl FnOnce(&mut Dom<'_>) -> R) -> R {
    let window = ctx.content_rect();
    let area = egui::Area::new(egui::Id::unique(("dom-layer", name))).order(order).fixed_pos(window.min).interactable(true);
    let out = area.show(ctx, |ui| {
        ui.set_clip_rect(window);
        let mut root = ui.new_child(egui::UiBuilder::new().max_rect(window).layout(egui::Layout::top_down(Align::Min)));
        let root_style = taffy::Style {
            display: taffy::Display::Block,
            size: taffy::Size { width: taffy::prelude::length(window.width()), height: taffy::prelude::length(window.height()) },
            ..Default::default()
        };
        egui_taffy::tui(&mut root, egui::Id::unique(("dom-layer-tui", name))).reserve_space(window.size()).style(root_style).show(|tui| {
            let mut dom = Dom::root(tui, cx, name);
            f(&mut dom)
        })
    });
    if modal {
        ctx.memory_mut(|m| m.set_modal_layer(out.response.layer_id));
    }
    out.inner
}
