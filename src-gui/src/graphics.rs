use super::*;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};

struct Window<'a>(&'a mut App);

impl eframe::App for Window<'_> {
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        eframe::App::clear_color(self.0, visuals)
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        eframe::App::raw_input_hook(self.0, ctx, input);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        eframe::App::ui(self.0, ui, frame);
    }
}

fn staging_failure(payload: &(dyn std::any::Any + Send)) -> bool {
    let message = payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| payload.downcast_ref::<&str>().copied())
        .unwrap_or_default();
    message.starts_with("Failed to create staging buffer for index data.")
        || message.starts_with("Failed to create staging buffer for vertex data.")
}

fn reupload(ctx: &egui::Context) {
    for loader in ctx.loaders().texture.lock().iter() {
        loader.forget_all();
    }
    let image = ctx.fonts(|fonts| fonts.image());
    ctx.tex_manager().write().set(
        egui::TextureId::default(),
        egui::epaint::ImageDelta::full(image, egui::TextureOptions::LINEAR),
    );
    ctx.request_repaint();
}

pub fn run(
    mut options: eframe::NativeOptions,
    create: impl FnOnce(&eframe::CreationContext<'_>) -> App,
    runtime: tokio::runtime::Handle,
    telemetry: Telemetry,
) -> eframe::Result {
    const NAME: &str = "Steam Manifest Downloader";
    let mut app = None;
    let mut create = Some(create);
    options.renderer = eframe::Renderer::Wgpu;
    options.run_and_return = true;
    let result = catch_unwind(AssertUnwindSafe(|| {
        eframe::run_native(
            NAME,
            options.clone(),
            Box::new(|cc| {
                let init = create.take().expect("initial window");
                Ok(Box::new(Window(app.insert(init(cc)))))
            }),
        )
    }));
    match result {
        Ok(Err(eframe::Error::Wgpu(_))) if app.is_none() => {}
        Ok(result) => return result,
        Err(payload) if app.is_some() && staging_failure(payload.as_ref()) => {}
        Err(payload) => resume_unwind(payload),
    }

    options.renderer = eframe::Renderer::Glow;
    let ctx = app.as_ref().map(|app| app.ctx.clone());
    if let Some(ctx) = &ctx {
        options.viewport.inner_size = Some(ctx.content_rect().size());
        reupload(ctx);
    }
    eframe::run_native_ext(
        NAME,
        options,
        ctx,
        Box::new(move |cc| {
            let mut app = match app {
                Some(mut app) => {
                    app.platform = Arc::new(smd_gui::platform::Native::new(window_handle(cc), runtime));
                    telemetry.mark_renderer_recovered();
                    app
                }
                None => create.expect("fallback window")(cc),
            };
            app.close_pending = false;
            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_gpu_staging_panics_trigger_a_retry() {
        let index = "Failed to create staging buffer for index data. Index count: 32".to_owned();
        assert!(staging_failure(&index));
        assert!(staging_failure(
            &"Failed to create staging buffer for vertex data. Vertex count: 10"
        ));
        assert!(!staging_failure(&"Failed to create staging buffer for user data."));
        assert!(!staging_failure(&"index out of bounds"));
        assert!(!staging_failure(&42));
    }
}
