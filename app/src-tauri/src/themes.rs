use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use serde::Serialize;
use serde_json::{Map, Value};

pub const MAX_PACKS: usize = 32;
pub const MAX_ENTRIES: usize = 256;
pub const MAX_THEME_JSON_BYTES: u64 = 256 * 1024;
pub const MAX_SPRITE_BYTES: u64 = 4 * 1024 * 1024;
pub const MAX_SPRITES: usize = 16;
pub const MAX_PROPS: usize = 24;
pub const MAX_ROOM_ENTRIES: usize = 32;
const MAX_NAME_CHARS: usize = 64;
const MAX_DESCRIPTION_CHARS: usize = 280;
const MAX_COLOR_CHARS: usize = 64;
const MAX_ANCHOR: f64 = 4096.0;

pub const TOKEN_NAMES: &[&str] = &[
    "--page",
    "--win",
    "--side",
    "--fg",
    "--fg2",
    "--fg3",
    "--line",
    "--fill",
    "--sel",
    "--tile",
    "--amber",
    "--amber-ink",
    "--red",
    "--green",
    "--blue",
    "--on-accent",
    "--term",
    "--term-fg",
    "--term-dim",
    "--thumb-a",
    "--thumb-b",
    "--thumb-c",
    "--st-wood-hi",
    "--st-wood",
    "--st-wood-lo",
    "--st-brass-hi",
    "--st-brass",
    "--st-brass-lo",
    "--st-enamel",
    "--st-enamel-lo",
    "--st-ink",
    "--st-led-work",
    "--st-led-need",
    "--st-led-mail",
    "--st-led-idle",
    "--st-spotlight",
];

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Anchor {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RoomProp {
    pub image: String,
    pub w: f64,
    pub h: f64,
    pub foot_y: f64,
    pub layer: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct ThemePackRoomOverride {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub palette: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub anchors: BTreeMap<String, Anchor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background_light: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub foreground: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modular: Option<bool>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub props: BTreeMap<String, RoomProp>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SpriteLayout {
    pub format: String,
    pub cols: u16,
    pub rows: u16,
    pub cell_w: u16,
    pub cell_h: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub foot_pad: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frames: Option<Vec<u16>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ThemePack {
    pub id: String,
    pub slug: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub tokens: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room: Option<ThemePackRoomOverride>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub sprites: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub sprite_layouts: BTreeMap<String, SpriteLayout>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layout: Option<crate::theme_layout::StudioLayout>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub layout_errors: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_cast: Option<bool>,
    pub plugins: Vec<crate::plugins::manifest::ThemePluginInfo>,
    pub plugin_errors: Vec<crate::plugins::manifest::ThemePluginError>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resolved_plugins: Vec<crate::plugins::standalone::ThemePluginSelection>,
    #[serde(skip)]
    pub attach: Vec<crate::plugins::manifest::ThemeAttach>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ThemeScan {
    pub packs: Vec<ThemePack>,
    pub warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retired_digests: Vec<String>,
}

pub fn is_valid_slug(slug: &str) -> bool {
    let bytes = slug.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 48
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-')
}

pub(crate) fn is_valid_key(key: &str) -> bool {
    let bytes = key.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 32
        && bytes[0].is_ascii_lowercase()
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-')
}

pub fn is_safe_color(value: &str) -> bool {
    if value.is_empty() || value.len() > MAX_COLOR_CHARS {
        return false;
    }
    const FORBIDDEN: &[&str] = &[
        "url(",
        "@import",
        ";",
        "{",
        "}",
        "expression",
        "<",
        ">",
        "\\",
        "\"",
        "'",
    ];
    let lower = value.to_ascii_lowercase();
    if FORBIDDEN.iter().any(|bad| lower.contains(bad)) || value.chars().any(char::is_control) {
        return false;
    }
    if let Some(hex) = value.strip_prefix('#') {
        return matches!(hex.len(), 3 | 4 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit());
    }
    let Some(open) = value.find('(') else {
        return false;
    };
    if !matches!(&value[..open], "rgb" | "rgba" | "hsl" | "hsla") {
        return false;
    }
    let Some(args) = value[open + 1..].strip_suffix(')') else {
        return false;
    };
    let pieces: Vec<&str> = args
        .split([',', '/', ' '])
        .filter(|piece| !piece.is_empty())
        .collect();
    (3..=4).contains(&pieces.len()) && pieces.iter().all(|piece| is_number(piece))
}

fn is_number(piece: &str) -> bool {
    let number = piece.strip_suffix('%').unwrap_or(piece);
    let digits = number.strip_prefix(['-', '+']).unwrap_or(number);
    !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && digits.bytes().filter(|b| *b == b'.').count() <= 1
        && digits.bytes().any(|b| b.is_ascii_digit())
}

fn is_safe_text(text: &str, max_chars: usize) -> bool {
    !text.trim().is_empty()
        && text.chars().count() <= max_chars
        && !text.chars().any(char::is_control)
}

pub fn scan_theme_packs(data_root: &Path) -> ThemeScan {
    crate::plugins::standalone::scan_plugin_catalog(data_root).themes
}

pub fn scan_themes_dir(themes: &Path) -> ThemeScan {
    let mut scan = ThemeScan::default();
    let Ok(meta) = fs::symlink_metadata(themes) else {
        return scan;
    };
    if !meta.is_dir() {
        scan.warnings
            .push("The themes location is not a folder; no theme packs were loaded.".to_owned());
        return scan;
    }
    let Ok(root) = fs::canonicalize(themes) else {
        return scan;
    };
    let Ok(entries) = fs::read_dir(&root) else {
        scan.warnings
            .push("The themes folder could not be read.".to_owned());
        return scan;
    };
    let mut slugs: Vec<String> = Vec::new();
    let mut invalid = 0usize;
    for entry in entries.flatten().take(MAX_ENTRIES) {
        match entry.file_name().to_str() {
            Some(name) if is_valid_slug(name) => slugs.push(name.to_owned()),
            Some(name) if name.starts_with('.') => {}
            _ => invalid += 1,
        }
    }
    if invalid > 0 {
        scan.warnings.push(format!(
            "{invalid} theme folder(s) with an invalid name were skipped."
        ));
    }
    slugs.sort();
    for slug in slugs {
        if scan.packs.len() >= MAX_PACKS {
            scan.warnings.push(format!(
                "Only the first {MAX_PACKS} theme packs were loaded."
            ));
            break;
        }
        match load_pack(&root, &slug) {
            Ok(pack) => scan.packs.push(pack),
            Err(reason) => scan
                .warnings
                .push(format!("Theme pack {slug} was skipped: {reason}")),
        }
    }
    scan
}

pub fn load_pack(root: &Path, slug: &str) -> Result<ThemePack, String> {
    if !is_valid_slug(slug) {
        return Err("invalid folder name.".to_owned());
    }
    let dir = fs::canonicalize(root.join(slug)).map_err(|_| "folder cannot be read.".to_owned())?;
    if !dir.starts_with(root) || dir == root {
        return Err("folder points outside the themes folder.".to_owned());
    }
    if !dir.is_dir() {
        return Err("not a folder.".to_owned());
    }
    let bytes = read_confined(&dir, Path::new("theme.json"), MAX_THEME_JSON_BYTES)?;
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|_| "theme.json is not valid JSON.".to_owned())?;
    let object = value
        .as_object()
        .ok_or_else(|| "theme.json is not an object.".to_owned())?;

    let name = object
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| is_safe_text(name, MAX_NAME_CHARS))
        .ok_or_else(|| "name is missing or invalid.".to_owned())?
        .to_owned();
    let description = match object.get("description") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) if is_safe_text(text, MAX_DESCRIPTION_CHARS) => {
            Some(text.clone())
        }
        Some(_) => return Err("description is invalid.".to_owned()),
    };

    let mut tokens = BTreeMap::new();
    if let Some(raw) = object.get("tokens") {
        for (key, value) in as_map(raw, "tokens")? {
            if !TOKEN_NAMES.contains(&key.as_str()) {
                return Err(format!("token {} is not allowed.", printable(key)));
            }
            let color = value
                .as_str()
                .filter(|color| is_safe_color(color))
                .ok_or_else(|| format!("token {key} has an unsafe value."))?;
            tokens.insert(key.clone(), color.to_owned());
        }
    }

    let room = match object.get("room") {
        None | Some(Value::Null) => None,
        Some(raw) => Some(parse_room(&dir, raw)?),
    };

    let mut sprites = BTreeMap::new();
    if let Some(raw) = object.get("sprites") {
        let map = as_map(raw, "sprites")?;
        if map.len() > MAX_SPRITES {
            return Err(format!("more than {MAX_SPRITES} sprites."));
        }
        for (key, value) in map {
            if !is_valid_key(key) {
                return Err(format!("sprite key {} is invalid.", printable(key)));
            }
            let relative = value
                .as_str()
                .ok_or_else(|| format!("sprite {key} is not a path."))?;
            sprites.insert(key.clone(), load_sprite(&dir, relative, key)?);
        }
    }

    let mut sprite_layouts = BTreeMap::new();
    if let Some(raw) = object.get("sprite_layouts") {
        let map = as_map(raw, "sprite_layouts")?;
        if map.len() > MAX_SPRITES {
            return Err(format!("more than {MAX_SPRITES} sprite_layouts."));
        }
        for (key, value) in map {
            if !is_valid_key(key) {
                return Err(format!("sprite_layouts key {} is invalid.", printable(key)));
            }
            sprite_layouts.insert(key.clone(), parse_sprite_layout(value, key)?);
        }
    }

    let (layout, layout_errors) =
        match crate::theme_layout::load_layout(&dir, room.as_ref().map(|r| &r.props)) {
            crate::theme_layout::LayoutLoad::Absent => (None, Vec::new()),
            crate::theme_layout::LayoutLoad::Valid(layout) => (Some(layout), Vec::new()),
            crate::theme_layout::LayoutLoad::Invalid(errors) => (None, errors),
        };

    let preview_cast = match object.get("preview_cast") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(flag)) => Some(*flag),
        Some(_) => return Err("preview_cast must be a boolean.".to_owned()),
    };

    let plugin_fields = crate::plugins::manifest::load_theme_plugins(&dir, object);

    Ok(ThemePack {
        id: format!("pack:{slug}"),
        slug: slug.to_owned(),
        name,
        description,
        tokens,
        room,
        sprites,
        sprite_layouts,
        layout,
        layout_errors,
        preview_cast,
        plugins: plugin_fields.plugins,
        plugin_errors: plugin_fields.plugin_errors,
        resolved_plugins: Vec::new(),
        attach: plugin_fields.attach,
    })
}

fn as_map<'a>(value: &'a Value, field: &str) -> Result<&'a Map<String, Value>, String> {
    value
        .as_object()
        .ok_or_else(|| format!("{field} is not an object."))
}

pub(crate) fn printable(key: &str) -> String {
    if key.len() <= 32
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        key.to_owned()
    } else {
        "(invalid)".to_owned()
    }
}

fn parse_sprite_layout(raw: &Value, key: &str) -> Result<SpriteLayout, String> {
    let object = as_map(raw, "sprite_layouts")?;
    let format = object
        .get("format")
        .and_then(Value::as_str)
        .filter(|fmt| {
            matches!(
                *fmt,
                "studio-chibi-v1" | "studio-chibi-v2" | "codex-pet-v1" | "codex-pet-v2"
            )
        })
        .ok_or_else(|| format!("sprite_layouts.{key}.format is invalid."))?
        .to_owned();
    let num = |field: &str, max: u64| -> Result<u16, String> {
        let v = object
            .get(field)
            .and_then(Value::as_u64)
            .filter(|n| (1..=max).contains(n))
            .ok_or_else(|| format!("sprite_layouts.{key}.{field} is invalid."))?;
        u16::try_from(v).map_err(|_| format!("sprite_layouts.{key}.{field} is out of range."))
    };
    let cols = num("cols", 32)?;
    let rows = num("rows", 32)?;
    let cell_w = num("cell_w", 1024)?;
    let cell_h = num("cell_h", 1024)?;
    let foot_pad = match object.get("foot_pad") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_f64()
                .filter(|n| n.is_finite() && (0.0..=0.5).contains(n))
                .ok_or_else(|| format!("sprite_layouts.{key}.foot_pad is invalid."))?,
        ),
    };
    let frames = match object.get("frames") {
        None | Some(Value::Null) => None,
        Some(Value::Array(list)) if list.len() <= usize::from(rows) => {
            let mut parsed = Vec::with_capacity(list.len());
            for item in list {
                let n = item
                    .as_u64()
                    .and_then(|v| u16::try_from(v).ok())
                    .filter(|n| *n >= 1 && *n <= cols)
                    .ok_or_else(|| format!("sprite_layouts.{key}.frames has an invalid count."))?;
                parsed.push(n);
            }
            Some(parsed)
        }
        Some(_) => return Err(format!("sprite_layouts.{key}.frames is invalid.")),
    };
    Ok(SpriteLayout {
        format,
        cols,
        rows,
        cell_w,
        cell_h,
        foot_pad,
        frames,
    })
}

fn parse_room(dir: &Path, raw: &Value) -> Result<ThemePackRoomOverride, String> {
    let object = as_map(raw, "room")?;
    let mut room = ThemePackRoomOverride::default();
    for (field, value) in object {
        match field.as_str() {
            "palette" => {
                let map = as_map(value, "room.palette")?;
                if map.len() > MAX_ROOM_ENTRIES {
                    return Err("room.palette has too many entries.".to_owned());
                }
                for (key, color) in map {
                    if !is_valid_key(key) {
                        return Err(format!("room color {} is invalid.", printable(key)));
                    }
                    let color = color
                        .as_str()
                        .filter(|color| is_safe_color(color))
                        .ok_or_else(|| format!("room color {key} has an unsafe value."))?;
                    room.palette.insert(key.clone(), color.to_owned());
                }
            }
            "anchors" => {
                let map = as_map(value, "room.anchors")?;
                if map.len() > MAX_ROOM_ENTRIES {
                    return Err("room.anchors has too many entries.".to_owned());
                }
                for (key, point) in map {
                    if !is_valid_key(key) {
                        return Err(format!("room anchor {} is invalid.", printable(key)));
                    }
                    let coordinate = |axis: &str| {
                        point
                            .get(axis)
                            .and_then(Value::as_f64)
                            .filter(|n| n.is_finite() && (0.0..=MAX_ANCHOR).contains(n))
                    };
                    let (Some(x), Some(y)) = (coordinate("x"), coordinate("y")) else {
                        return Err(format!("room anchor {key} is invalid."));
                    };
                    room.anchors.insert(key.clone(), Anchor { x, y });
                }
            }
            "background" => {
                let relative = value
                    .as_str()
                    .ok_or_else(|| "room.background is not a path.".to_owned())?;
                room.background = Some(load_sprite(dir, relative, "room.background")?);
            }
            "background_light" => {
                let relative = value
                    .as_str()
                    .ok_or_else(|| "room.background_light is not a path.".to_owned())?;
                room.background_light = Some(load_sprite(dir, relative, "room.background_light")?);
            }
            "foreground" => {
                let relative = value
                    .as_str()
                    .ok_or_else(|| "room.foreground is not a path.".to_owned())?;
                room.foreground = Some(load_sprite(dir, relative, "room.foreground")?);
            }
            "modular" => {
                let flag = value
                    .as_bool()
                    .ok_or_else(|| "room.modular must be a boolean.".to_owned())?;
                room.modular = Some(flag);
            }
            "props" => {
                let map = as_map(value, "room.props")?;
                if map.len() > MAX_PROPS {
                    return Err(format!("room.props has more than {MAX_PROPS} entries."));
                }
                for (key, raw_prop) in map {
                    if !is_valid_key(key) {
                        return Err(format!("room prop {} is invalid.", printable(key)));
                    }
                    room.props
                        .insert(key.clone(), parse_room_prop(dir, raw_prop, key)?);
                }
            }
            _ => return Err(format!("room.{} is not allowed.", printable(field))),
        }
    }
    Ok(room)
}

fn parse_room_prop(dir: &Path, raw: &Value, key: &str) -> Result<RoomProp, String> {
    if let Some(relative) = raw.as_str() {
        return Ok(RoomProp {
            image: load_sprite(dir, relative, &format!("room.props.{key}"))?,
            w: 0.16,
            h: 0.16,
            foot_y: 0.88,
            layer: "sorted".to_owned(),
        });
    }
    let obj = as_map(raw, "room.props")?;
    let relative = obj
        .get("image")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("room.props.{key}.image is missing or not a path."))?;
    let image = load_sprite(dir, relative, &format!("room.props.{key}"))?;
    let unit = |field: &str, default: f64, min: f64| -> Result<f64, String> {
        match obj.get(field) {
            None | Some(Value::Null) => Ok(default),
            Some(v) => v
                .as_f64()
                .filter(|n| n.is_finite() && *n >= min && *n <= 1.0)
                .ok_or_else(|| format!("room.props.{key}.{field} is invalid.")),
        }
    };
    let w = unit("w", 0.16, 0.01)?;
    let h = unit("h", 0.16, 0.01)?;
    let foot_y = unit("foot_y", 0.88, 0.0)?;
    let layer = match obj.get("layer") {
        None | Some(Value::Null) => "sorted".to_owned(),
        Some(Value::String(s)) if matches!(s.as_str(), "floor" | "sorted" | "wall") => s.clone(),
        _ => return Err(format!("room.props.{key}.layer is invalid.")),
    };
    Ok(RoomProp {
        image,
        w,
        h,
        foot_y,
        layer,
    })
}

pub(crate) fn load_sprite(dir: &Path, relative: &str, key: &str) -> Result<String, String> {
    let path = Path::new(relative);
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    let mime = match extension.as_deref() {
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        _ => return Err(format!("sprite {key} is not a .png or .webp file.")),
    };
    let bytes = read_confined(dir, path, MAX_SPRITE_BYTES)
        .map_err(|reason| format!("sprite {key}: {reason}"))?;
    let magic_ok = match mime {
        "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        _ => bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP",
    };
    if !magic_ok {
        return Err(format!("sprite {key} is not a valid image."));
    }
    Ok(format!("data:{mime};base64,{}", base64(&bytes)))
}

pub(crate) fn read_confined(dir: &Path, path: &Path, cap: u64) -> Result<Vec<u8>, String> {
    if path.as_os_str().is_empty()
        || !path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
        || path
            .components()
            .any(|component| component.as_os_str().to_string_lossy().starts_with('.'))
    {
        return Err("path is not a plain relative path inside the pack.".to_owned());
    }
    let joined: PathBuf = dir.join(path);
    let resolved =
        fs::canonicalize(&joined).map_err(|_| "file is missing or unreadable.".to_owned())?;
    if !resolved.starts_with(dir) {
        return Err("file points outside the pack.".to_owned());
    }
    let meta = fs::metadata(&resolved).map_err(|_| "file is unreadable.".to_owned())?;
    if !meta.is_file() {
        return Err("not a regular file.".to_owned());
    }
    if meta.len() > cap {
        return Err(format!("file is larger than {} KiB.", cap / 1024));
    }
    let file = fs::File::open(&resolved).map_err(|_| "file is unreadable.".to_owned())?;
    let mut bytes = Vec::new();
    file.take(cap + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "file is unreadable.".to_owned())?;
    if bytes.len() as u64 > cap {
        return Err(format!("file is larger than {} KiB.", cap / 1024));
    }
    Ok(bytes)
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    fn write_pack(themes: &Path, slug: &str, theme: &Value) -> PathBuf {
        let dir = themes.join(slug);
        fs::create_dir_all(&dir).expect("pack dir");
        fs::write(dir.join("theme.json"), theme.to_string()).expect("theme.json");
        dir
    }

    #[test]
    fn slugs_colors_and_base64() {
        for good in ["a", "0", "night-owl_2", &"a".repeat(48)] {
            assert!(is_valid_slug(good), "{good}");
        }
        for bad in [
            "",
            "..",
            ".x",
            "-a",
            "_a",
            "A",
            "a/b",
            "a b",
            &"a".repeat(49),
        ] {
            assert!(!is_valid_slug(bad), "{bad}");
        }
        for good in [
            "#fff",
            "#ffff",
            "#a0b1c2",
            "#a0b1c2ff",
            "rgb(1, 2, 3)",
            "rgba(1,2,3,0.5)",
            "rgb(10% 20% 30% / 50%)",
            "hsl(120, 50%, 40%)",
            "hsla(120 50% 40% / .5)",
        ] {
            assert!(is_safe_color(good), "{good}");
        }
        for bad in [
            "",
            "red",
            "#ff",
            "#ggg",
            "#fffff",
            "url(x)",
            "rgb(1,2,3);color:red",
            "rgb(1,2,3)}body{",
            "expression(alert(1))",
            "rgb(1,2,3) <b>",
            "rgb(\\31,2,3)",
            "rgb('1',2,3)",
            "rgb(var(--x),2,3)",
            "rgb(1,2)",
            "rgb(1,2,3,4,5)",
            "rgb(1,2,3",
            "@import x",
            "rgb(1,2,3)\n",
            "calc(1px)",
            "rgb(1px,2,3)",
        ] {
            assert!(!is_safe_color(bad), "{bad:?}");
        }
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn a_valid_pack_loads_with_tokens_room_and_sprites() {
        let root = tempfile::tempdir().expect("root");
        let themes = root.path().join("themes");
        let dir = write_pack(
            &themes,
            "night-owl",
            &json!({
                "name": "Night Owl",
                "description": "Dark and cozy.",
                "tokens": {"--page": "#101820", "--amber": "rgb(255, 180, 0)"},
                "room": {
                    "palette": {"floor": "#332211"},
                    "anchors": {"desk": {"x": 12, "y": 40.5}}
                },
                "sprites": {"owl": "sprites/owl.png"}
            }),
        );
        fs::create_dir_all(dir.join("sprites")).expect("sprites");
        fs::write(dir.join("sprites/owl.png"), PNG).expect("png");
        let scan = scan_theme_packs(root.path());
        assert_eq!(scan.warnings, Vec::<String>::new());
        assert_eq!(scan.packs.len(), 1);
        let pack = &scan.packs[0];
        assert_eq!(pack.id, "pack:night-owl");
        assert_eq!(pack.name, "Night Owl");
        assert_eq!(pack.tokens["--page"], "#101820");
        let room = pack.room.as_ref().expect("room");
        assert_eq!(room.palette["floor"], "#332211");
        assert_eq!(room.anchors["desk"], Anchor { x: 12.0, y: 40.5 });
        assert_eq!(
            pack.sprites["owl"],
            format!("data:image/png;base64,{}", base64(PNG))
        );
    }

    #[test]
    fn a_rigs_key_is_ignored_and_the_pack_keeps_its_sprites() {
        let root = tempfile::tempdir().expect("root");
        let themes = root.path().join("themes");
        let dir = write_pack(
            &themes,
            "rigged",
            &json!({
                "name": "Rigged",
                "sprites": {"codex": "sprites/codex.png"},
                "rigs": {"codex": "rigs/codex/rigset.json", "broken": 7}
            }),
        );
        fs::create_dir_all(dir.join("sprites")).expect("sprites");
        fs::write(dir.join("sprites/codex.png"), PNG).expect("png");
        let scan = scan_theme_packs(root.path());
        assert_eq!(scan.warnings, Vec::<String>::new());
        assert_eq!(scan.packs.len(), 1);
        let pack = &scan.packs[0];
        assert!(pack.sprites.contains_key("codex"));
        let wire = serde_json::to_value(pack).expect("serialize");
        assert!(wire.get("rigs").is_none());
        assert!(wire.get("rig_errors").is_none());
    }

    #[test]
    fn a_missing_themes_folder_is_empty() {
        let root = tempfile::tempdir().expect("root");
        assert_eq!(scan_theme_packs(root.path()), ThemeScan::default());
    }

    #[test]
    fn unsafe_packs_are_skipped_without_hiding_valid_ones() {
        let root = tempfile::tempdir().expect("root");
        let themes = root.path().join("themes");
        write_pack(&themes, "good", &json!({"name": "Good"}));
        write_pack(
            &themes,
            "bad-token",
            &json!({"name": "x", "tokens": {"--evil": "#fff"}}),
        );
        write_pack(
            &themes,
            "bad-value",
            &json!({"name": "x", "tokens": {"--fg": "url(https://x)"}}),
        );
        write_pack(
            &themes,
            "traversal",
            &json!({"name": "x", "sprites": {"a": "../good/theme.png"}}),
        );
        write_pack(
            &themes,
            "absolute",
            &json!({"name": "x", "sprites": {"a": "/etc/hosts.png"}}),
        );
        write_pack(
            &themes,
            "wrong-ext",
            &json!({"name": "x", "sprites": {"a": "theme.json"}}),
        );
        write_pack(&themes, "no-name", &json!({"tokens": {}}));
        fs::create_dir_all(themes.join("Bad Name")).expect("bad name");
        fs::create_dir_all(themes.join("broken")).expect("broken");
        fs::write(themes.join("broken/theme.json"), "{not json").expect("broken");
        let big = themes.join("huge");
        fs::create_dir_all(&big).expect("huge");
        fs::write(
            big.join("theme.json"),
            vec![b' '; MAX_THEME_JSON_BYTES as usize + 1],
        )
        .expect("huge");

        let scan = scan_theme_packs(root.path());
        let slugs: Vec<&str> = scan.packs.iter().map(|pack| pack.slug.as_str()).collect();
        assert_eq!(slugs, vec!["good"]);
        assert_eq!(scan.warnings.len(), 9, "{:?}", scan.warnings);
        assert!(scan.warnings.iter().all(|warning| !warning.contains('/')));
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_that_leave_the_themes_or_pack_folder_are_rejected() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().expect("root");
        let outside = tempfile::tempdir().expect("outside");
        write_pack(outside.path(), "elsewhere", &json!({"name": "Elsewhere"}));
        fs::write(outside.path().join("secret.png"), PNG).expect("secret");
        let themes = root.path().join("themes");
        fs::create_dir_all(&themes).expect("themes");
        symlink(outside.path().join("elsewhere"), themes.join("escape")).expect("dir link");
        let dir = write_pack(
            &themes,
            "sprite-escape",
            &json!({"name": "x", "sprites": {"a": "a.png"}}),
        );
        symlink(outside.path().join("secret.png"), dir.join("a.png")).expect("file link");
        let json_dir = themes.join("json-escape");
        fs::create_dir_all(&json_dir).expect("json dir");
        symlink(
            outside.path().join("elsewhere/theme.json"),
            json_dir.join("theme.json"),
        )
        .expect("json link");
        let inside = write_pack(
            &themes,
            "inside",
            &json!({"name": "In", "sprites": {"a": "link.png"}}),
        );
        fs::write(inside.join("real.png"), PNG).expect("real");
        symlink(inside.join("real.png"), inside.join("link.png")).expect("inner link");

        let scan = scan_theme_packs(root.path());
        let slugs: Vec<&str> = scan.packs.iter().map(|pack| pack.slug.as_str()).collect();
        assert_eq!(slugs, vec!["inside"]);
        assert_eq!(scan.warnings.len(), 3, "{:?}", scan.warnings);
    }

    #[test]
    fn room_backgrounds_and_sprite_layouts_load_and_validate() {
        let root = tempfile::tempdir().expect("root");
        let themes = root.path().join("themes");
        let dir = write_pack(
            &themes,
            "ai-studio",
            &json!({
                "name": "AI Studio",
                "preview_cast": true,
                "room": {
                    "background": "room-night.webp",
                    "background_light": "room-day.png",
                    "anchors": {"desk_0": {"x": 200, "y": 320}}
                },
                "sprites": {
                    "claude_code": "claude.webp"
                },
                "sprite_layouts": {
                    "claude_code": {
                        "format": "studio-chibi-v1",
                        "cols": 4,
                        "rows": 6,
                        "cell_w": 192,
                        "cell_h": 208
                    }
                }
            }),
        );
        let webp = b"RIFF\x04\x00\x00\x00WEBP";
        fs::write(dir.join("room-night.webp"), webp).expect("webp");
        fs::write(dir.join("room-day.png"), PNG).expect("png");
        fs::write(dir.join("claude.webp"), webp).expect("sprite");

        let scan = scan_theme_packs(root.path());
        assert!(scan.warnings.is_empty(), "{:?}", scan.warnings);
        assert_eq!(scan.packs.len(), 1);
        let pack = &scan.packs[0];
        let room = pack.room.as_ref().expect("room");
        assert!(
            room.background
                .as_deref()
                .unwrap_or("")
                .starts_with("data:image/webp;base64,")
        );
        assert!(
            room.background_light
                .as_deref()
                .unwrap_or("")
                .starts_with("data:image/png;base64,")
        );
        let layout = pack.sprite_layouts.get("claude_code").expect("layout");
        assert_eq!(layout.format, "studio-chibi-v1");
        assert_eq!(
            (layout.cols, layout.rows, layout.cell_w, layout.cell_h),
            (4, 6, 192, 208)
        );
        assert_eq!(pack.preview_cast, Some(true));
    }

    #[test]
    fn modular_room_props_load_and_validate() {
        let root = tempfile::tempdir().expect("root");
        let themes = root.path().join("themes");
        let dir = write_pack(
            &themes,
            "modstudio",
            &json!({
                "name": "Modular Loft",
                "room": {
                    "modular": true,
                    "background": "shell-night.webp",
                    "props": {
                        "desk": {
                            "image": "props/desk.webp",
                            "w": 0.18,
                            "h": 0.15,
                            "foot_y": 0.86,
                            "layer": "sorted"
                        },
                        "rug": {
                            "image": "props/rug.png",
                            "w": 0.34,
                            "h": 0.22,
                            "foot_y": 0.5,
                            "layer": "floor"
                        },
                        "plant": "props/plant.png"
                    }
                }
            }),
        );
        fs::create_dir_all(dir.join("props")).expect("props");
        fs::write(dir.join("shell-night.webp"), b"RIFF\x04\x00\x00\x00WEBP").expect("bg");
        fs::write(dir.join("props/desk.webp"), b"RIFF\x04\x00\x00\x00WEBP").expect("desk");
        fs::write(dir.join("props/rug.png"), PNG).expect("rug");
        fs::write(dir.join("props/plant.png"), PNG).expect("plant");

        let scan = scan_theme_packs(root.path());
        assert!(scan.warnings.is_empty(), "{:?}", scan.warnings);
        assert_eq!(scan.packs.len(), 1);
        let room = scan.packs[0].room.as_ref().expect("room");
        assert_eq!(room.modular, Some(true));
        assert_eq!(room.props.len(), 3);
        let desk = room.props.get("desk").expect("desk");
        assert!(desk.image.starts_with("data:image/webp;base64,"));
        assert_eq!(desk.layer, "sorted");
        assert!((desk.w - 0.18).abs() < 1e-9);
        assert_eq!(room.props.get("rug").expect("rug").layer, "floor");
        assert_eq!(room.props.get("plant").expect("plant").layer, "sorted");

        let bad = write_pack(
            &themes,
            "badprop",
            &json!({
                "name": "Bad Prop",
                "room": {
                    "props": {
                        "desk": { "image": "a.png", "layer": "ceiling" }
                    }
                }
            }),
        );
        fs::write(bad.join("a.png"), PNG).expect("png");
        let scan = scan_theme_packs(root.path());
        assert_eq!(scan.packs.len(), 1);
        assert_eq!(scan.warnings.len(), 1);
    }

    #[test]
    fn caps_apply_to_sprites_and_pack_count() {
        let root = tempfile::tempdir().expect("root");
        let themes = root.path().join("themes");
        let sprites: Map<String, Value> = (0..=MAX_SPRITES)
            .map(|index| (format!("s{index}"), json!("a.png")))
            .collect();
        let many = write_pack(&themes, "many", &json!({"name": "x", "sprites": sprites}));
        fs::write(many.join("a.png"), PNG).expect("png");
        let large = write_pack(
            &themes,
            "large",
            &json!({"name": "x", "sprites": {"a": "a.png"}}),
        );
        let mut big = PNG.to_vec();
        big.resize(MAX_SPRITE_BYTES as usize + 1, 0);
        fs::write(large.join("a.png"), big).expect("big");
        let fake = write_pack(
            &themes,
            "fake",
            &json!({"name": "x", "sprites": {"a": "a.webp"}}),
        );
        fs::write(fake.join("a.webp"), b"<svg></svg>").expect("fake");
        let scan = scan_theme_packs(root.path());
        assert!(scan.packs.is_empty());
        assert_eq!(scan.warnings.len(), 3);

        let root = tempfile::tempdir().expect("root");
        let themes = root.path().join("themes");
        for index in 0..MAX_PACKS + 2 {
            write_pack(&themes, &format!("p{index:02}"), &json!({"name": "P"}));
        }
        let scan = scan_theme_packs(root.path());
        assert_eq!(scan.packs.len(), MAX_PACKS);
        assert_eq!(scan.warnings.len(), 1);
    }

    #[test]
    fn studio_v4_tokens_layout_and_bad_layout_keeps_pack() {
        let root = tempfile::tempdir().expect("root");
        let themes = root.path().join("themes");
        let good = write_pack(
            &themes,
            "salon-pack",
            &json!({
                "name": "Salon Pack",
                "tokens": {
                    "--st-wood": "#6b4329",
                    "--st-brass": "#c9a45c",
                    "--st-enamel": "#f6eedd",
                    "--st-spotlight": "rgba(255, 214, 140, 0.35)"
                },
                "room": {
                    "modular": true,
                    "props": {
                        "desk": "desk.png"
                    }
                },
                "sprites": {
                    "claude_code": "claude.webp"
                },
                "sprite_layouts": {
                    "claude_code": {
                        "format": "studio-chibi-v2",
                        "cols": 8,
                        "rows": 12,
                        "cell_w": 192,
                        "cell_h": 208,
                        "foot_pad": 0.06,
                        "frames": [4, 8, 8, 8, 8, 6, 6, 6, 6, 4, 6, 6]
                    }
                }
            }),
        );
        fs::write(good.join("desk.png"), PNG).expect("desk");
        fs::write(good.join("claude.webp"), b"RIFF\x04\x00\x00\x00WEBP").expect("sprite");
        fs::write(
            good.join("layout.json"),
            json!({
                "version": 1,
                "grid": { "cols": 16, "rows": 20, "spawn": [8, 18] },
                "furniture": {
                    "workstation": {
                        "mount": "floor",
                        "cells": ["XXX", "#S#"],
                        "parts": [{ "prop": "desk", "origin": [1.5, 1.0], "sort_z": 1.0 }],
                        "slots": [{
                            "id": "seat",
                            "kind": "sit",
                            "at": [1, 1],
                            "facing": "up",
                            "pose": "sit_work",
                            "actions": ["work"],
                            "approach": [1, 2]
                        }]
                    }
                },
                "placements": [
                    { "id": "ws_0", "type": "workstation", "at": [1, 4], "binding": { "kind": "workstation", "order": 0 } }
                ]
            })
            .to_string(),
        )
        .expect("layout");

        let bad_layout = write_pack(
            &themes,
            "broken-layout",
            &json!({
                "name": "Broken Layout Pack",
                "room": { "modular": true, "props": { "desk": "desk.png" } }
            }),
        );
        fs::write(bad_layout.join("desk.png"), PNG).expect("desk");
        fs::write(bad_layout.join("layout.json"), "{ invalid json").expect("bad layout");

        let scan = scan_theme_packs(root.path());
        assert!(scan.warnings.is_empty(), "{:?}", scan.warnings);
        assert_eq!(scan.packs.len(), 2);

        let broken = scan
            .packs
            .iter()
            .find(|p| p.slug == "broken-layout")
            .expect("broken-layout pack still loaded");
        assert!(broken.layout.is_none());
        assert!(!broken.layout_errors.is_empty());

        let salon = scan
            .packs
            .iter()
            .find(|p| p.slug == "salon-pack")
            .expect("salon-pack");
        assert!(salon.layout_errors.is_empty());
        assert!(salon.layout.is_some());
        assert_eq!(salon.tokens["--st-brass"], "#c9a45c");
        let sl = salon.sprite_layouts.get("claude_code").expect("v2 layout");
        assert_eq!(sl.format, "studio-chibi-v2");
        assert_eq!(sl.foot_pad, Some(0.06));
        assert_eq!(sl.frames.as_ref().map(Vec::len), Some(12));
    }
}
