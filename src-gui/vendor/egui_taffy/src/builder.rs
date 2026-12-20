use super::*;

/// Helper trait to reduce code boilerplate
pub trait AsTuiBuilder<'r>: Sized {
    /// Associated builder type that will be used to create UI node
    type Builder: TuiBuilderParamsAccess<'r>
        + TuiBuilderLogic<'r>
        + AsTuiBuilder<'r, Builder = Self::Builder>;

    /// Initialize creation of tui new child node
    fn tui(self) -> Self::Builder;
}

impl<'r> AsTuiBuilder<'r> for &'r mut Tui {
    type Builder = TuiBuilder<'r>;

    #[inline]
    fn tui(self) -> Self::Builder {
        TuiBuilder {
            builder_tui: self,
            params: TuiBuilderParams {
                id: TuiId::Auto,
                style: None,
                disabled: false,
                wrap_mode: None,
                egui_style: None,
                layout: None,
                sticky: egui::Vec2b::FALSE,
                layer: None,
                stick_bottom: None,
            },
        }
    }
}

impl<'r> AsTuiBuilder<'r> for TuiBuilder<'r> {
    type Builder = Self;

    #[inline]
    fn tui(self) -> Self::Builder {
        self
    }
}

impl<'r, T> TuiBuilderLogic<'r> for T
where
    T: AsTuiBuilder<'r>,
{
    // Use default implementation
}

////////////////////////////////////////////////////////////////////////////////

/// Trait to allow users to override TuiBuilderLogic with their own logic
/// and to reuse existing logic
pub trait TuiBuilderParamsAccess<'r> {
    /// Access parameters for node currently being built
    fn params_mut(&mut self) -> &mut TuiBuilderParams;

    /// Access current inner Tui used to build new UI node
    fn builder_tui(&self) -> &Tui;

    /// Unpack parameters to build UI node
    fn unpack(self) -> TuiBuilder<'r>;
}

impl<'r> TuiBuilderParamsAccess<'r> for TuiBuilder<'r> {
    #[inline]
    fn params_mut(&mut self) -> &mut TuiBuilderParams {
        &mut self.params
    }

    #[inline]
    fn builder_tui(&self) -> &Tui {
        self.builder_tui
    }

    #[inline]
    fn unpack(self) -> TuiBuilder<'r> {
        self
    }
}

////////////////////////////////////////////////////////////////////////////////

/// Trait that implements TuiBuilder logic for child node creation in Tui UI.
pub trait TuiBuilderLogic<'r>: AsTuiBuilder<'r> + Sized {
    /// Override all child element parameters with given values
    #[inline]
    fn params(self, params: TuiBuilderParams) -> Self::Builder {
        let mut tui = self.tui();
        *tui.params_mut() = params;
        tui
    }

    /// Set child node id
    #[inline]
    fn id(self, id: impl Into<TuiId>) -> Self::Builder {
        let mut tui = self.tui();
        tui.params_mut().id = id.into();
        tui
    }

    /// Set child node style
    #[inline]
    fn style(self, style: taffy::Style) -> Self::Builder {
        let mut tui = self.tui();
        tui.params_mut().style = Some(style);
        tui
    }

    /// Set child node style to be the same as current node style
    fn reuse_style(self) -> Self::Builder {
        let mut tui = self.tui();
        tui.params_mut().style = Some(tui.builder_tui().current_style().clone());
        tui
    }

    /// Set child node id and style
    #[inline]
    fn id_style(self, id: impl Into<TuiId>, style: taffy::Style) -> Self::Builder {
        let mut tui = self.tui();
        tui.params_mut().id = id.into();
        tui.params_mut().style = Some(style);
        tui
    }

    /// Mutate child node style
    #[inline]
    fn mut_style(self, f: impl FnOnce(&mut taffy::Style)) -> Self::Builder {
        let mut tui = self.tui();
        f(tui.params_mut().style.get_or_insert_with(Default::default));
        tui
    }

    /// Set child enabled_ui egui flag
    #[inline]
    fn enabled_ui(self, enabled_ui: bool) -> Self::Builder {
        let mut tui = self.tui();
        tui.params_mut().disabled |= !enabled_ui;
        tui
    }

    /// Set child element to contain disabled [`egui::Ui`]
    ///
    /// See [`egui::Ui::disable`] for more information.
    #[inline]
    fn disabled(self) -> Self::Builder {
        let mut tui = self.tui();
        tui.params_mut().disabled = true;
        tui
    }

    /// Set child element wrap mode
    #[inline]
    fn wrap_mode(self, wrap_mode: egui::TextWrapMode) -> Self::Builder {
        let mut tui = self.tui();
        tui.params_mut().wrap_mode = Some(wrap_mode);
        tui
    }

    /// Set child element egui style
    #[inline]
    fn egui_style(self, style: Arc<egui::Style>) -> Self::Builder {
        let mut tui = self.tui();
        tui.params_mut().egui_style = Some(style);
        tui
    }

    /// Mutate child element egui style
    #[inline]
    fn mut_egui_style(self, f: impl FnOnce(&mut egui::Style)) -> Self::Builder {
        let mut tui = self.tui();

        // Unpack style efficiently
        let mut style = if let Some(style) = tui.params_mut().egui_style.take() {
            Arc::unwrap_or_clone(style)
        } else {
            tui.builder_tui().egui_ui().style().deref().clone()
        };
        f(&mut style);

        tui.params_mut().egui_style = Some(Arc::new(style));
        tui
    }

    /// Set child element egui layout
    #[inline]
    fn egui_layout(self, layout: egui::Layout) -> Self::Builder {
        let mut tui = self.tui();
        tui.params_mut().layout = Some(layout);
        tui
    }

    /// Set element as sticky in specified dimensions.
    ///
    /// Element position in specified dimensions will not be affected by ancestore `overflow: scroll` element
    /// scroll offset in specified dimension.
    #[inline]
    fn sticky(self, sticky: egui::Vec2b) -> Self::Builder {
        let mut tui = self.tui();
        tui.params_mut().sticky = sticky;
        tui
    }

    /// Paint the element and its descendants on another layer.
    #[inline]
    fn layer(self, layer: egui::LayerId) -> Self::Builder {
        let mut tui = self.tui();
        tui.params_mut().layer = Some(layer);
        tui
    }

    /// Keep the element visible at the bottom of the scrolled view.
    #[inline]
    fn stick_bottom(self, distance: f32) -> Self::Builder {
        let mut tui = self.tui();
        tui.params_mut().stick_bottom = Some(distance);
        tui
    }

    /// Add tui node as children to this node
    #[inline]
    fn add<T>(self, f: impl FnOnce(&mut Tui) -> T) -> T {
        let tui = self.tui().unpack();
        tui.builder_tui
            .add_child(tui.params, (), |tui, _| f(tui))
            .main
    }

    /// Add empty tui node as children to this node
    ///
    /// Useful to fill grid cells with empty content
    #[inline]
    fn add_empty(self) {
        self.add(|_| {})
    }

    /// Add tui node as children to this node and draw only background color
    #[inline]
    fn add_with_background_color<T>(self, f: impl FnOnce(&mut Tui) -> T) -> T {
        let tui = self.tui();

        fn background(ui: &mut egui::Ui, container: &TaffyContainerUi) {
            // TODO: Expand added to fill rounded gaps between elements
            // How to correctly fill space between elements?
            let rect = container.full_container().expand(1.);

            let _response = ui.interact(rect, ui.scope_id().with("bg"), egui::Sense::click_and_drag());
            // Background is not transparent to events

            let visuals = ui.style().visuals.noninteractive();
            let window_fill = ui.style().visuals.panel_fill;

            ui.painter()
                .rect_filled(rect, visuals.corner_radius, window_fill);
        }

        tui.add_with_background_ui(background, |tui, _| f(tui)).main
    }

    /// Add tui node as children to this node and draw popup background
    #[inline]
    fn add_with_background<T>(self, f: impl FnOnce(&mut Tui) -> T) -> T {
        let tui = self.tui().with_border_style_from_egui_style();

        fn background(ui: &mut egui::Ui, container: &TaffyContainerUi) {
            let rect = container.full_container();

            let _response = ui.interact(rect, ui.scope_id().with("bg"), egui::Sense::click_and_drag());
            // Background is not transparent to events

            let visuals = ui.style().visuals.noninteractive();
            let window_fill = ui.style().visuals.panel_fill;

            let stroke = visuals.bg_stroke;
            ui.painter().rect(
                rect,
                visuals.corner_radius,
                window_fill,
                stroke,
                egui::StrokeKind::Inside,
            );
        }

        let return_values = tui.add_with_background_ui(background, |tui, _| f(tui));
        return_values.main
    }

    /// To correctly layout element with border,
    /// set taffy style border size parameter
    /// from egui noninteractive widget visual bg_stroke width.
    fn with_border_style_from_egui_style(self) -> Self::Builder {
        let tui = self.tui();
        let border = tui
            .builder_tui()
            .egui_ui()
            .style()
            .noninteractive()
            .bg_stroke
            .width;

        tui.mut_style(|style| {
            // Allocate space for border in layout
            if style.border == Rect::zero() {
                style.border = length(border);
            }
        })
    }

    /// Add tui node as children to this node and draw simple group Frame background
    /// using styling from egui
    #[inline]
    fn add_with_border<T>(self, f: impl FnOnce(&mut Tui) -> T) -> T {
        fn background(ui: &mut egui::Ui, container: &TaffyContainerUi) {
            let visuals = ui.style().noninteractive();
            let rect = container.full_container();

            // Background is transparent to events
            let stroke = visuals.bg_stroke;
            ui.painter().rect_stroke(
                rect,
                visuals.corner_radius,
                stroke,
                egui::StrokeKind::Inside,
            );
        }

        let return_values = self
            .with_border_style_from_egui_style()
            .add_with_background_ui(background, |tui, _| f(tui));
        return_values.main
    }

    /// Add tui node as children to this node and draw simple group Frame background
    /// using styling from taffy
    #[inline]
    fn add_with_taffy_border<T>(self, f: impl FnOnce(&mut Tui) -> T) -> T {
        fn background(ui: &mut egui::Ui, container: &TaffyContainerUi) {
            let visuals = ui.style().noninteractive();
            let rect = container.full_container();
            let border = container.layout.border;

            // Background is transparent to events
            let stroke = visuals.bg_stroke;
            let bw = border.left;
            if border.left == bw && border.right == bw && border.top == bw && border.bottom == bw {
                if bw > 0. {
                    ui.painter().rect_stroke(
                        rect,
                        visuals.corner_radius,
                        egui::Stroke {
                            width: bw,
                            ..stroke
                        },
                        egui::StrokeKind::Inside,
                    );
                }
                return;
            }

            if border.bottom > 0. {
                ui.painter().hline(
                    rect.left()..=rect.right(),
                    rect.bottom() - (border.bottom / 2.).floor(),
                    egui::Stroke {
                        width: border.bottom,
                        ..stroke
                    },
                );
            }
            if border.top > 0. {
                ui.painter().hline(
                    rect.left()..=rect.right(),
                    rect.top() + (border.top / 2.).floor(),
                    egui::Stroke {
                        width: border.top,
                        ..stroke
                    },
                );
            }
            if border.left > 0. {
                ui.painter().vline(
                    rect.left() + (border.left / 2.).floor(),
                    rect.top()..=rect.bottom(),
                    egui::Stroke {
                        width: border.left,
                        ..stroke
                    },
                );
            }
            if border.right > 0. {
                ui.painter().vline(
                    rect.right() - (border.right / 2.).floor(),
                    rect.top()..=rect.bottom(),
                    egui::Stroke {
                        width: border.right,
                        ..stroke
                    },
                );
            }
        }

        let return_values = self.add_with_background_ui(background, |tui, _| f(tui));
        return_values.main
    }

    /// Add tui node with background that acts egui Collapsing header
    #[must_use = "You should check if the user clicked this with `if ….clicked() { … } "]
    fn clickable<T>(self, f: impl FnOnce(&mut Tui) -> T) -> TuiInnerResponse<T> {
        let tui = self.tui().unpack();

        fn background(ui: &mut egui::Ui, container: &TaffyContainerUi) -> Response {
            let rect = container.full_container();
            ui.interact(rect, ui.scope_id().with("bg"), egui::Sense::click())
        }

        let return_values =
            tui.builder_tui
                .add_child(tui.params, background, |tui, bg_response| {
                    setup_tui_visuals(tui, bg_response);
                    f(tui)
                });

        TuiInnerResponse {
            inner: return_values.main,
            response: return_values.background,
        }
    }

    /// Add tui node with background that acts as egui button
    #[must_use = "You should check if the user clicked this with `if ….clicked() { … } "]
    #[inline]
    fn filled_button<T>(
        self,
        target_tint_color: Option<egui::Color32>,
        f: impl FnOnce(&mut Tui) -> T,
    ) -> TuiInnerResponse<T> {
        let tui = self.with_border_style_from_egui_style().unpack();

        fn background(
            ui: &mut egui::Ui,
            container: &TaffyContainerUi,
            target_tint_color: Option<egui::Color32>,
        ) -> Response {
            let rect = container.full_container();
            let response = ui.interact(rect, ui.scope_id().with("bg"), egui::Sense::click());
            let visuals = ui.style().interact(&response);

            let stroke = visuals.bg_stroke;

            let mut bg_fill = visuals.weak_bg_fill;
            if let Some(fill) = target_tint_color {
                bg_fill = egui::ecolor::tint_color_towards(bg_fill, fill);
            }
            ui.painter().rect(
                rect,
                visuals.corner_radius,
                bg_fill,
                stroke,
                egui::StrokeKind::Inside,
            );

            response
        }

        let return_values = tui.builder_tui.add_child(
            tui.params,
            |ui: &mut egui::Ui, container: &TaffyContainerUi| {
                background(ui, container, target_tint_color)
            },
            |tui, bg_response| {
                setup_tui_visuals(tui, bg_response);

                f(tui)
            },
        );

        TuiInnerResponse {
            inner: return_values.main,
            response: return_values.background,
        }
    }

    /// Add tui node with background that acts as egui button
    #[must_use = "You should check if the user clicked this with `if ….clicked() { … } "]
    #[inline]
    fn button<T>(self, f: impl FnOnce(&mut Tui) -> T) -> TuiInnerResponse<T> {
        self.filled_button(None, f)
    }

    /// Add tui node with background that acts as selectable button
    #[must_use = "You should check if the user clicked this with `if ….clicked() { … } "]
    #[inline]
    fn selectable<T>(self, selected: bool, f: impl FnOnce(&mut Tui) -> T) -> TuiInnerResponse<T> {
        let tui = self.with_border_style_from_egui_style().unpack();

        fn background(ui: &mut egui::Ui, container: &TaffyContainerUi, selected: bool) -> Response {
            let rect = container.full_container();
            let response = ui.interact(rect, ui.scope_id().with("bg"), egui::Sense::click());

            let mut visuals = ui.style().interact_selectable(&response, selected);

            if response.hovered() && selected {
                // Add visual effect even if button is selected
                visuals.weak_bg_fill = ui.style().visuals.gray_out(visuals.weak_bg_fill);
            }

            let stroke = visuals.bg_stroke;
            ui.painter().rect(
                rect,
                visuals.corner_radius,
                visuals.weak_bg_fill,
                stroke,
                egui::StrokeKind::Inside,
            );

            response
        }

        fn background_true(ui: &mut egui::Ui, container: &TaffyContainerUi) -> Response {
            background(ui, container, true)
        }

        fn background_false(ui: &mut egui::Ui, container: &TaffyContainerUi) -> Response {
            background(ui, container, false)
        }

        let return_values = tui.builder_tui.add_child(
            tui.params,
            if selected {
                background_true
            } else {
                background_false
            },
            |tui, bg_response| {
                setup_tui_visuals(tui, bg_response);
                f(tui)
            },
        );

        TuiInnerResponse {
            inner: return_values.main,
            response: return_values.background,
        }
    }

    /// Add tui node as children to this node and draw custom background
    ///
    /// See [`TuiBuilderLogic::add_with_background`] for example
    #[inline]
    fn add_with_background_ui<FR, BR>(
        self,
        content: impl FnOnce(&mut egui::Ui, &TaffyContainerUi) -> BR,
        f: impl FnOnce(&mut Tui, &mut BR) -> FR,
    ) -> TaffyMainBackgroundReturnValues<FR, BR> {
        let tui = self.tui().unpack();
        tui.builder_tui.add_child(tui.params, content, f)
    }

    /// Add egui ui as tui leaf node
    #[inline]
    fn ui<T>(self, content: impl FnOnce(&mut Ui) -> T) -> T {
        self.ui_finite(content)
    }

    /// Add finite egui ui as tui leaf node
    #[inline]
    fn ui_finite<T>(self, content: impl FnOnce(&mut Ui) -> T) -> T {
        self.ui_manual(|ui, _params| {
            let inner = content(ui);
            TuiContainerResponse {
                inner,
                min_size: ui.min_size(),
                intrinsic_size: None,
                max_size: ui.min_size(),
                infinite: egui::Vec2b::FALSE,
                measure: None,
            }
        })
    }

    /// Add egui ui that can grow infinitely as tui leaf node
    #[inline]
    fn ui_infinite<T>(self, content: impl FnOnce(&mut Ui) -> T) -> T {
        self.ui_manual(|ui, _params| {
            let inner = content(ui);
            TuiContainerResponse {
                inner,
                min_size: ui.min_size(),
                intrinsic_size: None,
                max_size: ui.min_size(),
                infinite: egui::Vec2b::TRUE,
                measure: None,
            }
        })
    }

    /// Add egui ui as tui leaf node and provide custom information about necessary space for this
    /// node for layout calculation
    ///
    /// Useful when implementing [`TuiWidget`] trait
    #[inline]
    fn ui_manual<T>(
        self,
        content: impl FnOnce(&mut Ui, &TaffyContainerUi) -> TuiContainerResponse<T>,
    ) -> T {
        let tui = self.tui().unpack();
        tui.builder_tui.add_container(tui.params, content)
    }

    /// Add egui ui as tui leaf node whose size is calculated by the given measure function
    #[inline]
    fn ui_measured<T>(
        self,
        measure: LeafMeasure,
        content: impl FnOnce(&mut Ui, &TaffyContainerUi) -> T,
    ) -> T {
        self.ui_manual(|ui, container| {
            let inner = content(ui, container);
            TuiContainerResponse {
                inner,
                min_size: egui::Vec2::ZERO,
                intrinsic_size: None,
                max_size: egui::Vec2::ZERO,
                infinite: egui::Vec2b::FALSE,
                measure: Some(measure),
            }
        })
    }

    /// Add tui or egui widget that implements [`TuiWidget`]` as leaf node
    #[inline]
    fn ui_add<T: TuiWidget>(self, widget: T) -> T::Response {
        widget.taffy_ui(self.tui().unpack())
    }

    /// Add egui widget as leaf node and modify calculated used space information
    ///
    /// Useful when implementing [`TuiWidget`] trait
    #[inline]
    fn ui_add_manual(
        self,
        f: impl FnOnce(&mut egui::Ui) -> Response,
        transform: impl FnOnce(
            TuiContainerResponse<Response>,
            &egui::Ui,
        ) -> TuiContainerResponse<Response>,
    ) -> Response {
        self.ui_manual(|ui, _params| {
            let response = f(ui);

            let resp = TuiContainerResponse {
                min_size: response.rect.size(),
                intrinsic_size: response.intrinsic_size(),
                max_size: response.rect.size(),
                infinite: egui::Vec2b::FALSE,
                measure: None,
                inner: response,
            };

            transform(resp, ui)
        })
    }

    /// Add egui label as child node
    #[inline]
    fn label(self, text: impl Into<egui::WidgetText>) -> Response {
        egui::Label::new(text).taffy_ui(self.tui().unpack())
    }

    /// Add egui colored label as child node
    #[inline]
    fn colored_label(self, color: egui::Color32, text: impl Into<egui::RichText>) -> Response {
        egui::Label::new(text.into().color(color)).taffy_ui(self.tui().unpack())
    }

    /// Add label as child node with strong visual formatting
    #[inline]
    fn strong(self, text: impl Into<egui::RichText>) -> Response {
        egui::Label::new(text.into().strong()).taffy_ui(self.tui().unpack())
    }

    /// Add egui heading as child node
    #[inline]
    fn heading(self, text: impl Into<egui::RichText>) -> Response {
        egui::Label::new(text.into().heading()).taffy_ui(self.tui().unpack())
    }

    /// Add egui small text as child node
    #[inline]
    fn small(self, text: impl Into<egui::RichText>) -> Response {
        egui::Label::new(text.into().small()).taffy_ui(self.tui().unpack())
    }

    /// Add egui separator  as child node
    ///
    /// Seperator is drawn perpendiculary to parent element flex_direction (main_axis)
    #[inline]
    fn separator(self) -> Response {
        TaffySeparator::default().taffy_ui(self.tui().unpack())
    }
}
