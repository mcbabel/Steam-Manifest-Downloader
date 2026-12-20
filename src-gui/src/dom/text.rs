use super::*;

impl<'a> Dom<'a> {
    pub fn text(&mut self, text: impl AsRef<str>) {
        let frame = &self.stack[self.stack.len() - 1];
        let style = frame.style.clone();
        let shaped = shape_text(text.as_ref(), &style);
        if shaped.is_empty() {
            return;
        }
        let color = frame.color;
        let mut job = LayoutJob::default();
        self.take_prefix(&mut job);
        job.append(&shaped, 0.0, text_format(&style, color));
        self.text_job(job, Some(shaped));
    }

    fn take_prefix(&mut self, job: &mut LayoutJob) {
        let top = self.stack.len() - 1;
        let Some(prefix) = self.stack[top].prefix.take() else { return };
        let ctx = self.tui.egui_ctx().clone();
        if prefix.before > 0.0 {
            job.append(wrap::SPACER, 0.0, wrap::spacer(&ctx, prefix.before, &prefix.format));
        }
        job.append(&prefix.text, 0.0, prefix.format.clone());
        if prefix.after > 0.0 {
            job.append(wrap::SPACER, 0.0, wrap::spacer(&ctx, prefix.after, &prefix.format));
        }
    }

    pub fn html(&mut self, markup: impl AsRef<str>) -> Option<String> {
        let frame = &self.stack[self.stack.len() - 1];
        let base = frame.style.clone();
        let base_color = frame.color;
        let signature = frame.signature;
        let mut job = LayoutJob::default();
        self.take_prefix(&mut job);
        let ctx = self.tui.egui_ctx().clone();
        let mut inline_box: Option<InlineBox> = None;
        let mut plain = String::new();
        let mut links: Vec<String> = Vec::new();
        let mut previous_link: Option<String> = None;
        for span in html::parse(markup.as_ref()) {
            let mut style = base.clone();
            let mut color = base_color;
            let tags: Vec<&'static str> =
                [(span.link.is_some(), "a"), (span.bold, "strong"), (span.code, "code"), (span.italic, "em")].iter().filter(|(on, _)| *on).map(|(_, tag)| *tag).collect();
            let mut parent = base.clone();
            let mut sig = signature;
            let mut pushed = 0;
            for tag in tags {
                let mut node = NodeInfo { tag, ..Default::default() };
                if tag == "a" {
                    if let Some(class) = &span.link_class {
                        node.classes = class.split_whitespace().map(spec::intern).collect();
                    }
                }
                sig = hash_of(sig, &node, None);
                self.nodes.push(node);
                self.previous.push(None);
                pushed += 1;
                let chain = Chain { nodes: &self.nodes, previous: &self.previous };
                style = self.cx.sheet.compute(&chain, None, &parent, sig, self.cx.env);
                color = style.color;
                parent = style.clone();
            }
            for _ in 0..pushed {
                self.nodes.pop();
                self.previous.pop();
            }
            let text = span.text.split('\n').map(|line| shape_text_keep_edges(line, &style)).collect::<Vec<_>>().join("\n");
            let mut format = text_format(&style, color);
            format.line_height = Some(base.line_height_px().max(style.line_height_px().min(base.line_height_px())));
            let px = |len: Len| if let Len::Px(value) = len { value } else { 0.0 };
            let boxed = span.code && style.background_color.a() > 0;
            if boxed {
                let metrics = style.font_metrics();
                let radius = if let Len::Px(radius) = style.radius[0] { radius } else { 0.0 };
                inline_box = Some(InlineBox { color: style.background_color, radius, half_height: (metrics.ascent + metrics.descent) * style.font_size / 2.0 + px(style.padding[0]) });
                format.expand_bg = 1.0 + BOX_MARK;
            } else if pushed > 0 && style.background_color.a() > 0 {
                format.background = style.background_color;
            }
            match &span.link {
                Some(target) => {
                    if previous_link.as_ref() != Some(target) {
                        links.push(target.clone());
                    }
                    format.expand_bg += LINK_MARK * links.len() as f32;
                }
                None => {}
            }
            previous_link = span.link.clone();
            plain.push_str(&text);
            let (left, right) = if boxed { (px(style.padding[3]), px(style.padding[1])) } else { (0.0, 0.0) };
            if left > 0.0 {
                job.append(wrap::SPACER, 0.0, wrap::spacer(&ctx, left, &format));
            }
            job.append(&text, 0.0, format.clone());
            if right > 0.0 {
                job.append(wrap::SPACER, 0.0, wrap::spacer(&ctx, right, &format));
            }
        }
        if plain.trim().is_empty() {
            return None;
        }
        self.text_job_boxes(job, Some(plain), links, inline_box)
    }

    fn text_job(&mut self, job: LayoutJob, plain: Option<String>) {
        self.text_job_links(job, plain, Vec::new());
    }

    fn text_job_links(&mut self, job: LayoutJob, plain: Option<String>, links: Vec<String>) -> Option<String> {
        self.text_job_boxes(job, plain, links, None)
    }

    fn text_job_boxes(&mut self, job: LayoutJob, plain: Option<String>, links: Vec<String>, inline_box: Option<InlineBox>) -> Option<String> {
        let mut clicked: Option<String> = None;
        let link_id = self.stack[self.stack.len() - 1].id.with(("link", self.stack[self.stack.len() - 1].children, self.stack[self.stack.len() - 1].text_children));
        let top = self.stack.len() - 1;
        self.stack[top].text_children += 1;
        let frame = &self.stack[top];
        let style = frame.style.clone();
        let clip_gradient = style.background_clip_text.then(|| style.background_image.clone()).flatten();
        let path = if self.cx.record.is_some() { format!("{} > #text", frame.path) } else { String::new() };
        let ctx = self.tui.egui_ctx().clone();
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        job.hash(&mut hasher);
        (style.white_space as u8, style.ellipsis, style.break_anywhere, style.line_clamp, style.text_align as u8).hash(&mut hasher);
        let key = hasher.finish();
        let measure_job = job.clone();
        let measure_style = style.clone();
        let measure_ctx = ctx.clone();
        let leaf = LeafMeasure { key, measure: Arc::new(move |constraint| measure_text(&measure_ctx, &measure_job, &measure_style, constraint)) };
        let cx = self.cx;
        let selectable = style.selectable;
        let baselines = self.stack[top].baselines.clone();
        let mut leaf_style = taffy::Style::default();
        let lead = self.take_space();
        if lead > 0.0 {
            leaf_style.margin.left = taffy::prelude::length(lead);
        }
        self.tui.style(leaf_style).ui_measured(leaf, |ui, container| {
            let rect = container.full_container_without_border_and_padding();
            let width = container.unrounded_content_width();
            let laid = if wraps_by_words(&style) { aligned(wrap::wrap(ui.ctx(), &job, width).job, &style) } else { prepared(&job, &style, width + WRAP_SLACK) };
            let galley = ui.painter().layout_job(laid.clone());
            if !style.visible || container.first_frame() {
                return;
            }
            let exact_line = (style.text_align != TextAlign::Left && !style.centers_ink && !selectable && !style.ellipsis && galley.rows.len() == 1).then(|| {
                let mut left = laid;
                left.halign = Align::Min;
                let text_width = ui.painter().layout_job(left.clone()).size().x;
                let free = (width - text_width).max(0.0);
                let offset = if style.text_align == TextAlign::Center { free / 2.0 } else { free };
                if let Some(first) = left.sections.first_mut() {
                    first.leading_space += offset;
                }
                (ui.painter().layout_job(left), container.exact_container().left(), offset, text_width)
            });
            let (galley, exact_line) = match exact_line {
                Some((galley, left, offset, text_width)) => (galley, Some((left, offset, text_width))),
                None => (galley, None),
            };
            let line = LineBox::of(&style);
            let first = container.exact_content_top() + line.above;
            baselines.note(first, first + (galley.rows.len().max(1) - 1) as f32 * style.line_height_px());
            let model_top = rect.top() + line.above - line.ascent;
            let (galley, origin) = place_rows(galley, first, style.line_height_px());
            let rect = Rect::from_min_size(pos2(rect.left(), origin), rect.size());
            if let Some(record) = &cx.record {
                let (left, width) = match exact_line {
                    Some((left, offset, text_width)) => (left + offset, text_width),
                    None => {
                        let width = galley.size().x;
                        let left = match style.text_align {
                            TextAlign::Left => rect.left(),
                            TextAlign::Center => rect.center().x - width / 2.0,
                            TextAlign::Right => rect.right() - width,
                        };
                        (left, width)
                    }
                };
                let top = model_top;
                let height = (galley.rows.len().max(1) - 1) as f32 * style.line_height_px() + line.content;
                record.borrow_mut().push(Record { path, rect: Rect::from_min_size(pos2(left, top), egui::vec2(width, height)), text: plain, clips: false, sticky: false });
            }
            if selectable {
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(match style.text_align {
                    TextAlign::Left => Align::Min,
                    TextAlign::Center => Align::Center,
                    TextAlign::Right => Align::Max,
                })));
                child.add(egui::Label::new(galley).selectable(true));
                return;
            }
            let x = match (exact_line, style.text_align) {
                (Some((left, _, _)), _) => left,
                (None, TextAlign::Left) => rect.left(),
                (None, TextAlign::Center) => rect.center().x,
                (None, TextAlign::Right) => rect.right(),
            };
            let at = if style.centers_ink { ink_centered(ui.ctx(), &galley, pos2(x, rect.top()), container.parent_rect().center()) } else { pos2(x, rect.top()) };
            if !links.is_empty() {
                for (index, area) in link_rects(&galley, at) {
                    let response = ui.interact(area, link_id.with((index, area.min.y as i32)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                    if response.clicked() {
                        clicked = links.get(index).cloned();
                    }
                }
            }
            if let Some(inline_box) = &inline_box {
                for (_, area) in marked_rects(&galley, at, |(_, boxed)| boxed.then_some(0)) {
                    let middle = area.center().y;
                    let shape = Rect::from_min_max(pos2(area.left(), middle - inline_box.half_height), pos2(area.right(), middle + inline_box.half_height));
                    ui.painter().rect_filled(shape, inline_box.radius, inline_box.color);
                }
            }
            if let Some(gradient) = &clip_gradient {
                let stops = gradient.positions();
                let pair = crate::paint::Gradient { from: stops[0].1, to: stops[stops.len() - 1].1 };
                crate::paint::gradient_text(ui.painter(), at, &galley, pair);
            } else {
                ui.painter().galley(at, galley, Color32::PLACEHOLDER);
            }
        });
        clicked
    }
}
