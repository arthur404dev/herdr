//! Built-in UI component module homes.
//!
//! During the section/component migration, component-specific rendering and
//! hit-area logic should move into these files instead of `ui.rs`.

// The component model lands before the render refactor consumes it.
#![cfg_attr(not(test), allow(dead_code))]

use crate::config::UiComponentId;

pub(crate) mod attention;
pub(crate) mod explorer;
pub(crate) mod pane_status;
pub(crate) mod tabs;
pub(crate) mod workspaces;

pub(crate) const BUILT_IN_COMPONENTS: [UiComponentId; 5] = [
    UiComponentId::Tabs,
    UiComponentId::PaneStatus,
    UiComponentId::Workspaces,
    UiComponentId::Attention,
    UiComponentId::Explorer,
];

pub(crate) fn component_name(component: UiComponentId) -> &'static str {
    match component {
        UiComponentId::Tabs => "tabs",
        UiComponentId::PaneStatus => "pane_status",
        UiComponentId::Workspaces => "workspaces",
        UiComponentId::Attention => "attention",
        UiComponentId::Explorer => "explorer",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_components_keep_configured_names() {
        let names: Vec<_> = BUILT_IN_COMPONENTS
            .into_iter()
            .map(component_name)
            .collect();

        assert_eq!(
            names,
            ["tabs", "pane_status", "workspaces", "attention", "explorer"]
        );
    }
}
