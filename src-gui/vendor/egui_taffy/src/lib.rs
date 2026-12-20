#![warn(missing_docs)]
#![doc = include_str!("../README.md")]

use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use egui::emath::GuiRounding;
use egui::util::IdTypeMap;
use egui::{AsIdSalt, Pos2, Response, Ui, UiBuilder};
use parking_lot::{ArcMutexGuard, RawMutex};
use taffy::compute_leaf_layout;
use taffy::prelude::*;
use widgets::TaffySeparator;

////////////////////////////////////////////////////////////////////////////////

pub use taffy;

mod layout_engine;
mod builder;

pub use builder::{AsTuiBuilder, TuiBuilderLogic, TuiBuilderParamsAccess};

/// Widgets built combining multiple taffy nodes
pub mod widgets;

/// Implemets functionality for egui widgets to be used as taffy leaf containers
mod egui_widgets;

/// Helper functionality for virtual elements
pub mod virtual_tui;

/// Custom background implementations to paint UI node backgrounds
pub mod bg;

/// Helper function to initialize taffy layout
pub fn tui(ui: &mut egui::Ui, id: impl Into<egui::Id>) -> TuiInitializer<'_> {
    TuiInitializer {
        ui,
        id: id.into(),
        allocated_rect: None,
        available_space: Size {
            width: AvailableSpace::MinContent,
            height: AvailableSpace::MinContent,
        },
        style: Default::default(),
        known_size: Size {
            width: None,
            height: None,
        },
    }
}

/// Egui tui initialization helper to reserve/allocate necessary space
#[must_use]
pub struct TuiInitializer<'a> {
    ui: &'a mut egui::Ui,
    allocated_rect: Option<egui::Rect>,
    available_space: Size<AvailableSpace>,
    known_size: Size<Option<f32>>,
    style: taffy::Style,
    id: egui::Id,
}

impl<'a> TuiInitializer<'a> {
    /// Place ui in already allocated rectangle
    pub fn with_allocated_rect(mut self, rect: egui::Rect) -> TuiInitializer<'a> {
        self.allocated_rect = Some(rect);
        self.available_space = Size {
            width: AvailableSpace::Definite(rect.width()),
            height: AvailableSpace::Definite(rect.height()),
        };
        self
    }

    /// Reserve space
    pub fn reserve_space(self, space: egui::Vec2) -> TuiInitializer<'a> {
        self.reserve_width(space.x).reserve_height(space.y)
    }

    /// Reserve specific width for tui
    pub fn reserve_width(mut self, width: f32) -> TuiInitializer<'a> {
        self.ui.set_min_width(width);
        self.available_space.width = AvailableSpace::Definite(width);
        self.known_size.width = Some(width);
        self
    }

    /// Reserve specific height for tui
    pub fn reserve_height(mut self, height: f32) -> TuiInitializer<'a> {
        self.ui.set_min_height(height);
        self.available_space.height = AvailableSpace::Definite(height);
        self.known_size.height = Some(height);
        self
    }

    /// Reserve all available width
    pub fn reserve_available_space(self) -> TuiInitializer<'a> {
        self.reserve_available_width().reserve_available_height()
    }

    /// Reserve all available width
    pub fn reserve_available_width(self) -> TuiInitializer<'a> {
        let width = self.ui.available_size().x;
        self.reserve_width(width)
    }

    /// Reserve all available height
    pub fn reserve_available_height(self) -> TuiInitializer<'a> {
        let height = self.ui.available_size().y;
        self.reserve_height(height)
    }

    /// Set custom sizing constraints for taffy layouting algorithm for available space
    pub fn with_available_space(
        mut self,
        available_space: Size<AvailableSpace>,
    ) -> TuiInitializer<'a> {
        self.available_space = available_space;
        self
    }

    /// Set root container style
    pub fn style(mut self, style: taffy::Style) -> TuiInitializer<'a> {
        self.style = style;
        self
    }

    /// Show tui
    pub fn show<T>(self, f: impl FnOnce(&mut Tui) -> T) -> T {
        let ui = self.ui;
        let output = Tui::create(
            ui,
            self.id,
            ui.available_rect_before_wrap(),
            Some(self.available_space),
            self.style,
            f,
        );

        if self.allocated_rect.is_none() {
            // Space was not allocated yet, allocate used space
            let content = output.container.layout.scrollable_overflow_rect;
            ui.allocate_space(egui::Vec2 {
                x: content.right,
                y: content.bottom,
            });
        }
        output.inner
    }
}

/// Tui (Egui Taffy UI) is used to place ui nodes and set their id, style configuration
pub struct Tui {
    main_id: egui::Id,

    ui: egui::Ui,

    current_auto_id_prefix: egui::Id,

    current_id: egui::Id,
    current_node: Option<NodeId>,
    current_node_index: usize,
    current_viewport: egui::Rect,
    current_viewport_content: egui::Rect,
    current_rect: egui::Rect,
    taffy_container: TaffyContainerUi,

    last_scroll_offset: egui::Vec2,

    root_rect: egui::Rect,
    available_space: Option<Size<AvailableSpace>>,

    state: ArcMutexGuard<RawMutex, TaffyState>,

    /// Due to how egui style works with deeply nested structures,
    /// to avoid large amount of [`egui::Style`]` copies
    /// we can cache some style changes
    interactive_container_inactive_style_cache:
        HashMap<(*const egui::Style, InteractiveElementVisualCacheKey), Arc<egui::Style>>,
}


/// Tui returned information about final layout of the Tui
///
/// Can be used to allocate necessary space in parent egui::Ui
pub struct TaffyReturn<T> {
    /// Value returned by closure
    pub inner: T,
    /// Container layout information
    pub container: TaffyContainerUi,
}

/// Sizing context retrieved from Tui layout leaf nodes (egui widgets or child egui::Ui)
///
/// Used to calculate final layout in taffy layout calculations
#[derive(PartialEq, Default, Clone)]
pub struct Context {
    min_size: egui::Vec2,
    max_size: egui::Vec2,
    infinite: egui::Vec2b,
    measure: Option<LeafMeasure>,
}

/// Width constraint handed to a [`LeafMeasure`] function
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MeasureWidth {
    /// Lay out for exactly this width
    Exact(f32),
    /// Lay out for at most this width
    AtMost(f32),
    /// Smallest width the content can take without overflowing
    MinContent,
    /// Width the content takes when nothing limits it
    MaxContent,
}

/// Function type used by [`LeafMeasure`]
pub type LeafMeasureFn = dyn Fn(MeasureWidth) -> egui::Vec2 + Send + Sync;

/// Exact size function for a leaf node, called by taffy while the layout is calculated.
///
/// Two measures are considered equal when their keys are equal, the key has to change
/// whenever the measured content changes.
#[derive(Clone)]
pub struct LeafMeasure {
    /// Identity of the measured content
    pub key: u64,
    /// Returns the content size for the given width constraint
    pub measure: Arc<LeafMeasureFn>,
}

impl PartialEq for LeafMeasure {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl std::fmt::Debug for LeafMeasure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LeafMeasure").field("key", &self.key).finish()
    }
}

/// Helper to show the inner content of a container.
#[derive(Clone, Debug)]
pub struct TaffyContainerUi {
    layout: taffy::Layout,
    unrounded: taffy::Layout,
    error: egui::Vec2,
    parent_rect: egui::Rect,
    last_scroll_offset: egui::Vec2,
    sticky: egui::Vec2b,
    first_frame: bool,
    shift: egui::Vec2,
}

impl Default for TaffyContainerUi {
    fn default() -> Self {
        Self {
            layout: Default::default(),
            unrounded: Default::default(),
            error: egui::Vec2::ZERO,
            parent_rect: egui::Rect::ZERO,
            last_scroll_offset: Default::default(),
            sticky: Default::default(),
            first_frame: Default::default(),
            shift: egui::Vec2::ZERO,
        }
    }
}

#[inline]
fn sum_axis(rect: &taffy::Rect<f32>) -> taffy::Size<f32> {
    taffy::Size {
        width: rect.left + rect.right,
        height: rect.top + rect.bottom,
    }
}

#[inline]
fn top_left(rect: &taffy::Rect<f32>) -> taffy::Point<f32> {
    taffy::Point {
        x: rect.left,
        y: rect.top,
    }
}

#[inline]
fn taffy_point_to_egui_pos(point: taffy::Point<f32>) -> egui::Pos2 {
    egui::Pos2 {
        x: point.x,
        y: point.y,
    }
}

impl TaffyContainerUi {
    /// Sticky element compensation amount based on last scrollable ancestor scroll offset
    #[inline]
    pub fn sticky_offset(&self) -> egui::Vec2 {
        self.sticky.to_vec2() * self.last_scroll_offset
    }

    /// Full container size
    #[inline]
    pub fn full_container(&self) -> egui::Rect {
        self.full_container_with(true)
    }

    /// Full container size
    #[inline]
    pub fn full_container_with(&self, scroll_offset: bool) -> egui::Rect {
        let layout = &self.layout;
        let rect = egui::Rect::from_min_size(
            Pos2::new(layout.location.x, layout.location.y),
            egui::Vec2::new(layout.size.width, layout.size.height),
        );
        let mut offset = self.parent_rect.min.to_vec2() + self.shift;
        if scroll_offset {
            offset += -self.sticky_offset();
        }
        rect.translate(offset)
    }

    /// Full container rect without border
    #[inline]
    pub fn full_container_without_border(&self) -> egui::Rect {
        let layout = &self.layout;

        let pos = layout.location + top_left(&layout.border);
        let size = layout.size - sum_axis(&layout.border);

        let rect = egui::Rect::from_min_size(
            Pos2::new(pos.x, pos.y),
            egui::Vec2::new(size.width, size.height),
        );
        rect.translate(self.parent_rect.min.to_vec2() - self.sticky_offset() + self.shift)
    }

    /// Content width before the layout was rounded to whole pixels
    #[inline]
    pub fn unrounded_content_width(&self) -> f32 {
        let layout = &self.unrounded;
        layout.size.width - layout.padding.left - layout.padding.right - layout.border.left - layout.border.right
    }

    /// Container rect before the layout was rounded to whole pixels
    #[inline]
    pub fn exact_container(&self) -> egui::Rect {
        let rounded = self.full_container();
        egui::Rect::from_min_size(
            rounded.min + self.error,
            egui::Vec2::new(self.unrounded.size.width, self.unrounded.size.height),
        )
    }

    /// Top of the content box before the layout was rounded to whole pixels
    #[inline]
    pub fn exact_content_top(&self) -> f32 {
        self.exact_container().top() + self.unrounded.padding.top + self.unrounded.border.top
    }

    /// Full container rect without border and padding
    #[inline]
    pub fn full_container_without_border_and_padding(&self) -> egui::Rect {
        let layout = &self.layout;

        let pos = layout.location + top_left(&layout.padding) + top_left(&layout.border);
        let size = layout.size - sum_axis(&layout.padding) - sum_axis(&layout.border);

        let rect = egui::Rect::from_min_size(
            Pos2::new(pos.x, pos.y),
            egui::Vec2::new(size.width, size.height),
        );
        rect.translate(self.parent_rect.min.to_vec2() - self.sticky_offset() + self.shift)
    }

    /// Calculated taffy::Layout for this node
    #[inline]
    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// Is this the first frame.
    #[inline]
    pub fn first_frame(&self) -> bool {
        self.first_frame
    }

    /// Parent rect that is used to calculate rect of this node
    #[inline]
    pub fn parent_rect(&self) -> egui::Rect {
        self.parent_rect
    }

    /// Is element position sticky in specified dimensions
    #[inline]
    pub fn sticky(&self) -> egui::Vec2b {
        self.sticky
    }
}

/// Describes information about used space when laying out elements
///
/// This information is used for taffy layout calculation logic
pub struct TuiContainerResponse<T> {
    /// Closure return value
    pub inner: T,
    /// Minimal size that this widget can shrink to
    pub min_size: egui::Vec2,
    /// Minimal size reported by egui widget that this widget can shrink to
    pub intrinsic_size: Option<egui::Vec2>,
    /// Maximal size this widget can grow to
    ///
    /// See [`TuiContainerResponse::infinite`] to support containers that can grow infinitely
    pub max_size: egui::Vec2,
    /// Can widget grow to infinite size in given dimensions
    pub infinite: egui::Vec2b,
    /// Exact measure function, replaces the sizes above when set
    pub measure: Option<LeafMeasure>,
}

/// Return values from Main, Background closures
pub struct TaffyMainBackgroundReturnValues<F, B> {
    /// Value returned by main layout function
    pub main: F,
    /// Value returned by background drawing function
    pub background: B,
}

////////////////////////////////////////////////////////////////////////////////

/// Implement this trait for a widget to make it usable in a tui container.
///
/// The reason there is a separate trait is that we need to measure the content size independently
/// of the frame size. (The content will stay at it's intrinsic size while the frame will be
/// stretched according to the flex layout.)
///
/// If your widget has no frame, you can use [`TuiBuilderLogic::ui``] directly to implement this trait.
///
/// See [`crate::widgets`] and `./egui_widgets.rs` for example trait implementations.
///
/// Trait idea taken from egui_flex
pub trait TuiWidget {
    /// The response type of the widget
    type Response;
    /// Show your widget here. Use the provided [`TuiBuilder`] to draw your widget correctly
    /// using the given style.
    fn taffy_ui(self, tuib: TuiBuilder) -> Self::Response;
}

////////////////////////////////////////////////////////////////////////////////

/// Id type to simplify defining layout node ids
#[derive(Default, Clone)]
pub enum TuiId {
    /// Create id based on parent node id and given id
    ///
    /// This is useful to avoid duplicated ids if the same layout is used in multiple places
    Hiarchy(egui::Id),

    /// Unique id, useful if node will be moved around in the layout and
    /// full layout recalculation is not needed
    Unique(egui::Id),

    /// Auto generate id using which child in the sequence this element is in parent node
    #[default]
    Auto,
}

impl TuiId {
    /// Calculate final id based on the current Tui state
    fn resolve(self, tui: &Tui) -> egui::Id {
        match self {
            TuiId::Hiarchy(id) => tui.current_id.with(id),
            TuiId::Unique(id) => id,
            TuiId::Auto => tui
                .current_id
                .with(tui.current_auto_id_prefix)
                .with(tui.current_node_index),
        }
    }
}

impl From<egui::Id> for TuiId {
    #[inline]
    fn from(value: egui::Id) -> Self {
        Self::Hiarchy(value)
    }
}
impl From<&str> for TuiId {
    #[inline]
    fn from(value: &str) -> Self {
        Self::Hiarchy(egui::Id::unique(value))
    }
}

/// Helper function to generate TuiID that takes into account element hiarchy to avoid duplicated
/// ids
#[inline]
pub fn tid<T>(id: T) -> TuiId
where
    T: AsIdSalt,
{
    TuiId::Hiarchy(egui::Id::unique(id))
}

////////////////////////////////////////////////////////////////////////////////

pub(crate) struct UiTree<T>(TaffyTree<T>);

#[expect(unsafe_code, reason = "TaffyTree is safe as long as calc is not used")]
/// SAFETY: Taffy Tree becomes thread unsafe when you use the calc feature, which we do not implement
unsafe impl Send for UiTree<Context> {}

#[expect(unsafe_code, reason = "TaffyTree is safe as long as calc is not used")]
/// SAFETY: Taffy Tree becomes thread unsafe when you use the calc feature, which we do not implement
unsafe impl Sync for UiTree<Context> {}

impl<T> Deref for UiTree<T> {
    type Target = TaffyTree<T>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> DerefMut for UiTree<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

////////////////////////////////////////////////////////////////////////////////

/// Egui taffy layout state which stores calculated taffy node layout and hiarchy
pub struct TaffyState {
    taffy_tree: UiTree<Context>,

    id_to_node_id: HashMap<egui::Id, NodeData>,

    last_size: egui::Vec2,
}

/// Stores information about node that was identified by egui::Id
pub struct NodeData {
    /// [`taffy::TaffyTree`] node id
    pub node_id: NodeId,
    keep: bool,
}

fn scroll_bar(
    ui: &egui::Ui,
    container: egui::Rect,
    style: &egui::Style,
    id: egui::Id,
    offset: f32,
    content: f32,
    viewport: f32,
) {
    let width = style.spacing.scroll.bar_width;
    let range = content - viewport;
    if width <= 0.0 || range <= 0.5 || viewport <= 0.0 {
        return;
    }
    let inset = style.spacing.scroll.bar_outer_margin.clamp(0.0, (container.height() - width).max(0.0) / 2.0);
    let track = egui::Rect::from_min_max(
        Pos2::new(container.right() - width, container.top() + inset),
        Pos2::new(container.right(), container.bottom() - inset),
    );
    let length = (track.height() * viewport / content).clamp(width.min(track.height()), track.height());
    let travel = track.height() - length;
    let top = track.top() + travel * (offset / range).clamp(0.0, 1.0);
    let thumb = egui::Rect::from_min_size(Pos2::new(track.left(), top), egui::Vec2::new(width, length));
    let response = ui.interact(track, id.with("bar"), egui::Sense::click_and_drag());
    let pointer = response.interact_pointer_pos().or_else(|| response.hover_pos());
    let mut wanted = None;
    if response.dragged() && travel > 0.0 {
        wanted = Some(offset + response.drag_delta().y * range / travel);
    } else if response.clicked() {
        if let Some(pos) = pointer.filter(|pos| !thumb.contains(*pos)) {
            let step = if pos.y < thumb.top() { -viewport } else { viewport };
            wanted = Some(offset + step);
        }
    }
    if let Some(offset) = wanted {
        ui.ctx().data_mut(|data| data.insert_temp(id, offset.clamp(0.0, range)));
        ui.ctx().request_repaint();
    }
    let active = response.dragged() || pointer.is_some_and(|pos| thumb.contains(pos));
    let visuals = if active { &style.visuals.widgets.hovered } else { &style.visuals.widgets.inactive };
    if style.visuals.extreme_bg_color.a() > 0 {
        ui.painter().rect_filled(track, 0.0, style.visuals.extreme_bg_color);
    }
    ui.painter().rect_filled(thumb, visuals.corner_radius, visuals.bg_fill);
}

/// Wheel steps of the current frame in points, taken by the innermost scroll area under the pointer that can still move that way.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WheelSteps(pub egui::Vec2);

impl WheelSteps {
    /// Where the wheel steps of the current frame are kept in the context data.
    pub fn id() -> egui::Id {
        egui::Id::unique("egui_taffy::wheel_steps")
    }
}

#[derive(Clone, Copy, Default)]
struct WheelGlide {
    from: egui::Vec2,
    to: egui::Vec2,
    begin: f64,
    seconds: f64,
    retargeted: bool,
    shown: egui::Vec2,
}

const GLIDE_POINTS_PER_SECOND: f64 = 1000.0;
const GLIDE_LONGEST_SECONDS: f64 = 0.2;
const EASE: [f32; 4] = [0.25, 0.1, 0.25, 1.0];
const EASE_OUT: [f32; 4] = [0.0, 0.0, 0.58, 1.0];

/// Progress of a CSS cubic-bezier timing function at the given share of its duration.
pub fn cubic_bezier([x1, y1, x2, y2]: [f32; 4], share: f32) -> f32 {
    if share <= 0.0 {
        return 0.0;
    }
    if share >= 1.0 {
        return 1.0;
    }
    let at = |first: f32, second: f32, t: f32| {
        let rest = 1.0 - t;
        3.0 * rest * rest * t * first + 3.0 * rest * t * t * second + t * t * t
    };
    let (mut low, mut high) = (0.0_f32, 1.0_f32);
    for _ in 0..24 {
        let middle = (low + high) / 2.0;
        if at(x1, x2, middle) < share {
            low = middle;
        } else {
            high = middle;
        }
    }
    at(y1, y2, (low + high) / 2.0)
}

fn wheel_glide(
    ui: &egui::Ui,
    container: egui::Rect,
    wanted: egui::Id,
    offset: egui::Vec2,
    range: egui::Vec2,
    directions: egui::Vec2b,
) {
    let ctx = ui.ctx();
    let key = wanted.with("glide");
    let range = range.max(egui::Vec2::ZERO);
    let (now, lead) = ctx.input(|input| (input.time, f64::from(input.stable_dt)));
    let mut glide = ctx
        .data(|data| data.get_temp::<WheelGlide>(key))
        .filter(|glide| (glide.shown - offset).abs().max_elem() <= 0.5);
    let steps = ctx
        .data(|data| data.get_temp::<WheelSteps>(WheelSteps::id()))
        .unwrap_or_default()
        .0;
    if steps != egui::Vec2::ZERO && ui.is_enabled() && ui.rect_contains_pointer(container) {
        let mut taken = egui::Vec2::ZERO;
        for axis in 0..2 {
            let room = if steps[axis] > 0.0 { range[axis] - offset[axis] } else { offset[axis] };
            if directions[axis] && steps[axis] != 0.0 && room > 0.5 {
                taken[axis] = steps[axis];
            }
        }
        if taken != egui::Vec2::ZERO {
            ctx.data_mut(|data| data.insert_temp(WheelSteps::id(), WheelSteps(steps - taken)));
            let to = (glide.map_or(offset, |glide| glide.to) + taken).clamp(egui::Vec2::ZERO, range);
            let seconds = (f64::from((to - offset).length()) / GLIDE_POINTS_PER_SECOND).min(GLIDE_LONGEST_SECONDS);
            let retargeted = glide.is_some();
            glide = (seconds > 0.0).then_some(WheelGlide {
                from: offset,
                to,
                begin: if retargeted { now } else { now - lead / 2.0 },
                seconds,
                retargeted,
                shown: offset,
            });
        }
    }
    let Some(mut glide) = glide else {
        ctx.data_mut(|data| data.remove_temp::<WheelGlide>(key));
        return;
    };
    let share = ((now + lead - glide.begin) / glide.seconds).clamp(0.0, 1.0) as f32;
    let curve = if glide.retargeted { EASE_OUT } else { EASE };
    glide.shown = glide.from + (glide.to - glide.from) * cubic_bezier(curve, share);
    ctx.data_mut(|data| {
        if directions.y {
            data.insert_temp(wanted, glide.shown.y);
        }
        if directions.x {
            data.insert_temp(wanted.with("x"), glide.shown.x);
        }
        if share < 1.0 {
            data.insert_temp(key, glide);
        } else {
            data.remove_temp::<WheelGlide>(key);
        }
    });
    ctx.request_repaint();
}

impl TaffyState {
    fn new() -> Self {
        Self {
            taffy_tree: UiTree(TaffyTree::new()),
            last_size: egui::Vec2::ZERO,
            id_to_node_id: HashMap::default(),
        }
    }

    #[inline]
    fn layout(&self, node_id: NodeId) -> &Layout {
        self.taffy_tree.layout(node_id).unwrap()
    }


    /// Retrieve underlaying [`TaffyTree`] that stores calculated layout information
    #[inline]
    pub fn taffy_tree(&self) -> &TaffyTree<Context> {
        &self.taffy_tree
    }

    /// Mapping to retrieve nodes based on [`egui::Id`]
    #[inline]
    pub fn items(&self) -> &HashMap<egui::Id, NodeData> {
        &self.id_to_node_id
    }
}

////////////////////////////////////////////////////////////////////////////////

/// Helper structure to provide more egonomic API for child ui container creation
#[must_use]
pub struct TuiBuilder<'r> {
    builder_tui: &'r mut Tui,
    params: TuiBuilderParams,
}

/// Parameters for creating child element in Tui layout
#[derive(Clone)]
pub struct TuiBuilderParams {
    /// Child ui identifier to correctly match elements between frames
    pub id: TuiId,

    /// Child element taffy layout settings / style
    pub style: Option<taffy::Style>,

    /// Should layout descendant egui ui be disabled upon creation
    pub disabled: bool,

    /// Setting to set child ui style wrap_mode
    pub wrap_mode: Option<egui::TextWrapMode>,

    /// Egui style for child ui
    pub egui_style: Option<Arc<egui::Style>>,

    /// Layout for egui child ui
    pub layout: Option<egui::Layout>,

    /// Sticky position (Should last scroll offset affect the position of the element)
    pub sticky: egui::Vec2b,

    /// Paint and interact on this layer instead of the parent layer
    pub layer: Option<egui::LayerId>,

    /// Keep the element above the bottom edge of the scrolled view, at this distance
    pub stick_bottom: Option<f32>,
}

impl<'r> TuiBuilder<'r> {
    /// Retrieve underlaying Tui used to initialize child element
    pub fn builder_tui(&self) -> &&'r mut Tui {
        &self.builder_tui
    }
}

////////////////////////////////////////////////////////////////////////////////


////////////////////////////////////////////////////////////////////////////////

/// Helper structure to return:
///     1. [`egui::Response`] of the surrounding element,
///     2. return value of the inner closure.
#[derive(Debug)]
pub struct TuiInnerResponse<R> {
    /// What the user closure returned.
    pub inner: R,

    /// The response of the area.
    pub response: egui::Response,
}

impl<R> std::ops::Deref for TuiInnerResponse<R> {
    type Target = egui::Response;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.response
    }
}

////////////////////////////////////////////////////////////////////////////////

/// Types that can draw background
///
/// [`()`] type draws empty background.
trait BackgroundDraw {
    /// Value returned by background drawing functionality
    type ReturnValue;

    /// Implements background drawing functionality
    fn draw(self, ui: &mut egui::Ui, container: &TaffyContainerUi) -> Self::ReturnValue;
}

impl<T, B> BackgroundDraw for T
where
    T: FnOnce(&mut egui::Ui, &TaffyContainerUi) -> B,
{
    type ReturnValue = B;

    #[inline]
    fn draw(self, ui: &mut egui::Ui, container: &TaffyContainerUi) -> Self::ReturnValue {
        self(ui, container)
    }
}

impl BackgroundDraw for () {
    type ReturnValue = ();

    #[inline]
    fn draw(self, ui: &mut egui::Ui, container: &TaffyContainerUi) -> Self::ReturnValue {
        let _ = container;
        let _ = ui;
    }
}

stackbox::custom_dyn! {
    dyn BackgroundDrawDyn<Ret> : BackgroundDraw<ReturnValue = Ret>
    {
        fn draw_dyn(
            self: Self,
            ui: &mut egui::Ui,
            container: &TaffyContainerUi,
        ) -> Ret {
            self.draw(ui, container)
        }
    }
}

////////////////////////////////////////////////////////////////////////////////

/// Front ui rendering logic
trait FrontUi<Context, Ret> {
    fn show(self, tui: &mut Tui, bret: &mut Context) -> Ret;
}

impl<T, Context, Ret> FrontUi<Context, Ret> for T
where
    T: FnOnce(&mut Tui, &mut Context) -> Ret,
{
    #[inline]
    fn show(self, tui: &mut Tui, bret: &mut Context) -> Ret {
        self(tui, bret)
    }
}

stackbox::custom_dyn! {
    dyn FnOnceTuiUi<Context, Ret> : FrontUi<Context, Ret>
    {
        fn show_dyn(self: Self, tui: &mut Tui, bret: &mut Context) -> Ret {
            self.show(tui, bret)
        }
    }
}

////////////////////////////////////////////////////////////////////////////////

/// Egui node display trait
trait EguiUiContainer<Ret> {
    fn show(self, ui: &mut Ui, container: &TaffyContainerUi) -> TuiContainerResponse<Ret>;
}

impl<T, Ret> EguiUiContainer<Ret> for T
where
    T: FnOnce(&mut egui::Ui, &TaffyContainerUi) -> TuiContainerResponse<Ret>,
{
    #[inline]
    fn show(self, ui: &mut egui::Ui, container: &TaffyContainerUi) -> TuiContainerResponse<Ret> {
        self(ui, container)
    }
}

stackbox::custom_dyn! {
    dyn FnOnceEguiUiContainer<Ret> : EguiUiContainer<Ret>
    {
        fn show_dyn(self: Self, ui: &mut egui::Ui, container: &TaffyContainerUi) -> TuiContainerResponse<Ret> {
            self.show(ui, container)
        }
    }
}

////////////////////////////////////////////////////////////////////////////////

#[derive(Hash, PartialEq, Eq)]
enum InteractiveElementVisualCacheKey {
    Inactive,
    Active,
    Hovered,
}

/// Helper function to set up tui visuals based on background response interaction state
pub fn setup_tui_visuals(tui: &mut Tui, bg_response: &Response) {
    let response = bg_response;
    let style = tui.ui.style();
    let visuals = &style.visuals.widgets;

    // See `[egui::Visuals::style]`
    let (cache_key, visuals) = if !response.sense.interactive() {
        // Nothing to change, fast exit to avoid unnecessary copies of egui::Style
        (
            InteractiveElementVisualCacheKey::Inactive,
            &visuals.inactive,
        )
    } else if response.is_pointer_button_down_on() || response.has_focus() || response.clicked() {
        (InteractiveElementVisualCacheKey::Active, &visuals.active)
    } else if response.hovered() || response.highlighted() {
        (InteractiveElementVisualCacheKey::Hovered, &visuals.hovered)
    } else {
        // Nothing to change, fast exit to avoid unnecessary copies of egui::Style
        (
            InteractiveElementVisualCacheKey::Inactive,
            &visuals.inactive,
        )
    };

    // WARN: Optimization to avoid egui::Style full cloning on every interactive element
    let cached_style = tui
        .interactive_container_inactive_style_cache
        .entry((Arc::as_ptr(style), cache_key))
        .or_insert_with(|| {
            let mut egui_style: egui::Style = style.deref().clone();
            egui_style.interaction.selectable_labels = false;
            egui_style.visuals.widgets.inactive = *visuals;
            egui_style.visuals.widgets.noninteractive = *visuals;
            Arc::new(egui_style)
        })
        .clone();
    tui.egui_ui_mut().set_style(cached_style);
}
