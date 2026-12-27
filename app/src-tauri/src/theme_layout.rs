use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

use serde::Serialize;
use serde_json::{Map, Value};

use crate::themes::{RoomProp, is_valid_key, is_valid_slug, printable, read_confined};

pub const MAX_LAYOUT_JSON_BYTES: u64 = 64 * 1024;
pub const MIN_GRID_DIM: u16 = 8;
pub const MAX_GRID_DIM: u16 = 32;
pub const MAX_FURNITURE_TYPES: usize = 24;
pub const MAX_PLACEMENTS: usize = 48;
pub const MAX_PARTS_PER_TYPE: usize = 12;
pub const MAX_SLOTS_PER_TYPE: usize = 6;

const MOUNTS: &[&str] = &["floor", "wall", "fixture"];
const FACINGS: &[&str] = &["up", "down", "left", "right"];
const SLOT_KINDS: &[&str] = &["sit", "stand"];
const SLOT_ACTIONS: &[&str] = &["work", "wait", "idle", "tea", "browse", "gaze", "chat"];
const SLOT_POSES: &[&str] = &[
    "idle",
    "sit_work",
    "sit_front",
    "tea_sip",
    "browse",
    "gaze",
    "alert",
    "wave",
    "cheer",
];
const SLOT_FALLBACKS: &[&str] = &["seat_sink", "stand"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LayoutGrid {
    pub cols: u16,
    pub rows: u16,
    pub spawn: [u16; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FurniturePart {
    pub prop: String,
    pub origin: [f64; 2],
    pub sort_z: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screen: Option<[f64; 4]>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FurnitureSlot {
    pub id: String,
    pub kind: String,
    pub at: [i32; 2],
    pub facing: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry_facing: Option<BTreeMap<String, String>>,
    pub pose: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback: Option<String>,
    pub actions: Vec<String>,
    pub approach: [i32; 2],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seat_z: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seat_drop: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dwell: Option<[f64; 2]>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FurnitureDef {
    pub mount: String,
    pub cells: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<FurniturePart>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub slots: Vec<FurnitureSlot>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PlacementBinding {
    Workstation { order: u16 },
    Project { slug: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlacementUnlock {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seats_needed: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub milestones_done: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_projects: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FurniturePlacement {
    pub id: String,
    #[serde(rename = "type")]
    pub furniture_type: String,
    pub at: [i32; 2],
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mirror: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binding: Option<PlacementBinding>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unlock: Option<PlacementUnlock>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StudioLayout {
    pub version: u8,
    pub grid: LayoutGrid,
    pub furniture: BTreeMap<String, FurnitureDef>,
    pub placements: Vec<FurniturePlacement>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LayoutLoad {
    Absent,
    Valid(StudioLayout),
    Invalid(Vec<String>),
}

pub fn load_layout(dir: &Path, props: Option<&BTreeMap<String, RoomProp>>) -> LayoutLoad {
    let candidate = dir.join("layout.json");
    if std::fs::symlink_metadata(&candidate).is_err() {
        return LayoutLoad::Absent;
    }
    let bytes = match read_confined(dir, Path::new("layout.json"), MAX_LAYOUT_JSON_BYTES) {
        Ok(bytes) => bytes,
        Err(reason) => return LayoutLoad::Invalid(vec![format!("layout.json: {reason}")]),
    };
    let value: Value = match serde_json::from_slice(&bytes) {
        Ok(value) => value,
        Err(error) => {
            return LayoutLoad::Invalid(vec![format!("layout.json is not valid JSON: {error}")]);
        }
    };
    let empty_props = BTreeMap::new();
    let props = props.unwrap_or(&empty_props);
    match parse_layout_value(&value, props) {
        Ok(layout) => LayoutLoad::Valid(layout),
        Err(errors) => LayoutLoad::Invalid(errors),
    }
}

pub fn parse_layout_value(
    value: &Value,
    props: &BTreeMap<String, RoomProp>,
) -> Result<StudioLayout, Vec<String>> {
    let mut errors = Vec::new();
    let Some(root) = value.as_object() else {
        return Err(vec!["layout.json root must be a JSON object.".to_owned()]);
    };
    reject_unknown_keys(
        root,
        &["version", "grid", "furniture", "placements"],
        "layout.json",
        &mut errors,
    );

    let version = match root.get("version").and_then(Value::as_u64) {
        Some(1) => 1u8,
        Some(other) => {
            errors.push(format!("layout.json version must be 1 (got {other})."));
            1u8
        }
        None => {
            errors.push("layout.json version is missing or not integer 1.".to_owned());
            1u8
        }
    };

    let grid = parse_grid(root.get("grid"), &mut errors);
    let furniture = parse_furniture_map(root.get("furniture"), props, &mut errors);
    let placements = parse_placements(root.get("placements"), &furniture, &mut errors);

    if let Some(grid_val) = &grid {
        validate_semantics(grid_val, &furniture, &placements, &mut errors);
    }

    if errors.is_empty() {
        Ok(StudioLayout {
            version,
            grid: grid.expect("grid validated without errors"),
            furniture,
            placements,
        })
    } else {
        Err(errors)
    }
}

fn reject_unknown_keys(
    obj: &Map<String, Value>,
    allowed: &[&str],
    context: &str,
    errors: &mut Vec<String>,
) {
    for key in obj.keys() {
        if !allowed.contains(&key.as_str()) {
            errors.push(format!("{context}: unknown field \"{}\".", printable(key)));
        }
    }
}

fn parse_grid(raw: Option<&Value>, errors: &mut Vec<String>) -> Option<LayoutGrid> {
    let Some(obj) = raw.and_then(Value::as_object) else {
        errors.push("grid must be an object with cols, rows, and spawn.".to_owned());
        return None;
    };
    reject_unknown_keys(obj, &["cols", "rows", "spawn"], "grid", errors);

    let cols = parse_u16_range(
        obj.get("cols"),
        MIN_GRID_DIM,
        MAX_GRID_DIM,
        "grid.cols",
        errors,
    );
    let rows = parse_u16_range(
        obj.get("rows"),
        MIN_GRID_DIM,
        MAX_GRID_DIM,
        "grid.rows",
        errors,
    );
    let spawn = parse_u16_pair(obj.get("spawn"), "grid.spawn", errors);

    let (Some(cols), Some(rows), Some(spawn)) = (cols, rows, spawn) else {
        return None;
    };
    if spawn[0] >= cols || spawn[1] >= rows {
        errors.push(format!(
            "grid.spawn ({},{}) is outside grid {}x{}.",
            spawn[0], spawn[1], cols, rows
        ));
    }
    Some(LayoutGrid { cols, rows, spawn })
}

fn parse_furniture_map(
    raw: Option<&Value>,
    props: &BTreeMap<String, RoomProp>,
    errors: &mut Vec<String>,
) -> BTreeMap<String, FurnitureDef> {
    let mut out = BTreeMap::new();
    let Some(map) = raw.and_then(Value::as_object) else {
        errors.push("furniture must be a JSON object.".to_owned());
        return out;
    };
    if map.len() > MAX_FURNITURE_TYPES {
        errors.push(format!(
            "furniture defines {} types (max {MAX_FURNITURE_TYPES}).",
            map.len()
        ));
    }
    for (key, value) in map {
        if !is_valid_key(key) {
            errors.push(format!(
                "furniture key \"{}\" is invalid (use lowercase a-z, 0-9, _, -).",
                printable(key)
            ));
            continue;
        }
        if let Some(def) = parse_furniture_def(key, value, props, errors) {
            out.insert(key.clone(), def);
        }
    }
    out
}

fn parse_furniture_def(
    name: &str,
    raw: &Value,
    props: &BTreeMap<String, RoomProp>,
    errors: &mut Vec<String>,
) -> Option<FurnitureDef> {
    let ctx = format!("furniture.{name}");
    let Some(obj) = raw.as_object() else {
        errors.push(format!("{ctx} must be an object."));
        return None;
    };
    reject_unknown_keys(obj, &["mount", "cells", "parts", "slots"], &ctx, errors);

    let mount = match obj.get("mount").and_then(Value::as_str) {
        Some(m) if MOUNTS.contains(&m) => m.to_owned(),
        _ => {
            errors.push(format!("{ctx}.mount must be one of floor, wall, fixture."));
            "floor".to_owned()
        }
    };

    let mut cells = Vec::new();
    match obj.get("cells") {
        Some(Value::Array(rows)) => {
            let mut expected_width: Option<usize> = None;
            if rows.len() > usize::from(MAX_GRID_DIM) {
                errors.push(format!("{ctx}.cells has too many rows."));
            }
            for (row_idx, row_val) in rows.iter().enumerate() {
                let Some(row) = row_val.as_str() else {
                    errors.push(format!("{ctx}.cells[{row_idx}] must be a string."));
                    continue;
                };
                if row.is_empty() || row.len() > usize::from(MAX_GRID_DIM) {
                    errors.push(format!(
                        "{ctx}.cells[{row_idx}] width {} is out of bounds.",
                        row.len()
                    ));
                }
                if let Some(w) = expected_width {
                    if row.len() != w {
                        errors.push(format!(
                            "{ctx}.cells[{row_idx}] has length {}, expected {w}.",
                            row.len()
                        ));
                    }
                } else {
                    expected_width = Some(row.len());
                }
                if !row.bytes().all(|b| matches!(b, b'X' | b'#' | b'S' | b'.')) {
                    errors.push(format!(
                        "{ctx}.cells[{row_idx}] contains characters outside X#S."
                    ));
                }
                cells.push(row.to_owned());
            }
        }
        None if mount != "floor" => {}
        _ => errors.push(format!("{ctx}.cells must be an array of cell strings.")),
    }

    let mut parts = Vec::new();
    if let Some(raw_parts) = obj.get("parts") {
        match raw_parts.as_array() {
            Some(list) => {
                if list.len() > MAX_PARTS_PER_TYPE {
                    errors.push(format!(
                        "{ctx}.parts has {} entries (max {MAX_PARTS_PER_TYPE}).",
                        list.len()
                    ));
                }
                for (idx, item) in list.iter().enumerate() {
                    if let Some(part) =
                        parse_part(&format!("{ctx}.parts[{idx}]"), item, props, errors)
                    {
                        parts.push(part);
                    }
                }
            }
            None => errors.push(format!("{ctx}.parts must be an array.")),
        }
    }

    let mut slots = Vec::new();
    let mut seen_slot_ids = BTreeSet::new();
    if let Some(raw_slots) = obj.get("slots") {
        match raw_slots.as_array() {
            Some(list) => {
                if list.len() > MAX_SLOTS_PER_TYPE {
                    errors.push(format!(
                        "{ctx}.slots has {} entries (max {MAX_SLOTS_PER_TYPE}).",
                        list.len()
                    ));
                }
                for (idx, item) in list.iter().enumerate() {
                    if let Some(slot) = parse_slot(&format!("{ctx}.slots[{idx}]"), item, errors) {
                        if !seen_slot_ids.insert(slot.id.clone()) {
                            errors.push(format!(
                                "{ctx}.slots[{idx}]: duplicate slot id \"{}\".",
                                slot.id
                            ));
                        }
                        slots.push(slot);
                    }
                }
            }
            None => errors.push(format!("{ctx}.slots must be an array.")),
        }
    }

    Some(FurnitureDef {
        mount,
        cells,
        parts,
        slots,
    })
}

fn parse_part(
    ctx: &str,
    raw: &Value,
    props: &BTreeMap<String, RoomProp>,
    errors: &mut Vec<String>,
) -> Option<FurniturePart> {
    let Some(obj) = raw.as_object() else {
        errors.push(format!("{ctx} must be an object."));
        return None;
    };
    reject_unknown_keys(obj, &["prop", "origin", "sort_z", "screen"], ctx, errors);

    let prop = match obj.get("prop").and_then(Value::as_str) {
        Some(key) if is_valid_key(key) => {
            if !props.contains_key(key) {
                errors.push(format!(
                    "{ctx}: unknown prop \"{key}\" (not declared in theme.json room.props)."
                ));
            }
            key.to_owned()
        }
        _ => {
            errors.push(format!("{ctx}.prop must be a valid prop key."));
            return None;
        }
    };

    let origin = parse_f64_pair(obj.get("origin"), &format!("{ctx}.origin"), errors)?;
    let sort_z = parse_finite_f64(obj.get("sort_z"), &format!("{ctx}.sort_z"), errors)?;
    let screen = match obj.get("screen") {
        None | Some(Value::Null) => None,
        Some(val) => parse_screen_rect(val, &format!("{ctx}.screen"), errors),
    };

    Some(FurniturePart {
        prop,
        origin,
        sort_z,
        screen,
    })
}

fn parse_slot(ctx: &str, raw: &Value, errors: &mut Vec<String>) -> Option<FurnitureSlot> {
    let Some(obj) = raw.as_object() else {
        errors.push(format!("{ctx} must be an object."));
        return None;
    };
    reject_unknown_keys(
        obj,
        &[
            "id",
            "kind",
            "at",
            "facing",
            "entry_facing",
            "pose",
            "fallback",
            "actions",
            "approach",
            "seat_z",
            "seat_drop",
            "dwell",
        ],
        ctx,
        errors,
    );

    let id = match obj.get("id").and_then(Value::as_str) {
        Some(id) if is_valid_key(id) => id.to_owned(),
        _ => {
            errors.push(format!("{ctx}.id must be a valid key."));
            return None;
        }
    };

    let kind = match obj.get("kind").and_then(Value::as_str) {
        Some(k) if SLOT_KINDS.contains(&k) => k.to_owned(),
        _ => {
            errors.push(format!("{ctx}.kind must be \"sit\" or \"stand\"."));
            "stand".to_owned()
        }
    };

    let at = parse_i32_pair(obj.get("at"), &format!("{ctx}.at"), errors)?;

    let facing = match obj.get("facing").and_then(Value::as_str) {
        Some(f) if FACINGS.contains(&f) => f.to_owned(),
        _ => {
            errors.push(format!(
                "{ctx}.facing must be one of up, down, left, right."
            ));
            "down".to_owned()
        }
    };

    let entry_facing = match obj.get("entry_facing") {
        None | Some(Value::Null) => None,
        Some(Value::Object(map)) => {
            let mut parsed = BTreeMap::new();
            for (k, v) in map {
                if !FACINGS.contains(&k.as_str()) {
                    errors.push(format!(
                        "{ctx}.entry_facing key \"{}\" must be one of up, down, left, right.",
                        printable(k)
                    ));
                    continue;
                }
                match v.as_str() {
                    Some(f) if FACINGS.contains(&f) => {
                        parsed.insert(k.clone(), f.to_owned());
                    }
                    _ => {
                        errors.push(format!(
                            "{ctx}.entry_facing[\"{}\"] must be one of up, down, left, right.",
                            printable(k)
                        ));
                    }
                }
            }
            if parsed.is_empty() {
                None
            } else {
                Some(parsed)
            }
        }
        Some(_) => {
            errors.push(format!(
                "{ctx}.entry_facing must be an object mapping up/down/left/right to up/down/left/right."
            ));
            None
        }
    };

    let pose = match obj.get("pose").and_then(Value::as_str) {
        Some(p) if SLOT_POSES.contains(&p) => p.to_owned(),
        _ => {
            errors.push(format!("{ctx}.pose is invalid."));
            "idle".to_owned()
        }
    };

    let fallback = match obj.get("fallback") {
        None | Some(Value::Null) => None,
        Some(Value::String(fb)) if SLOT_FALLBACKS.contains(&fb.as_str()) => Some(fb.clone()),
        _ => {
            errors.push(format!(
                "{ctx}.fallback must be \"seat_sink\" or \"stand\"."
            ));
            None
        }
    };

    let mut actions = Vec::new();
    match obj.get("actions").and_then(Value::as_array) {
        Some(list) if !list.is_empty() => {
            for action_val in list {
                match action_val.as_str() {
                    Some(a) if SLOT_ACTIONS.contains(&a) => actions.push(a.to_owned()),
                    _ => errors.push(format!("{ctx}.actions contains an invalid action.")),
                }
            }
        }
        _ => errors.push(format!("{ctx}.actions must be a non-empty array.")),
    }

    let approach = match obj.get("approach") {
        None | Some(Value::Null) => {
            if kind == "sit" {
                errors.push(format!("{ctx}.approach is required for sit slots."));
            }
            at
        }
        Some(val) => parse_i32_pair(Some(val), &format!("{ctx}.approach"), errors).unwrap_or(at),
    };

    let seat_z = match obj.get("seat_z") {
        None | Some(Value::Null) => None,
        Some(v) => parse_finite_f64(Some(v), &format!("{ctx}.seat_z"), errors),
    };

    let seat_drop = match obj.get("seat_drop") {
        None | Some(Value::Null) => None,
        Some(v) => match parse_finite_f64(Some(v), &format!("{ctx}.seat_drop"), errors) {
            Some(d) if (0.0..=1.0).contains(&d) => Some(d),
            Some(_) => {
                errors.push(format!("{ctx}.seat_drop must be within 0..=1."));
                None
            }
            None => None,
        },
    };

    let dwell = match obj.get("dwell") {
        None | Some(Value::Null) => None,
        Some(v) => match parse_f64_pair(Some(v), &format!("{ctx}.dwell"), errors) {
            Some([min_s, max_s]) if min_s >= 1.0 && max_s >= min_s => Some([min_s, max_s]),
            Some(_) => {
                errors.push(format!(
                    "{ctx}.dwell must be [min, max] with 1 <= min <= max."
                ));
                None
            }
            None => None,
        },
    };

    Some(FurnitureSlot {
        id,
        kind,
        at,
        facing,
        entry_facing,
        pose,
        fallback,
        actions,
        approach,
        seat_z,
        seat_drop,
        dwell,
    })
}

fn parse_placements(
    raw: Option<&Value>,
    furniture: &BTreeMap<String, FurnitureDef>,
    errors: &mut Vec<String>,
) -> Vec<FurniturePlacement> {
    let mut out = Vec::new();
    let Some(list) = raw.and_then(Value::as_array) else {
        errors.push("placements must be an array.".to_owned());
        return out;
    };
    if list.len() > MAX_PLACEMENTS {
        errors.push(format!(
            "placements has {} entries (max {MAX_PLACEMENTS}).",
            list.len()
        ));
    }
    let mut seen_ids = BTreeSet::new();
    for (idx, item) in list.iter().enumerate() {
        let ctx = format!("placements[{idx}]");
        let Some(obj) = item.as_object() else {
            errors.push(format!("{ctx} must be an object."));
            continue;
        };
        reject_unknown_keys(
            obj,
            &["id", "type", "at", "mirror", "binding", "unlock"],
            &ctx,
            errors,
        );

        let id = match obj.get("id").and_then(Value::as_str) {
            Some(id) if is_valid_key(id) => id.to_owned(),
            _ => {
                errors.push(format!("{ctx}.id must be a valid key."));
                continue;
            }
        };
        if !seen_ids.insert(id.clone()) {
            errors.push(format!("{ctx} \"{id}\": duplicate placement id."));
        }
        let label = format!("{ctx} \"{id}\"");

        let furniture_type = match obj.get("type").and_then(Value::as_str) {
            Some(ft) if is_valid_key(ft) => {
                if !furniture.contains_key(ft) {
                    errors.push(format!("{label}: unknown furniture type \"{ft}\"."));
                }
                ft.to_owned()
            }
            _ => {
                errors.push(format!("{label}: type must be a valid furniture key."));
                continue;
            }
        };

        let Some(at) = parse_i32_pair(obj.get("at"), &format!("{label}.at"), errors) else {
            continue;
        };

        let mirror = match obj.get("mirror") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            _ => {
                errors.push(format!("{label}.mirror must be a boolean."));
                false
            }
        };

        let binding = match obj.get("binding") {
            None | Some(Value::Null) => None,
            Some(v) => parse_binding(v, &format!("{label}.binding"), errors),
        };

        let unlock = match obj.get("unlock") {
            None | Some(Value::Null) => None,
            Some(v) => parse_unlock(v, &format!("{label}.unlock"), errors),
        };

        out.push(FurniturePlacement {
            id,
            furniture_type,
            at,
            mirror,
            binding,
            unlock,
        });
    }
    out
}

fn parse_binding(raw: &Value, ctx: &str, errors: &mut Vec<String>) -> Option<PlacementBinding> {
    let Some(obj) = raw.as_object() else {
        errors.push(format!("{ctx} must be an object."));
        return None;
    };
    match obj.get("kind").and_then(Value::as_str) {
        Some("workstation") => {
            reject_unknown_keys(obj, &["kind", "order"], ctx, errors);
            let order = parse_u16_range(obj.get("order"), 0, 31, &format!("{ctx}.order"), errors)?;
            Some(PlacementBinding::Workstation { order })
        }
        Some("project") => {
            reject_unknown_keys(obj, &["kind", "slug"], ctx, errors);
            match obj.get("slug").and_then(Value::as_str) {
                Some(slug) if is_valid_slug(slug) => Some(PlacementBinding::Project {
                    slug: slug.to_owned(),
                }),
                _ => {
                    errors.push(format!("{ctx}.slug must be a valid project slug."));
                    None
                }
            }
        }
        _ => {
            errors.push(format!(
                "{ctx}.kind must be \"workstation\" or \"project\"."
            ));
            None
        }
    }
}

fn parse_unlock(raw: &Value, ctx: &str, errors: &mut Vec<String>) -> Option<PlacementUnlock> {
    let Some(obj) = raw.as_object() else {
        errors.push(format!("{ctx} must be an object."));
        return None;
    };
    reject_unknown_keys(
        obj,
        &["seats_needed", "milestones_done", "active_projects"],
        ctx,
        errors,
    );
    let seats_needed = obj
        .get("seats_needed")
        .and_then(|v| parse_u16_range(Some(v), 1, 1000, &format!("{ctx}.seats_needed"), errors));
    let milestones_done = obj
        .get("milestones_done")
        .and_then(|v| parse_u16_range(Some(v), 1, 1000, &format!("{ctx}.milestones_done"), errors));
    let active_projects = obj
        .get("active_projects")
        .and_then(|v| parse_u16_range(Some(v), 1, 1000, &format!("{ctx}.active_projects"), errors));
    let count = usize::from(obj.contains_key("seats_needed"))
        + usize::from(obj.contains_key("milestones_done"))
        + usize::from(obj.contains_key("active_projects"));
    if count != 1 {
        errors.push(format!(
            "{ctx} must specify exactly one of seats_needed, milestones_done, active_projects."
        ));
        return None;
    }
    Some(PlacementUnlock {
        seats_needed,
        milestones_done,
        active_projects,
    })
}

fn footprint_width(def: &FurnitureDef) -> i32 {
    def.cells.first().map_or(0, |row| row.len() as i32)
}

fn mirror_local_x(lx: i32, width: i32, mirror: bool) -> i32 {
    if mirror && width > 0 {
        width - 1 - lx
    } else {
        lx
    }
}

fn validate_semantics(
    grid: &LayoutGrid,
    furniture: &BTreeMap<String, FurnitureDef>,
    placements: &[FurniturePlacement],
    errors: &mut Vec<String>,
) {
    let cols = i32::from(grid.cols);
    let rows = i32::from(grid.rows);
    let total = usize::from(grid.cols) * usize::from(grid.rows);

    let mut occupied: Vec<Option<(usize, char)>> = vec![None; total];
    let idx_of = |x: i32, z: i32| -> Option<usize> {
        if (0..cols).contains(&x) && (0..rows).contains(&z) {
            Some(z as usize * usize::from(grid.cols) + x as usize)
        } else {
            None
        }
    };

    for (p_idx, placement) in placements.iter().enumerate() {
        let Some(def) = furniture.get(&placement.furniture_type) else {
            continue;
        };
        if def.mount != "floor" {
            continue;
        }
        let width = footprint_width(def);
        for (cz, row) in def.cells.iter().enumerate() {
            for (cx, byte) in row.bytes().enumerate() {
                let ch = byte as char;
                let local_x = mirror_local_x(cx as i32, width, placement.mirror);
                let wx = placement.at[0] + local_x;
                let wz = placement.at[1] + cz as i32;
                let Some(cell_idx) = idx_of(wx, wz) else {
                    errors.push(format!(
                        "placements[{p_idx}] \"{}\": footprint cell ({wx},{wz}) is out of bounds.",
                        placement.id
                    ));
                    continue;
                };
                if ch == '.' {
                    continue;
                }
                if let Some((other_idx, _)) = occupied[cell_idx] {
                    errors.push(format!(
                        "placements[{p_idx}] \"{}\": cell ({wx},{wz}) overlaps with \"{}\".",
                        placement.id, placements[other_idx].id
                    ));
                } else {
                    occupied[cell_idx] = Some((p_idx, ch));
                }
            }
        }
    }

    let spawn_x = i32::from(grid.spawn[0]);
    let spawn_z = i32::from(grid.spawn[1]);
    let mut reachable = vec![false; total];
    if let Some(spawn_idx) = idx_of(spawn_x, spawn_z) {
        if let Some((blocker_idx, _)) = occupied[spawn_idx] {
            errors.push(format!(
                "grid.spawn ({spawn_x},{spawn_z}) is blocked by \"{}\".",
                placements[blocker_idx].id
            ));
        } else {
            let mut queue = VecDeque::new();
            reachable[spawn_idx] = true;
            queue.push_back((spawn_x, spawn_z));
            while let Some((x, z)) = queue.pop_front() {
                for (nx, nz) in [(x, z - 1), (x + 1, z), (x, z + 1), (x - 1, z)] {
                    if let Some(n_idx) = idx_of(nx, nz)
                        && !reachable[n_idx]
                        && occupied[n_idx].is_none()
                    {
                        reachable[n_idx] = true;
                        queue.push_back((nx, nz));
                    }
                }
            }
        }
    }

    let mut has_primary_work_slot = false;

    for (p_idx, placement) in placements.iter().enumerate() {
        let Some(def) = furniture.get(&placement.furniture_type) else {
            continue;
        };
        let width = footprint_width(def);
        let is_primary_ws = matches!(
            placement.binding,
            Some(PlacementBinding::Workstation { order }) if order <= 3
        );
        for slot in &def.slots {
            if is_primary_ws && slot.actions.iter().any(|a| a == "work") {
                has_primary_work_slot = true;
            }
            let slot_lx = mirror_local_x(slot.at[0], width, placement.mirror);
            let slot_wx = placement.at[0] + slot_lx;
            let slot_wz = placement.at[1] + slot.at[1];

            match idx_of(slot_wx, slot_wz) {
                None => errors.push(format!(
                    "placements[{p_idx}] \"{}\" slot \"{}\": tile ({slot_wx},{slot_wz}) is out of bounds.",
                    placement.id, slot.id
                )),
                Some(slot_idx) => {
                    if slot.kind == "sit" {
                        match occupied[slot_idx] {
                            Some((owner_idx, 'S')) if owner_idx == p_idx => {}
                            _ => errors.push(format!(
                                "placements[{p_idx}] \"{}\" slot \"{}\": sit tile ({slot_wx},{slot_wz}) must land on an 'S' cell of this furniture.",
                                placement.id, slot.id
                            )),
                        }
                    } else if let Some((blocker_idx, _)) = occupied[slot_idx] {
                        errors.push(format!(
                            "placements[{p_idx}] \"{}\" slot \"{}\": stand tile ({slot_wx},{slot_wz}) is blocked by \"{}\".",
                            placement.id, slot.id, placements[blocker_idx].id
                        ));
                    }
                }
            }

            let app_lx = mirror_local_x(slot.approach[0], width, placement.mirror);
            let app_wx = placement.at[0] + app_lx;
            let app_wz = placement.at[1] + slot.approach[1];
            match idx_of(app_wx, app_wz) {
                None => errors.push(format!(
                    "placements[{p_idx}] \"{}\" slot \"{}\": approach ({app_wx},{app_wz}) is out of bounds.",
                    placement.id, slot.id
                )),
                Some(app_idx) => {
                    if let Some((blocker_idx, _)) = occupied[app_idx] {
                        errors.push(format!(
                            "placements[{p_idx}] \"{}\": approach ({app_wx},{app_wz}) is blocked by \"{}\".",
                            placement.id, placements[blocker_idx].id
                        ));
                    } else if !reachable[app_idx] {
                        errors.push(format!(
                            "placements[{p_idx}] \"{}\": approach ({app_wx},{app_wz}) is not reachable from spawn ({spawn_x},{spawn_z}).",
                            placement.id
                        ));
                    }
                }
            }
        }
    }

    if !has_primary_work_slot {
        errors.push(
            "layout must contain at least one workstation placement bound to order 0..=3 with a \"work\" slot."
                .to_owned(),
        );
    }
}

fn parse_u16_range(
    raw: Option<&Value>,
    min: u16,
    max: u16,
    ctx: &str,
    errors: &mut Vec<String>,
) -> Option<u16> {
    let Some(v) = raw.and_then(Value::as_u64) else {
        errors.push(format!("{ctx} must be an integer in {min}..={max}."));
        return None;
    };
    if let Ok(n) = u16::try_from(v)
        && (min..=max).contains(&n)
    {
        return Some(n);
    }
    errors.push(format!("{ctx} ({v}) must be in {min}..={max}."));
    None
}

fn parse_u16_pair(raw: Option<&Value>, ctx: &str, errors: &mut Vec<String>) -> Option<[u16; 2]> {
    let Some(arr) = raw.and_then(Value::as_array).filter(|a| a.len() == 2) else {
        errors.push(format!("{ctx} must be a 2-element integer array [x, z]."));
        return None;
    };
    let (Some(x), Some(z)) = (
        arr[0].as_u64().and_then(|n| u16::try_from(n).ok()),
        arr[1].as_u64().and_then(|n| u16::try_from(n).ok()),
    ) else {
        errors.push(format!("{ctx} must contain non-negative integers."));
        return None;
    };
    Some([x, z])
}

fn parse_i32_pair(raw: Option<&Value>, ctx: &str, errors: &mut Vec<String>) -> Option<[i32; 2]> {
    let Some(arr) = raw.and_then(Value::as_array).filter(|a| a.len() == 2) else {
        errors.push(format!("{ctx} must be a 2-element integer array [x, z]."));
        return None;
    };
    let (Some(x), Some(z)) = (
        arr[0].as_i64().and_then(|n| i32::try_from(n).ok()),
        arr[1].as_i64().and_then(|n| i32::try_from(n).ok()),
    ) else {
        errors.push(format!("{ctx} must contain integers."));
        return None;
    };
    Some([x, z])
}

fn parse_finite_f64(raw: Option<&Value>, ctx: &str, errors: &mut Vec<String>) -> Option<f64> {
    match raw.and_then(Value::as_f64) {
        Some(n) if n.is_finite() => Some(n),
        _ => {
            errors.push(format!("{ctx} must be a finite number."));
            None
        }
    }
}

fn parse_f64_pair(raw: Option<&Value>, ctx: &str, errors: &mut Vec<String>) -> Option<[f64; 2]> {
    let Some(arr) = raw.and_then(Value::as_array).filter(|a| a.len() == 2) else {
        errors.push(format!("{ctx} must be a 2-element numeric array."));
        return None;
    };
    let (Some(a), Some(b)) = (
        arr[0].as_f64().filter(|n| n.is_finite()),
        arr[1].as_f64().filter(|n| n.is_finite()),
    ) else {
        errors.push(format!("{ctx} must contain finite numbers."));
        return None;
    };
    Some([a, b])
}

fn parse_screen_rect(raw: &Value, ctx: &str, errors: &mut Vec<String>) -> Option<[f64; 4]> {
    let Some(arr) = raw.as_array().filter(|a| a.len() == 4) else {
        errors.push(format!("{ctx} must be [x, y, w, h] in 0..=1."));
        return None;
    };
    let vals: Option<Vec<f64>> = arr
        .iter()
        .map(|v| v.as_f64().filter(|n| n.is_finite()))
        .collect();
    let Some(v) = vals else {
        errors.push(format!("{ctx} must contain finite numbers."));
        return None;
    };
    let (x, y, w, h) = (v[0], v[1], v[2], v[3]);
    if !(0.0..=1.0).contains(&x)
        || !(0.0..=1.0).contains(&y)
        || w <= 0.0
        || h <= 0.0
        || x + w > 1.0 + 1e-6
        || y + h > 1.0 + 1e-6
    {
        errors.push(format!(
            "{ctx} must stay within 0..=1 with positive w and h."
        ));
        return None;
    }
    Some([x, y, w, h])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_props() -> BTreeMap<String, RoomProp> {
        let prop = |name: &str| {
            (
                name.to_owned(),
                RoomProp {
                    image: "data:image/png;base64,AA==".to_owned(),
                    w: 0.16,
                    h: 0.16,
                    foot_y: 0.88,
                    layer: "sorted".to_owned(),
                },
            )
        };
        BTreeMap::from([
            prop("desk"),
            prop("chair_seat"),
            prop("chair_back"),
            prop("tea_counter"),
        ])
    }

    fn valid_layout_json() -> Value {
        json!({
            "version": 1,
            "grid": { "cols": 16, "rows": 20, "spawn": [8, 18] },
            "furniture": {
                "workstation": {
                    "mount": "floor",
                    "cells": ["XXX", "#S#"],
                    "parts": [
                        { "prop": "desk", "origin": [1.5, 1.0], "sort_z": 1.0, "screen": [0.3, 0.1, 0.4, 0.28] },
                        { "prop": "chair_seat", "origin": [1.5, 2.0], "sort_z": 1.2 },
                        { "prop": "chair_back", "origin": [1.5, 2.0], "sort_z": 1.9 }
                    ],
                    "slots": [
                        {
                            "id": "seat",
                            "kind": "sit",
                            "at": [1, 1],
                            "facing": "up",
                            "pose": "sit_work",
                            "fallback": "seat_sink",
                            "actions": ["work", "wait"],
                            "approach": [1, 2],
                            "seat_z": 1.5,
                            "seat_drop": 0.2
                        }
                    ]
                },
                "tea_counter": {
                    "mount": "floor",
                    "cells": ["XXX"],
                    "parts": [
                        { "prop": "tea_counter", "origin": [1.5, 1.0], "sort_z": 1.0 }
                    ],
                    "slots": [
                        {
                            "id": "sip_l",
                            "kind": "stand",
                            "at": [0, 1],
                            "facing": "up",
                            "pose": "tea_sip",
                            "actions": ["tea"],
                            "dwell": [15, 25]
                        }
                    ]
                },
                "stargaze_window": {
                    "mount": "fixture",
                    "cells": [],
                    "slots": [
                        {
                            "id": "gaze",
                            "kind": "stand",
                            "at": [1, 1],
                            "facing": "up",
                            "pose": "gaze",
                            "actions": ["idle"],
                            "dwell": [20, 40]
                        }
                    ]
                }
            },
            "placements": [
                { "id": "ws_0", "type": "workstation", "at": [1, 4], "binding": { "kind": "workstation", "order": 0 } },
                { "id": "tea", "type": "tea_counter", "at": [11, 9], "mirror": true },
                { "id": "win_l", "type": "stargaze_window", "at": [2, 0] }
            ]
        })
    }

    #[test]
    fn valid_layout_parses_and_mirrors() {
        let props = sample_props();
        let layout = parse_layout_value(&valid_layout_json(), &props).expect("valid layout");
        assert_eq!(layout.version, 1);
        assert_eq!(layout.grid.cols, 16);
        assert_eq!(layout.placements.len(), 3);
        assert!(layout.placements[1].mirror);
    }

    #[test]
    fn detects_overlap_even_when_locked() {
        let props = sample_props();
        let mut val = valid_layout_json();
        val["placements"].as_array_mut().unwrap().push(json!({
            "id": "ws_overlap",
            "type": "workstation",
            "at": [2, 4],
            "binding": { "kind": "workstation", "order": 4 },
            "unlock": { "seats_needed": 5 }
        }));
        let errs = parse_layout_value(&val, &props).expect_err("overlap");
        assert!(
            errs.iter().any(|e| e.contains("overlaps with \"ws_0\"")),
            "{errs:?}"
        );
    }

    #[test]
    fn detects_unreachable_approach_walled_off_from_spawn() {
        let props = sample_props();
        let val = json!({
            "version": 1,
            "grid": { "cols": 8, "rows": 8, "spawn": [4, 7] },
            "furniture": {
                "workstation": {
                    "mount": "floor",
                    "cells": ["XS"],
                    "parts": [{ "prop": "desk", "origin": [1.0, 1.0], "sort_z": 1.0 }],
                    "slots": [{
                        "id": "seat",
                        "kind": "sit",
                        "at": [1, 0],
                        "facing": "up",
                        "pose": "sit_work",
                        "actions": ["work"],
                        "approach": [1, 1]
                    }]
                },
                "wall_bar": {
                    "mount": "floor",
                    "cells": ["XXXXXXXX"],
                    "parts": [{ "prop": "tea_counter", "origin": [4.0, 1.0], "sort_z": 1.0 }],
                    "slots": []
                }
            },
            "placements": [
                { "id": "ws_0", "type": "workstation", "at": [1, 1], "binding": { "kind": "workstation", "order": 0 } },
                { "id": "divider", "type": "wall_bar", "at": [0, 4] }
            ]
        });
        let errs = parse_layout_value(&val, &props).expect_err("unreachable");
        assert!(
            errs.iter().any(|e| e.contains("not reachable from spawn")),
            "{errs:?}"
        );
    }

    #[test]
    fn rejects_unknown_prop_bad_enum_and_unknown_key() {
        let props = sample_props();
        let mut val = valid_layout_json();
        val["bogus"] = json!(1);
        val["furniture"]["tea_counter"]["parts"][0]["prop"] = json!("missing_prop");
        val["furniture"]["tea_counter"]["slots"][0]["facing"] = json!("diagonal");
        let errs = parse_layout_value(&val, &props).expect_err("invalid");
        assert!(
            errs.iter().any(|e| e.contains("unknown field \"bogus\"")),
            "{errs:?}"
        );
        assert!(
            errs.iter()
                .any(|e| e.contains("unknown prop \"missing_prop\"")),
            "{errs:?}"
        );
        assert!(
            errs.iter().any(|e| e.contains("facing must be")),
            "{errs:?}"
        );
    }

    #[test]
    fn rejects_sit_slot_not_on_s_cell_and_missing_primary_work_slot() {
        let props = sample_props();
        let mut val = valid_layout_json();
        val["furniture"]["workstation"]["slots"][0]["at"] = json!([0, 0]);
        val["placements"][0]["binding"] = json!({ "kind": "workstation", "order": 5 });
        let errs = parse_layout_value(&val, &props).expect_err("invalid");
        assert!(
            errs.iter().any(|e| e.contains("must land on an 'S' cell")),
            "{errs:?}"
        );
        assert!(errs.iter().any(|e| e.contains("order 0..=3")), "{errs:?}");
    }

    #[test]
    fn parses_valid_entry_facing_and_rejects_invalid_entries() {
        let props = sample_props();
        let mut val = valid_layout_json();
        val["furniture"]["tea_counter"]["slots"][0]["entry_facing"] = json!({
            "up": "up",
            "left": "right",
            "right": "left"
        });
        let parsed = parse_layout_value(&val, &props).expect("valid entry_facing");
        let ef = parsed.furniture["tea_counter"].slots[0]
            .entry_facing
            .as_ref()
            .expect("entry_facing preserved");
        assert_eq!(ef.get("up").map(String::as_str), Some("up"));
        assert_eq!(ef.get("left").map(String::as_str), Some("right"));
        assert_eq!(ef.get("right").map(String::as_str), Some("left"));

        val["furniture"]["tea_counter"]["slots"][0]["entry_facing"] = json!({
            "north": "up",
            "up": "diagonal"
        });
        let errs = parse_layout_value(&val, &props).expect_err("invalid entry_facing");
        assert!(
            errs.iter()
                .any(|e| e.contains("entry_facing key \"north\"")),
            "{errs:?}"
        );
        assert!(
            errs.iter().any(|e| e.contains("entry_facing[\"up\"]")),
            "{errs:?}"
        );
    }

    #[test]
    fn rejects_oversize_layout_file_without_panicking() {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::write(
            dir.path().join("layout.json"),
            vec![b' '; MAX_LAYOUT_JSON_BYTES as usize + 1],
        )
        .expect("write");
        let canonical = std::fs::canonicalize(dir.path()).expect("canon");
        match load_layout(&canonical, None) {
            LayoutLoad::Invalid(errs) => {
                assert!(errs[0].contains("larger than"), "{errs:?}");
            }
            other => panic!("expected Invalid, got {other:?}"),
        }
    }
}
