#[cfg_attr(unix, derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RgbColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostAppearance {
    Dark,
    Light,
}

impl RgbColor {
    pub fn inferred_appearance(self) -> HostAppearance {
        let luminance = u32::from(self.r) * 299 + u32::from(self.g) * 587 + u32::from(self.b) * 114;
        if luminance >= 128_000 {
            HostAppearance::Light
        } else {
            HostAppearance::Dark
        }
    }
}

pub type IndexedPalette = [Option<RgbColor>; 256];

#[cfg_attr(unix, derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalTheme {
    pub foreground: Option<RgbColor>,
    pub background: Option<RgbColor>,
    #[cfg_attr(unix, serde(with = "indexed_palette_serde"))]
    pub palette: IndexedPalette,
}

#[cfg(unix)]
mod indexed_palette_serde {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::{IndexedPalette, RgbColor};

    pub fn serialize<S>(palette: &IndexedPalette, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        palette.as_slice().serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<IndexedPalette, D::Error>
    where
        D: Deserializer<'de>,
    {
        let colors = Vec::<Option<RgbColor>>::deserialize(deserializer)?;
        let len = colors.len();
        colors
            .try_into()
            .map_err(|_| serde::de::Error::invalid_length(len, &"256 palette colors"))
    }
}

impl Default for TerminalTheme {
    fn default() -> Self {
        Self {
            foreground: None,
            background: None,
            palette: [None; 256],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultColorKind {
    Foreground,
    Background,
}

pub static HOST_COLOR_QUERY_SEQUENCE: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| {
        let mut sequence = String::new();
        for index in 0..=255 {
            use std::fmt::Write;
            let _ = write!(sequence, "\x1b]4;{index};?\x1b\\");
        }
        sequence.push_str("\x1b]10;?\x1b\\\x1b]11;?\x1b\\");
        sequence
    });
pub const HOST_COLOR_SCHEME_REPORT_ENABLE_SEQUENCE: &str = "\x1b[?2031h";
pub const HOST_COLOR_SCHEME_REPORT_DISABLE_SEQUENCE: &str = "\x1b[?2031l";

impl TerminalTheme {
    pub fn with_color(mut self, kind: DefaultColorKind, color: RgbColor) -> Self {
        match kind {
            DefaultColorKind::Foreground => self.foreground = Some(color),
            DefaultColorKind::Background => self.background = Some(color),
        }
        self
    }

    pub fn with_palette_color(mut self, index: u8, color: RgbColor) -> Self {
        self.palette[usize::from(index)] = Some(color);
        self
    }

    pub fn without_palette(mut self) -> Self {
        self.palette = [None; 256];
        self
    }

    pub fn has_default_colors(self) -> bool {
        self.foreground.is_some() || self.background.is_some()
    }

    pub fn is_empty(self) -> bool {
        !self.has_default_colors() && self.palette.iter().all(Option::is_none)
    }
}

pub fn parse_default_color_response(sequence: &str) -> Option<(DefaultColorKind, RgbColor)> {
    let body = sequence.strip_prefix("\x1b]")?;
    let body = body
        .strip_suffix("\x1b\\")
        .or_else(|| body.strip_suffix('\u{7}'))?;
    let (command, value) = body.split_once(';')?;
    let kind = match command {
        "10" => DefaultColorKind::Foreground,
        "11" => DefaultColorKind::Background,
        _ => return None,
    };
    Some((kind, parse_rgb_color(value)?))
}

pub fn parse_palette_color_response(sequence: &str) -> Option<(u8, RgbColor)> {
    let body = sequence.strip_prefix("\x1b]")?;
    let body = body
        .strip_suffix("\x1b\\")
        .or_else(|| body.strip_suffix('\u{7}'))?;
    let mut parts = body.split(';');
    if parts.next()? != "4" {
        return None;
    }
    let index = parts.next()?.parse::<u8>().ok()?;
    let color = parse_rgb_color(parts.next()?)?;
    (parts.next().is_none()).then_some((index, color))
}

pub fn osc_set_default_color_sequence(kind: DefaultColorKind, color: RgbColor) -> String {
    let command = match kind {
        DefaultColorKind::Foreground => 10,
        DefaultColorKind::Background => 11,
    };
    format!(
        "\x1b]{command};rgb:{:02x}/{:02x}/{:02x}\x1b\\",
        color.r, color.g, color.b
    )
}

pub fn osc_reset_default_color_sequence(kind: DefaultColorKind) -> &'static str {
    match kind {
        DefaultColorKind::Foreground => "\x1b]110\x1b\\",
        DefaultColorKind::Background => "\x1b]111\x1b\\",
    }
}

fn parse_rgb_color(value: &str) -> Option<RgbColor> {
    if let Some(rgb) = value.strip_prefix("rgb:") {
        let mut parts = rgb.split('/');
        let color = RgbColor {
            r: parse_hex_component(parts.next()?)?,
            g: parse_hex_component(parts.next()?)?,
            b: parse_hex_component(parts.next()?)?,
        };
        return parts.next().is_none().then_some(color);
    }

    if let Some(hex) = value.strip_prefix('#') {
        let digits = hex.len() / 3;
        if !matches!(digits, 1..=4) || hex.len() != digits * 3 {
            return None;
        }
        return Some(RgbColor {
            r: parse_hex_component(&hex[..digits])?,
            g: parse_hex_component(&hex[digits..digits * 2])?,
            b: parse_hex_component(&hex[digits * 2..])?,
        });
    }

    None
}

fn parse_hex_component(component: &str) -> Option<u8> {
    if component.is_empty()
        || component.len() > 4
        || !component.chars().all(|ch| ch.is_ascii_hexdigit())
    {
        return None;
    }
    let value = u32::from_str_radix(component, 16).ok()?;
    let max = (1u32 << (component.len() * 4)) - 1;
    Some(((value * 255 + (max / 2)) / max) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_st_terminated_rgb_response() {
        let parsed = parse_default_color_response("\x1b]10;rgb:cccc/dddd/eeee\x1b\\");
        assert_eq!(
            parsed,
            Some((
                DefaultColorKind::Foreground,
                RgbColor {
                    r: 0xcc,
                    g: 0xdd,
                    b: 0xee,
                },
            ))
        );
    }

    #[test]
    fn parses_bel_terminated_hash_response() {
        let parsed = parse_default_color_response("\x1b]11;#123456\u{7}");
        assert_eq!(
            parsed,
            Some((
                DefaultColorKind::Background,
                RgbColor {
                    r: 0x12,
                    g: 0x34,
                    b: 0x56,
                },
            ))
        );
    }

    #[test]
    fn host_query_covers_every_palette_slot_once() {
        let queries = HOST_COLOR_QUERY_SEQUENCE
            .split("\x1b\\")
            .filter(|query| query.starts_with("\x1b]4;"))
            .collect::<Vec<_>>();
        assert_eq!(queries.len(), 256);
        for (index, query) in queries.into_iter().enumerate() {
            assert_eq!(query, format!("\x1b]4;{index};?"));
        }
        assert!(HOST_COLOR_QUERY_SEQUENCE.ends_with("\x1b]10;?\x1b\\\x1b]11;?\x1b\\"));
    }

    #[test]
    fn parses_palette_responses_with_st_and_bel() {
        assert_eq!(
            parse_palette_color_response("\x1b]4;64;rgb:1111/2222/3333\x1b\\"),
            Some((
                64,
                RgbColor {
                    r: 0x11,
                    g: 0x22,
                    b: 0x33,
                },
            ))
        );
        assert_eq!(
            parse_palette_color_response("\x1b]4;223;#abcdef\u{7}"),
            Some((
                223,
                RgbColor {
                    r: 0xab,
                    g: 0xcd,
                    b: 0xef,
                },
            ))
        );
    }

    #[test]
    fn rejects_malformed_palette_responses() {
        assert_eq!(
            parse_palette_color_response("\x1b]4;256;#123456\x1b\\"),
            None
        );
        assert_eq!(parse_palette_color_response("\x1b]4;x;#123456\x1b\\"), None);
        assert_eq!(parse_palette_color_response("\x1b]4;1;nope\x1b\\"), None);
        assert_eq!(
            parse_palette_color_response("\x1b]4;1;#123456;extra\x1b\\"),
            None
        );
    }

    #[test]
    fn partial_palette_updates_only_one_slot() {
        let color = RgbColor { r: 1, g: 2, b: 3 };
        let theme = TerminalTheme::default().with_palette_color(64, color);
        assert_eq!(theme.palette[64], Some(color));
        assert!(!theme.is_empty());
        assert!(!theme.has_default_colors());
        assert!(theme
            .palette
            .iter()
            .enumerate()
            .all(|(index, value)| index == 64 || value.is_none()));
    }

    #[cfg(unix)]
    #[test]
    fn terminal_theme_round_trips_for_handoff() {
        let mut theme = TerminalTheme {
            foreground: Some(RgbColor { r: 1, g: 2, b: 3 }),
            ..TerminalTheme::default()
        };
        theme.palette[223] = Some(RgbColor { r: 4, g: 5, b: 6 });

        let encoded = serde_json::to_vec(&theme).unwrap();
        let decoded: TerminalTheme = serde_json::from_slice(&encoded).unwrap();

        assert_eq!(decoded, theme);
    }

    #[test]
    fn default_color_reset_sequences_use_xterm_osc_numbers() {
        assert_eq!(
            osc_reset_default_color_sequence(DefaultColorKind::Foreground),
            "\x1b]110\x1b\\"
        );
        assert_eq!(
            osc_reset_default_color_sequence(DefaultColorKind::Background),
            "\x1b]111\x1b\\"
        );
    }

    #[test]
    fn scales_short_hex_components() {
        assert_eq!(parse_hex_component("f"), Some(255));
        assert_eq!(parse_hex_component("80"), Some(128));
        assert_eq!(parse_hex_component("800"), Some(128));
        assert_eq!(parse_hex_component("8000"), Some(128));
    }
}
