mod backends;
#[cfg(not(feature = "demo"))]
mod cache_folder;
mod config_sync;
#[cfg(feature = "demo")]
mod demo;
mod desktop;
#[cfg(all(feature = "demo", not(target_family = "wasm")))]
mod mock_thumbnails;
mod project_files;
mod trust_sync;

use gpui::{App, AppContext};
use model::Notices;

#[cfg(all(target_family = "wasm", not(feature = "demo")))]
compile_error!("the browser build is a demo build: build it with `--features demo`");

fn main() {
    #[cfg(target_family = "wasm")]
    {
        gpui_platform::web_init();
        // Debug builds log each shader wgpu compiles, which buries the warnings.
        log::set_max_level(log::LevelFilter::Info);
    }
    #[cfg(feature = "demo")]
    let demo = demo::Options::read().unwrap_or_else(|problem| demo::stop(&problem));
    let backends::Startup {
        projects,
        paths,
        recent,
        config,
        language_servers,
        settings,
        check,
    } = backends::startup();

    gpui_platform::application()
        .with_assets(assets::Assets)
        .run(move |cx: &mut App| {
            theme::init(cx);
            ui::init(cx);
            settings(cx);
            ui::declare_language_settings(&language_servers.providers(), cx);
            #[cfg(all(feature = "demo", not(target_family = "wasm")))]
            mock_thumbnails::start(cx);
            let projects = cx.new(|_| projects);
            match config {
                Some(config) => config_sync::init(config, projects.clone(), cx),
                // With nowhere to keep it, the list starts empty each launch.
                None => projects.update(cx, |projects, cx| {
                    projects.set_trusted_repositories(Default::default(), cx)
                }),
            }
            let desktop = cx.background_executor().spawn(async { desktop::read() });
            cx.spawn(async move |cx| {
                let desktop = desktop.await;
                cx.update(|cx| cx.set_global(desktop));
            })
            .detach();
            let checking = cx.background_executor().spawn(async move { check() });
            cx.spawn(async move |cx| {
                for notice in checking.await {
                    cx.update(|cx| Notices::post(notice, cx));
                }
            })
            .detach();

            cx.on_window_closed(|cx, _window_id| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            ui::follow_base_branches(projects.clone(), cx);
            ui::follow_language_servers(projects.clone(), cx);
            projects.update(cx, |projects, cx| {
                projects.set_language_servers(language_servers, cx)
            });
            let opening = projects.update(cx, |projects, cx| projects.launch(recent, paths, cx));
            // The demo opens on its sample projects, which it already has.
            #[cfg(feature = "demo")]
            {
                drop(opening);
                ui::open_demo_window(projects, demo.mock.as_deref(), demo.size, cx)
                    .expect("the demo's options name a mock that exists");
            }
            #[cfg(not(feature = "demo"))]
            ui::open_window(projects, opening, cx);
            cx.activate(true);
        });
}
