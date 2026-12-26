use crate::model::{
    Event, EventId, EventPayload, ProjectState, ResourceAction, ReviewStatus, UtcTime, WorkStatus,
};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DeliveryUsage {
    pub first_ms: u64,
    pub accepted_ms: Option<u64>,
    pub actual: BTreeMap<String, u64>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub units: BTreeMap<String, String>,
}

fn elapsed(start: UtcTime, end: UtcTime) -> Option<u64> {
    u64::try_from(end.millis() - start.millis()).ok()
}

pub fn build(project: &ProjectState, events: &[Event]) -> BTreeMap<EventId, DeliveryUsage> {
    let by_id: BTreeMap<_, _> = events
        .iter()
        .filter(|e| e.project == project.summary.slug)
        .map(|e| (&e.id, e))
        .collect();
    let mut first = BTreeMap::new();
    for d in project.deliveries.values() {
        let at = by_id.get(&d.id).map(|e| e.ts);
        let entry = first.entry(&d.attempt).or_insert(at);
        *entry = (*entry).min(at);
    }
    project.deliveries.values().filter_map(|d|{
        let start=by_id.get(&d.attempt)?;
        if !matches!(&start.payload,EventPayload::WorkProgress(b) if b.status==WorkStatus::Started) || start.refs.node.as_ref()!=Some(&d.node){return None;}
        let first_at=first[&d.attempt]?;
        let first_ms=elapsed(start.ts,first_at)?;
        let accepted_ms=d.review_event.as_ref().filter(|_|d.review==ReviewStatus::Accepted && !d.review_conflict)
            .and_then(|id|by_id.get(id)).filter(|e|e.ts>=first_at).and_then(|e|elapsed(start.ts,e.ts));
        let mut actual=BTreeMap::new();
        let mut units=BTreeMap::new();
        for (meter,row) in &project.resources {
            for (record,unit) in row.history.iter().zip(row.history_units()) {
                if !record.conflict && record.session.as_ref()==start.writer.session()
                    && let ResourceAction::Consume{scope:Some(scope),at,..}=&record.change.action
                    && scope.attempt==d.attempt && *at>=start.ts && *at<=by_id.get(&d.id)?.ts{
                    actual.insert(meter.clone(),scope.amount);
                    if unit==row.unit {units.remove(meter);} else {units.insert(meter.clone(),unit.to_owned());}
                }
            }
        }
        Some((d.id.clone(),DeliveryUsage{first_ms,accepted_ms,actual,units}))
    }).collect()
}

#[test]
fn overlap_does_not_add_agent_durations() {
    let start = UtcTime::parse("2026-12-20T10:00:00.000Z").unwrap();
    let minute = 60000;
    let parallel = start.add_millis(15 * minute);
    let earliest = start.min(parallel);
    assert_eq!(
        elapsed(earliest, start.add_millis(60 * minute)),
        Some(3600000)
    );
    assert_eq!(
        elapsed(earliest, start.add_millis(80 * minute)),
        Some(4800000)
    );
    assert_eq!(elapsed(parallel, start), None);
}
