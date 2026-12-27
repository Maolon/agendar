use std::io::Read;
use std::path::Path;

use serde_json::{Value, json};

use agendar_core::error::{AgendarError, ErrorCode, Result};
use agendar_core::model::{
    BlobExt, EventId, HandoffAction, MailArtifact, MailAttachment, MailTagActor, MailTagAssignment,
    MailThreadStatus, NodePath, ProjectSlug, STANDARD_TRIAGE_TAGS, SessionId,
};
use agendar_core::service::{HandoffSpec, Service};

use crate::args::{
    Context, HandoffCommand, MailCommand, MailContentFlags, TagFlags, parse_duration,
};
use crate::commands::{MAX_JSON_INPUT_BYTES, finish, freshness, open, read_json_input};
use crate::delivery::{self, BlobInput};
use crate::evidence::EvidenceFlags;
use crate::output;

const IMAGE_EXTS: [BlobExt; 4] = [BlobExt::Png, BlobExt::Jpg, BlobExt::Webp, BlobExt::Gif];
const REPORT_EXTS: [BlobExt; 3] = [BlobExt::Md, BlobExt::Html, BlobExt::Txt];

pub fn run(context: &Context, action: MailCommand) -> i32 {
    match execute(context, action) {
        Ok(code) => code,
        Err(error) => output::error(&error),
    }
}

fn execute(context: &Context, action: MailCommand) -> Result<i32> {
    let project = context.require_project()?;
    let session = context.require_session()?;
    let service = open(context)?;
    let request_id = context.request_id.as_deref();
    match action {
        MailCommand::List {
            all,
            tags,
            untagged,
            from_project,
            all_projects,
        } => {
            service.require_session(&session, &project)?;
            let from = other_project(from_project.as_deref(), &project)?;
            let data = if all_projects {
                let threads = service.mail_list_all(all, context.cached, &tags, untagged)?;
                json!({"threads": threads})
            } else if let Some(from) = &from {
                let mut threads =
                    service.mail_list(from, None, all, context.cached, &tags, untagged)?;
                for item in &mut threads {
                    item.project = Some(from.clone());
                }
                json!({"project": from, "threads": threads})
            } else {
                let threads = service.mail_list(
                    &project,
                    Some(&session),
                    all,
                    context.cached,
                    &tags,
                    untagged,
                )?;
                let mut data = json!({"threads": threads});
                let handoffs = service.mail_handoff_inbox(&project, &session, true)?;
                if !handoffs.is_empty() {
                    data["handoffs"] = json!(handoffs);
                }
                data
            };
            let fresh = freshness(&service, context.cached);
            Ok(output::success("mail list", data, fresh))
        }
        MailCommand::Read {
            thread,
            from_project,
        } => {
            service.require_session(&session, &project)?;
            let thread = thread_id(&thread)?;
            let read = match other_project(from_project.as_deref(), &project)? {
                Some(from) => service.mail_read(&from, &thread, context.cached)?,
                None => service.mail_read_agent(&project, &session, &thread, context.cached)?,
            };
            let fresh = freshness(&service, context.cached);
            Ok(output::success("mail read", json!(read), fresh))
        }
        MailCommand::Handoff { action } => {
            handoff(&service, context, &project, &session, request_id, action)
        }
        MailCommand::Ack {
            thread,
            message,
            emoji,
            tagging,
        } => {
            let thread = thread_id(&thread)?;
            let message = message.as_deref().map(EventId::parse).transpose()?;
            let tagger = ThreadTagger::check(&service, &project, &session, &thread, tagging)?;
            let mut data = service.mail_ack_agent(
                &project,
                &session,
                &thread,
                message.as_ref(),
                Some(emoji),
                request_id,
            )?;
            if let Some(tagger) = tagger {
                data["tagging"] = tagger.write(&service, &project, &session, request_id)?;
            }
            Ok(finish(&service, "mail ack", data, false))
        }
        MailCommand::Open {
            subject,
            message,
            node,
            content,
            tags,
            new_tag,
            force,
        } => {
            if content.asks.is_empty() && !force && crate::hooks::mail_reply_needs_ask(&message) {
                return Err(choice_in_open_thread());
            }
            let node = node
                .as_deref()
                .map(NodePath::parse)
                .transpose()
                .map_err(|error| error.with_field("/node"))?;
            service.require_session(&session, &project)?;
            let (attachments, artifacts) = build_content(&service, &project, content)?.finish(None);
            let data = service
                .mail_open_agent(
                    &project,
                    &session,
                    subject,
                    node,
                    message,
                    attachments,
                    artifacts,
                    tags,
                    new_tag,
                    force,
                    request_id,
                )
                .map_err(|error| tag_error_for(error, "--force"))?;
            Ok(finish(&service, "mail open", data, false))
        }
        MailCommand::Reply {
            thread,
            message,
            content,
            annotation_to,
            addressed,
            declined,
            questions,
            annotation_replies_json,
            resolve,
            force,
            tagging,
        } => {
            let thread = thread_id(&thread)?;
            if content.asks.is_empty() && !force && crate::hooks::mail_reply_needs_ask(&message) {
                return Err(proposal_without_ask());
            }
            if annotation_replies_json.as_deref() == Some("-") && content.reads_stdin() {
                return Err(AgendarError::new(
                    ErrorCode::Usage,
                    "Stdin (`-`) can only be used once per command.",
                )
                .with_field("/annotation_replies_json"));
            }
            service.require_session(&session, &project)?;
            let tagger = ThreadTagger::check(&service, &project, &session, &thread, tagging)?;
            let content = build_content(&service, &project, content)?;
            let answers = crate::annotations::AnswerFlags {
                to: annotation_to,
                addressed,
                declined,
                questions,
                json: annotation_replies_json,
            };
            let answered = crate::annotations::build(&service, &project, &thread, answers)?;
            let (attachments, artifacts) = content.finish(answered);
            let mut data = service.mail_reply_agent(
                &project,
                &session,
                &thread,
                message,
                attachments,
                artifacts,
                resolve,
                request_id,
            )?;
            if let Some(tagger) = tagger {
                data["tagging"] = tagger.write(&service, &project, &session, request_id)?;
            }
            Ok(finish(&service, "mail reply", data, false))
        }
        MailCommand::Tag {
            thread,
            tags,
            clear,
            batch,
            new,
            force,
            dry_run,
        } => {
            let assignments = match (batch, thread) {
                (Some(batch), _) => read_tag_plan(&batch)?,
                (None, Some(thread)) => {
                    if tags.is_empty() && !clear {
                        return Err(AgendarError::new(
                            ErrorCode::Usage,
                            "Name the thread's tags with `--tag` (repeatable), or pass `--clear`.",
                        )
                        .with_field("/tags")
                        .with_detail("mail_tag_missing"));
                    }
                    vec![MailTagAssignment {
                        thread_id: thread_id(&thread)?,
                        tags,
                    }]
                }
                (None, None) => {
                    return Err(AgendarError::new(
                        ErrorCode::Usage,
                        "Name a thread with `--thread`, or a plan with `--batch`.",
                    )
                    .with_field("/thread"));
                }
            };
            let data = service.mail_tag_agent(
                &project,
                &session,
                assignments,
                new,
                force,
                dry_run,
                request_id,
            )?;
            Ok(finish(&service, "mail tag", data, false))
        }
        MailCommand::Tags => {
            service.require_session(&session, &project)?;
            let vocab = service.mail_tags(&project, context.cached)?;
            let fresh = freshness(&service, context.cached);
            Ok(output::success(
                "mail tags",
                json!({
                    "project_tags": vocab.tags,
                    "standard_tags": STANDARD_TRIAGE_TAGS,
                    "aliases": vocab.aliases,
                    "untagged_open": vocab.untagged_open,
                }),
                fresh,
            ))
        }
        MailCommand::TagMerge { from, to } => {
            let data = service.mail_tag_merge(
                &project,
                MailTagActor::Agent(session.clone()),
                from,
                to,
                request_id,
            )?;
            Ok(finish(&service, "mail tag-merge", data, false))
        }
        MailCommand::Resolve { thread, note } => {
            let data = service.mail_set_status_agent(
                &project,
                &session,
                &thread_id(&thread)?,
                MailThreadStatus::Resolved,
                note,
                request_id,
            )?;
            Ok(finish(&service, "mail resolve", data, false))
        }
        MailCommand::Reopen { thread } => {
            let data = service.mail_set_status_agent(
                &project,
                &session,
                &thread_id(&thread)?,
                MailThreadStatus::Open,
                None,
                request_id,
            )?;
            Ok(finish(&service, "mail reopen", data, false))
        }
        MailCommand::Wait { thread, timeout } => {
            let thread = thread.as_deref().map(thread_id).transpose()?;
            let duration = parse_duration(&timeout)?;
            let read =
                service.wait_for_mail(&project, &session, thread.as_ref(), Some(duration))?;
            let fresh = freshness(&service, false);
            Ok(output::success("mail wait", json!(read), fresh))
        }
    }
}

fn thread_id(value: &str) -> Result<EventId> {
    EventId::parse(value).map_err(|error| error.with_field("/thread"))
}

fn other_project(value: Option<&str>, own: &ProjectSlug) -> Result<Option<ProjectSlug>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let slug = ProjectSlug::parse(value).map_err(|error| error.with_field("/from_project"))?;
    Ok((&slug != own).then_some(slug))
}

fn handoff(
    service: &Service,
    context: &Context,
    project: &ProjectSlug,
    session: &SessionId,
    request_id: Option<&str>,
    action: HandoffCommand,
) -> Result<i32> {
    match action {
        HandoffCommand::Send {
            thread,
            to_project,
            to_thread,
            message,
            in_reply_to,
            max_hops,
            target_session,
            content,
        } => {
            let thread = thread_id(&thread)?;
            let spec = HandoffSpec {
                to_project: to_project
                    .as_deref()
                    .map(ProjectSlug::parse)
                    .transpose()
                    .map_err(|error| error.with_field("/to_project"))?,
                to_thread: to_thread
                    .as_deref()
                    .map(EventId::parse)
                    .transpose()
                    .map_err(|error| error.with_field("/to_thread"))?,
                in_reply_to: in_reply_to
                    .as_deref()
                    .map(EventId::parse)
                    .transpose()
                    .map_err(|error| error.with_field("/in_reply_to"))?,
                max_hops,
                target_session: target_session
                    .as_deref()
                    .map(SessionId::parse)
                    .transpose()
                    .map_err(|error| error.with_field("/target_session"))?,
            };
            service.require_session(session, project)?;
            let (attachments, artifacts) = build_content(service, project, content)?.finish(None);
            let data = service.mail_handoff_send_agent(
                project,
                session,
                &thread,
                spec,
                message,
                attachments,
                artifacts,
                request_id,
            )?;
            Ok(finish(service, "mail handoff send", data, false))
        }
        HandoffCommand::Ack { handoff, note } => {
            let handoff = EventId::parse(&handoff).map_err(|error| error.with_field("/handoff"))?;
            let data = service.mail_handoff_agent(
                project,
                session,
                &handoff,
                HandoffAction::Ack,
                note,
                request_id,
            )?;
            Ok(finish(service, "mail handoff ack", data, false))
        }
        HandoffCommand::Complete { handoff, note } => {
            let handoff = EventId::parse(&handoff).map_err(|error| error.with_field("/handoff"))?;
            let data = service.mail_handoff_agent(
                project,
                session,
                &handoff,
                HandoffAction::Complete,
                note,
                request_id,
            )?;
            Ok(finish(service, "mail handoff complete", data, false))
        }
        HandoffCommand::List { thread } => {
            service.require_session(session, project)?;
            let thread = thread.as_deref().map(thread_id).transpose()?;
            let data = service.mail_handoff_list(project, thread.as_ref(), context.cached)?;
            let fresh = freshness(service, context.cached);
            Ok(output::success("mail handoff list", data, fresh))
        }
    }
}

struct ThreadTagger {
    assignment: MailTagAssignment,
    allow_new: bool,
    force: bool,
}

impl ThreadTagger {
    fn check(
        service: &Service,
        project: &ProjectSlug,
        session: &SessionId,
        thread: &EventId,
        flags: TagFlags,
    ) -> Result<Option<Self>> {
        if flags.tags.is_empty() {
            return Ok(None);
        }
        let tagger = Self {
            assignment: MailTagAssignment {
                thread_id: thread.clone(),
                tags: flags.tags,
            },
            allow_new: flags.new_tag,
            force: flags.force_tag,
        };
        let plan = service
            .mail_tag_agent(
                project,
                session,
                vec![tagger.assignment.clone()],
                tagger.allow_new,
                tagger.force,
                true,
                None,
            )
            .map_err(tag_flag_error)?;
        let rejected = plan["results"]
            .as_array()
            .is_some_and(|results| results.iter().any(|r| r["outcome"] == "reject"));
        if rejected {
            let error = service
                .mail_tag_agent(
                    project,
                    session,
                    vec![tagger.assignment.clone()],
                    tagger.allow_new,
                    tagger.force,
                    false,
                    None,
                )
                .err()
                .unwrap_or_else(|| {
                    AgendarError::new(ErrorCode::Usage, "The thread's tags were refused.")
                });
            return Err(tag_flag_error(error));
        }
        Ok(Some(tagger))
    }

    fn write(
        self,
        service: &Service,
        project: &ProjectSlug,
        session: &SessionId,
        request_id: Option<&str>,
    ) -> Result<Value> {
        let request_id = request_id.map(|id| format!("{id}:tag"));
        service
            .mail_tag_agent(
                project,
                session,
                vec![self.assignment],
                self.allow_new,
                self.force,
                false,
                request_id.as_deref(),
            )
            .map_err(tag_flag_error)
    }
}

fn tag_flag_error(error: AgendarError) -> AgendarError {
    tag_error_for(error, "--force-tag")
}

fn tag_error_for(error: AgendarError, force_flag: &str) -> AgendarError {
    let hint = match error.detail() {
        Some("mail_tag_new") => {
            "Reuse one of the project's tags (`mail tags`), or add `--new-tag` to create it."
                .to_owned()
        }
        Some("mail_tag_near_duplicate") => {
            format!("Use the existing tag, or add `{force_flag}` to keep this one.")
        }
        Some("mail_tag_vocab_cap") => format!(
            "Reuse a tag or merge some first (`mail tag-merge`); `{force_flag}` adds it anyway."
        ),
        _ => return error,
    };
    error.with_field("/tag").with_hint(hint)
}

struct MailContent {
    attachments: Vec<MailAttachment>,
    artifacts: Vec<MailArtifact>,
    evidence: Vec<MailArtifact>,
}

impl MailContent {
    fn finish(self, answered: Option<MailArtifact>) -> (Vec<MailAttachment>, Vec<MailArtifact>) {
        let mut artifacts = self.artifacts;
        artifacts.extend(answered);
        artifacts.extend(self.evidence);
        (self.attachments, artifacts)
    }
}

fn build_content(
    service: &Service,
    project: &ProjectSlug,
    flags: MailContentFlags,
) -> Result<MailContent> {
    let stdin_diffs = flags.diffs.iter().filter(|diff| *diff == "-").count();
    if stdin_diffs > 1 {
        return Err(AgendarError::new(
            ErrorCode::Usage,
            "Stdin (`-`) can only be used once per command.",
        )
        .with_field("/diff"));
    }
    if stdin_diffs > 0 && flags.evidence_json.as_deref() == Some("-") {
        return Err(AgendarError::new(
            ErrorCode::Usage,
            "Stdin (`-`) cannot be used for both `--diff -` and `--evidence-json -`.",
        )
        .with_field("/evidence_json"));
    }
    let attachments = flags
        .images
        .iter()
        .map(|file| upload_image(service, project, file))
        .collect::<Result<Vec<_>>>()?;
    let mut artifacts: Vec<MailArtifact> = Vec::new();
    for (index, video_file) in flags.videos.iter().enumerate() {
        let poster_file = flags.video_posters.get(index).map(String::as_str);
        artifacts.push(upload_video(service, project, video_file, poster_file)?);
    }
    for file in &flags.files {
        let path = Path::new(file);
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|_| path.is_file())
            .ok_or_else(|| {
                AgendarError::new(
                    ErrorCode::Usage,
                    "Expected a regular file with a UTF-8 name.",
                )
            })?;
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .and_then(|f| {
                f.take(agendar_core::model::MAX_BLOB_BYTES + 1)
                    .read_to_end(&mut bytes)
            })
            .map_err(|e| {
                AgendarError::new(ErrorCode::Usage, format!("Cannot read attachment: {e}"))
            })?;
        artifacts.push(service.upload_mail_file(project, name.to_owned(), &bytes)?);
    }
    for report in &flags.reports {
        artifacts.push(resolve_report_arg(service, project, report)?);
    }
    for ask in &flags.asks {
        let ask_id = EventId::parse(ask).map_err(|error| error.with_field("/ask"))?;
        artifacts.push(service.resolve_decision_artifact(project, &ask_id)?);
    }
    artifacts.extend(
        service
            .resolve_thread_refs(project, &flags.ref_threads)
            .map_err(|error| error.with_field("/ref_thread"))?,
    );
    for (index, diff_file) in flags.diffs.iter().enumerate() {
        let title = flags.diff_titles.get(index).map(String::as_str);
        artifacts.push(upload_diff_arg(service, project, diff_file, title)?);
    }
    let evidence_flags = EvidenceFlags {
        checks: flags.evidence_checks,
        refs: flags.evidence_refs,
        snippets: flags.evidence_snippets,
        images: flags.evidence_images,
        json: flags
            .evidence_json
            .as_deref()
            .map(read_json_input)
            .transpose()?,
    };
    let evidence = if evidence_flags.is_empty() {
        Vec::new()
    } else {
        crate::evidence::build(service, project, evidence_flags)?
            .into_iter()
            .map(|item| MailArtifact::Evidence { item })
            .collect()
    };
    Ok(MailContent {
        attachments,
        artifacts,
        evidence,
    })
}

fn read_tag_plan(value: &str) -> Result<Vec<MailTagAssignment>> {
    let bytes = if value == "-" {
        let mut bytes = Vec::new();
        std::io::stdin()
            .take(MAX_JSON_INPUT_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| batch_error(format!("Cannot read the plan from stdin: {error}.")))?;
        bytes
    } else {
        std::fs::read(value)
            .map_err(|error| batch_error(format!("Cannot read the plan file: {error}.")))?
    };
    if bytes.len() > MAX_JSON_INPUT_BYTES {
        return Err(batch_error(format!(
            "The plan must be at most {} KiB; split it into several runs.",
            MAX_JSON_INPUT_BYTES / 1024
        )));
    }
    serde_json::from_slice(&bytes).map_err(|error| {
        batch_error(format!(
            "The plan is not a JSON array of {{\"thread_id\", \"tags\"}}: {error}."
        ))
    })
}

fn batch_error(message: String) -> AgendarError {
    AgendarError::new(ErrorCode::Usage, message)
        .with_field("/batch")
        .with_detail("mail_tag_plan")
}

fn upload_image(
    service: &agendar_core::service::Service,
    project: &agendar_core::model::ProjectSlug,
    file: &str,
) -> Result<MailAttachment> {
    let ext = match Path::new(file)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("png") => BlobExt::Png,
        Some("jpg" | "jpeg") => BlobExt::Jpg,
        Some("webp") => BlobExt::Webp,
        Some("gif") => BlobExt::Gif,
        _ => {
            return Err(AgendarError::new(
                ErrorCode::Usage,
                "A mail image is a .png, .jpg, .webp or .gif file.",
            )
            .with_field("/image")
            .with_detail("mail_image_ext"));
        }
    };
    let input = BlobInput {
        file: Some(file.to_owned()),
        ext: Some(ext),
        blob: None,
        alt: None,
        check: None,
    };
    let blob = delivery::upload_blob(service, project, &input, "/image", &IMAGE_EXTS)?;
    Ok(MailAttachment {
        blob,
        caption: None,
    })
}

fn upload_video(
    service: &agendar_core::service::Service,
    project: &agendar_core::model::ProjectSlug,
    file: &str,
    poster_file: Option<&str>,
) -> Result<MailArtifact> {
    let ext = Path::new(file)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase);
    if ext.as_deref() != Some("mp4") {
        return Err(AgendarError::new(
            ErrorCode::Usage,
            "A mail video must be an .mp4 file (H.264/AAC for macOS and iOS compatibility).",
        )
        .with_field("/video")
        .with_detail("mail_video_ext"));
    }
    let input = BlobInput {
        file: Some(file.to_owned()),
        ext: Some(BlobExt::Mp4),
        blob: None,
        alt: None,
        check: None,
    };
    let blob = delivery::upload_blob(service, project, &input, "/video", &[BlobExt::Mp4])?;
    let poster = match poster_file {
        Some(poster_path) => {
            let p_ext = match Path::new(poster_path)
                .extension()
                .and_then(|ext| ext.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("png") => BlobExt::Png,
                Some("jpg" | "jpeg") => BlobExt::Jpg,
                Some("webp") => BlobExt::Webp,
                _ => {
                    return Err(AgendarError::new(
                        ErrorCode::Usage,
                        "A video poster is a static .png, .jpg or .webp file.",
                    )
                    .with_field("/video_poster")
                    .with_detail("mail_video_poster_ext"));
                }
            };
            let p_input = BlobInput {
                file: Some(poster_path.to_owned()),
                ext: Some(p_ext),
                blob: None,
                alt: None,
                check: None,
            };
            Some(delivery::upload_blob(
                service,
                project,
                &p_input,
                "/video_poster",
                &[BlobExt::Png, BlobExt::Jpg, BlobExt::Webp],
            )?)
        }
        None => None,
    };
    Ok(MailArtifact::Video {
        blob,
        poster,
        caption: None,
        duration_ms: None,
    })
}

fn resolve_report_arg(
    service: &agendar_core::service::Service,
    project: &agendar_core::model::ProjectSlug,
    value: &str,
) -> Result<MailArtifact> {
    if let Ok(report_id) = EventId::parse(value) {
        return service.resolve_report_artifact(project, &report_id);
    }
    let path = Path::new(value);
    let ext = match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("md" | "markdown") => BlobExt::Md,
        Some("html" | "htm") => BlobExt::Html,
        Some("txt") => BlobExt::Txt,
        _ => {
            return Err(AgendarError::new(
                ErrorCode::Usage,
                "A mail report is an existing report ULID or a .md, .html or .txt file.",
            )
            .with_field("/report")
            .with_detail("mail_report_ext"));
        }
    };
    let input = BlobInput {
        file: Some(value.to_owned()),
        ext: Some(ext),
        blob: None,
        alt: None,
        check: None,
    };
    let blob = delivery::upload_blob(service, project, &input, "/report", &REPORT_EXTS)?;
    let title = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(str::trim)
        .filter(|stem| !stem.is_empty())
        .unwrap_or("Report")
        .to_owned();
    Ok(MailArtifact::Report {
        report_id: None,
        title,
        summary: None,
        report_kind: None,
        domain: None,
        blob,
        assets: Vec::new(),
    })
}

fn upload_diff_arg(
    service: &agendar_core::service::Service,
    project: &agendar_core::model::ProjectSlug,
    file: &str,
    title_override: Option<&str>,
) -> Result<MailArtifact> {
    let text = if file == "-" {
        let mut buf = String::new();
        std::io::stdin().read_to_string(&mut buf).map_err(|error| {
            AgendarError::new(
                ErrorCode::Usage,
                format!("Cannot read diff from stdin: {error}."),
            )
            .with_field("/diff")
        })?;
        buf
    } else {
        std::fs::read_to_string(file).map_err(|error| {
            AgendarError::new(
                ErrorCode::Usage,
                format!("Cannot read diff file {file}: {error}."),
            )
            .with_field("/diff")
        })?
    };
    let title = title_override
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if file == "-" {
                "Diff".to_owned()
            } else {
                Path::new(file)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .unwrap_or("Diff")
                    .to_owned()
            }
        });
    service.upload_diff_artifact(project, title, &text)
}

fn proposal_without_ask() -> AgendarError {
    AgendarError::new(
        ErrorCode::Usage,
        "This thread reply looks like a proposal or asks the human to choose without attaching a decision card (--ask).",
    )
    .with_field("/message")
    .with_hint(
        "Use `agendar ask --node <step> --question \"…\" --option \"…\" --option \"…\"` first, then pass `--ask <ASK_ID>` to `agendar mail reply` so the human can click a Needs-you decision card. If this is genuinely not a proposal or question for the human, retry with `--force`.",
    )
}

fn choice_in_open_thread() -> AgendarError {
    AgendarError::new(
        ErrorCode::Usage,
        "This new thread reads like a choice for the human (options, approval or go/no-go) without a decision card (--ask).",
    )
    .with_field("/message")
    .with_detail("mail_open_needs_ask")
    .with_hint(
        "A blocking decision or bounded choice goes on a card: `agendar ask --node <step> --question \"…\" --option \"…\" --option \"…\"`, then pass `--ask <ASK_ID>` here (or to `mail reply`). `mail open` is for non-blocking discussion: a plan or RFC draft, a research brief, a side finding, a walkthrough. If this is genuinely not a choice for the human, retry with `--force`.",
    )
}
