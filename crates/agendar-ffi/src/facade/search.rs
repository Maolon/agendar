#![forbid(unsafe_code)]

use agendar_core::model::{MailThreadStatus, ProjectState};
use agendar_core::reduce::attention::is_active_need;

use super::activity::review_state;
use super::detail::thread_title;
use super::read::step_row;
use super::shared::harness_name;
use super::{FfiError, SearchHit, SearchKind, Session};

const EXCERPT_SIDE: usize = 40;
const HITS_MAX: usize = 100;

struct Query {
    words: Vec<String>,
}

impl Query {
    fn rank(&self, title: &str, other: &str) -> Option<u8> {
        let title = title.to_lowercase();
        if self.words.iter().all(|word| title.contains(word)) {
            return Some(u8::from(!title.starts_with(&self.words[0])));
        }
        let other = other.to_lowercase();
        self.words
            .iter()
            .all(|word| title.contains(word) || other.contains(word))
            .then_some(2)
    }

    fn excerpt(&self, text: &str) -> Option<String> {
        let line: Vec<char> = text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .collect();
        let lower: Vec<char> = line
            .iter()
            .map(|c| c.to_lowercase().next().unwrap_or(*c))
            .collect();
        let at = self
            .words
            .iter()
            .filter_map(|word| {
                let word: Vec<char> = word.chars().collect();
                lower.windows(word.len()).position(|run| run == word)
            })
            .min()?;
        let from = at.saturating_sub(EXCERPT_SIDE);
        let to = (at + EXCERPT_SIDE * 2).min(line.len());
        let mut out: String = line[from..to].iter().collect();
        if from > 0 {
            out.insert(0, '…');
        }
        if to < line.len() {
            out.push('…');
        }
        Some(out)
    }
}

impl Session {
    pub fn search(&self, query: String, limit: u32) -> Result<Vec<SearchHit>, FfiError> {
        let query = Query {
            words: query.split_whitespace().map(str::to_lowercase).collect(),
        };
        if query.words.is_empty() {
            return Ok(Vec::new());
        }
        let fresh = self.cached()?;
        let mut hits: Vec<(u8, SearchHit)> = Vec::new();
        for project in fresh
            .state
            .projects
            .values()
            .filter(|project| !project.summary.archived)
        {
            collect(&query, project, &mut hits);
        }
        hits.sort_by(|(left_rank, left), (right_rank, right)| {
            (left_rank, !left.open, left.kind, &right.at, &left.id).cmp(&(
                right_rank,
                !right.open,
                right.kind,
                &left.at,
                &right.id,
            ))
        });
        let limit = usize::try_from(limit).unwrap_or(HITS_MAX).min(HITS_MAX);
        Ok(hits.into_iter().take(limit).map(|(_, hit)| hit).collect())
    }
}

fn collect(query: &Query, project: &ProjectState, hits: &mut Vec<(u8, SearchHit)>) {
    let summary = &project.summary;
    let blank = |kind, id: &str, title: &str| SearchHit {
        kind,
        id: id.to_owned(),
        project: summary.slug.as_str().to_owned(),
        project_title: summary.title.clone(),
        title: title.to_owned(),
        excerpt: None,
        node: None,
        at: None,
        open: true,
        step: None,
        review: None,
    };
    let mut push = |mut hit: SearchHit, other: &str| {
        if let Some(rank) = query.rank(&hit.title, other) {
            if rank == 2 {
                hit.excerpt = query.excerpt(other);
            }
            hits.push((rank, hit));
        }
    };

    push(
        SearchHit {
            at: summary.last_event.as_ref().map(ToString::to_string),
            ..blank(SearchKind::Project, summary.slug.as_str(), &summary.title)
        },
        &format!("{} {} {}", summary.goal, summary.brief, summary.slug),
    );
    for need in project.needs_you.iter().filter(|need| is_active_need(need)) {
        push(
            SearchHit {
                node: need.node.as_ref().map(ToString::to_string),
                at: Some(need.since.to_string()),
                ..blank(SearchKind::Need, &need.id, &need.question)
            },
            &need.reason,
        );
    }
    for feature in project.features.values() {
        push(
            SearchHit {
                node: Some(feature.node.to_string()),
                open: !feature.progress.is_terminal(),
                step: Some(step_row(feature)),
                ..blank(SearchKind::Step, feature.node.as_str(), &feature.title)
            },
            &format!(
                "{} {} {}",
                feature.node,
                feature.milestone.as_deref().unwrap_or_default(),
                feature.watch_for.as_deref().unwrap_or_default()
            ),
        );
    }
    for thread in project.mail.values() {
        let bodies: Vec<&str> = thread
            .messages
            .iter()
            .map(|message| message.body.as_str())
            .collect();
        push(
            SearchHit {
                node: thread.node.as_ref().map(ToString::to_string),
                at: Some(thread.updated_at.to_string()),
                open: thread.status == MailThreadStatus::Open && !thread.archived,
                ..blank(
                    SearchKind::Thread,
                    thread.id.as_str(),
                    &thread_title(thread),
                )
            },
            &bodies.join(" "),
        );
    }
    for decision in project.decisions.values() {
        if project
            .needs_you
            .iter()
            .any(|need| is_active_need(need) && need.source == decision.id)
        {
            continue;
        }
        let receipt = decision
            .effective_receipt
            .as_ref()
            .and_then(|id| project.receipts.get(id));
        push(
            SearchHit {
                node: Some(decision.node.to_string()),
                at: receipt.map(|receipt| receipt.created_at.to_string()),
                open: false,
                ..blank(
                    SearchKind::Decision,
                    decision.id.as_str(),
                    &decision.card.question,
                )
            },
            &receipt.map_or_else(String::new, |receipt| {
                format!(
                    "{} {}",
                    receipt.chose.label,
                    receipt.own_answer.as_deref().unwrap_or_default()
                )
            }),
        );
    }
    for report in &project.reports {
        push(
            SearchHit {
                node: report.node.as_ref().map(ToString::to_string),
                at: Some(report.ts.to_string()),
                ..blank(SearchKind::Report, report.id.as_str(), &report.title)
            },
            &report.summary,
        );
    }
    for delivery in project
        .deliveries
        .values()
        .filter(|delivery| delivery.superseded_by.is_none())
    {
        push(
            SearchHit {
                node: Some(delivery.node.to_string()),
                open: delivery.review == agendar_core::model::ReviewStatus::Pending,
                review: Some(review_state(delivery.review)),
                ..blank(SearchKind::Delivery, delivery.id.as_str(), &delivery.name)
            },
            delivery.node.as_str(),
        );
    }
    for session in project.sessions.values() {
        push(
            SearchHit {
                node: session.current_node.as_ref().map(ToString::to_string),
                at: Some(session.last_event_ts.to_string()),
                open: session.liveness == agendar_core::model::Liveness::Live,
                ..blank(
                    SearchKind::Agent,
                    session.id.as_str(),
                    agendar_core::reduce::activity::harness_label(session.harness),
                )
            },
            &format!(
                "{} {}",
                harness_name(session.harness),
                session.model.as_deref().unwrap_or_default()
            ),
        );
    }
}
