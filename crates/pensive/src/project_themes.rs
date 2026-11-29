//! Loads the themes each open project shares in its repository into the user's themes, where
//! only that project can pick them.

use std::collections::HashMap;

use gpui::{App, Entity, Global};
use model::{PROJECT_THEMES, ProjectId, Projects};
use theme::UserThemes;

/// The shared themes last loaded for each project, to load them again only when they change.
#[derive(Default)]
struct Loaded(HashMap<ProjectId, Vec<(String, String)>>);

impl Global for Loaded {}

pub fn init(projects: Entity<Projects>, cx: &mut App) {
    cx.default_global::<Loaded>();
    cx.observe(&projects, |projects, cx| load(&projects, cx))
        .detach();
}

fn load(projects: &Entity<Projects>, cx: &mut App) {
    let read: Vec<_> = projects
        .read(cx)
        .projects
        .iter()
        .filter_map(|project| {
            let themes = projects.read(cx).themes(project.id)?.to_vec();
            let folder = project.repository.root.join(PROJECT_THEMES);
            Some((project.id, project.name.clone(), themes, folder))
        })
        .collect();
    let mut changed = false;
    for (project, name, themes, folder) in read {
        if cx.global::<Loaded>().0.get(&project) == Some(&themes) {
            continue;
        }
        cx.global_mut::<Loaded>().0.insert(project, themes.clone());
        let problems = cx
            .default_global::<UserThemes>()
            .load_project(project.0, name, themes, folder);
        crate::config_sync::warn("Theme problem", problems, cx);
        changed = true;
    }
    if changed {
        crate::config_sync::apply_theme(cx);
    }
}
