use super::*;

impl<'a> Dom<'a> {
    pub fn icon(&mut self, element: impl Into<El>, def: IconDef) {
        self.icon_with(element, def, 2.0, true);
    }

    pub fn icon_with(&mut self, element: impl Into<El>, def: IconDef, stroke: f32, round: bool) {
        let mut element: El = element.into();
        if element.node.tag == "div" {
            element.node.tag = "svg";
        }
        let (frame, memory) = self.enter(&element, 0);
        self.leave();
        let style = frame.style.clone();
        if style.display == Display::None {
            return;
        }
        let baselines = self.stack[self.stack.len() - 1].baselines.clone();
        let mut taffy_style = layout::to_taffy(&style, self.cx.env.viewport);
        taffy_style.display = taffy::Display::Block;
        let lead = self.take_space();
        if lead > 0.0 {
            let own = if let Len::Px(left) = style.margin[3] { left } else { 0.0 };
            taffy_style.margin.left = taffy::prelude::length(own + lead);
        }
        if style.width == Len::Auto && style.height == Len::Auto {
            let [width, height] = element.size.unwrap_or(def.view);
            taffy_style.size = taffy::Size { width: taffy::prelude::length(width), height: taffy::prelude::length(height) };
        }
        if let Some(align) = self.inline_in_block(&style) {
            align_in_block(&mut taffy_style, &style, align);
            if let Len::Px(bottom) = style.margin[2] {
                taffy_style.margin.bottom = taffy::prelude::length(bottom + self.strut_below());
            }
        }
        let parent = &self.stack[self.stack.len() - 1];
        if parent.flow && style.vertical_shift != 0.0 {
            let height = if let Len::Px(height) = style.height { height } else { element.size.unwrap_or(def.view)[1] };
            let line = parent.style.line_height_px();
            let wanted = LineBox::of(&parent.style).above - height + style.vertical_shift;
            let shift = wanted - (line - height) / 2.0;
            let px = |len: Len| if let Len::Px(value) = len { value } else { 0.0 };
            if shift > 0.0 {
                taffy_style.margin.top = taffy::prelude::length(px(style.margin[0]) + 2.0 * shift);
            } else {
                taffy_style.margin.bottom = taffy::prelude::length(px(style.margin[2]) - 2.0 * shift);
            }
        }
        taffy_style.flex_shrink = if style.flex_shrink == 1.0 && style.width != Len::Auto { 0.0 } else { style.flex_shrink };
        let id = frame.id;
        let mut memory = memory.unwrap_or_else(|| Memory::new(self.cx));
        let target = Visual::of(&style);
        let visual = self.animate(id, &mut memory, target, style.max_transition());
        let cx = self.cx;
        let ctx = self.tui.egui_ctx().clone();
        let path = frame.path.clone();
        let time = self.cx.time;
        self.tui.id(tid(id)).style(taffy_style).add_with_background_ui(
            |ui, container| {
                let rect = container.full_container();
                memory.rect = rect;
                let exact = container.exact_container();
                memory.height = exact.height();
                baselines.note(exact.bottom(), exact.bottom());
                if !style.visible {
                    Self::remember(&ctx, id, memory.clone());
                    return;
                }
                if let Some(record) = &cx.record {
                    record.borrow_mut().push(Record { path, rect, text: None, clips: false, sticky: false });
                }
                let tint = if matches!(def.name, "app_small" | "flag_gb" | "flag_de") { Color32::WHITE } else { visual.color };
                let mut icon = Icon::new(def, tint.gamma_multiply(visual.opacity)).stroke(stroke);
                if !round {
                    icon = icon.butt();
                }
                let spinning = style.animation.as_ref().filter(|a| a.infinite && a.name.contains("spin"));
                let rect = rect.translate(visual.translation(rect.size()));
                match spinning {
                    Some(animation) => {
                        let angle = ((time / animation.duration.max(0.01) as f64) % 1.0) as f32 * std::f32::consts::TAU;
                        icon.paint_rotated(ui, rect, angle);
                        ui.ctx().request_repaint();
                    }
                    None => icon.paint(ui, rect),
                }
                Self::remember(&ctx, id, memory.clone());
            },
            |_, _| (),
        );
    }

    pub fn input(&mut self, element: impl Into<El>, value: &mut String, placeholder: &str) -> Response {
        self.input_with(element, value, placeholder, false)
    }

    pub fn input_with(&mut self, element: impl Into<El>, value: &mut String, placeholder: &str, password: bool) -> Response {
        self.edit(element.into(), value, placeholder, password, None)
    }

    pub fn textarea(&mut self, element: impl Into<El>, value: &mut String, placeholder: &str, rows: usize) -> Response {
        self.edit(element.into(), value, placeholder, false, Some(rows.max(1)))
    }

    fn edit(&mut self, mut element: El, value: &mut String, placeholder: &str, password: bool, rows: Option<usize>) -> Response {
        if element.node.tag == "div" {
            element.node.tag = "input";
        }
        let readonly = element.node.attrs.iter().any(|(name, _)| *name == "readonly");
        let parent = &self.stack[self.stack.len() - 1];
        let id = match element.key {
            Some(key) => parent.id.with(("k", key)),
            None => parent.id.with(parent.children),
        };
        let edit_id = id.with("edit");
        let ctx = self.tui.egui_ctx().clone();
        let disabled = element.node.is(crate::style::selector::DISABLED);
        let focused = ctx.memory(|m| m.has_focus(edit_id));
        let state = if focused { FOCUS | FOCUS_VISIBLE } else { 0 };
        let placeholder = placeholder.to_string();
        let mut response: Option<Response> = None;
        let out = self.node(element, None, state, |dom| {
            let frame = &dom.stack[dom.stack.len() - 1];
            let style = frame.style.clone();
            let color = frame.color;
            let hint_color = {
                let chain = Chain { nodes: &dom.nodes, previous: &dom.previous };
                let hint = dom.cx.sheet.compute(&chain, Some(PseudoElement::Placeholder), &style, frame.signature ^ 0x2545_f491, dom.cx.env);
                if dom.cx.sheet.may_have(PseudoElement::Placeholder, &frame.node) && hint.color != style.color {
                    hint.color
                } else {
                    color.gamma_multiply(0.55)
                }
            };
            let line = LineBox::of(&style);
            let row_height = style.line_height_px();
            let grip_id = edit_id.with("grip");
            let resizable = rows.is_some() && style.resize_vertical && !disabled;
            let extra = if resizable { ctx.data(|data| data.get_temp::<f32>(grip_id)).unwrap_or(0.0) } else { 0.0 };
            let height = row_height * rows.unwrap_or(1) as f32 + extra;
            let measure = LeafMeasure {
                key: height.to_bits() as u64,
                measure: Arc::new(move |constraint| match constraint {
                    MeasureWidth::Exact(width) => egui::vec2(width, height),
                    MeasureWidth::AtMost(width) => egui::vec2(width.min(180.0), height),
                    MeasureWidth::MaxContent => egui::vec2(180.0, height),
                    MeasureWidth::MinContent => egui::vec2(0.0, height),
                }),
            };
            let format = text_format(&style, color);
            let hint_format = text_format(&style, hint_color);
            let result = dom.tui.style(taffy::Style { flex_grow: 1.0, flex_shrink: 1.0, ..Default::default() }).ui_measured(measure, |ui, container| {
                let rect = container.full_container_without_border_and_padding().translate(egui::vec2(0.0, line.paint_shift));
                if !style.visible {
                    return ui.interact(Rect::NOTHING, edit_id.with("hidden"), Sense::hover());
                }
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::left_to_right(Align::Min)));
                child.set_clip_rect(rect.expand2(egui::vec2(1.0, 4.0)).intersect(ui.clip_rect()));
                let multiline = rows.is_some();
                let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap: f32| {
                    let mut job = LayoutJob::default();
                    let shown: String = if password { "\u{2022}".repeat(text.as_str().chars().count()) } else { text.as_str().to_string() };
                    job.append(&shown, 0.0, format.clone());
                    job.wrap.max_width = if multiline { wrap } else { f32::INFINITY };
                    ui.fonts_mut(|f| f.layout_job(job))
                };
                let mut hint = LayoutJob::default();
                hint.append(&placeholder, 0.0, hint_format.clone());
                let base = if multiline { egui::TextEdit::multiline(value).desired_rows(rows.unwrap_or(1)) } else { egui::TextEdit::singleline(value) };
                let edit = base
                    .id(edit_id)
                    .frame(egui::Frame::NONE)
                    .margin(egui::Margin::ZERO)
                    .desired_width(rect.width())
                    .min_size(egui::vec2(rect.width(), height))
                    .hint_text(hint)
                    .interactive(!disabled && !readonly)
                    .layouter(&mut layouter);
                let response = child.add(edit);
                if resizable {
                    let px = |len: Len| if let Len::Px(value) = len { value } else { 0.0 };
                    let corner = container.full_container_without_border_and_padding().right_bottom() + egui::vec2(px(style.padding[1]), px(style.padding[2]));
                    let grip = Rect::from_min_max(corner - egui::vec2(15.0, 15.0), corner);
                    let drag = ui.interact(grip, grip_id, Sense::drag()).on_hover_and_drag_cursor(CursorIcon::ResizeVertical);
                    if drag.dragged() {
                        let grown = (extra + drag.drag_delta().y).max(0.0);
                        ui.ctx().data_mut(|data| data.insert_temp(grip_id, grown));
                        ui.ctx().request_repaint();
                    }
                    let stroke = egui::Stroke::new(1.0, hint_color);
                    for inset in [4.0, 9.0] {
                        ui.painter().line_segment([pos2(grip.left() + inset, grip.bottom() - 2.0), pos2(grip.right() - 2.0, grip.top() + inset)], stroke);
                    }
                }
                response
            });
            response = Some(result);
        });
        let _ = out;
        match response {
            Some(response) => {
                if !disabled && !readonly && self.cx.focus_first.replace(false) {
                    response.request_focus();
                }
                response
            }
            None => self.tui.egui_ui_mut().interact(Rect::NOTHING, edit_id, Sense::hover()),
        }
    }

    pub fn markup(&mut self, source: impl AsRef<str>) -> Option<String> {
        let nodes = markup::parsed(source.as_ref());
        let mut clicked = None;
        self.markup_nodes(&nodes, &mut clicked);
        clicked
    }

    fn markup_nodes(&mut self, nodes: &[markup::Node], clicked: &mut Option<String>) {
        let mut index = 0;
        let top = self.stack.len() - 1;
        self.stack[top].tight = true;
        let inline_container = self.stack[top].style.display.is_inline_level();
        let mut first = self.stack[top].children == 0 && self.stack[top].text_children == 0;
        while index < nodes.len() {
            let mut lone_element = false;
            if markup::is_phrasing(&nodes[index]) {
                let end = (index..nodes.len()).find(|at| !markup::is_phrasing(&nodes[*at])).unwrap_or(nodes.len());
                let has_text = nodes[index..end].iter().any(|node| matches!(node, markup::Node::Text(_)) && !markup::is_blank(node));
                let has_element = nodes[index..end].iter().any(|node| matches!(node, markup::Node::El(e) if e.tag != "br"));
                lone_element = !has_text && has_element;
                if lone_element && !matches!(&nodes[index], markup::Node::El(e) if e.tag != "br") {
                    if !first || inline_container {
                        self.stack[top].pending_space = true;
                    }
                    index += 1;
                    continue;
                }
            }
            if markup::is_phrasing(&nodes[index]) && !lone_element {
                let start = index;
                while index < nodes.len() && markup::is_phrasing(&nodes[index]) {
                    index += 1;
                }
                let run = &nodes[start..index];
                if run.iter().all(markup::is_blank) {
                    if !first || inline_container {
                        self.stack[top].pending_space = true;
                    }
                    continue;
                }
                let mut html = String::new();
                markup::serialize(run, &mut html);
                if html.starts_with(char::is_whitespace) && (!first || inline_container) {
                    self.stack[top].pending_space = true;
                }
                let trailing = html.ends_with(char::is_whitespace);
                if let Some(link) = self.html(html.trim()) {
                    *clicked = Some(link);
                }
                if trailing {
                    self.stack[top].pending_space = true;
                }
                first = false;
                continue;
            }
            first = false;
            let markup::Node::El(e) = &nodes[index] else { unreachable!("text is phrasing") };
            index += 1;
            let mut element = el_dyn(&e.tag, e.attr("id"), e.attr("class").unwrap_or(""));
            for (name, value) in &e.attrs {
                match name.as_str() {
                    "class" | "id" | "data-click" | "data-context" | "data-icon" | "data-butt" | "data-stroke" | "data-hide-on-error" | "name" | "href" | "src" | "alt" | "aria-hidden" | "aria-label" => {}
                    "title" => element = element.title(value.clone()),
                    "data-key" => element = element.key(value),
                    "disabled" => element = element.state(DISABLED, true),
                    "style" => {
                        for declaration in value.split(';') {
                            if let Some((property, value)) = declaration.split_once(':') {
                                element = element.css_dyn(property.trim(), value.trim());
                            }
                        }
                    }
                    "width" | "height" => {}
                    _ => element = element.attr_dyn(name, value),
                }
            }
            if let (Some(width), Some(height)) = (e.attr("width").and_then(|v| v.parse::<f32>().ok()), e.attr("height").and_then(|v| v.parse::<f32>().ok())) {
                element = element.size(width, height);
            }
            element = element.state(EMPTY, e.children.is_empty());
            match e.tag.as_str() {
                "svg" | "icon" => {
                    if let Some(def) = e.attr("data-icon").or_else(|| e.attr("name")).and_then(crate::icons::by_name) {
                        let stroke = e.attr("data-stroke").and_then(|v| v.parse::<f32>().ok()).unwrap_or(2.0);
                        self.icon_with(element, def, stroke, e.attr("data-butt").is_none());
                    }
                }
                "img" => {
                    let hide = e.attr("data-hide-on-error").is_some();
                    self.image(element, e.attr("src").unwrap_or(""), hide);
                }
                _ => {
                    let action = e.attr("data-click").map(str::to_string).or_else(|| (e.tag == "a").then(|| e.attr("href").map(|href| format!("open:{href}"))).flatten());
                    match action {
                        Some(action) => {
                            let response = self.button(element, |dom| dom.markup_nodes(&e.children, clicked));
                            if response.clicked() {
                                *clicked = Some(action);
                            } else if response.secondary_clicked() {
                                if let Some(context) = e.attr("data-context") {
                                    *clicked = Some(context.to_string());
                                }
                            }
                        }
                        None => {
                            self.el(element, |dom| dom.markup_nodes(&e.children, clicked));
                        }
                    }
                }
            }
        }
    }

    pub fn image(&mut self, element: impl Into<El>, uri: &str, hide_on_error: bool) {
        let mut element: El = element.into();
        if element.node.tag == "div" {
            element.node.tag = "img";
        }
        let status = if uri.is_empty() { crate::images::Status::Failed } else { self.cx.images.status(uri) };
        if hide_on_error && status == crate::images::Status::Failed {
            return;
        }
        let (frame, memory) = self.enter(&element, 0);
        self.leave();
        let style = frame.style.clone();
        if style.display == Display::None {
            return;
        }
        let mut taffy_style = layout::to_taffy(&style, self.cx.env.viewport);
        let lead = self.take_space();
        if lead > 0.0 {
            let own = if let Len::Px(left) = style.margin[3] { left } else { 0.0 };
            taffy_style.margin.left = taffy::prelude::length(own + lead);
        }
        let natural = match status {
            crate::images::Status::Ready(size) => Some(size),
            _ => element.size,
        };
        if let Some([width, height]) = natural {
            match (style.width == Len::Auto, style.height == Len::Auto) {
                (true, true) => {
                    let [w, h] = element.size.unwrap_or([width, height]);
                    taffy_style.size = taffy::Size { width: taffy::prelude::length(w), height: taffy::prelude::length(h) };
                }
                (true, false) | (false, true) if height > 0.0 => taffy_style.aspect_ratio = Some(width / height),
                _ => {}
            }
        }
        if let Some(align) = self.inline_in_block(&style) {
            align_in_block(&mut taffy_style, &style, align);
        }
        let id = frame.id;
        let mut memory = memory.unwrap_or_else(|| Memory::new(self.cx));
        let target = Visual::of(&style);
        let visual = self.animate(id, &mut memory, target, style.max_transition());
        let cx = self.cx;
        let ctx = self.tui.egui_ctx().clone();
        let path = frame.path.clone();
        let uri = uri.to_string();
        self.tui.id(tid(id)).style(taffy_style).add_with_background_ui(
            |ui, container| {
                let rect = container.full_container();
                memory.rect = rect;
                memory.height = container.exact_container().height();
                if let Some(record) = &cx.record {
                    record.borrow_mut().push(Record { path, rect, text: None, clips: false, sticky: false });
                }
                if !style.visible {
                    Self::remember(&ctx, id, memory.clone());
                    return;
                }
                paint_box(ui.painter(), rect, &style, &visual);
                if let crate::images::Status::Ready([width, height]) = status {
                    let mut uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                    if style.object_fit_cover && width > 0.0 && height > 0.0 && rect.width() > 0.0 && rect.height() > 0.0 {
                        let image_ratio = width / height;
                        let box_ratio = rect.width() / rect.height();
                        if image_ratio > box_ratio {
                            let visible = box_ratio / image_ratio;
                            uv = Rect::from_min_max(pos2((1.0 - visible) / 2.0, 0.0), pos2((1.0 + visible) / 2.0, 1.0));
                        } else {
                            let visible = image_ratio / box_ratio;
                            uv = Rect::from_min_max(pos2(0.0, (1.0 - visible) / 2.0), pos2(1.0, (1.0 + visible) / 2.0));
                        }
                    }
                    let radius = paint::radius_of(&style, rect);
                    egui::Image::new(uri.as_str()).uv(uv).corner_radius(radius).tint(Color32::WHITE.gamma_multiply(visual.opacity)).paint_at(ui, rect);
                }
                Self::remember(&ctx, id, memory.clone());
            },
            |_, _| (),
        );
    }

    pub fn leaf(&mut self, element: impl Into<El>, paint: impl FnOnce(&mut egui::Ui, Rect, &Computed)) {
        let element: El = element.into();
        let (frame, memory) = self.enter(&element, 0);
        self.leave();
        let style = frame.style.clone();
        if style.display == Display::None {
            return;
        }
        let taffy_style = layout::to_taffy(&style, self.cx.env.viewport);
        let id = frame.id;
        let mut memory = memory.unwrap_or_else(|| Memory::new(self.cx));
        let target = Visual::of(&style);
        let visual = self.animate(id, &mut memory, target, style.max_transition());
        let cx = self.cx;
        let ctx = self.tui.egui_ctx().clone();
        let path = frame.path.clone();
        self.tui.id(tid(id)).style(taffy_style).add_with_background_ui(
            |ui, container| {
                let rect = container.full_container();
                memory.rect = rect;
                memory.height = container.exact_container().height();
                if let Some(record) = &cx.record {
                    record.borrow_mut().push(Record { path, rect, text: None, clips: false, sticky: false });
                }
                paint_box(ui.painter(), rect, &style, &visual);
                paint(ui, rect, &style);
                Self::remember(&ctx, id, memory.clone());
            },
            |_, _| (),
        );
    }
}
