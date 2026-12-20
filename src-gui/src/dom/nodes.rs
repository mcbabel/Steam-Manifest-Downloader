use super::*;

impl<'a> Dom<'a> {
    pub(super) fn node<R>(&mut self, element: El, sense: Option<Sense>, extra_state: u16, f: impl FnOnce(&mut Dom<'_>) -> R) -> Option<Out<R>> {
        let mut content = Some(f);
        let mut result = None;
        let out = self.node_dyn(element, sense, extra_state, &mut |dom| {
            if let Some(content) = content.take() {
                result = Some(content(dom));
            }
        })?;
        Some(Out { response: out.response, inner: result?, rect: out.rect })
    }

    fn node_dyn(&mut self, element: El, sense: Option<Sense>, extra_state: u16, f: &mut dyn FnMut(&mut Dom<'_>)) -> Option<Out<()>> {
        let (mut frame, memory) = self.enter(&element, extra_state);
        if frame.style.display == Display::None {
            self.leave();
            return None;
        }
        let align = self.inline_in_block(&frame.style);
        match align {
            Some(align) if frame.style.width == Len::Auto => {
                frame.inline_box = frame.style.display == Display::Inline;
                let (lead, height) = self.line_strut(&frame.style, memory.as_ref());
                let mut line = taffy::Style {
                    display: taffy::Display::Flex,
                    justify_content: match align {
                        TextAlign::Left => taffy::JustifyContent::FLEX_START,
                        TextAlign::Center => taffy::JustifyContent::CENTER,
                        TextAlign::Right => taffy::JustifyContent::FLEX_END,
                    },
                    ..Default::default()
                };
                if height > 0.0 {
                    line.align_items = taffy::AlignItems::FLEX_START;
                    line.padding.top = taffy::prelude::length(lead);
                    line.min_size.height = taffy::prelude::length(height);
                }
                let cx = self.cx;
                let line_id = frame.id.with("line");
                let stack = &mut self.stack;
                let nodes = &mut self.nodes;
                let previous = &mut self.previous;
                self.tui.id(tid(line_id)).style(line).add(|tui| {
                    let mut inner = Dom { tui, cx, stack: std::mem::take(stack), nodes: std::mem::take(nodes), previous: std::mem::take(previous) };
                    let out = inner.finish(frame, memory, element, sense, None, f);
                    *stack = inner.stack;
                    *nodes = inner.nodes;
                    *previous = inner.previous;
                    out
                })
            }
            other => self.finish(frame, memory, element, sense, other, f),
        }
    }

    pub(super) fn finish(&mut self, mut frame: Frame, memory: Option<Memory>, element: El, sense: Option<Sense>, align: Option<TextAlign>, f: &mut dyn FnMut(&mut Dom<'_>)) -> Option<Out<()>> {
        let style = frame.style.clone();
        let inline_box = frame.inline_box;
        let id = frame.id;
        let mut memory = memory.unwrap_or_else(|| Memory::new(self.cx));
        let born = memory.born;
        let target = Visual::of(&style);
        let mut visual = self.animate(id, &mut memory, target, style.max_transition());
        if let Some(animation) = &style.animation {
            let age = (self.cx.time - born) as f32;
            if !animation.infinite && animation.duration > 0.0 && age < animation.duration {
                let t = ease((age / animation.duration).clamp(0.0, 1.0));
                match animation.name.as_str() {
                    "fadeIn" => {
                        visual.opacity *= t;
                        visual.translate.y += 10.0 * (1.0 - t);
                    }
                    "modalIn" => {
                        visual.opacity *= t;
                        visual.translate.y += 10.0 * (1.0 - t);
                        visual.scale *= 0.95 + 0.05 * t;
                    }
                    _ => {}
                }
                self.tui.egui_ctx().request_repaint();
            }
            if animation.infinite && animation.duration > 0.0 && style.visible {
                let t = (age / animation.duration).fract();
                if animation.name.contains("spin") {
                    visual.rotate = t * std::f32::consts::TAU;
                    self.tui.egui_ctx().request_repaint();
                } else if animation.name == "pulse" {
                    let phase = if t < 0.5 { t * 2.0 } else { (1.0 - t) * 2.0 };
                    visual.opacity *= 1.0 - 0.6 * ease(phase);
                    self.tui.egui_ctx().request_repaint();
                }
            }
        }
        frame.color = visual.color;

        let mut taffy_style = layout::to_taffy(&style, self.cx.env.viewport);
        if let Some(align) = align {
            align_in_block(&mut taffy_style, &style, align);
            if frame.node.tag == "textarea" {
                let bottom = if let Len::Px(bottom) = style.margin[2] { bottom } else { 0.0 };
                taffy_style.margin.bottom = taffy::prelude::length(bottom + self.strut_below());
            }
        }
        apply_layout_animation(&mut taffy_style, &visual);
        let lead = self.take_space();
        if lead > 0.0 && style.display.is_inline_level() {
            let own = if let Len::Px(left) = style.margin[3] { left } else { 0.0 };
            taffy_style.margin.left = taffy::prelude::length(own + lead);
        }
        let px = |len: Len| if let Len::Px(value) = len { value } else { 0.0 };
        let top = self.stack.len() - 1;
        if self.stack[top].flow && style.display.is_inline_level() && style.vertical_shift != 0.0 {
            let shift = style.vertical_shift;
            if shift > 0.0 {
                taffy_style.margin.top = taffy::prelude::length(px(style.margin[0]) + 2.0 * shift);
                self.stack[top].drop = self.stack[top].drop.max(shift);
            } else {
                taffy_style.margin.bottom = taffy::prelude::length(px(style.margin[2]) - 2.0 * shift);
            }
        }
        let flows = memory.flow && matches!(style.display, Display::Block | Display::Inline | Display::InlineBlock);
        if flows && memory.drop > 0.0 {
            taffy_style.padding.bottom = taffy::prelude::length(px(style.padding[2]) + memory.drop);
        }
        if flows {
            let format = text_format(&style, style.color);
            let space = wrap::space_width(self.tui.egui_ctx(), &format);
            taffy_style.display = taffy::Display::Flex;
            taffy_style.flex_direction = taffy::FlexDirection::Row;
            let shrink_to_fit = style.display == Display::InlineBlock && style.width == Len::Auto;
            taffy_style.flex_wrap = if shrink_to_fit { taffy::FlexWrap::NoWrap } else { taffy::FlexWrap::Wrap };
            taffy_style.align_items = taffy::AlignItems::CENTER;
            taffy_style.gap.width = taffy::prelude::length(if memory.tight { 0.0 } else { layout::snap(space) });
            taffy_style.justify_content = match style.text_align {
                TextAlign::Left => taffy::JustifyContent::FLEX_START,
                TextAlign::Center => taffy::JustifyContent::CENTER,
                TextAlign::Right => taffy::JustifyContent::FLEX_END,
            };
        }
        frame.flow = flows;
        let transformed = visual.translate != Vec2::ZERO || visual.translate_fraction != Vec2::ZERO || visual.scale != 1.0;
        let popup = matches!(style.position, Position::Absolute | Position::Fixed) && style.z_index.is_some_and(|z| z >= 20);
        let popup_layer = egui::LayerId::new(egui::Order::Tooltip, id.with("popup"));
        let layer = if popup { popup_layer } else { self.tui.egui_ui().layer_id() };
        let ctx = self.tui.egui_ctx().clone();
        let start = transformed.then(|| ctx.graphics(|g| g.get(layer).map_or(egui::layers::ShapeIdx(0), |l| l.next_idx())));
        let cx = self.cx;
        let path = frame.path.clone();
        let label = element.label.clone();
        let title = element.title.clone();
        let cursor = cursor_icon(style.cursor);
        let outline_style = style.clone();
        let outline_visual = visual.clone();
        let opacity = visual.opacity;
        let mut seen_rect = Rect::NOTHING;
        let mut seen_exact = Rect::NOTHING;
        let checked = frame.node.is(crate::style::selector::CHECKED);
        let scrolls = style.overflow.iter().any(|o| *o == crate::style::Overflow::Auto);
        let clips = style.overflow.iter().any(|o| *o != crate::style::Overflow::Visible);
        let sense = sense.or_else(|| (style.position == Position::Sticky).then(Sense::click));
        let bar = scrolls.then(|| self.scrollbar(&frame));
        if let Some(bar) = bar.as_ref().filter(|_| memory.overflows && style.overflow[1] == crate::style::Overflow::Auto) {
            taffy_style.scrollbar_width = bar.width;
        }
        let mut overflows = memory.overflows;
        let stack = &mut self.stack;
        let nodes = &mut self.nodes;
        let previous = &mut self.previous;
        stack.push(frame);
        let mut builder = self.tui.id(tid(id)).style(taffy_style);
        if popup {
            builder = builder.layer(popup_layer);
        }
        let sticky_bottom = (style.position == Position::Sticky).then(|| if let Len::Px(bottom) = style.inset[2] { Some(bottom) } else { None }).flatten();
        if let Some(bottom) = sticky_bottom {
            builder = builder.stick_bottom(bottom);
        }
        if let Some(bar) = bar {
            let inset = style.radius[1].px().unwrap_or_default().max(style.radius[2].px().unwrap_or_default());
            builder = builder.mut_egui_style(move |egui_style| bar.apply(egui_style, inset));
        }
        let out = builder.add_with_background_ui(
            |ui, container| {
                let rect = container.full_container();
                seen_rect = rect;
                seen_exact = container.exact_container();
                if scrolls {
                    let layout = container.layout();
                    let room = layout.size.height - layout.border.top - layout.border.bottom;
                    overflows = layout.scrollable_overflow_rect.bottom > room + 0.5;
                }
                if opacity < 1.0 {
                    ui.multiply_opacity(opacity);
                }
                let shown = if inline_box { inline_content_box(rect, &style) } else { rect };
                if style.visible {
                    paint_surface(ui, ui.painter(), shown, &style, &visual);
                    if style.native_control != 0 {
                        paint_native_control(ui.painter(), rect, &style, checked, visual.opacity);
                    }
                }
                if let Some(record) = cx.record.as_ref().filter(|_| style.visible) {
                    record.borrow_mut().push(Record { path, rect: shown, text: None, clips, sticky: style.position == Position::Sticky });
                }
                let response = sense.filter(|_| style.pointer_events && style.visible).map(|sense| {
                    let mut response = ui.interact(rect, id.with("hit"), sense);
                    if let Some(label) = &label {
                        let label = label.clone();
                        response.widget_info(move || egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
                    }
                    if let Some(icon) = cursor {
                        response = response.on_hover_cursor(icon);
                    }
                    if let Some(title) = &title {
                        response = response.on_hover_text(title.clone());
                    }
                    response
                });
                if response.is_none() {
                    if let (Some(title), true) = (&title, ui.rect_contains_pointer(rect)) {
                        ui.interact(rect, id.with("tip"), Sense::hover()).on_hover_text(title.clone());
                    }
                }
                response
            },
            |tui, _| {
                let mut inner = Dom { tui, cx, stack: std::mem::take(stack), nodes: std::mem::take(nodes), previous: std::mem::take(previous) };
                inner.pseudo(PseudoElement::Before);
                let result = f(&mut inner);
                inner.flush_prefix();
                inner.pseudo(PseudoElement::After);
                *stack = inner.stack;
                *nodes = inner.nodes;
                *previous = inner.previous;
                result
            },
        );
        let frame = self.stack.pop().expect("frame");
        self.leave();
        if outline_style.outline_width > 0.0 {
            paint_outline(self.tui.egui_ui().painter(), seen_rect, &outline_style, &outline_visual);
        }
        if let Some(start) = start.filter(|_| seen_rect.is_finite()) {
            let pivot = seen_rect.center().to_vec2();
            let transform = egui::emath::TSTransform::from_translation(visual.translation(seen_rect.size()) + pivot)
                * egui::emath::TSTransform::from_scaling(visual.scale)
                * egui::emath::TSTransform::from_translation(-pivot);
            ctx.graphics_mut(|g| {
                let list = g.entry(layer);
                let end = list.next_idx();
                list.transform_range(start, end, transform);
            });
        }
        if element.scroll && seen_rect.is_finite() {
            self.tui.egui_ui().scroll_to_rect(seen_rect, None);
        }
        memory.rect = seen_rect;
        memory.overflows = overflows;
        memory.children = frame.children;
        if let Some(name) = element.track.or(frame.node.id) {
            self.cx.rects.borrow_mut().insert(name, seen_rect);
        }
        if seen_rect.is_finite() && style.display != Display::None && !matches!(style.position, Position::Absolute | Position::Fixed) {
            let own = frame.baselines.0.get().map(|(first, last)| if matches!(style.display, Display::Flex | Display::InlineFlex | Display::Grid) { first } else { last });
            let line = own.unwrap_or(seen_exact.bottom());
            let top = self.stack.len() - 1;
            self.stack[top].baselines.note(line, line);
            memory.height = seen_exact.height();
            let relative = own.map(|line| line - seen_exact.top());
            let moved = match (relative, memory.baseline) {
                (Some(now), Some(before)) => (now - before).abs() > 0.5,
                (None, None) => false,
                _ => true,
            };
            if moved {
                memory.baseline = relative;
                if style.display.is_inline_level() {
                    ctx.request_discard("inline baseline");
                }
            }
        }
        let flow = frame.inline_elements >= 1 && frame.block_children == 0 && frame.inline_elements + frame.text_children >= 2;
        if flow != memory.flow || frame.tight != memory.tight || (frame.drop - memory.drop).abs() > 0.1 {
            memory.flow = flow;
            memory.tight = frame.tight;
            memory.drop = frame.drop;
            ctx.request_discard("inline flow");
        }
        if frame.pending_space && frame.style.display.is_inline_level() {
            let top = self.stack.len() - 1;
            self.stack[top].pending_space = true;
        }
        Self::remember(&ctx, id, memory);
        Some(Out { response: out.background, inner: out.main, rect: seen_rect })
    }

    fn scrollbar(&mut self, frame: &Frame) -> Scrollbar {
        let mut bar = Scrollbar { width: 8.0, thumb: Color32::from_rgba_unmultiplied(128, 128, 128, 90), thumb_hover: None, track: Color32::TRANSPARENT, radius: 4.0 };
        self.nodes.push(frame.node.clone());
        self.previous.push(None);
        for which in [PseudoElement::Scrollbar, PseudoElement::ScrollbarThumb, PseudoElement::ScrollbarTrack] {
            if !self.cx.sheet.may_have(which, &frame.node) {
                continue;
            }
            let chain = Chain { nodes: &self.nodes, previous: &self.previous };
            let style = self.cx.sheet.compute(&chain, Some(which), &frame.style, frame.signature ^ 0x9747_b28c, self.cx.env);
            match which {
                PseudoElement::Scrollbar => {
                    if let Len::Px(width) = style.width {
                        bar.width = width;
                    }
                }
                PseudoElement::ScrollbarThumb => {
                    bar.thumb = style.background_color;
                    if let Len::Px(radius) = style.radius[0] {
                        bar.radius = radius;
                    }
                }
                _ => bar.track = style.background_color,
            }
        }
        let mut hovered = frame.node.clone();
        hovered.state |= HOVER;
        if self.cx.sheet.may_have(PseudoElement::ScrollbarThumb, &hovered) {
            let last = self.nodes.len() - 1;
            self.nodes[last] = hovered;
            let chain = Chain { nodes: &self.nodes, previous: &self.previous };
            let style = self.cx.sheet.compute(&chain, Some(PseudoElement::ScrollbarThumb), &frame.style, frame.signature ^ 0x1b87_3593, self.cx.env);
            bar.thumb_hover = Some(style.background_color);
        }
        self.nodes.pop();
        self.previous.pop();
        bar
    }

    pub fn el<R>(&mut self, element: impl Into<El>, f: impl FnOnce(&mut Dom<'_>) -> R) -> Option<R> {
        self.node(element.into(), None, 0, f).map(|out| out.inner)
    }

    pub fn empty(&mut self, element: impl Into<El>) {
        self.node(element.into(), None, 0, |_| ());
    }

    pub fn hit<R>(&mut self, element: impl Into<El>, sense: Sense, f: impl FnOnce(&mut Dom<'_>) -> R) -> Option<Out<R>> {
        self.node(element.into(), Some(sense), 0, f)
    }

    pub fn button<R>(&mut self, element: impl Into<El>, f: impl FnOnce(&mut Dom<'_>) -> R) -> Response {
        let mut content = Some(f);
        self.button_dyn(element.into(), &mut |dom| {
            if let Some(content) = content.take() {
                content(dom);
            }
        })
    }

    fn button_dyn(&mut self, element: El, f: &mut dyn FnMut(&mut Dom<'_>)) -> Response {
        let parent = &self.stack[self.stack.len() - 1];
        let id = match element.key {
            Some(key) => parent.id.with(("k", key)),
            None => parent.id.with(parent.children),
        };
        let hit = id.with("hit");
        let ctx = self.tui.egui_ctx().clone();
        let disabled = element.node.is(crate::style::selector::DISABLED);
        let mut state = 0;
        if !disabled {
            if ctx.memory(|m| m.has_focus(hit)) {
                state |= FOCUS;
                if let Some(name) = element.node.id {
                    self.cx.focused.set(Some(name));
                }
                if ctx.input(|i| !i.pointer.any_down()) && ctx.data(|d| d.get_temp::<bool>(egui::Id::unique("dom-keyboard-focus")).unwrap_or(false)) {
                    state |= FOCUS_VISIBLE;
                }
            }
            if ctx.is_being_dragged(hit) || ctx.read_response(hit).is_some_and(|r| r.is_pointer_button_down_on()) {
                state |= ACTIVE;
            }
        }
        let sense = if disabled { Sense::hover() } else { Sense::click() };
        let focusable = !disabled && matches!(element.node.tag, "button" | "a");
        match self.node_dyn(element, Some(sense), state, f) {
            Some(Out { response: Some(response), .. }) => {
                if focusable && self.cx.focus_first.replace(false) {
                    response.request_focus();
                }
                response
            }
            _ => self.tui.egui_ui_mut().interact(Rect::NOTHING, hit, Sense::hover()),
        }
    }
}
