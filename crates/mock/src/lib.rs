//! Named mock states for views, rendered headlessly for review and regression tests.

#[cfg(not(target_family = "wasm"))]
mod atlas;
pub mod diff;
pub mod grid;
#[cfg(not(target_family = "wasm"))]
mod headless;
pub mod matrix;

#[cfg(not(target_family = "wasm"))]
pub use atlas::Atlas;
use gpui::{
    AnyElement, AnyView, App, AppContext, Context, IntoElement, ParentElement, Pixels, Render,
    Size, Styled, Window, div, px, size,
};
use theme::ActiveTheme;

/// One view or component in one state, built from fixed data.
#[derive(Clone)]
pub struct Mock {
    /// The view or component this shows. Also its output folder.
    pub subject: &'static str,
    pub name: &'static str,
    pub size: Size<Pixels>,
    /// Whether `cargo mocks --matrix` renders it.
    pub in_matrix: bool,
    content: Content,
    /// What the app sets up at start that the mock needs, such as key bindings.
    #[cfg_attr(
        target_family = "wasm",
        expect(dead_code, reason = "the browser has no headless renderer to set up")
    )]
    setup: Option<fn(&mut App)>,
}

#[derive(Clone)]
enum Content {
    View(fn(&mut Window, &mut App) -> AnyView),
    Element(fn() -> AnyElement),
}

impl Mock {
    /// A mock of a view, or of anything that needs `App` to set up.
    pub fn new(
        subject: &'static str,
        name: &'static str,
        build: fn(&mut Window, &mut App) -> AnyView,
    ) -> Self {
        Self::with_content(subject, name, Content::View(build))
    }

    /// A mock of a stateless component, rebuilt from its props every frame.
    pub fn component(
        subject: &'static str,
        name: &'static str,
        render: fn() -> AnyElement,
    ) -> Self {
        Self::with_content(subject, name, Content::Element(render))
    }

    #[expect(clippy::disallowed_methods, reason = "a mock's window is a fixed size")]
    fn with_content(subject: &'static str, name: &'static str, content: Content) -> Self {
        Self {
            subject,
            name,
            size: size(px(960.), px(640.)),
            in_matrix: false,
            content,
            setup: None,
        }
    }

    /// The window the mock renders in, in pixels.
    #[expect(clippy::disallowed_methods, reason = "a mock's window is a fixed size")]
    pub fn size(self, width: f32, height: f32) -> Self {
        Self {
            size: size(px(width), px(height)),
            ..self
        }
    }

    /// Renders it across the matrix's window sizes, zooms and densities.
    pub fn in_matrix(self) -> Self {
        Self {
            in_matrix: true,
            ..self
        }
    }

    /// Runs `setup` on the fresh app a headless render starts with, before building the mock.
    /// A running app has already set itself up, so the mock browser skips it.
    pub fn with_setup(self, setup: fn(&mut App)) -> Self {
        Self {
            setup: Some(setup),
            ..self
        }
    }

    /// `<subject>/<name>`, which is also its PNG's path under `target/mocks`.
    pub fn id(&self) -> String {
        format!("{}/{}", self.subject, self.name)
    }

    pub fn build(&self, window: &mut Window, cx: &mut App) -> AnyView {
        match self.content {
            Content::View(build) => build(window, cx),
            Content::Element(render) => element_view(cx, render),
        }
    }
}

/// The browser has no headless renderer, and GPUI's test support doesn't build for it.
#[cfg(not(target_family = "wasm"))]
impl Mock {
    /// Renders the mock at twice its size without opening a window, with the default theme and
    /// the bundled fonts and assets. Returns `None` on platforms with no headless renderer.
    pub fn render(&self) -> gpui::Result<Option<image::RgbaImage>> {
        headless::render_headless(self.size, |window, cx| self.frame(window, cx))
    }

    /// Renders the mock like `render`, in a window of `cell`'s size at its zoom and density.
    #[expect(clippy::disallowed_methods, reason = "a matrix cell is in pixels")]
    pub fn render_in(&self, cell: &matrix::Cell) -> gpui::Result<Option<image::RgbaImage>> {
        let window_size = size(px(cell.size.width as f32), px(cell.size.height as f32));
        headless::render_headless(window_size, |window, cx| {
            theme::set_size(cell.density, cell.zoom, cx);
            self.frame(window, cx)
        })
    }

    fn frame(&self, window: &mut Window, cx: &mut App) -> gpui::Entity<headless::Frame> {
        if let Some(setup) = self.setup {
            setup(cx);
        }
        let view = self.build(window, cx);
        cx.new(|_| headless::Frame(view))
    }
}

/// Wraps a component's render function in a view on the app background, for mocks that need
/// `App` to set up before showing a component.
pub fn element_view(cx: &mut App, render: fn() -> AnyElement) -> AnyView {
    cx.new(|_| ElementView(render)).into()
}

struct ElementView(fn() -> AnyElement);

impl Render for ElementView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(cx.theme().colors.surface_app)
            .child((self.0)())
    }
}
