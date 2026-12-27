use std::collections::{BTreeMap, BTreeSet};

use agendar_core::model::state::Lease;
use agendar_core::model::{
    DecisionOption, DecisionState, MsgArg, NeedsKind, NeedsYouItem, Progress, ProjectState, UtcTime,
};
use agendar_core::reduce::attention::notification_eligible;
use agendar_core::reduce::motion::is_moving;

use crate::preferences::{Lang, fill};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    Unknown,
    Available,
    Unavailable,
}

impl Availability {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Available => "available",
            Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoticeSpec {
    pub id: String,
    pub title: String,
    pub body: String,
    pub choices: Vec<String>,
    pub project: String,
    pub item_id: String,
    pub sound: bool,
}

pub trait NoticeSink: Send + Sync {
    fn show(&self, notice: &NoticeSpec) -> Result<(), String>;
    fn withdraw(&self, id: &str) -> Result<(), String>;
    fn capability(&self) -> Availability;
    fn reason(&self) -> Option<String>;
    fn start(&self) {}
    fn shutdown(&self) {}
    fn last_error(&self) -> Option<String> {
        None
    }
    fn refresh(&self) {}
}

pub use agendar_core::guard::{approve_eligible, choice_options, notice_eligible};

const _: () = assert!(agendar_core::guard::MAX_NOTICE_CHOICES == agendar_notify::MAX_CHOICES);

fn stalls_an_agent(need: &NeedsYouItem) -> bool {
    notification_eligible(need) && need.kind == NeedsKind::Decide
}

pub fn notice_for(
    id: String,
    project_title: &str,
    need: &NeedsYouItem,
    decision: Option<&DecisionState>,
    lang: Lang,
    sound: bool,
) -> NoticeSpec {
    NoticeSpec {
        id,
        title: title_for(project_title, need, lang),
        body: question_text(need, lang),
        choices: choice_options(need, decision)
            .into_iter()
            .map(|(_, label)| label)
            .collect(),
        project: need.project.as_str().to_owned(),
        item_id: need.id.clone(),
        sound,
    }
}

fn title_for(project_title: &str, need: &NeedsYouItem, lang: Lang) -> String {
    let template = match need.kind {
        NeedsKind::Rescue => lang.pick(
            "Rescue needed — {project}",
            "需要救援 — {project}",
            "需要救援 — {project}",
        ),
        _ => lang.pick(
            "{project} needs you",
            "{project} 需要你",
            "{project} 需要你",
        ),
    };
    fill(template, &[("project", project_title)])
}

fn question_text(need: &NeedsYouItem, lang: Lang) -> String {
    let Some(msg) = &need.question_msg else {
        return need.question.clone();
    };
    let text = |name: &str| match msg.args.get(name) {
        Some(MsgArg::Text(value)) => value.clone(),
        _ => String::new(),
    };
    let template = match msg.key.as_str() {
        "need.q.abandoned" => lang.pick(
            "{node}: abandoned · open to any agent",
            "{node}：已无人在做 · 任何 agent 都可接手",
            "{node}：已無人在做 · 任何 AI 代理都可接手",
        ),
        "need.q.conflict" => lang.pick(
            "Who should continue {node}?",
            "谁来继续 {node}？",
            "誰來繼續 {node}？",
        ),
        "need.q.cycle" => lang.pick(
            "Remove {from} → {to} to repair the plan?",
            "移除 {from} → {to} 来修复计划？",
            "移除 {from} → {to} 來修復計畫？",
        ),
        "need.q.review" => lang.pick(
            "Review {name}: does it do what you asked?",
            "审核 {name}：它做到你要求的了吗？",
            "審核 {name}：它做到你要求的了嗎？",
        ),
        "need.q.review_ready" => lang.pick("Review {name}", "审核 {name}", "審核 {name}"),
        _ => return need.question.clone(),
    };
    fill(
        template,
        &[
            ("node", &text("node")),
            ("from", &text("from")),
            ("to", &text("to")),
            ("name", &text("name")),
        ],
    )
}

pub fn recommended_option(decision: &DecisionState) -> Option<&DecisionOption> {
    decision
        .card
        .options
        .iter()
        .find(|option| option.id == decision.card.recommended.option)
}

pub const STOP_QUIET_MS: i64 = 180_000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProgressMark {
    finished_milestones: BTreeSet<String>,
    running: bool,
    run_open: bool,
    finished_at_run_start: BTreeSet<String>,
    run_steps: Vec<String>,
    idle_since: Option<UtcTime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressFacts {
    pub finished_milestones: BTreeSet<String>,
    pub running: bool,
    pub finished: BTreeMap<String, String>,
    pub active_steps: Vec<String>,
    pub latest_note: Option<String>,
    pub total: usize,
    pub waits_on_human: bool,
}

impl ProgressFacts {
    pub fn of(project: &ProjectState) -> Self {
        Self::of_with_note(project, None)
    }

    pub fn of_with_note(project: &ProjectState, latest_note: Option<String>) -> Self {
        let mut by_milestone: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        let mut finished = BTreeMap::new();
        let mut active_steps = Vec::new();
        let mut total = 0;
        let mut running = false;
        for feature in project.features.values() {
            if feature.progress == Progress::Dropped {
                continue;
            }
            let done = matches!(feature.progress, Progress::Done | Progress::Verified);
            let abandoned = feature.dormant
                || feature
                    .claim
                    .as_ref()
                    .is_some_and(|claim| claim.state == Lease::Free);
            if !done && abandoned {
                continue;
            }
            total += 1;
            if done {
                finished.insert(feature.node.as_str().to_owned(), feature.title.clone());
            }
            let moving = !feature.paused && is_moving(feature);
            running |= moving;
            if moving || (feature.progress == Progress::Doing && !feature.paused) {
                active_steps.push(feature.title.clone());
            }
            if let Some(milestone) = feature.milestone.as_deref() {
                let entry = by_milestone.entry(milestone).or_default();
                entry.0 += usize::from(done);
                entry.1 += 1;
            }
        }
        if project
            .observed_agents
            .iter()
            .any(|agent| agent.state == agendar_core::model::ObservedState::Working)
        {
            running = true;
        }
        Self {
            finished_milestones: by_milestone
                .into_iter()
                .filter(|(_, (done, all))| *all > 0 && done == all)
                .map(|(name, _)| name.to_owned())
                .collect(),
            running,
            finished,
            active_steps,
            latest_note: latest_note.filter(|s| !s.trim().is_empty()),
            total,
            waits_on_human: project.needs_you.iter().any(stalls_an_agent),
        }
    }
}

impl ProgressMark {
    pub fn seed(facts: &ProgressFacts) -> Self {
        Self {
            finished_milestones: facts.finished_milestones.clone(),
            running: facts.running,
            run_open: facts.running,
            finished_at_run_start: facts.finished.keys().cloned().collect(),
            run_steps: facts.active_steps.clone(),
            idle_since: None,
        }
    }
}

fn short_project_title(title: &str) -> String {
    let trimmed = title.trim();
    const MAX: usize = 24;
    if trimmed.chars().count() <= MAX {
        return trimmed.to_owned();
    }
    if let Some((head, _)) = trimmed.split_once(':').or_else(|| trimmed.split_once('：')) {
        let head = head.trim();
        if !head.is_empty() && head.chars().count() <= MAX {
            return head.to_owned();
        }
    }
    let cut: String = trimmed.chars().take(MAX - 1).collect();
    format!("{}…", cut.trim_end())
}

fn short_snippet(text: &str, max: usize) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    if line.chars().count() <= max {
        line.to_owned()
    } else {
        let cut: String = line.chars().take(max.saturating_sub(1)).collect();
        format!("{}…", cut.trim_end())
    }
}

pub fn progress_notice(
    project_title: &str,
    mark: &mut ProgressMark,
    facts: &ProgressFacts,
    now: UtcTime,
    lang: Lang,
) -> Option<(String, String)> {
    let milestones: Vec<String> = facts
        .finished_milestones
        .difference(&mark.finished_milestones)
        .cloned()
        .collect();
    mark.finished_milestones = facts.finished_milestones.clone();
    let mut stopped: Option<Vec<&str>> = None;
    let mut paused_steps: Vec<String> = Vec::new();
    if facts.running {
        if !mark.run_open {
            mark.run_open = true;
            mark.finished_at_run_start = facts.finished.keys().cloned().collect();
            mark.run_steps.clear();
        }
        if !facts.active_steps.is_empty() {
            mark.run_steps = facts.active_steps.clone();
        }
        mark.running = true;
        mark.idle_since = None;
    } else {
        if mark.running {
            mark.running = false;
            mark.idle_since = Some(now);
        }
        if mark.run_open
            && mark
                .idle_since
                .is_some_and(|since| now.millis() - since.millis() >= STOP_QUIET_MS)
        {
            mark.run_open = false;
            mark.idle_since = None;
            paused_steps = if !facts.active_steps.is_empty() {
                facts.active_steps.clone()
            } else {
                std::mem::take(&mut mark.run_steps)
            };
            if !facts.waits_on_human {
                stopped = Some(
                    facts
                        .finished
                        .iter()
                        .filter(|(node, _)| !mark.finished_at_run_start.contains(*node))
                        .map(|(_, title)| title.as_str())
                        .collect(),
                );
            }
        }
    }
    let left = facts.total.saturating_sub(facts.finished.len());
    let count = left.to_string();
    let remaining = match left {
        0 => lang.pick("all clear", "全部完成", "全部完成").to_owned(),
        1 => lang
            .pick("1 step left", "还剩 1 步", "還剩 1 步")
            .to_owned(),
        _ => fill(
            lang.pick("{n} steps left", "还剩 {n} 步", "還剩 {n} 步"),
            &[("n", &count)],
        ),
    };
    let project = short_project_title(project_title);
    match (milestones.as_slice(), stopped) {
        ([], None) => None,
        ([], Some(done)) if !done.is_empty() => {
            let done_count = done.len().to_string();
            let title = if done.len() == 1 {
                fill(
                    lang.pick(
                        "{project} · 1 step done",
                        "{project} · 完成 1 步",
                        "{project} · 完成 1 步",
                    ),
                    &[("project", &project)],
                )
            } else {
                fill(
                    lang.pick(
                        "{project} · {n} steps done",
                        "{project} · 完成 {n} 步",
                        "{project} · 完成 {n} 步",
                    ),
                    &[("project", &project), ("n", &done_count)],
                )
            };
            let body = fill(
                lang.pick(
                    "Done: {steps} · {remaining}",
                    "已完成：{steps} · {remaining}",
                    "已完成：{steps} · {remaining}",
                ),
                &[
                    ("steps", &name_steps(&done, lang)),
                    ("remaining", &remaining),
                ],
            );
            Some((title, body))
        }
        ([], Some(_)) => {
            let step_refs: Vec<&str> = paused_steps.iter().map(String::as_str).collect();
            let title = if step_refs.len() == 1 {
                let step = short_snippet(step_refs[0], 26);
                fill(
                    lang.pick(
                        "{project} · {step} paused",
                        "{project} · {step} 已暂停",
                        "{project} · {step} 已暫停",
                    ),
                    &[("project", &project), ("step", &step)],
                )
            } else {
                fill(
                    lang.pick(
                        "{project} · Work paused",
                        "{project} · 运行已暂停",
                        "{project} · 執行已暫停",
                    ),
                    &[("project", &project)],
                )
            };
            let body = if let Some(note) = facts.latest_note.as_deref() {
                let snippet = short_snippet(note, 72);
                fill(
                    lang.pick(
                        "Last: {note} · {remaining}",
                        "最新进展：{note} · {remaining}",
                        "最新進展：{note} · {remaining}",
                    ),
                    &[("note", &snippet), ("remaining", &remaining)],
                )
            } else if !step_refs.is_empty() {
                fill(
                    lang.pick(
                        "Paused on: {steps} · {remaining}",
                        "停在：{steps} · {remaining}",
                        "停在：{steps} · {remaining}",
                    ),
                    &[
                        ("steps", &name_steps(&step_refs, lang)),
                        ("remaining", &remaining),
                    ],
                )
            } else {
                fill(
                    lang.pick(
                        "No active steps · {remaining}",
                        "暂无进行中步骤 · {remaining}",
                        "暫無進行中步驟 · {remaining}",
                    ),
                    &[("remaining", &remaining)],
                )
            };
            Some((title, body))
        }
        (names, stopped) => {
            let finished = facts.finished.len().to_string();
            let total = facts.total.to_string();
            let mut body = fill(
                lang.pick(
                    "{finished}/{total} done · {remaining}",
                    "已完成 {finished}/{total} 步 · {remaining}",
                    "已完成 {finished}/{total} 步 · {remaining}",
                ),
                &[
                    ("finished", &finished),
                    ("total", &total),
                    ("remaining", &remaining),
                ],
            );
            if stopped.is_some() {
                body.push_str(lang.pick(" · run complete", " · 本轮结束", " · 本輪結束"));
            }
            let names = names.join(lang.pick(", ", "、", "、"));
            Some((
                fill(
                    lang.pick(
                        "{project} · {names} finished",
                        "{project} · {names} 已完成",
                        "{project} · {names} 已完成",
                    ),
                    &[("project", &project), ("names", &names)],
                ),
                body,
            ))
        }
    }
}

fn name_steps(titles: &[&str], lang: Lang) -> String {
    const MAX_TITLE: usize = 48;
    let short = |title: &str| -> String {
        if title.chars().count() <= MAX_TITLE {
            title.to_owned()
        } else {
            let cut: String = title.chars().take(MAX_TITLE - 1).collect();
            format!("{}…", cut.trim_end())
        }
    };
    let mut text = titles
        .iter()
        .take(2)
        .map(|title| short(title))
        .collect::<Vec<_>>()
        .join(lang.pick(", ", "、", "、"));
    if titles.len() > 2 {
        let more = (titles.len() - 2).to_string();
        text.push_str(&fill(
            lang.pick(" +{n} more", "，另有 {n} 项", "，另有 {n} 項"),
            &[("n", &more)],
        ));
    }
    text
}

#[cfg(test)]
mod progress_tests {
    use super::*;

    fn at(minute: i64) -> UtcTime {
        UtcTime::parse("2026-11-06T10:00:00.000Z")
            .expect("time")
            .add_millis(minute * 60_000)
    }

    fn facts(running: bool, finished: usize, milestones: &[&str]) -> ProgressFacts {
        ProgressFacts {
            finished_milestones: milestones.iter().map(|name| (*name).to_owned()).collect(),
            running,
            finished: (0..finished)
                .map(|i| (format!("s{i:02}"), format!("Step {i}")))
                .collect(),
            active_steps: Vec::new(),
            latest_note: None,
            total: 10,
            waits_on_human: false,
        }
    }

    #[test]
    fn a_short_gap_between_steps_stays_silent_and_a_real_stop_names_what_finished() {
        let mut mark = ProgressMark::seed(&facts(true, 2, &[]));
        assert_eq!(
            progress_notice("P", &mut mark, &facts(false, 3, &[]), at(0), Lang::En),
            None
        );
        assert_eq!(
            progress_notice("P", &mut mark, &facts(false, 3, &[]), at(2), Lang::En),
            None
        );
        assert_eq!(
            progress_notice("P", &mut mark, &facts(true, 3, &[]), at(2), Lang::En),
            None
        );
        assert_eq!(
            progress_notice("P", &mut mark, &facts(false, 5, &[]), at(10), Lang::En),
            None
        );
        let stop = progress_notice("P", &mut mark, &facts(false, 5, &[]), at(13), Lang::En);
        assert_eq!(
            stop,
            Some((
                "P · 3 steps done".to_owned(),
                "Done: Step 2, Step 3 +1 more · 5 steps left".to_owned()
            ))
        );
        assert_eq!(
            progress_notice("P", &mut mark, &facts(false, 5, &[]), at(30), Lang::En),
            None,
            "once per stop"
        );
        assert_eq!(
            progress_notice("P", &mut mark, &facts(true, 5, &[]), at(40), Lang::En),
            None
        );
        assert_eq!(
            progress_notice("P", &mut mark, &facts(false, 6, &[]), at(41), Lang::En),
            None
        );
        let stop = progress_notice("P", &mut mark, &facts(false, 6, &[]), at(45), Lang::En);
        assert_eq!(
            stop,
            Some((
                "P · 1 step done".to_owned(),
                "Done: Step 5 · 4 steps left".to_owned()
            ))
        );
        let mut running_with_step = facts(true, 6, &[]);
        running_with_step.active_steps = vec!["Archiving".to_owned()];
        assert_eq!(
            progress_notice(
                "PageTurn: page feedback + live documents",
                &mut mark,
                &running_with_step,
                at(50),
                Lang::En
            ),
            None
        );
        let mut paused_with_note = facts(false, 6, &[]);
        paused_with_note.latest_note = Some("Sync fix deployed".to_owned());
        assert_eq!(
            progress_notice(
                "PageTurn: page feedback + live documents",
                &mut mark,
                &paused_with_note,
                at(51),
                Lang::En
            ),
            None
        );
        let idle = progress_notice(
            "PageTurn: page feedback + live documents",
            &mut mark,
            &paused_with_note,
            at(55),
            Lang::En,
        );
        assert_eq!(
            idle,
            Some((
                "PageTurn · Archiving paused".to_owned(),
                "Last: Sync fix deployed · 4 steps left".to_owned()
            ))
        );
    }

    #[test]
    fn a_milestone_announces_once_and_folds_in_a_stop() {
        let mut mark = ProgressMark::seed(&facts(true, 2, &["MVP"]));
        assert_eq!(
            progress_notice("P", &mut mark, &facts(true, 2, &["MVP"]), at(1), Lang::En),
            None,
            "already finished when first seen"
        );
        let done = progress_notice(
            "P",
            &mut mark,
            &facts(true, 6, &["MVP", "Beta"]),
            at(2),
            Lang::En,
        );
        assert_eq!(
            done,
            Some((
                "P · Beta finished".to_owned(),
                "6/10 done · 4 steps left".to_owned()
            ))
        );
        assert_eq!(
            progress_notice(
                "P",
                &mut mark,
                &facts(false, 6, &["MVP", "Beta"]),
                at(3),
                Lang::En
            ),
            None
        );
        let both = progress_notice(
            "P",
            &mut mark,
            &facts(false, 10, &["MVP", "Beta", "GA"]),
            at(7),
            Lang::En,
        );
        assert_eq!(
            both,
            Some((
                "P · GA finished".to_owned(),
                "10/10 done · all clear · run complete".to_owned()
            ))
        );
    }

    #[test]
    fn progress_notices_follow_the_language() {
        let mut mark = ProgressMark::seed(&facts(true, 2, &[]));
        let done = progress_notice(
            "P",
            &mut mark,
            &facts(true, 6, &["MVP"]),
            at(2),
            Lang::ZhHans,
        );
        assert_eq!(
            done,
            Some((
                "P · MVP 已完成".to_owned(),
                "已完成 6/10 步 · 还剩 4 步".to_owned()
            ))
        );
        assert_eq!(
            name_steps(&["A", "B", "C"], Lang::ZhHant),
            "A、B，另有 1 項"
        );
    }

    #[test]
    fn a_stop_while_an_agent_waits_on_you_is_left_to_the_decision_notice() {
        let mut mark = ProgressMark::seed(&facts(true, 1, &[]));
        let waiting = ProgressFacts {
            waits_on_human: true,
            ..facts(false, 1, &[])
        };
        assert_eq!(
            progress_notice("P", &mut mark, &waiting, at(0), Lang::En),
            None
        );
        assert_eq!(
            progress_notice("P", &mut mark, &waiting, at(5), Lang::En),
            None
        );
        assert_eq!(
            progress_notice("P", &mut mark, &facts(false, 1, &[]), at(9), Lang::En),
            None
        );
    }

    fn reduced(steps: &[(&str, i64, i64)], now: i64) -> ProjectState {
        use agendar_core::model::{SourcePath, parse_event};
        let mut events = Vec::new();
        let mut push = |id: usize,
                        writer: &str,
                        minute: i64,
                        kind: &str,
                        refs: serde_json::Value,
                        body: serde_json::Value| {
            let value = serde_json::json!({
                "v": 1, "id": format!("{:026}", 1000 + id), "seq": id + 1, "writer": writer,
                "ts": at(minute), "project": "p", "refs": refs, "kind": kind, "body": body,
            });
            let source = SourcePath::from_relative_path(&format!("projects/p/{writer}.jsonl"))
                .expect("path");
            let line = format!("{value}\n");
            events.push(parse_event(line.as_bytes(), &source).expect("event"));
        };
        let operator = "h-00000000000000000000000001/operator";
        push(
            0,
            operator,
            0,
            "project.declared",
            serde_json::json!({}),
            serde_json::json!({"title": "P", "brief": "b", "goal": "g"}),
        );
        for (index, (node, start, max_s)) in steps.iter().enumerate() {
            push(
                1 + 2 * index,
                operator,
                0,
                "plan.feature",
                serde_json::json!({"node": node}),
                serde_json::json!({"title": node, "slice": "s", "demo_kind": "cli_transcript"}),
            );
            let session = format!("{:026}", 101 + index);
            let writer = format!("h-00000000000000000000000001/s-{session}");
            push(
                2 + 2 * index,
                &writer,
                *start,
                "work.progress",
                serde_json::json!({"node": node}),
                serde_json::json!({"agent": {"session": session, "harness": "generic"},
                    "status": "started", "eta": {"min_s": 600, "max_s": max_s}, "evidence": []}),
            );
        }
        let state = agendar_core::reduce::reduce(
            &events,
            &agendar_core::reduce::ReduceContext { as_of: at(now) },
        );
        state.projects.values().next().expect("project").clone()
    }

    #[test]
    fn a_quiet_agent_inside_its_eta_is_running_and_abandoned_steps_are_not_left() {
        let project = reduced(&[("a", 0, 7_200), ("z", -2 * 24 * 60, 600)], 60);
        let a = &project.features[&agendar_core::model::NodePath::parse("a").expect("node")];
        assert_eq!(a.liveness, agendar_core::model::state::Liveness::Quiet);
        let facts = ProgressFacts::of(&project);
        assert!(facts.running, "quiet inside its ETA is still running");
        assert_eq!(facts.total, 1, "the abandoned step is not left to do");
        let mut mark = ProgressMark::seed(&facts);
        for minute in [61, 70, 90, 119] {
            let facts = ProgressFacts::of(&reduced(
                &[("a", 0, 7_200), ("z", -2 * 24 * 60, 600)],
                minute,
            ));
            assert!(facts.running, "minute {minute}");
            assert_eq!(
                progress_notice("P", &mut mark, &facts, at(minute), Lang::En),
                None
            );
        }
        let facts = ProgressFacts::of(&reduced(&[("a", 0, 7_200)], 130));
        assert!(!facts.running);
    }

    #[test]
    fn long_step_titles_are_shortened() {
        let long = "A".repeat(60);
        assert_eq!(name_steps(&[long.as_str()], Lang::En).chars().count(), 48);
        assert!(name_steps(&[long.as_str()], Lang::En).ends_with('…'));
    }
}
