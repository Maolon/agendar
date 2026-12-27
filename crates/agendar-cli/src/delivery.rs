use std::fs;
use std::path::Path;

use serde::Deserialize;
use serde_json::{Value, json};

use agendar_core::error::{AgendarError, ErrorCode, Result};
use agendar_core::model::{
    Agent, BlobExt, BlobRef, CardMedia, CheckResult, Claim, CliTranscriptDemo, CriterionId,
    CriterionResult, Delivery, Demo, DemoCheck, DemoKind, Disclosure, EventId, MAX_GIF_BYTES,
    MAX_VIDEO_BYTES, ProjectSlug, RECOMMENDED_GIF_BYTES, RECOMMENDED_GIF_SECONDS,
    RECOMMENDED_VIDEO_BYTES, RECOMMENDED_VIDEO_SECONDS, Reply, ReportAsset, ScreenshotDemo,
    SessionId,
};
use agendar_core::runtime::checks::{CheckProfile, NormalizedProfile, profile_digest};
use agendar_core::service::Service;
use agendar_core::vault::blobs::{put_blob, read_blob};

pub fn parse_blob_ext(value: &str) -> Result<BlobExt> {
    match value {
        "txt" => Ok(BlobExt::Txt),
        "md" => Ok(BlobExt::Md),
        "html" => Ok(BlobExt::Html),
        "png" => Ok(BlobExt::Png),
        "jpg" => Ok(BlobExt::Jpg),
        "webp" => Ok(BlobExt::Webp),
        "gif" => Ok(BlobExt::Gif),
        "mp4" => Ok(BlobExt::Mp4),
        "svg" => Ok(BlobExt::Svg),
        "webm" => Err(AgendarError::new(
            ErrorCode::Unsupported,
            "WebM video uploads are not supported on cross-platform surfaces; use .mp4 (H.264/AAC) for macOS and iOS playback.",
        )
        .with_detail("blob_ext_video_unsupported")
        .with_hint("Convert with ffmpeg: ffmpeg -i in.webm -c:v libx264 -pix_fmt yuv420p -movflags +faststart out.mp4")),
        other => Err(AgendarError::validation_at(
            "/ext",
            "blob_ext",
            format!("Unknown attachment extension `{other}`."),
        )
        .with_hint("Use png, jpg, webp, gif, mp4, txt, md or html.")),
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisclosureInput {
    #[serde(default)]
    pub proven: Vec<String>,
    #[serde(default)]
    pub not_proven_yet: Option<Vec<String>>,
    #[serde(default)]
    pub not_proven: Option<Vec<String>>,
    #[serde(default)]
    pub faked_for_now: Option<Vec<String>>,
    #[serde(default)]
    pub faked: Option<Vec<String>>,
}

impl DisclosureInput {
    fn into_disclosure(self) -> Result<Disclosure> {
        let not_proven_yet = self.not_proven_yet.or(self.not_proven).unwrap_or_default();
        let faked_for_now = self.faked_for_now.or(self.faked).unwrap_or_default();
        for (field, values) in [
            ("/disclosure/proven", &self.proven),
            ("/disclosure/not_proven_yet", &not_proven_yet),
            ("/disclosure/faked_for_now", &faked_for_now),
        ] {
            if values.len() > 10 {
                return Err(AgendarError::validation_at(
                    field,
                    "disclosure_count",
                    "Each disclosure column holds at most ten statements.",
                ));
            }
            if values
                .iter()
                .any(|value| value.trim().is_empty() || value.chars().count() > 240)
            {
                return Err(AgendarError::validation_at(
                    field,
                    "disclosure_text",
                    "Disclosure statements must be 1..=240 characters.",
                ));
            }
        }
        Ok(Disclosure {
            proven: self.proven,
            not_proven_yet,
            faked_for_now,
        })
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlobInput {
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub ext: Option<BlobExt>,
    #[serde(default)]
    pub blob: Option<BlobRef>,
    #[serde(default)]
    pub alt: Option<String>,
    #[serde(default)]
    pub check: Option<DemoCheck>,
}

impl BlobInput {
    fn exactly_one(&self, field: &str) -> Result<()> {
        match (&self.file, &self.blob) {
            (Some(_), None) | (None, Some(_)) => Ok(()),
            _ => Err(AgendarError::validation_at(
                field,
                "blob_input_shape",
                "Each attachment must contain exactly one of `file` or `blob`.",
            )),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DemoInput {
    pub kind: DemoKind,
    pub body: Value,
}

fn demo_body<T: serde::de::DeserializeOwned>(body: &Value, field: &str, shape: &str) -> Result<T> {
    serde_json::from_value(body.clone()).map_err(|error| {
        AgendarError::validation_at(
            field,
            "demo_body_shape",
            format!("This demo body is {shape}: {error}."),
        )
    })
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CriterionInput {
    pub criterion: CriterionId,
    pub status: CheckResult,
    #[serde(default)]
    pub claim: Option<Claim>,
    #[serde(default)]
    pub evidence: Option<BlobInput>,
    #[serde(default)]
    pub observation: Option<EventId>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckProposalInput {
    pub criterion: CriterionId,
    pub argv: Vec<String>,
    pub cwd: String,
    #[serde(default)]
    pub timeout_s: Option<u32>,
}

impl CheckProposalInput {
    fn profile(&self) -> CheckProfile {
        CheckProfile {
            id: None,
            argv: self.argv.clone(),
            args: Vec::new(),
            executable: None,
            cwd: Some(self.cwd.clone()),
            repo_root: None,
            timeout_s: self.timeout_s,
            delivery_id: None,
            criterion: Some(self.criterion.clone()),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeliveryInput {
    pub name: String,
    pub demos: Vec<DemoInput>,
    #[serde(default)]
    pub criteria: Vec<CriterionInput>,
    pub disclosure: DisclosureInput,
    #[serde(default)]
    pub checks: Vec<CheckProposalInput>,
    #[serde(default)]
    pub replies: Vec<Reply>,
}

pub fn upload_blob(
    service: &Service,
    project: &ProjectSlug,
    input: &BlobInput,
    field: &str,
    allowed: &[BlobExt],
) -> Result<BlobRef> {
    input.exactly_one(field)?;
    if let Some(blob) = &input.blob {
        blob.validate(field)?;
        if !allowed.contains(&blob.ext) {
            return Err(AgendarError::validation_at(
                format!("{field}/ext"),
                "blob_ext_not_allowed",
                format!(
                    "This attachment type must be one of {}.",
                    allowed
                        .iter()
                        .map(|ext| ext.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ));
        }
        read_blob(service.vault(), project, blob)?;
        return Ok(blob.clone());
    }
    let file = input.file.as_deref().unwrap_or_default();
    if file.is_empty() {
        return Err(AgendarError::validation_at(
            format!("{field}/file"),
            "blob_input_file",
            "The attachment file path must not be blank.",
        ));
    }
    let ext = input.ext.ok_or_else(|| {
        AgendarError::validation_at(
            format!("{field}/ext"),
            "blob_input_ext",
            "A local attachment requires an explicit ext.",
        )
    })?;
    if !allowed.contains(&ext) {
        return Err(AgendarError::validation_at(
            format!("{field}/ext"),
            "blob_ext_not_allowed",
            format!(
                "This attachment type must be one of {}.",
                allowed
                    .iter()
                    .map(|ext| ext.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ));
    }
    upload_file(service, project, Path::new(file), ext)
}

fn upload_file(
    service: &Service,
    project: &ProjectSlug,
    path: &Path,
    ext: BlobExt,
) -> Result<BlobRef> {
    let canonical = path.canonicalize().map_err(|error| {
        AgendarError::new(
            ErrorCode::Validation,
            format!("Cannot read the attachment file: {error}."),
        )
        .with_field("/file")
        .with_detail("attachment_missing")
    })?;
    let metadata = fs::metadata(&canonical)?;
    if !metadata.is_file() {
        return Err(AgendarError::validation_at(
            "/file",
            "attachment_not_file",
            "An attachment must be a regular file.",
        ));
    }
    check_media_size(ext, metadata.len(), "/file")?;
    let mut handle = fs::File::open(&canonical)?;
    put_blob(
        service.vault(),
        service.local(),
        project,
        service.host(),
        ext,
        &mut handle,
    )
}

pub fn check_media_size(ext: BlobExt, bytes: u64, field: &str) -> Result<()> {
    match ext {
        BlobExt::Gif => {
            if bytes > MAX_GIF_BYTES {
                return Err(AgendarError::validation_at(
                    field,
                    "gif_size",
                    format!(
                        "Animated GIF is {:.1} MiB, exceeding the 10 MiB hard limit.",
                        bytes as f64 / (1024.0 * 1024.0)
                    ),
                )
                .with_hint(format!(
                    "Keep GIFs small (recommended <= 3 MiB, <= {RECOMMENDED_GIF_SECONDS}s). Compress with gifsicle -O3 or convert to animated .webp / short .mp4."
                )));
            }
            if bytes > RECOMMENDED_GIF_BYTES {
                eprintln!(
                    "agendar: note: GIF is {:.1} MiB (recommended <= 3 MiB, <= {RECOMMENDED_GIF_SECONDS}s; hard limit 10 MiB).",
                    bytes as f64 / (1024.0 * 1024.0)
                );
            }
        }
        BlobExt::Mp4 => {
            if bytes > MAX_VIDEO_BYTES {
                return Err(AgendarError::validation_at(
                    field,
                    "video_size",
                    format!(
                        "MP4 video is {:.1} MiB, exceeding the 25 MiB hard limit.",
                        bytes as f64 / (1024.0 * 1024.0)
                    ),
                )
                .with_hint(format!(
                    "Keep screen recordings short (recommended <= 8 MiB, <= {RECOMMENDED_VIDEO_SECONDS}s). Compress with: ffmpeg -i in.mp4 -c:v libx264 -pix_fmt yuv420p -crf 28 -movflags +faststart out.mp4"
                )));
            }
            if bytes > RECOMMENDED_VIDEO_BYTES {
                eprintln!(
                    "agendar: note: MP4 video is {:.1} MiB (recommended <= 8 MiB, <= {RECOMMENDED_VIDEO_SECONDS}s; hard limit 25 MiB).",
                    bytes as f64 / (1024.0 * 1024.0)
                );
            }
        }
        _ => {}
    }
    Ok(())
}

pub fn media_ext_from_path(file: &str, field: &str) -> Result<BlobExt> {
    let ext = Path::new(file)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("png") => Ok(BlobExt::Png),
        Some("jpg" | "jpeg") => Ok(BlobExt::Jpg),
        Some("webp") => Ok(BlobExt::Webp),
        Some("gif") => Ok(BlobExt::Gif),
        Some("mp4") => Ok(BlobExt::Mp4),
        Some("webm") => Err(AgendarError::new(
            ErrorCode::Unsupported,
            "Use .mp4 (H.264/AAC) instead of .webm so both macOS and iOS can play it natively.",
        )
        .with_field(field)
        .with_detail("video_mp4_only")),
        _ => Err(AgendarError::validation_at(
            field,
            "media_ext",
            "Media assets must be .png, .jpg, .webp, .gif or .mp4 files.",
        )),
    }
}

pub fn upload_report_asset(
    service: &Service,
    project: &ProjectSlug,
    spec: &str,
) -> Result<ReportAsset> {
    let (explicit_name, file) = match spec.split_once('=') {
        Some((name, path)) if !name.is_empty() && !path.is_empty() => (Some(name.trim()), path),
        _ => (None, spec),
    };
    let name = match explicit_name {
        Some(name) => name.to_owned(),
        None => Path::new(file)
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .ok_or_else(|| {
                AgendarError::validation_at(
                    "/asset",
                    "report_asset_name",
                    "Cannot derive an asset name from that file path; pass NAME=FILE.",
                )
            })?
            .to_owned(),
    };
    let ext = media_ext_from_path(file, "/asset")?;
    let allowed = if ext == BlobExt::Mp4 {
        &[BlobExt::Mp4][..]
    } else {
        &IMAGE_EXTS[..]
    };
    let input = BlobInput {
        file: Some(file.to_owned()),
        ext: Some(ext),
        blob: None,
        alt: None,
        check: None,
    };
    let blob = upload_blob(service, project, &input, "/asset", allowed)?;
    Ok(ReportAsset {
        name,
        blob,
        poster: None,
        caption: None,
        duration_ms: None,
    })
}

pub fn upload_card_media(
    service: &Service,
    project: &ProjectSlug,
    file: &str,
) -> Result<CardMedia> {
    let ext = media_ext_from_path(file, "/media")?;
    let allowed = if ext == BlobExt::Mp4 {
        &[BlobExt::Mp4][..]
    } else {
        &IMAGE_EXTS[..]
    };
    let input = BlobInput {
        file: Some(file.to_owned()),
        ext: Some(ext),
        blob: None,
        alt: None,
        check: None,
    };
    let blob = upload_blob(service, project, &input, "/media", allowed)?;
    Ok(CardMedia {
        blob,
        poster: None,
        caption: None,
        duration_ms: None,
    })
}

const IMAGE_EXTS: [BlobExt; 4] = [BlobExt::Png, BlobExt::Jpg, BlobExt::Webp, BlobExt::Gif];
const TEXT_EXTS: [BlobExt; 3] = [BlobExt::Txt, BlobExt::Md, BlobExt::Html];
const TRANSCRIPT_EXTS: [BlobExt; 3] = [BlobExt::Txt, BlobExt::Md, BlobExt::Html];

pub fn build_body(
    service: &Service,
    project: &ProjectSlug,
    session: &SessionId,
    harness: agendar_core::model::Harness,
    input: &DeliveryInput,
) -> Result<(Delivery, Vec<BlobRef>)> {
    if input.name.trim().is_empty() || input.name.trim().chars().count() > 80 {
        return Err(AgendarError::validation_at(
            "/name",
            "delivery_name",
            "A delivery name must be 1..=80 characters.",
        ));
    }
    if input.demos.is_empty() || input.demos.len() > 3 {
        return Err(AgendarError::validation_at(
            "/demos",
            "delivery_demos",
            "A delivery must contain 1..=3 demos.",
        ));
    }
    let mut uploaded = Vec::new();
    let mut demos = Vec::new();
    let criteria_ids: Vec<CriterionId> = input
        .criteria
        .iter()
        .map(|criterion| criterion.criterion.clone())
        .collect();
    let mut config: Option<agendar_core::runtime::Config> = None;
    for (index, demo) in input.demos.iter().enumerate() {
        let field = format!("/demos/{index}/body");
        if demo.kind == DemoKind::Diff {
            let diff: crate::diff::DiffInput = demo_body(
                &demo.body,
                &field,
                "{\"commit\", \"repo\"?, \"hunks\": [{\"file\", \"hunk\", \"why\"}]}",
            )?;
            let cut = crate::diff::cut_commit(&diff, &field)?;
            let blob = put_blob(
                service.vault(),
                service.local(),
                project,
                service.host(),
                BlobExt::Txt,
                &mut cut.excerpt.as_slice(),
            )?;
            uploaded.push(blob.clone());
            demos.push(Demo::Diff(cut.into_demo(blob)));
            continue;
        }
        let body: BlobInput = demo_body(
            &demo.body,
            &field,
            "{\"file\", \"ext\"} or {\"blob\"}, with optional alt and check",
        )?;
        let check = match &body.check {
            Some(raw) => Some(canonical_demo_check(
                service,
                project,
                raw,
                &criteria_ids,
                &mut config,
            )?),
            None => None,
        };
        match demo.kind {
            DemoKind::Screenshot => {
                let blob = upload_blob(service, project, &body, &field, &IMAGE_EXTS)?;
                let alt = body.alt.clone().ok_or_else(|| {
                    AgendarError::validation_at(
                        format!("/demos/{index}/body/alt"),
                        "screenshot_alt",
                        "A screenshot demo requires alt text.",
                    )
                })?;
                if alt.trim().is_empty() || alt.trim().chars().count() > 160 {
                    return Err(AgendarError::validation_at(
                        format!("/demos/{index}/body/alt"),
                        "screenshot_alt",
                        "Screenshot alt text must be 1..=160 characters.",
                    ));
                }
                uploaded.push(blob.clone());
                demos.push(Demo::Screenshot(ScreenshotDemo { blob, alt, check }));
            }
            DemoKind::CliTranscript => {
                let blob = upload_blob(service, project, &body, &field, &TRANSCRIPT_EXTS)?;
                uploaded.push(blob.clone());
                demos.push(Demo::CliTranscript(CliTranscriptDemo { blob, check }));
            }
            DemoKind::PreviewUrl | DemoKind::Recording | DemoKind::Diff => {
                return Err(AgendarError::new(
                    ErrorCode::Unsupported,
                    "This demo kind is not implemented in this version.",
                )
                .with_detail("demo_kind_unsupported")
                .with_hint("Use a screenshot, CLI transcript or diff demo."));
            }
        }
    }
    if input.criteria.len() > 8 {
        return Err(AgendarError::validation_at(
            "/criteria",
            "delivery_criteria",
            "A delivery must contain at most 8 criteria.",
        ));
    }
    let mut criteria = Vec::new();
    for (index, criterion) in input.criteria.iter().enumerate() {
        let claim = criterion.claim.unwrap_or(Claim::AgentSays);
        if claim != Claim::AgentSays {
            return Err(AgendarError::validation_at(
                format!("/criteria/{index}/claim"),
                "delivery_seen_requires_later_observation",
                "Delivery criteria must claim agent_says and omit observation.",
            ));
        }
        if criterion.observation.is_some() {
            return Err(AgendarError::validation_at(
                format!("/criteria/{index}/observation"),
                "delivery_observation_forbidden",
                "Delivery criteria must omit observation.",
            ));
        }
        let evidence = match &criterion.evidence {
            Some(evidence) => {
                let blob = upload_blob(
                    service,
                    project,
                    evidence,
                    &format!("/criteria/{index}/evidence"),
                    &TEXT_EXTS,
                )?;
                uploaded.push(blob.clone());
                Some(blob)
            }
            None => None,
        };
        criteria.push(CriterionResult {
            criterion: criterion.criterion.clone(),
            status: criterion.status,
            claim,
            evidence,
            observation: None,
        });
    }
    let body = Delivery {
        agent: Agent {
            session: session.clone(),
            harness,
        },
        name: input.name.clone(),
        demos,
        criteria,
        disclosure: input.disclosure.clone().into_disclosure()?,
        replies: input.replies.clone(),
    };
    Ok((body, uploaded))
}

pub fn validate_proposals(
    service: &Service,
    project: &ProjectSlug,
    delivery: Option<&EventId>,
    input: &DeliveryInput,
) -> Result<()> {
    if input.checks.is_empty() {
        return Ok(());
    }
    let config = agendar_core::runtime::Config::load_or_default(service.local().data_root())?;
    for (index, proposal) in input.checks.iter().enumerate() {
        let normalized: NormalizedProfile = proposal.profile().normalize().map_err(|error| {
            AgendarError::validation_at(
                format!("/checks/{index}"),
                "check_proposal",
                error.message(),
            )
        })?;
        agendar_core::runtime::checks::validate_cwd(
            &normalized.cwd,
            &config,
            Some(project.as_str()),
        )?;
        let digest = profile_digest(&normalized);
        if let Some(delivery) = delivery {
            agendar_core::runtime::checks::store_proposal(
                service.local(),
                service.vault(),
                delivery,
                &proposal.criterion,
                &normalized,
                &digest,
            )?;
        }
    }
    Ok(())
}

fn canonical_demo_check(
    service: &Service,
    project: &ProjectSlug,
    raw: &DemoCheck,
    criteria: &[CriterionId],
    config: &mut Option<agendar_core::runtime::Config>,
) -> Result<DemoCheck> {
    if !criteria.contains(&raw.criterion) {
        return Err(AgendarError::validation_at(
            "/demos/check/criterion",
            "check_criterion",
            "A proposed check must address one of the delivery's criteria.",
        ));
    }
    let profile = CheckProfile {
        id: None,
        argv: raw.argv.clone(),
        args: Vec::new(),
        executable: None,
        cwd: Some(raw.cwd.clone()),
        repo_root: None,
        timeout_s: Some(raw.timeout_s),
        delivery_id: None,
        criterion: Some(raw.criterion.clone()),
    };
    let normalized = profile.normalize()?;
    if config.is_none() {
        *config = Some(agendar_core::runtime::Config::load_or_default(
            service.local().data_root(),
        )?);
    }
    let cwd = if let Some(config) = config.as_ref() {
        agendar_core::runtime::checks::validate_cwd(
            &normalized.cwd,
            config,
            Some(project.as_str()),
        )?
    } else {
        return Err(AgendarError::new(
            ErrorCode::Context,
            "Local repository links are not available.",
        ));
    };
    Ok(DemoCheck {
        criterion: raw.criterion.clone(),
        argv: raw.argv.clone(),
        cwd: cwd.to_string_lossy().into_owned(),
        timeout_s: raw.timeout_s,
    })
}

pub fn blob_put_result(blob: &BlobRef) -> serde_json::Value {
    json!({"blob": blob})
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ImageInput {
    #[serde(default)]
    file: Option<String>,
    #[serde(default)]
    ext: Option<BlobExt>,
    #[serde(default)]
    blob: Option<BlobRef>,
}

pub fn without_option_images(card: &Value) -> Value {
    let mut bare = card.clone();
    if let Some(options) = bare.get_mut("options").and_then(Value::as_array_mut) {
        for option in options {
            if let Some(option) = option.as_object_mut() {
                option.remove("image");
            }
        }
    }
    bare
}

pub fn resolve_option_images(
    service: &Service,
    project: &ProjectSlug,
    card: &mut Value,
) -> Result<()> {
    let Some(options) = card.get_mut("options").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    for (index, option) in options.iter_mut().enumerate() {
        let Some(slot) = option
            .as_object_mut()
            .and_then(|option| option.get_mut("image"))
        else {
            continue;
        };
        let field = format!("/card/options/{index}/image");
        let input: ImageInput = serde_json::from_value(slot.clone()).map_err(|error| {
            AgendarError::validation_at(
                field.clone(),
                "option_image_input",
                format!(
                    "An option image is {{\"file\": \"<path>\", \"ext\": \"png\"}} or {{\"blob\": ...}} from blob put: {error}."
                ),
            )
        })?;
        let input = BlobInput {
            file: input.file,
            ext: input.ext,
            blob: input.blob,
            alt: None,
            check: None,
        };
        let blob = upload_blob(service, project, &input, &field, &IMAGE_EXTS)?;
        *slot = serde_json::to_value(&blob).map_err(|error| {
            AgendarError::new(
                ErrorCode::Io,
                format!("Cannot encode the option image reference: {error}."),
            )
        })?;
    }
    Ok(())
}

const ICON_EXT_LIST: &str = "png, jpg, webp, svg";

fn icon_ext_from_name(name: &str) -> Option<BlobExt> {
    match name.to_ascii_lowercase().as_str() {
        "png" => Some(BlobExt::Png),
        "jpg" | "jpeg" => Some(BlobExt::Jpg),
        "webp" => Some(BlobExt::Webp),
        "svg" => Some(BlobExt::Svg),
        _ => None,
    }
}

fn normalize_icon_input(slot: &Value) -> Result<Value> {
    let mut object = match slot {
        Value::String(path) => {
            let mut object = serde_json::Map::new();
            object.insert("file".to_owned(), Value::from(path.as_str()));
            object
        }
        Value::Object(object) => object.clone(),
        _ => {
            return Err(AgendarError::validation_at(
                "/icon",
                "project_icon_input",
                format!(
                    "A project icon is a file path (\"/abs/logo.svg\"), {{\"file\": \"<path>\", \"ext\": \"svg\"}} or {{\"blob\": ...}} from blob put; allowed types: {ICON_EXT_LIST}."
                ),
            ));
        }
    };
    if object.contains_key("blob") {
        return Ok(Value::Object(object));
    }
    let explicit = match object.get("ext") {
        None | Some(Value::Null) => None,
        Some(Value::String(ext)) => Some(ext.trim().trim_start_matches('.').to_owned()),
        Some(other) => Some(other.to_string()),
    };
    let ext = match explicit {
        Some(ext) => icon_ext_from_name(&ext).ok_or_else(|| {
            AgendarError::validation_at(
                "/icon/ext",
                "blob_ext_not_allowed",
                format!("A project icon must be one of {ICON_EXT_LIST}; got {ext:?}."),
            )
        })?,
        None => {
            let file = object
                .get("file")
                .and_then(Value::as_str)
                .unwrap_or_default();
            Path::new(file)
                .extension()
                .and_then(|ext| ext.to_str())
                .and_then(icon_ext_from_name)
                .ok_or_else(|| {
                    AgendarError::validation_at(
                        "/icon/ext",
                        "blob_input_ext",
                        format!(
                            "Cannot tell the icon type of {file:?}: use a file ending in .png, .jpg/.jpeg, .webp or .svg, or give \"ext\" (one of {ICON_EXT_LIST})."
                        ),
                    )
                })?
        }
    };
    object.insert("ext".to_owned(), Value::from(ext.as_str()));
    Ok(Value::Object(object))
}

pub fn resolve_project_icon(
    service: &Service,
    project: &ProjectSlug,
    patch: &mut Value,
) -> Result<()> {
    let Some(slot) = patch
        .as_object_mut()
        .and_then(|patch| patch.get_mut("icon"))
    else {
        return Ok(());
    };
    let normalized = normalize_icon_input(slot)?;
    let input: ImageInput = serde_json::from_value(normalized).map_err(|error| {
        AgendarError::validation_at(
            "/icon",
            "project_icon_input",
            format!(
                "A project icon is a file path, {{\"file\": \"<path>\", \"ext\": \"png\"}} or {{\"blob\": ...}} from blob put (types: {ICON_EXT_LIST}): {error}."
            ),
        )
    })?;
    let input = BlobInput {
        file: input.file,
        ext: input.ext,
        blob: input.blob,
        alt: None,
        check: None,
    };
    let blob = upload_blob(
        service,
        project,
        &input,
        "/icon",
        &agendar_core::model::validate::ICON_EXTS,
    )?;
    *slot = serde_json::to_value(&blob).map_err(|error| {
        AgendarError::new(
            ErrorCode::Io,
            format!("Cannot encode the project icon reference: {error}."),
        )
    })?;
    Ok(())
}
