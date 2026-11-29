use std::fs;
use std::path::PathBuf;

#[derive(Debug, PartialEq, Eq)]
pub struct GeneralConfig {
    pub aur_only: bool,
    pub repo_only: bool,
    pub verbose: bool,
    pub diff_prog: String,
    pub build_dir: String,
    pub animations: bool,
    pub privilege_cmd: Option<String>,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        let home = std::env::var("HOME").map_or_else(|_| PathBuf::from("/"), PathBuf::from);
        Self {
            aur_only: false,
            repo_only: false,
            verbose: false,
            diff_prog: "vimdiff".to_string(),
            build_dir: home.join(".cache/haj/aur").to_string_lossy().to_string(),
            animations: true,
            privilege_cmd: None,
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct HajConfig {
    pub general: GeneralConfig,
}

enum TomlScalar {
    Bool(bool),
    Str(String),
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_double {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else {
            match ch {
                '"' => in_double = true,
                '\'' => in_single = true,
                '#' => return &line[..idx],
                _ => {}
            }
        }
    }
    line
}

fn parse_toml_scalar(raw: &str) -> Result<TomlScalar, String> {
    let val = raw.trim();
    if val == "true" {
        return Ok(TomlScalar::Bool(true));
    }
    if val == "false" {
        return Ok(TomlScalar::Bool(false));
    }
    if let Some(inner) = val.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some('r') => out.push('\r'),
                    Some(other) => return Err(format!("unsupported escape \\{other}")),
                    None => return Err("unterminated escape sequence".to_string()),
                }
            } else if ch == '"' {
                return Err("unexpected unescaped quote in string".to_string());
            } else {
                out.push(ch);
            }
        }
        return Ok(TomlScalar::Str(out));
    }
    if let Some(inner) = val.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        return Ok(TomlScalar::Str(inner.to_string()));
    }
    Err(format!("invalid config value: {val}"))
}

fn expect_bool(v: TomlScalar, key: &str) -> Result<bool, String> {
    match v {
        TomlScalar::Bool(b) => Ok(b),
        TomlScalar::Str(_) => Err(format!("expected boolean for '{key}'")),
    }
}

fn expect_string(v: TomlScalar, key: &str) -> Result<String, String> {
    match v {
        TomlScalar::Str(s) => Ok(s),
        TomlScalar::Bool(_) => Err(format!("expected string for '{key}'")),
    }
}

pub fn parse_haj_config(contents: &str) -> Result<HajConfig, String> {
    let mut cfg = HajConfig::default();
    let mut section = String::new();

    for (idx, raw_line) in contents.lines().enumerate() {
        let line_no = idx + 1;
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
                return Err(format!("line {line_no}: invalid section header"));
            };
            section = name.trim().to_string();
            continue;
        }
        let Some((key_raw, val_raw)) = line.split_once('=') else {
            return Err(format!("line {line_no}: expected 'key = value'"));
        };
        let key = key_raw.trim();
        if key.is_empty() {
            return Err(format!("line {line_no}: empty key"));
        }
        let parsed = parse_toml_scalar(val_raw).map_err(|e| format!("line {line_no}: {e}"))?;
        if section == "general" {
            match key {
                "aur_only" => cfg.general.aur_only = expect_bool(parsed, key)?,
                "repo_only" => cfg.general.repo_only = expect_bool(parsed, key)?,
                "verbose" => cfg.general.verbose = expect_bool(parsed, key)?,
                "animations" => cfg.general.animations = expect_bool(parsed, key)?,
                "diff_prog" => cfg.general.diff_prog = expect_string(parsed, key)?,
                "build_dir" => cfg.general.build_dir = expect_string(parsed, key)?,
                "privilege_cmd" => cfg.general.privilege_cmd = Some(expect_string(parsed, key)?),
                _ => {}
            }
        }
    }

    Ok(cfg)
}

fn escape_toml_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out
}

pub fn format_haj_config(cfg: &HajConfig) -> String {
    let g = &cfg.general;
    let mut out = format!(
        "# haj package manager configuration\n\n[general]\naur_only = {}\nrepo_only = {}\nverbose = {}\ndiff_prog = \"{}\"\nbuild_dir = \"{}\"\nanimations = {}\n",
        g.aur_only,
        g.repo_only,
        g.verbose,
        escape_toml_string(&g.diff_prog),
        escape_toml_string(&g.build_dir),
        g.animations,
    );
    if let Some(ref priv_cmd) = g.privilege_cmd {
        out.push_str(&format!(
            "privilege_cmd = \"{}\"\n",
            escape_toml_string(priv_cmd)
        ));
    }
    out
}

pub fn expand_tilde(path: &str, home: Option<&str>) -> PathBuf {
    if path == "~"
        && let Some(h) = home
    {
        return PathBuf::from(h);
    }
    if let Some(rest) = path.strip_prefix("~/")
        && let Some(h) = home
    {
        return PathBuf::from(h).join(rest);
    }
    PathBuf::from(path)
}

pub fn resolve_aur_cache_dir() -> PathBuf {
    let cfg = load_config();
    let home = std::env::var("HOME").ok();
    expand_tilde(&cfg.general.build_dir, home.as_deref())
}

pub fn load_config() -> HajConfig {
    let config_dir = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .ok()
        .or_else(|| {
            std::env::var("HOME")
                .map(|h| PathBuf::from(h).join(".config"))
                .ok()
        })
        .unwrap_or_else(|| PathBuf::from("/etc/haj"))
        .join("haj");

    let config_path = config_dir.join("config.toml");

    if !config_path.exists() {
        if let Err(e) = fs::create_dir_all(&config_dir) {
            eprintln!("\x1b[31m✗ failed to create config directory: {e}\x1b[0m");
            return HajConfig::default();
        }

        let default_config = HajConfig::default();
        let toml_string = format_haj_config(&default_config);

        if let Err(e) = fs::write(&config_path, toml_string) {
            eprintln!("\x1b[31m✗ failed to write config.toml: {e}\x1b[0m");
        }

        return default_config;
    }

    match fs::read_to_string(&config_path) {
        Ok(contents) => match parse_haj_config(&contents) {
            Ok(config) => {
                let updated_toml = format_haj_config(&config);
                if contents != updated_toml
                    && let Err(e) = fs::write(&config_path, &updated_toml)
                {
                    eprintln!("\x1b[31m✗ failed to update config.toml: {e}\x1b[0m");
                }
                config
            }
            Err(e) => {
                eprintln!("\x1b[31m✗ failed to parse config.toml: {e}\x1b[0m");
                HajConfig::default()
            }
        },
        Err(_) => HajConfig::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_and_format_config_roundtrip() {
        let input = r#"
# custom user settings
[general]
aur_only = true
diff_prog = "nvim -d" # inline comment
build_dir = '/tmp/aur#dir'
animations = false
privilege_cmd = "doas"
"#;
        let cfg = parse_haj_config(input).unwrap();
        assert!(cfg.general.aur_only);
        assert!(!cfg.general.repo_only);
        assert!(!cfg.general.animations);
        assert_eq!(cfg.general.diff_prog, "nvim -d");
        assert_eq!(cfg.general.build_dir, "/tmp/aur#dir");
        assert_eq!(cfg.general.privilege_cmd.as_deref(), Some("doas"));

        let rendered = format_haj_config(&cfg);
        let reparsed = parse_haj_config(&rendered).unwrap();
        assert_eq!(cfg, reparsed);
    }

    #[test]
    fn test_parse_config_rejects_invalid_toml() {
        assert!(parse_haj_config("invalid toml syntax = {[").is_err());
        assert!(parse_haj_config("[general\naur_only = true").is_err());
        assert!(parse_haj_config("[general]\nverbose = \"yes\"").is_err());
        assert!(parse_haj_config("[general]\ndiff_prog = \"unclosed").is_err());
    }

    #[test]
    fn test_expand_tilde() {
        assert_eq!(
            expand_tilde("~/.cache/haj/aur", Some("/home/alice")),
            PathBuf::from("/home/alice/.cache/haj/aur")
        );
        assert_eq!(
            expand_tilde("/var/tmp/aur", Some("/home/alice")),
            PathBuf::from("/var/tmp/aur")
        );
    }
}
