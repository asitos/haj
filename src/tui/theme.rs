use crate::config::ColorConfig;
use ratatui::style::Color;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Theme {
    pub accent: Color,
    pub secondary: Color,
    pub heading: Color,
    pub text: Color,
    pub muted: Color,
    pub success: Color,
    pub warning: Color,
    pub error: Color,
    pub repo_core: Color,
    pub repo_extra: Color,
    pub repo_multilib: Color,
    pub repo_aur: Color,
}

impl Theme {
    pub fn from_config(cfg: &ColorConfig) -> Self {
        Self {
            accent: parse_color(&cfg.accent, Color::Cyan),
            secondary: parse_color(&cfg.secondary, Color::Magenta),
            heading: parse_color(&cfg.heading, Color::LightMagenta),
            text: parse_color(&cfg.text, Color::White),
            muted: parse_color(&cfg.muted, Color::DarkGray),
            success: parse_color(&cfg.success, Color::Green),
            warning: parse_color(&cfg.warning, Color::Yellow),
            error: parse_color(&cfg.error, Color::Red),
            repo_core: parse_color(&cfg.repo_core, Color::Cyan),
            repo_extra: parse_color(&cfg.repo_extra, Color::Green),
            repo_multilib: parse_color(&cfg.repo_multilib, Color::Yellow),
            repo_aur: parse_color(&cfg.repo_aur, Color::Magenta),
        }
    }
}

pub fn parse_color(spec: &str, fallback: Color) -> Color {
    let s = spec.trim();
    if let Some(hex) = s.strip_prefix('#')
        && hex.len() == 6
        && let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&hex[0..2], 16),
            u8::from_str_radix(&hex[2..4], 16),
            u8::from_str_radix(&hex[4..6], 16),
        )
    {
        return Color::Rgb(r, g, b);
    }
    if let Ok(idx) = s.parse::<u8>() {
        return Color::Indexed(idx);
    }
    match s.to_ascii_lowercase().replace('-', "_").as_str() {
        "black" => Color::Black,
        "red" => Color::Red,
        "green" => Color::Green,
        "yellow" => Color::Yellow,
        "blue" => Color::Blue,
        "magenta" => Color::Magenta,
        "cyan" => Color::Cyan,
        "gray" | "grey" => Color::Gray,
        "dark_gray" | "dark_grey" => Color::DarkGray,
        "light_red" => Color::LightRed,
        "light_green" => Color::LightGreen,
        "light_yellow" => Color::LightYellow,
        "light_blue" => Color::LightBlue,
        "light_magenta" => Color::LightMagenta,
        "light_cyan" => Color::LightCyan,
        "white" => Color::White,
        "reset" => Color::Reset,
        _ => fallback,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_color_variants_and_theme_defaults() {
        assert_eq!(
            parse_color("#8bd5ca", Color::White),
            Color::Rgb(139, 213, 202)
        );
        assert_eq!(parse_color("208", Color::White), Color::Indexed(208));
        assert_eq!(
            parse_color("light-magenta", Color::White),
            Color::LightMagenta
        );
        assert_eq!(parse_color("light_cyan", Color::White), Color::LightCyan);
        assert_eq!(parse_color("not_a_color", Color::Cyan), Color::Cyan);

        let theme = Theme::from_config(&ColorConfig::default());
        assert_eq!(theme.accent, Color::Cyan);
        assert_eq!(theme.heading, Color::LightMagenta);
        assert_eq!(theme.repo_aur, Color::Magenta);
    }
}
