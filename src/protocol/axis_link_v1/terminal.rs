//! Canonical terminal input/control domain events emitted after runtime authorization.

use std::fmt::Write as _;

use super::generated::{Dimensions, InputEvent};

pub(crate) fn app_input_target(attachment_id: &[u8; 16]) -> String {
    let mut target = String::with_capacity(41);
    target.push_str("axis.app.");
    for byte in attachment_id {
        let _ = write!(target, "{byte:02x}");
    }
    target
}

#[derive(Clone, Debug, PartialEq)]
pub enum TerminalDispatch {
    Attach {
        pane_id: String,
        ownership_generation: u64,
    },
    Observe {
        pane_id: String,
        dimensions: Dimensions,
    },
    Takeover {
        pane_id: String,
        ownership_generation: u64,
    },
    ScrollAttach {
        pane_id: String,
        attached: bool,
        ownership_generation: u64,
    },
    Input {
        pane_id: String,
        ownership_generation: u64,
        events: Vec<InputEvent>,
    },
}

pub(super) fn valid_pane_id(pane_id: &str) -> bool {
    !pane_id.is_empty() && pane_id.len() <= 4096
}

pub(super) fn valid_input_events(events: &[InputEvent]) -> bool {
    !events.is_empty() && events.len() <= 4096 && events.iter().all(valid_input_event)
}

fn valid_input_event(event: &InputEvent) -> bool {
    use super::generated::input_event::Event;
    match event.event.as_ref() {
        Some(Event::Key(value)) => !value.key.is_empty() && value.key.len() <= 128,
        Some(Event::Mouse(value)) => value.action.len() <= 64,
        Some(Event::Paste(value)) => value.text.len() <= 1024 * 1024,
        Some(Event::Focus(_)) => true,
        Some(Event::Raw(value)) => !value.data.is_empty() && value.data.len() <= 1024 * 1024,
        Some(Event::Scroll(_)) => true,
        Some(Event::Resize(value)) => value.dimensions.as_ref().is_some_and(valid_dimensions),
        None => false,
    }
}

pub(super) fn valid_dimensions(dimensions: &Dimensions) -> bool {
    dimensions.columns != 0 && dimensions.rows != 0
}
