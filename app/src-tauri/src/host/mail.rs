use serde_json::{Value, json};

use agendar_core::model::{
    BlobExt, BlobRef, EventId, HandoffAction, MAX_MAIL_ARTIFACTS, MailArtifact, MailAttachment,
    MailTagActor, MailThreadStatus, NodePath, ProjectSlug, ReportAnnotation, SessionId, Sha256,
};
use agendar_core::service::{HandoffSpec, Service};
use agendar_core::vault::blobs::put_blob;

use super::{Host, RequestEntry, not_configured, optional_str, request_conflict, required_str};
use crate::error::{ApiResult, AppError};
use crate::guard;

pub const MAX_MAIL_IMAGE_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_MAIL_IMAGES: usize = agendar_core::model::MAX_MAIL_ATTACHMENTS;

struct ImageUpload {
    bytes: Vec<u8>,
    ext: BlobExt,
    caption: Option<String>,
}

impl Host {
    pub fn adjust_resource(&self, request: &Value) -> ApiResult<Value> {
        required_id(request, "request_id")?;
        let change = serde_json::from_value(request["change"].clone())
            .map_err(|_| AppError::validation("/change", "Invalid resource change."))?;
        self.project_write(request, "adjust_resource", move |service, project| {
            service
                .adjust_resource(project, change)
                .map_err(AppError::from)
        })
    }

    pub fn request_point(&self, request: &Value) -> ApiResult<Value> {
        required_id(request, "request_id")?;
        let id = required_id(request, "id")?;
        let revision = required_id(request, "revision")?;
        let owner = SessionId::parse(required_str(request, "owner")?).map_err(AppError::from)?;
        let action = serde_json::from_value(request["action"].clone())
            .map_err(|_| AppError::validation("/action", "Unknown decision action."))?;
        self.project_write(request, "request_point", move |service, project| {
            let event = service
                .request_point(project, &id, &revision, &owner, action)
                .map_err(AppError::from)?;
            Ok(json!({"event_id":event}))
        })
    }

    pub fn mail_post(&self, request: &Value) -> ApiResult<Value> {
        let thread_id = optional_id(request, "thread_id")?;
        let subject = optional_str(request, "subject").map(str::to_owned);
        let node = optional_str(request, "node")
            .map(NodePath::parse)
            .transpose()
            .map_err(AppError::from)?;
        let target_session = optional_str(request, "target_session")
            .map(SessionId::parse)
            .transpose()
            .map_err(AppError::from)?;
        let body = optional_str(request, "body").unwrap_or_default().to_owned();
        let images = parse_images(request.get("images"), "/images")?;
        let report_ids = parse_ids(request.get("report_ids"), "/report_ids")?;
        let ask_ids = parse_ids(request.get("ask_ids"), "/ask_ids")?;
        let annotations = parse_annotations(request.get("annotations"))?;
        let thread_refs = parse_thread_refs(request.get("thread_refs"))?;
        let handoff = parse_handoff(request.get("handoff"))?;
        let files = match request.get("files") {
            None => &[][..],
            Some(value) => value
                .as_array()
                .ok_or_else(|| AppError::validation("/files", "Expected a file list."))?
                .as_slice(),
        };
        if report_ids.len()
            + files.len()
            + ask_ids.len()
            + usize::from(annotations.is_some())
            + thread_refs.len()
            + usize::from(handoff.is_some())
            > MAX_MAIL_ARTIFACTS
        {
            return Err(AppError::validation(
                "/report_ids",
                format!("A message carries at most {MAX_MAIL_ARTIFACTS} artifacts."),
            ));
        }
        self.project_write(request, "mail_post", move |service, project| {
            let attachments = store_images(service, project, images)?;
            let mut artifacts = resolve_artifacts(service, project, &report_ids, &ask_ids)?;
            for file in files {
                let name = required_str(file, "name")?;
                let data = required_str(file, "data_base64")?;
                let max = agendar_core::model::MAX_BLOB_BYTES as usize;
                let bytes = (data.len() <= max.div_ceil(3) * 4)
                    .then(|| decode_base64(data))
                    .flatten()
                    .filter(|b| !b.is_empty() && b.len() <= max)
                    .ok_or_else(|| {
                        AppError::validation("/files", "Expected base64 data, 1 byte to 50 MiB.")
                    })?;
                artifacts.push(
                    service
                        .upload_mail_file(project, name.to_owned(), &bytes)
                        .map_err(AppError::from)?,
                );
            }
            artifacts.extend(annotations);
            artifacts.extend(
                service
                    .resolve_thread_refs(project, &thread_refs)
                    .map_err(AppError::from)?,
            );
            if let Some(spec) = handoff {
                artifacts.push(
                    service
                        .handoff_artifact(project, thread_id.as_ref(), spec)
                        .map_err(|error| AppError::from(error.with_field("/handoff")))?,
                );
            }
            let write = service
                .mail_post_human(
                    project,
                    thread_id.as_ref(),
                    subject,
                    node,
                    target_session,
                    body,
                    attachments.clone(),
                    artifacts.clone(),
                )
                .map_err(AppError::from)?;
            Ok(json!({
                "thread_id": write.thread_id,
                "message_id": write.message_id,
                "attachments": attachments,
                "artifacts": artifacts,
            }))
        })
    }

    pub fn report_annotations(&self, request: &Value) -> ApiResult<Value> {
        let project =
            ProjectSlug::parse(required_str(request, "project")?).map_err(AppError::from)?;
        let sha = Sha256::parse(required_str(request, "doc_sha256")?)
            .map_err(|error| AppError::from(error.with_field("/doc_sha256")))?;
        let service = {
            let inner = self.lock();
            inner
                .service
                .as_ref()
                .ok_or_else(|| not_configured(&inner))?
                .clone()
        };
        let view = service
            .report_annotations(&project, &sha, false)
            .map_err(AppError::from)?;
        Ok(json!(view))
    }

    pub fn mail_edit(&self, request: &Value) -> ApiResult<Value> {
        let thread_id = required_id(request, "thread_id")?;
        let message_id = required_id(request, "message_id")?;
        let body = optional_str(request, "body").unwrap_or_default().to_owned();
        let keep: Option<Vec<BlobRef>> = match request.get("keep_attachments") {
            None | Some(Value::Null) => None,
            Some(value) => Some(serde_json::from_value(value.clone()).map_err(|error| {
                AppError::validation(
                    "/keep_attachments",
                    format!("keep_attachments is a list of blob references: {error}."),
                )
            })?),
        };
        let images = parse_images(request.get("new_images"), "/new_images")?;
        let replace = request
            .get("replace_attachments")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let replace_artifacts = request
            .get("replace_artifacts")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let report_ids = match request.get("report_ids") {
            None | Some(Value::Null) => None,
            Some(value) => Some(parse_ids(Some(value), "/report_ids")?),
        };
        let ask_ids = match request.get("ask_ids") {
            None | Some(Value::Null) => None,
            Some(value) => Some(parse_ids(Some(value), "/ask_ids")?),
        };
        if report_ids.as_deref().unwrap_or(&[]).len() + ask_ids.as_deref().unwrap_or(&[]).len()
            > MAX_MAIL_ARTIFACTS
        {
            return Err(AppError::validation(
                "/report_ids",
                format!("A message carries at most {MAX_MAIL_ARTIFACTS} artifacts."),
            ));
        }
        self.project_write(request, "mail_edit", move |service, project| {
            let attachments = if replace || keep.is_some() || !images.is_empty() {
                let thread = service
                    .mail_read(project, &thread_id, false)
                    .map_err(AppError::from)?
                    .thread;
                let current = thread
                    .message(&message_id)
                    .map(|message| message.attachments.clone())
                    .unwrap_or_default();
                let mut kept = Vec::new();
                for (index, blob) in keep.unwrap_or_default().into_iter().enumerate() {
                    let attachment = current
                        .iter()
                        .find(|attachment| attachment.blob == blob)
                        .cloned()
                        .ok_or_else(|| {
                            AppError::validation(
                                format!("/keep_attachments/{index}"),
                                "Only an image the message already carries can be kept.",
                            )
                        })?;
                    kept.push(attachment);
                }
                if kept.len() + images.len() > MAX_MAIL_IMAGES {
                    return Err(too_many_images("/new_images"));
                }
                kept.extend(store_images(service, project, images)?);
                Some(kept)
            } else {
                None
            };
            let artifacts = if replace_artifacts || report_ids.is_some() || ask_ids.is_some() {
                Some(resolve_artifacts(
                    service,
                    project,
                    report_ids.as_deref().unwrap_or(&[]),
                    ask_ids.as_deref().unwrap_or(&[]),
                )?)
            } else {
                None
            };
            let event_id = service
                .mail_edit_human(
                    project,
                    &thread_id,
                    &message_id,
                    body,
                    attachments.clone(),
                    artifacts.clone(),
                )
                .map_err(AppError::from)?;
            let mut data = json!({"event_id": event_id});
            if let Some(attachments) = attachments {
                data["attachments"] = json!(attachments);
            }
            if let Some(artifacts) = artifacts {
                data["artifacts"] = json!(artifacts);
            }
            Ok(data)
        })
    }

    pub fn mail_react(&self, request: &Value) -> ApiResult<Value> {
        let thread_id = required_id(request, "thread_id")?;
        let message_id = required_id(request, "message_id")?;
        let emoji = required_str(request, "emoji")?.to_owned();
        let remove = request
            .get("remove")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        self.project_write(request, "mail_react", move |service, project| {
            let event_id = service
                .mail_react_human(project, &thread_id, &message_id, emoji, remove)
                .map_err(AppError::from)?;
            Ok(json!({"event_id": event_id}))
        })
    }

    pub fn mail_set_status(&self, request: &Value) -> ApiResult<Value> {
        let thread_id = required_id(request, "thread_id")?;
        let status: MailThreadStatus = serde_json::from_value(
            request
                .get("status")
                .cloned()
                .ok_or_else(|| AppError::validation("/status", "status is required."))?,
        )
        .map_err(|_| AppError::validation("/status", "status is open or resolved."))?;
        let note = optional_str(request, "note").map(str::to_owned);
        self.project_write(request, "mail_set_status", move |service, project| {
            let event_id = service
                .mail_set_status_human(project, &thread_id, status, note)
                .map_err(AppError::from)?;
            Ok(json!({"event_id": event_id, "status": status}))
        })
    }

    pub fn mail_archive(&self, request: &Value) -> ApiResult<Value> {
        let thread_id = required_id(request, "thread_id")?;
        let archived = request
            .get("archived")
            .map_or(Some(true), Value::as_bool)
            .ok_or_else(|| AppError::validation("/archived", "archived is a boolean."))?;
        self.project_write(request, "mail_archive", move |service, project| {
            let event_id = service
                .mail_archive_human(project, &thread_id, archived)
                .map_err(AppError::from)?;
            Ok(json!({"event_id": event_id, "archived": archived}))
        })
    }

    pub fn mail_delete(&self, request: &Value) -> ApiResult<Value> {
        let thread_id = required_id(request, "thread_id")?;
        self.project_write(request, "mail_delete", move |service, project| {
            let event_id = service
                .mail_delete_human(project, &thread_id)
                .map_err(AppError::from)?;
            Ok(json!({"event_id": event_id}))
        })
    }

    pub fn mail_handoff_action(&self, request: &Value) -> ApiResult<Value> {
        let handoff_id = required_id(request, "handoff_id")?;
        let action = match required_str(request, "action")? {
            "approve" => HandoffAction::Approve,
            "decline" => HandoffAction::Decline,
            "stop" => HandoffAction::Stop,
            _ => {
                return Err(AppError::validation(
                    "/action",
                    "action is approve, decline or stop.",
                ));
            }
        };
        let note = optional_str(request, "note").map(str::to_owned);
        let max_hops = match request.get("max_hops") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .as_u64()
                    .and_then(|hops| u8::try_from(hops).ok())
                    .ok_or_else(|| {
                        AppError::validation("/max_hops", "max_hops is a number from 1 to 8.")
                    })?,
            ),
        };
        self.project_write(request, "mail_handoff_action", move |service, project| {
            let event_id = service
                .mail_handoff_human(project, &handoff_id, action, note, max_hops)
                .map_err(AppError::from)?;
            Ok(json!({
                "already": event_id.is_none(),
                "event_id": event_id,
                "handoff_id": handoff_id,
                "action": action,
            }))
        })
    }

    pub fn mail_mark_read(&self, request: &Value) -> ApiResult<Value> {
        let thread_id = required_id(request, "thread_id")?;
        let read_up_to = optional_id(request, "read_up_to")?;
        self.project_write(request, "mail_mark_read", move |service, project| {
            let event_id = service
                .mail_mark_read_human(project, &thread_id, read_up_to.as_ref())
                .map_err(AppError::from)?;
            Ok(json!({"already": event_id.is_none(), "event_id": event_id}))
        })
    }

    pub fn mail_set_tags(&self, request: &Value) -> ApiResult<Value> {
        let thread_id = required_id(request, "thread_id")?;
        let tags = parse_tags(request.get("tags"), "/tags")?;
        self.project_write(request, "mail_set_tags", move |service, project| {
            let event_id = service
                .mail_tag_human(project, &thread_id, tags)
                .map_err(AppError::from)?;
            Ok(json!({"already": event_id.is_none(), "event_id": event_id}))
        })
    }

    pub fn mail_merge_tags(&self, request: &Value) -> ApiResult<Value> {
        let from = parse_tags(request.get("from"), "/from")?;
        let to = required_str(request, "to")?.to_owned();
        let request_id = optional_str(request, "request_id").map(str::to_owned);
        self.project_write(request, "mail_merge_tags", move |service, project| {
            service
                .mail_tag_merge(
                    project,
                    MailTagActor::Human,
                    from,
                    to,
                    request_id.as_deref(),
                )
                .map_err(AppError::from)
        })
    }

    fn project_write(
        &self,
        request: &Value,
        command: &'static str,
        write: impl FnOnce(&Service, &ProjectSlug) -> ApiResult<Value>,
    ) -> ApiResult<Value> {
        let project =
            ProjectSlug::parse(required_str(request, "project")?).map_err(AppError::from)?;
        let request_id = optional_str(request, "request_id")
            .map(|id| EventId::parse(id).map(|_| id.to_owned()))
            .transpose()
            .map_err(AppError::from)?;
        let mut digest_value = request.clone();
        if let Value::Object(object) = &mut digest_value {
            object.remove("request_id");
        }
        let digest = guard::payload_digest(&digest_value);
        let mut inner = self.lock();
        if let Some(entry) = request_id.as_ref().and_then(|id| inner.requests.get(id)) {
            if entry.command == command && entry.digest == digest {
                return Ok(entry.data.clone());
            }
            return Err(request_conflict());
        }
        let service = inner
            .service
            .as_ref()
            .ok_or_else(|| not_configured(&inner))?;
        let data = write(service, &project)?;
        if data.get("already") != Some(&Value::Bool(true)) {
            self.appended();
            self.request_publish();
        }
        if let Some(request_id) = request_id {
            inner.requests.insert(
                request_id,
                RequestEntry {
                    command,
                    digest,
                    data: data.clone(),
                },
            );
        }
        Ok(data)
    }
}

fn required_id(request: &Value, name: &str) -> ApiResult<EventId> {
    EventId::parse(required_str(request, name)?)
        .map_err(|error| AppError::from(error.with_field(format!("/{name}"))))
}

fn optional_id(request: &Value, name: &str) -> ApiResult<Option<EventId>> {
    optional_str(request, name)
        .map(|id| {
            EventId::parse(id).map_err(|error| AppError::from(error.with_field(format!("/{name}"))))
        })
        .transpose()
}

fn parse_tags(value: Option<&Value>, field: &str) -> ApiResult<Vec<String>> {
    let Some(Value::Array(items)) = value else {
        return Err(AppError::validation(field, "Expected a list of tags."));
    };
    items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            item.as_str().map(str::to_owned).ok_or_else(|| {
                AppError::validation(format!("{field}/{index}"), "A tag must be a string.")
            })
        })
        .collect()
}

fn parse_thread_refs(value: Option<&Value>) -> ApiResult<Vec<String>> {
    let items = match value {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(items)) => items,
        Some(_) => {
            return Err(AppError::validation(
                "/thread_refs",
                "thread_refs is a list of {project, thread_id}.",
            ));
        }
    };
    if items.len() > MAX_MAIL_ARTIFACTS {
        return Err(AppError::validation(
            "/thread_refs",
            format!("A message carries at most {MAX_MAIL_ARTIFACTS} artifacts."),
        ));
    }
    items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let field = |name: &str| format!("/thread_refs/{index}/{name}");
            let project = item
                .get("project")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::validation(field("project"), "project is required."))
                .and_then(|slug| {
                    ProjectSlug::parse(slug)
                        .map_err(|error| AppError::from(error.with_field(field("project"))))
                })?;
            let thread = item
                .get("thread_id")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::validation(field("thread_id"), "thread_id is required."))
                .and_then(|id| {
                    EventId::parse(id)
                        .map_err(|error| AppError::from(error.with_field(field("thread_id"))))
                })?;
            Ok(format!("{project}/{thread}"))
        })
        .collect()
}

fn parse_handoff(value: Option<&Value>) -> ApiResult<Option<HandoffSpec>> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request {
        #[serde(default)]
        to_project: Option<ProjectSlug>,
        #[serde(default)]
        to_thread: Option<EventId>,
        #[serde(default)]
        max_hops: Option<u8>,
        #[serde(default)]
        in_reply_to: Option<EventId>,
        #[serde(default)]
        target_session: Option<SessionId>,
    }
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    let request: Request = serde_json::from_value(value.clone())
        .map_err(|error| AppError::validation("/handoff", format!("Invalid handoff: {error}.")))?;
    Ok(Some(HandoffSpec {
        to_project: request.to_project,
        to_thread: request.to_thread,
        in_reply_to: request.in_reply_to,
        max_hops: request.max_hops,
        target_session: request.target_session,
    }))
}

fn too_many_images(field: &str) -> AppError {
    AppError::validation(
        field,
        format!("A message carries at most {MAX_MAIL_IMAGES} images."),
    )
}

fn parse_ids(value: Option<&Value>, field: &str) -> ApiResult<Vec<EventId>> {
    let items = match value {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(items)) => items,
        Some(_) => return Err(AppError::validation(field, "Expected a list of IDs.")),
    };
    if items.len() > MAX_MAIL_ARTIFACTS {
        return Err(AppError::validation(
            field,
            format!("A message carries at most {MAX_MAIL_ARTIFACTS} artifacts."),
        ));
    }
    items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let raw = item.as_str().ok_or_else(|| {
                AppError::validation(format!("{field}/{index}"), "ID must be a string.")
            })?;
            EventId::parse(raw)
                .map_err(|error| AppError::from(error.with_field(format!("{field}/{index}"))))
        })
        .collect()
}

fn parse_annotations(value: Option<&Value>) -> ApiResult<Option<MailArtifact>> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request {
        doc: BlobRef,
        #[serde(default)]
        report_id: Option<EventId>,
        items: Vec<ReportAnnotation>,
    }
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    let request: Request = serde_json::from_value(value.clone()).map_err(|error| {
        AppError::validation("/annotations", format!("Invalid annotations: {error}."))
    })?;
    let artifact = MailArtifact::Annotations {
        doc: request.doc,
        report_id: request.report_id,
        items: request.items,
    };
    agendar_core::model::validate::validate_mail_artifacts(std::slice::from_ref(&artifact))
        .map_err(|error| AppError::from(error.with_field("/annotations")))?;
    Ok(Some(artifact))
}

fn resolve_artifacts(
    service: &Service,
    project: &ProjectSlug,
    report_ids: &[EventId],
    ask_ids: &[EventId],
) -> ApiResult<Vec<MailArtifact>> {
    let mut artifacts = Vec::with_capacity(report_ids.len() + ask_ids.len());
    for id in report_ids {
        artifacts.push(
            service
                .resolve_report_artifact(project, id)
                .map_err(AppError::from)?,
        );
    }
    for id in ask_ids {
        artifacts.push(
            service
                .resolve_decision_artifact(project, id)
                .map_err(AppError::from)?,
        );
    }
    Ok(artifacts)
}

fn parse_images(value: Option<&Value>, field: &str) -> ApiResult<Vec<ImageUpload>> {
    let items = match value {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(items)) => items,
        Some(_) => return Err(AppError::validation(field, "Images are a list.")),
    };
    if items.len() > MAX_MAIL_IMAGES {
        return Err(too_many_images(field));
    }
    items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let at = |name: &str| format!("{field}/{index}/{name}");
            let ext = match item.get("ext").and_then(Value::as_str) {
                Some("png") => BlobExt::Png,
                Some("jpg" | "jpeg") => BlobExt::Jpg,
                Some("webp") => BlobExt::Webp,
                Some("gif") => BlobExt::Gif,
                _ => {
                    return Err(AppError::validation(
                        at("ext"),
                        "An image is png, jpg, webp or gif.",
                    ));
                }
            };
            let data = item
                .get("data_base64")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    AppError::validation(at("data_base64"), "The image data is required.")
                })?;
            let data = data
                .split_once(";base64,")
                .map_or(data, |(_, payload)| payload);
            if data.len() > MAX_MAIL_IMAGE_BYTES.div_ceil(3) * 4 + 4 {
                return Err(image_too_large(&at("data_base64")));
            }
            let bytes = decode_base64(data).ok_or_else(|| {
                AppError::validation(at("data_base64"), "The image data is not base64.")
            })?;
            if bytes.is_empty() {
                return Err(AppError::validation(
                    at("data_base64"),
                    "The image is empty.",
                ));
            }
            if bytes.len() > MAX_MAIL_IMAGE_BYTES {
                return Err(image_too_large(&at("data_base64")));
            }
            if !magic_matches(&bytes, ext) {
                return Err(AppError::validation(
                    at("data_base64"),
                    format!("The image is not a {} file.", ext.as_str()),
                ));
            }
            let caption = item
                .get("caption")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|caption| !caption.is_empty())
                .map(str::to_owned);
            Ok(ImageUpload {
                bytes,
                ext,
                caption,
            })
        })
        .collect()
}

fn image_too_large(field: &str) -> AppError {
    AppError::validation(field, "An image is at most 10 MB.")
}

fn store_images(
    service: &Service,
    project: &ProjectSlug,
    images: Vec<ImageUpload>,
) -> ApiResult<Vec<MailAttachment>> {
    images
        .into_iter()
        .map(|image| {
            let mut reader = image.bytes.as_slice();
            let blob = put_blob(
                service.vault(),
                service.local(),
                project,
                service.host(),
                image.ext,
                &mut reader,
            )
            .map_err(AppError::from)?;
            Ok(MailAttachment {
                blob,
                caption: image.caption,
            })
        })
        .collect()
}

fn magic_matches(bytes: &[u8], ext: BlobExt) -> bool {
    match ext {
        BlobExt::Png => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        BlobExt::Jpg => bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
        BlobExt::Webp => bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP",
        BlobExt::Gif => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        _ => false,
    }
}

fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let text = text.trim().trim_end_matches('=');
    if text.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() / 4 * 3 + 2);
    let mut buffer = 0_u32;
    let mut bits = 0_u32;
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_decodes_standard_url_safe_and_unpadded() {
        assert_eq!(decode_base64("aGVsbG8=").as_deref(), Some(&b"hello"[..]));
        assert_eq!(decode_base64("aGVsbG8").as_deref(), Some(&b"hello"[..]));
        assert_eq!(decode_base64("-_8=").as_deref(), Some(&[0xFB, 0xFF][..]));
        assert_eq!(decode_base64("").as_deref(), Some(&[][..]));
        assert!(decode_base64("a").is_none());
        assert!(decode_base64("a*bc").is_none());
    }

    #[test]
    fn images_are_checked_for_type_size_and_count() {
        let png = "iVBORw0KGgoAAAANSUhEUg==";
        let images = parse_images(
            Some(&json!([{"data_base64": png, "ext": "png", "caption": " circled "}])),
            "/images",
        )
        .expect("png");
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].ext, BlobExt::Png);
        assert_eq!(images[0].caption.as_deref(), Some("circled"));
        let data_url = format!("data:image/png;base64,{png}");
        assert!(
            parse_images(
                Some(&json!([{"data_base64": data_url, "ext": "png"}])),
                "/images"
            )
            .is_ok()
        );
        let error = parse_images(
            Some(&json!([{"data_base64": png, "ext": "jpg"}])),
            "/images",
        )
        .err()
        .expect("png bytes are not a jpg");
        assert_eq!(error.field.as_deref(), Some("/images/0/data_base64"));
        assert!(
            parse_images(
                Some(&json!([{"data_base64": png, "ext": "bmp"}])),
                "/images"
            )
            .is_err()
        );
        assert!(magic_matches(b"GIF89a\x01\x00", BlobExt::Gif));
        assert!(!magic_matches(b"PNG89a", BlobExt::Gif));
        let seven: Vec<Value> = (0..7)
            .map(|_| json!({"data_base64": png, "ext": "png"}))
            .collect();
        assert!(parse_images(Some(&json!(seven)), "/images").is_err());
        let huge = "A".repeat(MAX_MAIL_IMAGE_BYTES / 3 * 4 + 400);
        assert!(
            parse_images(
                Some(&json!([{"data_base64": huge, "ext": "png"}])),
                "/images"
            )
            .is_err()
        );
        assert!(magic_matches(b"RIFF\0\0\0\0WEBPVP8 ", BlobExt::Webp));
        assert!(!magic_matches(b"RIFF", BlobExt::Webp));
    }
}
