//! High-level desktop section module homes.
//!
//! Section modules own placement and area composition. Components own content.
//! Overlay chrome (toasts, modals, context menus, copy feedback, release notes)
//! stays above sections and is not a section component.

// The section model lands before the render refactor consumes it.
#![cfg_attr(not(test), allow(dead_code))]

use crate::config::{Config, UiComponentId, UiSectionConfig};

pub(crate) mod bottom_bar;
pub(crate) mod left_sidebar;
pub(crate) mod right_sidebar;
pub(crate) mod top_bar;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UiSectionId {
    TopBar,
    BottomBar,
    LeftSidebar,
    RightSidebar,
}

impl UiSectionId {
    pub(crate) const ALL: [Self; 4] = [
        Self::TopBar,
        Self::BottomBar,
        Self::LeftSidebar,
        Self::RightSidebar,
    ];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::TopBar => "top_bar",
            Self::BottomBar => "bottom_bar",
            Self::LeftSidebar => "left_sidebar",
            Self::RightSidebar => "right_sidebar",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct UiSectionDefinition<'a> {
    pub(crate) placement: UiSectionId,
    pub(crate) config: &'a UiSectionConfig,
}

impl UiSectionDefinition<'_> {
    pub(crate) fn components(&self) -> &[UiComponentId] {
        &self.config.components
    }
}

pub(crate) fn section_definition(
    config: &Config,
    placement: UiSectionId,
) -> UiSectionDefinition<'_> {
    UiSectionDefinition {
        placement,
        config: section_config(config, placement),
    }
}

pub(crate) fn section_config(config: &Config, placement: UiSectionId) -> &UiSectionConfig {
    match placement {
        UiSectionId::TopBar => &config.ui.top_bar,
        UiSectionId::BottomBar => &config.ui.bottom_bar,
        UiSectionId::LeftSidebar => &config.ui.left_sidebar,
        UiSectionId::RightSidebar => &config.ui.right_sidebar,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{UiComponentId, UiSectionConfig};
    use crate::ui::components::{component_name, BUILT_IN_COMPONENTS};

    #[test]
    fn section_ids_keep_product_names() {
        let names: Vec<_> = UiSectionId::ALL
            .into_iter()
            .map(UiSectionId::name)
            .collect();

        assert_eq!(
            names,
            ["top_bar", "bottom_bar", "left_sidebar", "right_sidebar"]
        );
    }

    #[test]
    fn section_model_distinguishes_placement_from_component_content() {
        let mut config = Config::default();
        config.ui.left_sidebar = UiSectionConfig::new(false, vec![UiComponentId::Attention]);

        let section = section_definition(&config, UiSectionId::LeftSidebar);

        assert_eq!(section.placement, UiSectionId::LeftSidebar);
        assert!(!section.config.enabled);
        assert_eq!(section.components(), [UiComponentId::Attention]);
    }

    #[test]
    fn default_sections_read_configured_components() {
        let config = Config::default();

        assert_eq!(
            section_definition(&config, UiSectionId::TopBar).components(),
            [UiComponentId::Tabs]
        );
        assert_eq!(
            section_definition(&config, UiSectionId::BottomBar).components(),
            [UiComponentId::PaneStatus]
        );
        assert_eq!(
            section_definition(&config, UiSectionId::LeftSidebar).components(),
            [UiComponentId::Workspaces, UiComponentId::Attention]
        );
        assert!(section_definition(&config, UiSectionId::RightSidebar)
            .components()
            .is_empty());
    }

    #[test]
    fn overlay_chrome_is_not_modeled_as_section_components() {
        let component_names: Vec<_> = BUILT_IN_COMPONENTS
            .into_iter()
            .map(component_name)
            .collect();

        for chrome in [
            "toasts",
            "modals",
            "context_menus",
            "copy_feedback",
            "release_notes",
        ] {
            assert!(!component_names.contains(&chrome));
        }
    }
}
