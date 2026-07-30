//! Target-neutral compile check for committed Axis Link generated artifacts.

// Generated naming/layout and pbjson 0.7 output must remain byte-stable.
#![allow(
    dead_code,
    clippy::enum_variant_names,
    clippy::large_enum_variant,
    clippy::useless_borrows_in_formatting
)]

pub mod axis_link_v1 {
    include!("../../../../src/protocol/generated/axis.link.v1.rs");
    include!("../../../../src/protocol/generated/axis.link.v1.serde.rs");
}
