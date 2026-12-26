use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::model::event::{Event, EventPayload};
use crate::model::ids::{BlobRef, EventId, HostId, ProjectSlug, UtcTime};
use crate::model::state::State;

pub const SUPERSEDED_AFTER_S: i64 = 30 * 24 * 60 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BlobUse {
    DeliveryDemo,
    DeliveryEvidence,
    Observation,
    ProgressEvidence,
    OptionImage,
    AskReport,
    Report,
    Icon,
    MailAttachment,
    DeletedMail,
}

impl BlobUse {
    pub const fn is_report(self) -> bool {
        matches!(self, Self::AskReport | Self::Report)
    }

    pub const fn category(self) -> BlobCategory {
        match self {
            Self::DeliveryDemo | Self::DeliveryEvidence => BlobCategory::Delivery,
            Self::Observation
            | Self::ProgressEvidence
            | Self::MailAttachment
            | Self::DeletedMail => BlobCategory::Evidence,
            Self::OptionImage => BlobCategory::DecisionImage,
            Self::AskReport | Self::Report => BlobCategory::Report,
            Self::Icon => BlobCategory::Icon,
        }
    }
}

pub fn visit_event_blobs(event: &Event, visit: &mut dyn FnMut(BlobUse, &BlobRef)) {
    match &event.payload {
        EventPayload::Delivery(body) => {
            for demo in &body.demos {
                for blob in demo.blobs() {
                    visit(BlobUse::DeliveryDemo, &blob);
                }
            }
            for criterion in &body.criteria {
                if let Some(blob) = &criterion.evidence {
                    visit(BlobUse::DeliveryEvidence, blob);
                }
            }
        }
        EventPayload::EvidenceObserved(body) => visit(BlobUse::Observation, &body.output),
        EventPayload::WorkProgress(body) => {
            for criterion in &body.evidence {
                if let Some(blob) = &criterion.evidence {
                    visit(BlobUse::ProgressEvidence, blob);
                }
            }
        }
        EventPayload::DecisionAsk(body) => {
            for option in &body.card.options {
                if let Some(blob) = &option.image {
                    visit(BlobUse::OptionImage, blob);
                }
            }
            if let Some(blob) = &body.card.report {
                visit(BlobUse::AskReport, blob);
            }
            for media in &body.card.media {
                visit(BlobUse::OptionImage, &media.blob);
                if let Some(poster) = &media.poster {
                    visit(BlobUse::OptionImage, poster);
                }
            }
        }
        EventPayload::ProjectDeclared(body) => {
            if let Some(blob) = &body.icon {
                visit(BlobUse::Icon, blob);
            }
        }
        EventPayload::ReportPublished(body) => {
            visit(BlobUse::Report, &body.report);
            for asset in &body.assets {
                visit(BlobUse::Report, &asset.blob);
                if let Some(poster) = &asset.poster {
                    visit(BlobUse::Report, poster);
                }
            }
        }
        EventPayload::Pulse(body) => {
            for item in &body.evidence {
                if let crate::model::event::PulseEvidence::Image { blob, .. } = item {
                    visit(BlobUse::ProgressEvidence, blob);
                }
            }
        }
        EventPayload::MailPosted(body) => {
            for attachment in &body.attachments {
                visit(BlobUse::MailAttachment, &attachment.blob);
            }
            visit_mail_artifacts(&body.artifacts, visit);
        }
        EventPayload::MailEdited(body) => {
            for attachment in body.attachments.iter().flatten() {
                visit(BlobUse::MailAttachment, &attachment.blob);
            }
            if let Some(artifacts) = &body.artifacts {
                visit_mail_artifacts(artifacts, visit);
            }
        }
        _ => {}
    }
}

fn visit_mail_artifacts(
    artifacts: &[crate::model::MailArtifact],
    visit: &mut dyn FnMut(BlobUse, &BlobRef),
) {
    for artifact in artifacts {
        match artifact {
            crate::model::MailArtifact::Report { blob, assets, .. } => {
                visit(BlobUse::Report, blob);
                for asset in assets {
                    visit(BlobUse::Report, &asset.blob);
                    if let Some(poster) = &asset.poster {
                        visit(BlobUse::Report, poster);
                    }
                }
            }
            crate::model::MailArtifact::Video { blob, poster, .. } => {
                visit(BlobUse::MailAttachment, blob);
                if let Some(poster) = poster {
                    visit(BlobUse::MailAttachment, poster);
                }
            }
            crate::model::MailArtifact::Annotations { doc: blob, .. } => {
                visit(BlobUse::Report, blob);
            }
            crate::model::MailArtifact::File { blob, .. }
            | crate::model::MailArtifact::Diff { blob, .. } => visit(BlobUse::MailAttachment, blob),
            crate::model::MailArtifact::Evidence {
                item: crate::model::event::PulseEvidence::Image { blob, .. },
            } => visit(BlobUse::MailAttachment, blob),
            crate::model::MailArtifact::Evidence { .. }
            | crate::model::MailArtifact::Decision { .. }
            | crate::model::MailArtifact::AnnotationReplies { .. }
            | crate::model::MailArtifact::ThreadRef { .. }
            | crate::model::MailArtifact::Handoff { .. } => {}
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BlobCategory {
    Delivery,
    Evidence,
    DecisionImage,
    Report,
    Icon,
    Unreferenced,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BlobStatus {
    Reclaimable,
    Superseded,
    Unreferenced,
    Kept,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BlobReason {
    ArchivedProjectDelivery,
    DeletedThread,
    SupersededDelivery,
    CurrentDelivery,
    SupersededRecently,
    Evidence,
    DecisionImage,
    Report,
    Icon,
    Unreferenced,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobFile {
    pub host: HostId,
    pub name: String,
    pub bytes: u64,
    pub local: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectFiles {
    pub event_bytes: u64,
    pub event_local_bytes: u64,
    pub blobs: Vec<BlobFile>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Tally {
    pub count: u32,
    pub bytes: u64,
    pub local_bytes: u64,
}

impl Tally {
    fn add(&mut self, bytes: u64, local_bytes: u64) {
        self.count += 1;
        self.bytes += bytes;
        self.local_bytes += local_bytes;
    }

    fn merge(&mut self, other: Self) {
        self.count += other.count;
        self.bytes += other.bytes;
        self.local_bytes += other.local_bytes;
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BlobReferrer {
    pub event: EventId,
    #[serde(rename = "use")]
    pub usage: BlobUse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BlobUsage {
    pub path: String,
    pub host: HostId,
    pub file: String,
    pub bytes: u64,
    pub local_bytes: u64,
    pub category: BlobCategory,
    pub status: BlobStatus,
    pub reason: BlobReason,
    pub referrers: Vec<BlobReferrer>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct UsageNumbers {
    pub total_bytes: u64,
    pub total_local_bytes: u64,
    pub event_bytes: u64,
    pub event_local_bytes: u64,
    pub attachments: Tally,
    pub categories: BTreeMap<BlobCategory, Tally>,
    pub reclaimable: Tally,
    pub superseded: Tally,
    pub unreferenced: Tally,
}

impl UsageNumbers {
    fn merge(&mut self, other: &Self) {
        self.total_bytes += other.total_bytes;
        self.total_local_bytes += other.total_local_bytes;
        self.event_bytes += other.event_bytes;
        self.event_local_bytes += other.event_local_bytes;
        self.attachments.merge(other.attachments);
        for (category, tally) in &other.categories {
            self.categories.entry(*category).or_default().merge(*tally);
        }
        self.reclaimable.merge(other.reclaimable);
        self.superseded.merge(other.superseded);
        self.unreferenced.merge(other.unreferenced);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectUsage {
    pub project: ProjectSlug,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub archived: bool,
    #[serde(flatten)]
    pub numbers: UsageNumbers,
    pub blobs: Vec<BlobUsage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StorageUsage {
    pub evaluated_at: UtcTime,
    pub superseded_after_days: u32,
    pub total: UsageNumbers,
    pub projects: Vec<ProjectUsage>,
}

struct Referenced {
    bytes: u64,
    referrers: Vec<(EventId, UtcTime, BlobUse)>,
}

pub fn storage_usage(
    events: &[Event],
    state: &State,
    files: &BTreeMap<ProjectSlug, ProjectFiles>,
    now: UtcTime,
    only: Option<&ProjectSlug>,
) -> StorageUsage {
    let wanted = |project: &ProjectSlug| only.is_none_or(|slug| slug == project);
    let mut referenced: BTreeMap<ProjectSlug, BTreeMap<(HostId, String), Referenced>> =
        BTreeMap::new();
    for event in events {
        if !wanted(&event.project) {
            continue;
        }
        let blobs = referenced.entry(event.project.clone()).or_default();
        let deleted = deleted_thread(event, state);
        visit_event_blobs(event, &mut |usage, blob| {
            let usage = if deleted && usage == BlobUse::MailAttachment {
                BlobUse::DeletedMail
            } else {
                usage
            };
            let key = (blob.host.clone(), blob_file_name(blob));
            let entry = blobs.entry(key).or_insert(Referenced {
                bytes: 0,
                referrers: Vec::new(),
            });
            entry.bytes = entry.bytes.max(blob.bytes);
            entry.referrers.push((event.id.clone(), event.ts, usage));
        });
    }

    let mut slugs: BTreeSet<&ProjectSlug> = state.projects.keys().collect();
    slugs.extend(referenced.keys());
    slugs.extend(files.keys());
    let empty_files = ProjectFiles::default();
    let empty_refs = BTreeMap::new();
    let mut projects: Vec<ProjectUsage> = slugs
        .into_iter()
        .filter(|slug| wanted(slug))
        .map(|slug| {
            project_usage(
                slug,
                state,
                referenced.get(slug).unwrap_or(&empty_refs),
                files.get(slug).unwrap_or(&empty_files),
                now,
            )
        })
        .collect();
    projects.sort_by(|a, b| {
        b.numbers
            .total_bytes
            .cmp(&a.numbers.total_bytes)
            .then_with(|| a.project.cmp(&b.project))
    });
    let mut total = UsageNumbers::default();
    for project in &projects {
        total.merge(&project.numbers);
    }
    StorageUsage {
        evaluated_at: now,
        superseded_after_days: u32::try_from(SUPERSEDED_AFTER_S / 86_400).unwrap_or(u32::MAX),
        total,
        projects,
    }
}

fn blob_file_name(blob: &BlobRef) -> String {
    format!("{}.{}", blob.sha256, blob.ext.as_str())
}

fn deleted_thread(event: &Event, state: &State) -> bool {
    let thread = match &event.payload {
        EventPayload::MailPosted(body) => body.thread_id.as_ref().unwrap_or(&event.id),
        EventPayload::MailEdited(body) => &body.thread_id,
        _ => return false,
    };
    state
        .projects
        .get(&event.project)
        .is_some_and(|project| project.mail_deleted.contains(thread))
}

fn project_usage(
    slug: &ProjectSlug,
    state: &State,
    referenced: &BTreeMap<(HostId, String), Referenced>,
    files: &ProjectFiles,
    now: UtcTime,
) -> ProjectUsage {
    let project = state.projects.get(slug);
    let archived = project.is_some_and(|project| project.summary.archived);
    let present: BTreeMap<(&HostId, &str), &BlobFile> = files
        .blobs
        .iter()
        .map(|file| ((&file.host, file.name.as_str()), file))
        .collect();
    let cutoff_ms = now.millis() - SUPERSEDED_AFTER_S * 1000;

    let mut blobs: Vec<BlobUsage> = Vec::new();
    for ((host, file), entry) in referenced {
        let category = entry
            .referrers
            .iter()
            .map(|(_, _, usage)| usage.category())
            .max()
            .unwrap_or(BlobCategory::Delivery);
        let only_deleted = entry
            .referrers
            .iter()
            .all(|(_, _, usage)| *usage == BlobUse::DeletedMail);
        let (status, reason) = match category {
            _ if only_deleted => (BlobStatus::Reclaimable, BlobReason::DeletedThread),
            BlobCategory::Delivery if archived => {
                (BlobStatus::Reclaimable, BlobReason::ArchivedProjectDelivery)
            }
            BlobCategory::Delivery => {
                let superseded = |id: &EventId| {
                    project
                        .and_then(|project| project.deliveries.get(id))
                        .is_some_and(|delivery| delivery.superseded_by.is_some())
                };
                if !entry.referrers.iter().all(|(id, _, _)| superseded(id)) {
                    (BlobStatus::Kept, BlobReason::CurrentDelivery)
                } else if entry
                    .referrers
                    .iter()
                    .all(|(_, ts, _)| ts.millis() < cutoff_ms)
                {
                    (BlobStatus::Superseded, BlobReason::SupersededDelivery)
                } else {
                    (BlobStatus::Kept, BlobReason::SupersededRecently)
                }
            }
            BlobCategory::Evidence => (BlobStatus::Kept, BlobReason::Evidence),
            BlobCategory::DecisionImage => (BlobStatus::Kept, BlobReason::DecisionImage),
            BlobCategory::Report => (BlobStatus::Kept, BlobReason::Report),
            BlobCategory::Icon => (BlobStatus::Kept, BlobReason::Icon),
            BlobCategory::Unreferenced => (BlobStatus::Unreferenced, BlobReason::Unreferenced),
        };
        let local_bytes = present
            .get(&(host, file.as_str()))
            .filter(|found| found.local)
            .map_or(0, |found| found.bytes);
        blobs.push(BlobUsage {
            path: blob_path(slug, host, file),
            host: host.clone(),
            file: file.clone(),
            bytes: entry.bytes,
            local_bytes,
            category,
            status,
            reason,
            referrers: entry
                .referrers
                .iter()
                .map(|(event, _, usage)| BlobReferrer {
                    event: event.clone(),
                    usage: *usage,
                })
                .collect(),
        });
    }
    let mut seen: BTreeSet<(&HostId, &str)> = BTreeSet::new();
    for file in &files.blobs {
        let key = (&file.host, file.name.as_str());
        if referenced.contains_key(&(file.host.clone(), file.name.clone())) || !seen.insert(key) {
            continue;
        }
        blobs.push(BlobUsage {
            path: blob_path(slug, &file.host, &file.name),
            host: file.host.clone(),
            file: file.name.clone(),
            bytes: file.bytes,
            local_bytes: if file.local { file.bytes } else { 0 },
            category: BlobCategory::Unreferenced,
            status: BlobStatus::Unreferenced,
            reason: BlobReason::Unreferenced,
            referrers: Vec::new(),
        });
    }
    blobs.sort_by(|a, b| {
        a.status
            .cmp(&b.status)
            .then_with(|| b.bytes.cmp(&a.bytes))
            .then_with(|| a.path.cmp(&b.path))
    });

    let mut numbers = UsageNumbers {
        event_bytes: files.event_bytes,
        event_local_bytes: files.event_local_bytes,
        ..UsageNumbers::default()
    };
    for blob in &blobs {
        numbers.attachments.add(blob.bytes, blob.local_bytes);
        numbers
            .categories
            .entry(blob.category)
            .or_default()
            .add(blob.bytes, blob.local_bytes);
        match blob.status {
            BlobStatus::Reclaimable => numbers.reclaimable.add(blob.bytes, blob.local_bytes),
            BlobStatus::Superseded => numbers.superseded.add(blob.bytes, blob.local_bytes),
            BlobStatus::Unreferenced => numbers.unreferenced.add(blob.bytes, blob.local_bytes),
            BlobStatus::Kept => {}
        }
    }
    numbers.total_bytes = numbers.event_bytes + numbers.attachments.bytes;
    numbers.total_local_bytes = numbers.event_local_bytes + numbers.attachments.local_bytes;
    ProjectUsage {
        project: slug.clone(),
        title: project.map(|project| project.summary.title.clone()),
        archived,
        numbers,
        blobs,
    }
}

fn blob_path(project: &ProjectSlug, host: &HostId, file: &str) -> String {
    format!("projects/{}/{host}/blobs/{file}", project.as_str())
}
