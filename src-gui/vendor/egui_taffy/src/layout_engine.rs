use super::*;

impl Tui {
    /// Manually create Tui, user must manually allocate space in egui Ui if this method is used
    /// directly instead of helper method [`tui`]
    #[cfg_attr(
        feature = "tracing",
        tracing::instrument(level = "trace", skip(ui, root_rect, available_space, style, f))
    )]
    pub fn create<T>(
        ui: &mut Ui,
        id: egui::Id,
        root_rect: egui::Rect,
        available_space: Option<Size<AvailableSpace>>,
        style: Style,
        f: impl FnOnce(&mut Tui) -> T,
    ) -> TaffyReturn<T> {
        let ui = ui.new_child(UiBuilder::new());

        // Create stored state
        let state = ui.data_mut(|data: &mut IdTypeMap| {
            let state: Arc<parking_lot::Mutex<TaffyState>> = data
                .get_temp_mut_or_insert_with(id, || {
                    Arc::new(parking_lot::Mutex::new(TaffyState::new()))
                })
                .clone();
            state
        });
        let state = state
            .try_lock_arc()
            .expect("Each egui_taffy instance should have unique id");

        let mut this = Self {
            main_id: id,

            current_auto_id_prefix: egui::Id::unique("taffy_auto_id_"),

            ui,
            current_node: None,
            current_node_index: 0,
            current_rect: root_rect,
            current_viewport: root_rect,
            current_viewport_content: root_rect,
            taffy_container: Default::default(),
            root_rect,
            available_space,
            current_id: id,
            last_scroll_offset: egui::Vec2::ZERO,
            state,
            interactive_container_inactive_style_cache: Default::default(),
        };

        let res = this.tui().id(id).style(style).add(|state| {
            let resp = f(state);
            let container = state.recalculate();
            TaffyReturn {
                inner: resp,
                container,
            }
        });

        log::trace!(
            "Cached {} interactive styles!",
            this.interactive_container_inactive_style_cache.len()
        );

        res
    }

    /// Add taffy child node, correctly update taffy tree state
    fn add_child_node(
        &mut self,
        id: egui::Id,
        style: taffy::Style,
        sticky: egui::Vec2b,
    ) -> (NodeId, TaffyContainerUi) {
        let child_idx = self.current_node_index;
        self.current_node_index += 1;

        let mut first_frame = false;

        let state: &mut TaffyState = &mut self.state;

        let node_id = match state.id_to_node_id.entry(id) {
            std::collections::hash_map::Entry::Occupied(mut occupied_entry) => {
                let val = occupied_entry.get_mut();

                if val.keep {
                    log::error!("Taffy layout id collision!");
                }
                val.keep = true;

                let node_id = val.node_id;
                if state.taffy_tree.style(node_id).unwrap() != &style {
                    state.taffy_tree.set_style(node_id, style).unwrap();
                }
                node_id
            }
            std::collections::hash_map::Entry::Vacant(vacant_entry) => {
                first_frame = true;
                let node_id = state.taffy_tree.new_leaf(style).unwrap();
                vacant_entry.insert(NodeData {
                    node_id,
                    keep: true,
                });
                node_id
            }
        };

        if let Some(current_node) = self.current_node {
            if child_idx < state.taffy_tree.child_count(current_node) {
                // Check if child at position matches
                if state
                    .taffy_tree
                    .child_at_index(current_node, child_idx)
                    .unwrap()
                    != node_id
                {
                    // Layout has changed, remove all following children
                    //
                    // Because node one by one removal is slow if items have changed their location.
                    // Faster is to remove whole tail.
                    let count = state.taffy_tree.child_count(current_node);
                    state
                        .taffy_tree
                        .remove_children_range(current_node, child_idx..count)
                        .unwrap();

                    // Add element to the end
                    state.taffy_tree.add_child(current_node, node_id).unwrap();
                }
            } else {
                // Add element to the end
                state.taffy_tree.add_child(current_node, node_id).unwrap();
            }
        }

        let layout = *state.layout(node_id);
        let unrounded = *state.taffy_tree.unrounded_layout(node_id);
        let error = self.taffy_container.error
            + egui::vec2(
                unrounded.location.x - layout.location.x,
                unrounded.location.y - layout.location.y,
            );
        let container = TaffyContainerUi {
            layout,
            unrounded,
            error,
            parent_rect: self.current_rect,
            first_frame,
            sticky,
            last_scroll_offset: self.last_scroll_offset,
            shift: egui::Vec2::ZERO,
        };

        (node_id, container)
    }

    /// Add child taffy node to the layout with optional function to draw background
    #[inline]
    pub(super) fn add_child<FR, B>(
        &mut self,
        params: TuiBuilderParams,
        background_draw: B,
        f: impl FnOnce(&mut Tui, &mut <B as BackgroundDraw>::ReturnValue) -> FR,
    ) -> TaffyMainBackgroundReturnValues<FR, B::ReturnValue>
    where
        B: BackgroundDraw,
    {
        let mut background_slot = stackbox::Slot::VACANT;
        let mut ui_slot = stackbox::Slot::VACANT;

        self.add_child_dyn(
            params,
            background_slot.stackbox(background_draw).into_dyn(),
            ui_slot.stackbox(f).into_dyn(),
        )
    }

    fn add_child_dyn<FR, BR>(
        &mut self,
        params: TuiBuilderParams,
        background_draw: StackBoxDynBackgroundDrawDyn<BR>,
        f: StackBoxDynFnOnceTuiUi<BR, FR>,
    ) -> TaffyMainBackgroundReturnValues<FR, BR> {
        let TuiBuilderParams {
            id,
            style,
            disabled,
            wrap_mode,
            egui_style,
            layout,
            sticky,
            layer,
            stick_bottom,
        } = params;

        let style = style.unwrap_or_default();

        let id = id.resolve(self);

        let overflow_style = style.overflow;

        let (node_id, mut current_taffy_container) = self.add_child_node(id, style, sticky);

        let stored_id = self.current_id;
        let stored_node = self.current_node;
        let stored_current_node_index = self.current_node_index;
        let stored_current_rect = self.current_rect;

        std::mem::swap(&mut current_taffy_container, &mut self.taffy_container);
        let stored_taffy_container = current_taffy_container;

        if let Some(bottom) = stick_bottom {
            let natural = self.taffy_container.full_container();
            if natural.is_finite() {
                let over = natural.bottom() - (self.current_viewport.bottom() - bottom);
                let room = natural.top() - stored_current_rect.top();
                if over > 0.0 && room > 0.0 {
                    self.taffy_container.shift.y = -over.min(room);
                }
            }
        }

        let mut full_container_without_border =
            self.taffy_container.full_container_without_border();
        full_container_without_border = if full_container_without_border.any_nan() {
            self.current_rect
        } else {
            full_container_without_border
        }.round_ui();

        self.current_id = id;
        self.current_node = Some(node_id);
        self.current_node_index = 0;
        self.current_rect = self.taffy_container.full_container();

        let mut ui_builder = egui::UiBuilder::new()
            .id_salt(id.with("_ui"))
            // This does not set clipping, therefore we can still paint outside child ui
            // (on border) and avoid initialising two child user interfaces
            .max_rect(full_container_without_border);

        ui_builder.style = egui_style;
        ui_builder.layout = layout;
        ui_builder.disabled = disabled;
        ui_builder.layer_id = layer;

        if let Some(layer) = layer {
            let rect = self.current_rect;
            if rect.is_finite() && rect.is_positive() {
                self.ui.ctx().memory_mut(|memory| {
                    let fresh = !memory.areas().visible_last_frame(&layer);
                    memory.areas_mut().set_state(
                        layer,
                        egui::AreaState {
                            pivot_pos: Some(rect.min),
                            pivot: egui::Align2::LEFT_TOP,
                            size: Some(rect.size()),
                            interactable: true,
                            last_became_visible_at: None,
                        },
                    );
                    if fresh {
                        memory.areas_mut().move_to_top(layer);
                    }
                });
            }
        }

        let mut child_ui = self.ui.new_child(ui_builder);
        child_ui.expand_to_include_rect(full_container_without_border);

        if let Some(wrap_mode) = wrap_mode
            && child_ui.style().wrap_mode != Some(wrap_mode)
        {
            child_ui.style_mut().wrap_mode = Some(wrap_mode);
        }

        let mut bg = background_draw.draw_dyn(&mut child_ui, &self.taffy_container);

        let fg = {
            let mut scroll_in_directions = egui::Vec2b::FALSE;
            match overflow_style.y {
                taffy::Overflow::Visible => {
                    // Do nothing
                }
                taffy::Overflow::Clip | taffy::Overflow::Hidden | taffy::Overflow::Scroll => {
                    // Add scroll area
                    if overflow_style.y == taffy::Overflow::Scroll {
                        scroll_in_directions.y = true;
                    }

                    // Hide overflow
                    let mut clip_rect = child_ui.clip_rect();
                    clip_rect.min.y = full_container_without_border.min.y;
                    clip_rect.max.y = full_container_without_border.max.y;
                    child_ui.shrink_clip_rect(clip_rect);
                }
            }

            match overflow_style.x {
                taffy::Overflow::Visible => {
                    // Do nothing
                }
                taffy::Overflow::Clip | taffy::Overflow::Hidden | taffy::Overflow::Scroll => {
                    // Add scroll area
                    if overflow_style.x == taffy::Overflow::Scroll {
                        scroll_in_directions.x = true;
                    }

                    // Hide overflow
                    let mut clip_rect = child_ui.clip_rect();
                    clip_rect.min.x = full_container_without_border.min.x;
                    clip_rect.max.x = full_container_without_border.max.x;
                    child_ui.shrink_clip_rect(clip_rect);
                }
            }

            if scroll_in_directions.any() {
                let container_width = full_container_without_border.width();
                let container_height = full_container_without_border.height();
                let bar_style = child_ui.style().clone();
                let mut scroll = egui::ScrollArea::new(scroll_in_directions)
                    .max_height(container_height)
                    .max_width(container_width)
                    .scroll_bar_visibility(
                        egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                    );
                let wanted_key = self.current_id.with("scroll_wanted");
                if let Some(offset) = child_ui
                    .ctx()
                    .data_mut(|data| data.remove_temp::<f32>(wanted_key))
                {
                    scroll = scroll.vertical_scroll_offset(offset);
                }
                if let Some(offset) = child_ui
                    .ctx()
                    .data_mut(|data| data.remove_temp::<f32>(wanted_key.with("x")))
                {
                    scroll = scroll.horizontal_scroll_offset(offset);
                }

                if scroll_in_directions.x {
                    scroll = scroll.min_scrolled_width(container_width)
                }

                if scroll_in_directions.y {
                    scroll = scroll.min_scrolled_height(container_height)
                }

                let resp = scroll.show_viewport(&mut child_ui, |ui, viewport_rect| {
                    // Allocate expected size for scroll area to correctly calculate inner size.
                    // taffy 0.15+ scrollable_overflow_rect is relative to the padding-box
                    // scroll origin, so right/bottom are already the content extent.
                    let content = self.taffy_container.layout.scrollable_overflow_rect;
                    ui.set_min_size(
                        egui::Vec2::new(content.right, content.bottom).max(egui::Vec2::ZERO),
                    );

                    let rect = ui.min_rect();
                    let scale = ui.ctx().pixels_per_point();
                    let snapped = Pos2::new(
                        (rect.min.x * scale).round() / scale,
                        (rect.min.y * scale).round() / scale,
                    ).round_ui();
                    let nudge = snapped - rect.min;
                    let rect = rect.translate(nudge);
                    let mut offset = -viewport_rect.min.to_vec2() + nudge;

                    let stored_viewport = self.current_viewport;
                    let stored_viewport_content = self.current_viewport_content;

                    self.current_viewport = self.current_rect;
                    self.current_viewport_content = rect;
                    std::mem::swap(&mut self.last_scroll_offset, &mut offset);

                    // We need to modify current rect to take into account nonexistent
                    // borders when placing child elements
                    //
                    // taffy calculates child elements in relation to parent node
                    // (including borders)
                    self.current_rect = rect.translate(
                        -taffy_point_to_egui_pos(top_left(&self.taffy_container.layout.border))
                            .to_vec2(),
                    );

                    std::mem::swap(ui, &mut self.ui);

                    let resp = f.show_dyn(self, &mut bg);

                    std::mem::swap(ui, &mut self.ui);
                    // std::mem::swap(&mut self.current_rect, &mut rect);
                    std::mem::swap(&mut self.last_scroll_offset, &mut offset);
                    self.current_viewport_content = stored_viewport_content;
                    self.current_viewport = stored_viewport;

                    resp
                });
                wheel_glide(
                    &child_ui,
                    full_container_without_border,
                    wanted_key,
                    resp.state.clamped_offset(),
                    resp.content_size - resp.inner_rect.size(),
                    scroll_in_directions,
                );
                if scroll_in_directions.y {
                    scroll_bar(
                        &child_ui,
                        full_container_without_border,
                        &bar_style,
                        wanted_key,
                        resp.state.clamped_offset().y,
                        resp.content_size.y,
                        resp.inner_rect.height(),
                    );
                }
                resp.inner
            } else {
                std::mem::swap(&mut child_ui, &mut self.ui);
                let resp = f.show_dyn(self, &mut bg);
                std::mem::swap(&mut child_ui, &mut self.ui);
                resp
            }
        };

        let current_cnt = self.state.taffy_tree.child_count(node_id);
        if current_cnt > self.current_node_index {
            self.state
                .taffy_tree
                .remove_children_range(node_id, self.current_node_index..current_cnt)
                .unwrap();
        }

        self.current_id = stored_id;
        self.current_node = stored_node;
        self.current_node_index = stored_current_node_index;
        self.current_rect = stored_current_rect;
        self.taffy_container = stored_taffy_container;

        TaffyMainBackgroundReturnValues {
            main: fg,
            background: bg,
        }
    }

    #[inline]
    pub(super) fn add_container<T>(
        &mut self,
        params: TuiBuilderParams,
        content: impl FnOnce(&mut Ui, &TaffyContainerUi) -> TuiContainerResponse<T>,
    ) -> T {
        let mut ui_slot = stackbox::Slot::VACANT;
        self.add_container_dyn(params, ui_slot.stackbox(content).into_dyn())
    }

    /// Add egui user interface as child node in the Tui
    fn add_container_dyn<T>(
        &mut self,
        params: TuiBuilderParams,
        content: StackBoxDynFnOnceEguiUiContainer<T>,
    ) -> T {
        let fg_bg = self.add_child(params, (), |tui, _| {
            let taffy_container = &tui.taffy_container;

            let mut ui_builder = UiBuilder::new()
                .max_rect(taffy_container.full_container_without_border_and_padding().round_ui());
            if taffy_container.first_frame {
                ui_builder = ui_builder.sizing_pass().invisible();
            }
            let mut child_ui = tui.ui.new_child(ui_builder);

            let resp = content.show_dyn(&mut child_ui, taffy_container);

            let nodeid = tui.current_node.unwrap();

            let min_size = if let Some(intrinsic_size) = resp.intrinsic_size {
                resp.min_size.min(intrinsic_size).ceil()
            } else {
                resp.min_size.ceil()
            };

            let mut max_size = resp.max_size;
            max_size = max_size.max(min_size);

            let new_content = Context {
                min_size,
                max_size,
                infinite: resp.infinite,
                measure: resp.measure,
            };
            if tui.state.taffy_tree.get_node_context(nodeid) != Some(&new_content) {
                tui.state
                    .taffy_tree
                    .set_node_context(nodeid, Some(new_content))
                    .unwrap();
            }

            resp.inner
        });

        fg_bg.main
    }

    /// Check if tui layout has changed, recalculate if necessary and trigger
    /// request discard for egui to redraw the UI
    #[cfg_attr(feature = "tracing", tracing::instrument(level = "trace", skip_all))]
    fn recalculate(&mut self) -> TaffyContainerUi {
        let root_rect = self.root_rect;
        let available_space = self.available_space.unwrap_or(Size {
            width: AvailableSpace::Definite(root_rect.width()),
            height: AvailableSpace::Definite(root_rect.height()),
        });

        let current_node = self.current_node.unwrap();

        // Remove all unused nodes
        let state = self.state.deref_mut();
        state.id_to_node_id.retain(|_k, node_data| {
            if node_data.keep {
                node_data.keep = false;
                return true;
            }

            // Remove unused node
            let node_id = node_data.node_id;
            if let Some(parent) = state.taffy_tree.parent(node_id) {
                state.taffy_tree.remove_child(parent, node_id).unwrap();
            }
            state.taffy_tree.remove(node_id).unwrap();
            false
        });

        let taffy = &mut state.taffy_tree;

        if taffy.dirty(current_node).unwrap() || state.last_size != root_rect.size() {
            // let ctx = self.ui.ctx();

            state.last_size = root_rect.size();
            taffy
                .compute_layout_with_measure(
                    current_node,
                    available_space,
                    |inputs, _id, context, style| {
                        compute_leaf_layout(inputs, style, |_, _| 0.0, |known_size, available_space| {
                            let context = context.as_deref().cloned().unwrap_or(Context {
                                min_size: egui::Vec2::ZERO,
                                max_size: egui::Vec2::ZERO,
                                infinite: egui::Vec2b::FALSE,
                                measure: None,
                            });

                            if let Some(leaf) = context.measure.as_ref() {
                                let constraint = match (known_size.width, available_space.width) {
                                    (Some(width), _) => MeasureWidth::Exact(width),
                                    (None, AvailableSpace::Definite(width)) => MeasureWidth::AtMost(width),
                                    (None, AvailableSpace::MinContent) => MeasureWidth::MinContent,
                                    (None, AvailableSpace::MaxContent) => MeasureWidth::MaxContent,
                                };
                                let size = (leaf.measure)(constraint);
                                return Size {
                                    width: known_size.width.unwrap_or(size.x),
                                    height: known_size.height.unwrap_or(size.y),
                                };
                            }

                            let Context {
                                mut min_size,
                                mut max_size,
                                infinite,
                                measure: _,
                            } = context;

                            if min_size.any_nan() {
                                min_size = egui::Vec2::ZERO;
                            }
                            if max_size.any_nan() {
                                max_size = root_rect.size();
                            }

                            let max_size = egui::Vec2 {
                                x: if infinite.x {
                                    root_rect.width()
                                } else {
                                    max_size.x
                                },
                                y: if infinite.y {
                                    root_rect.height()
                                } else {
                                    max_size.y
                                },
                            };

                            let width = match available_space.width {
                                AvailableSpace::Definite(num) => {
                                    num.clamp(min_size.x, max_size.x.max(min_size.x))
                                }
                                AvailableSpace::MinContent => min_size.x,
                                AvailableSpace::MaxContent => max_size.x,
                            };
                            let height = match available_space.height {
                                AvailableSpace::Definite(num) => {
                                    num.clamp(min_size.y, max_size.y.max(min_size.y))
                                }
                                AvailableSpace::MinContent => min_size.y,
                                AvailableSpace::MaxContent => max_size.y,
                            };

                            Size { width, height }
                        })
                    },
                )
                .unwrap();
            // taffy.print_tree(current_node);

            log::trace!("Taffy recalculation done!");
            self.ui.ctx().request_discard("Taffy recalculation");
        }

        TaffyContainerUi {
            parent_rect: root_rect,
            layout: *self.state.layout(current_node),
            unrounded: *self.state.taffy_tree.unrounded_layout(current_node),
            error: egui::Vec2::ZERO,
            first_frame: false,
            sticky: egui::Vec2b::FALSE,
            last_scroll_offset: egui::Vec2::ZERO,
            shift: egui::Vec2::ZERO,
        }
    }

    /// Access underlaying egui ui
    #[inline]
    pub fn egui_ui(&self) -> &egui::Ui {
        &self.ui
    }

    /// Access underlaying egui ui
    #[inline]
    pub fn egui_ctx(&self) -> &egui::Context {
        self.ui.ctx()
    }

    /// Access underlaying egui ui
    #[inline]
    pub fn egui_ui_mut(&mut self) -> &mut egui::Ui {
        &mut self.ui
    }

    /// Calling `disable()` will cause the [`egui::Ui`] to deny all future interaction
    /// and all the widgets will draw with a gray look.
    ///
    /// Note that once disabled, there is no way to re-enable the [`egui::Ui`].
    ///
    /// Shorthand for
    /// ```ignore
    /// tui.egui_ui_mut().disable();
    /// ```
    #[inline]
    pub fn disable(&mut self) {
        self.egui_ui_mut().disable();
    }

    /// Modify underlaying egui style
    #[inline]
    pub fn egui_style_mut(&mut self) -> &mut egui::Style {
        self.ui.style_mut()
    }

    /// Initial root rect size set by the user
    ///
    /// (Used size in reality could change based on available space settings )
    #[inline]
    pub fn root_rect(&self) -> egui::Rect {
        self.root_rect
    }

    /// Retrieve and clone current taffy style
    ///
    /// Useful when need to create child nodes with the same style
    #[inline]
    pub fn current_style(&self) -> &taffy::Style {
        self.state
            .taffy_tree
            .style(self.current_node.unwrap())
            .unwrap()
    }

    /// Current Tui UI id
    #[inline]
    pub fn current_id(&self) -> egui::Id {
        self.current_id
    }

    /// Current Tui auto id prefix (used to generate unique ids)
    #[inline]
    pub fn current_auto_id_prefix(&self) -> egui::Id {
        self.current_auto_id_prefix
    }

    /// Current Tui auto id prefix (used to generate unique ids for added ui nodes)
    ///
    /// Useful to set different auto id generation pattern, if UI content changes.
    /// This helps to layout new UI fully separately from old layout.
    /// (Historical spacing does not impact new element spacing)
    #[inline]
    pub fn with_auto_id_prefix<F, R>(&mut self, mut id: egui::Id, f: F) -> R
    where
        F: FnOnce(&mut Tui) -> R,
    {
        std::mem::swap(&mut self.current_auto_id_prefix, &mut id);
        let resp = f(self);
        std::mem::swap(&mut self.current_auto_id_prefix, &mut id);
        resp
    }

    /// Last viewport rect (Full tui layout or last scrollable element)
    #[inline]
    pub fn current_viewport(&self) -> egui::Rect {
        self.current_viewport
    }

    /// Current viewport content rect (Full tui layout or last scrollable element content rect)
    #[inline]
    pub fn current_viewport_content(&self) -> egui::Rect {
        self.current_viewport_content
    }

    /// Retrieve current Tui node [`NodeId`]
    #[inline]
    pub fn current_node(&self) -> NodeId {
        // Public function is only called when current_node is initialised
        self.current_node.unwrap()
    }

    /// Retrieve layout information of current Tui node
    #[inline]
    pub fn taffy_container(&self) -> &TaffyContainerUi {
        &self.taffy_container
    }

    /// Retrieve inner state of taffy layout
    #[inline]
    pub(super) fn taffy_state(&self) -> &TaffyState {
        &self.state
    }

    /// Retrieve taffy id that was used to identify this egui_taffy instance in egui data
    #[inline]
    pub fn main_taffy_id(&self) -> egui::Id {
        self.main_id
    }
}
