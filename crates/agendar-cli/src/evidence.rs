use std::path::Path;

use serde_json::Value;

use agendar_core::error::{AgendarError, Result};
use agendar_core::model::{BlobExt, ProjectSlug, PulseEvidence};
use agendar_core::service::Service;

use crate::delivery::{self, BlobInput};

const IMAGE_EXTS: [BlobExt; 4] = [BlobExt::Png, BlobExt::Jpg, BlobExt::Webp, BlobExt::Gif];

#[derive(Debug, Default, Clone)]
pub struct EvidenceFlags {
    pub checks: Vec<String>,
    pub refs: Vec<String>,
    pub snippets: Vec<String>,
    pub images: Vec<String>,
    pub json: Option<Value>,
}

impl EvidenceFlags {
    pub fn is_empty(&self) -> bool {
        self.checks.is_empty()
            && self.refs.is_empty()
            && self.snippets.is_empty()
            && self.images.is_empty()
            && self.json.is_none()
    }
}

pub fn parse_check(value: &str) -> Result<PulseEvidence> {
    let parts: Vec<&str> = value.split(':').collect();
    let verdict = parts
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, part)| matches!(part.trim(), "pass" | "fail"));
    let Some((index, verdict)) = verdict else {
        return Err(flag_error(
            "--evidence-check",
            "Write the check as `label:pass` or `label:fail[:summary]`.",
        ));
    };
    let summary = parts[index + 1..].join(":");
    Ok(PulseEvidence::Check {
        label: parts[..index].join(":").trim().to_owned(),
        passed: verdict.trim() == "pass",
        summary: Some(summary.trim().to_owned()).filter(|summary| !summary.is_empty()),
    })
}

pub fn parse_ref(value: &str) -> Result<PulseEvidence> {
    let Some((kind, rest)) = value.split_once(':') else {
        return Err(flag_error(
            "--evidence-ref",
            "Write the reference as `kind:value[:label]`, e.g. `commit:2d71f756f`.",
        ));
    };
    let kind = kind.trim();
    agendar_core::model::validate::check_evidence_ref_kind("/evidence-ref", kind)?;
    let (value, label) = match rest.split_once(':') {
        Some((value, label)) if kind != "url" => (value, Some(label)),
        _ => (rest, None),
    };
    Ok(PulseEvidence::Ref {
        ref_kind: kind.to_owned(),
        value: value.trim().to_owned(),
        label: label
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .map(str::to_owned),
    })
}

pub fn build(
    service: &Service,
    project: &ProjectSlug,
    flags: EvidenceFlags,
) -> Result<Vec<PulseEvidence>> {
    let mut evidence = Vec::new();
    if let Some(json) = flags.json {
        let Value::Array(items) = json else {
            return Err(flag_error(
                "--evidence-json",
                "The evidence JSON must be an array of items.",
            ));
        };
        for (index, item) in items.iter().enumerate() {
            if item["kind"] == "ref"
                && let Some(kind) = item["ref_kind"].as_str()
            {
                agendar_core::model::validate::check_evidence_ref_kind(
                    &format!("/evidence/{index}/ref_kind"),
                    kind,
                )?;
            }
        }
        for (index, mut item) in items.into_iter().enumerate() {
            let field = format!("/evidence/{index}");
            resolve_image_file(service, project, &mut item, &field)?;
            let parsed: PulseEvidence = serde_json::from_value(item).map_err(|error| {
                AgendarError::validation_at(
                    field.clone(),
                    "pulse_evidence_shape",
                    format!("Invalid evidence item: {error}."),
                )
                .with_hint(
                    "Each item is {\"kind\": \"check\", \"label\", \"passed\", \"summary\"?}, \
                     {\"kind\": \"ref\", \"ref_kind\", \"value\", \"label\"?}, \
                     {\"kind\": \"snippet\", \"title\"?, \"text\"} or \
                     {\"kind\": \"image\", \"file\" or \"blob\", \"alt\"}.",
                )
            })?;
            evidence.push(parsed);
        }
    }
    for check in &flags.checks {
        evidence.push(parse_check(check)?);
    }
    for reference in &flags.refs {
        evidence.push(parse_ref(reference)?);
    }
    for snippet in flags.snippets {
        evidence.push(PulseEvidence::Snippet {
            title: None,
            text: snippet,
        });
    }
    for file in &flags.images {
        let blob = upload_image(service, project, file, None, "/evidence/image")?;
        let alt = Path::new(file)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("image")
            .to_owned();
        evidence.push(PulseEvidence::Image { blob, alt });
    }
    Ok(evidence)
}

fn resolve_image_file(
    service: &Service,
    project: &ProjectSlug,
    item: &mut Value,
    field: &str,
) -> Result<()> {
    let Some(object) = item.as_object_mut() else {
        return Ok(());
    };
    if object.get("kind").and_then(Value::as_str) != Some("image") {
        return Ok(());
    }
    let Some(file) = object.remove("file") else {
        return Ok(());
    };
    let file = file.as_str().unwrap_or_default().to_owned();
    let ext = match object.remove("ext") {
        Some(Value::String(ext)) => Some(delivery::parse_blob_ext(&ext)?),
        _ => None,
    };
    let blob = upload_image(service, project, &file, ext, field)?;
    object.insert(
        "blob".to_owned(),
        serde_json::to_value(&blob).map_err(|error| {
            AgendarError::validation_at(field, "pulse_evidence_shape", error.to_string())
        })?,
    );
    Ok(())
}

fn upload_image(
    service: &Service,
    project: &ProjectSlug,
    file: &str,
    ext: Option<BlobExt>,
    field: &str,
) -> Result<agendar_core::model::BlobRef> {
    let ext = match ext {
        Some(ext) => ext,
        None => image_ext(file)?,
    };
    let input = BlobInput {
        file: Some(file.to_owned()),
        ext: Some(ext),
        blob: None,
        alt: None,
        check: None,
    };
    delivery::upload_blob(service, project, &input, field, &IMAGE_EXTS)
}

fn image_ext(file: &str) -> Result<BlobExt> {
    let ext = Path::new(file)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("png") => Ok(BlobExt::Png),
        Some("jpg" | "jpeg") => Ok(BlobExt::Jpg),
        Some("webp") => Ok(BlobExt::Webp),
        Some("gif") => Ok(BlobExt::Gif),
        _ => Err(flag_error(
            "--evidence-image",
            "An evidence image is a .png, .jpg, .webp or .gif file.",
        )),
    }
}

fn flag_error(flag: &str, message: &str) -> AgendarError {
    AgendarError::new(
        agendar_core::error::ErrorCode::Usage,
        format!("Invalid argument: {flag}. {message}"),
    )
    .with_detail("pulse_evidence_flag")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_checks_and_refs_parse() {
        assert_eq!(
            parse_check("cargo test:pass:596 passed").expect("check"),
            PulseEvidence::Check {
                label: "cargo test".to_owned(),
                passed: true,
                summary: Some("596 passed".to_owned()),
            }
        );
        assert_eq!(
            parse_check("ns:lint:fail").expect("check"),
            PulseEvidence::Check {
                label: "ns:lint".to_owned(),
                passed: false,
                summary: None,
            }
        );
        assert!(parse_check("no verdict").is_err());
        assert!(parse_check("pass").is_err());
        assert_eq!(
            parse_ref("deploy:Worker 0db23fa7").expect("ref"),
            PulseEvidence::Ref {
                ref_kind: "deploy".to_owned(),
                value: "Worker 0db23fa7".to_owned(),
                label: None,
            }
        );
        assert_eq!(
            parse_ref("commit:2d71f756f:core").expect("ref"),
            PulseEvidence::Ref {
                ref_kind: "commit".to_owned(),
                value: "2d71f756f".to_owned(),
                label: Some("core".to_owned()),
            }
        );
        assert_eq!(
            parse_ref("url:https://example.com:8080/x").expect("ref"),
            PulseEvidence::Ref {
                ref_kind: "url".to_owned(),
                value: "https://example.com:8080/x".to_owned(),
                label: None,
            }
        );
        assert!(parse_ref("nocolon").is_err());
        assert_eq!(image_ext("shot.JPEG").expect("ext"), BlobExt::Jpg);
        assert!(image_ext("shot.svg").is_err());
    }
}
