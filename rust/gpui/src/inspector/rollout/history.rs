//! What KubeCove saw change during one investigation. It lives in memory only
//! and compares the reads the rollout card already makes. The web client keeps
//! the same rules in `rollout-diagnosis/history.ts`.

use chrono::{DateTime, TimeDelta, Utc};
use kubecove_lib::models::{
    ResourceSummary, RolloutDiagnosis, RolloutFact, RolloutFactField, RolloutGapStatus,
    RolloutObjectRef, RolloutObserved, RolloutState,
};
use std::collections::{BTreeMap, HashMap, VecDeque};

#[cfg(test)]
mod tests;

const MAX_ENTRIES: usize = 60;
/// More than one read lists: a Deployment, its ReplicaSet and 20 Pods.
const MAX_OBJECTS: usize = 30;
/// Reads run every 15 s. Two missed ones in a row are a gap.
const MAX_SILENCE: TimeDelta = TimeDelta::seconds(40);
const WATCH_SOURCE: &str = "watch";

type Time = DateTime<Utc>;

/// The resolved context and the UID, so a recreated object never shares a key.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct ObjectKey {
    cluster: String,
    uid: String,
}

impl From<&RolloutObjectRef> for ObjectKey {
    fn from(object: &RolloutObjectRef) -> Self {
        Self {
            cluster: object.cluster.clone(),
            uid: object.uid.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum EntryKind {
    First {
        created_at: Option<String>,
    },
    Change {
        field: RolloutFactField,
        from: Option<String>,
        to: Option<String>,
        /// Set when Kubernetes says when the new value came about.
        recorded_at: Option<String>,
        /// When the object was last seen before a gap. The change happened at some point after it.
        unwatched_since: Option<Time>,
    },
    Gap {
        reason: String,
        from: Time,
        to: Option<Time>,
    },
    Source {
        message: String,
    },
}

#[derive(Clone)]
pub(super) struct Entry {
    pub(super) id: u64,
    pub(super) at: Time,
    /// Absent for gaps and sources, which concern every object.
    object: Option<ObjectKey>,
    pub(super) kind: EntryKind,
}

pub(super) struct Group {
    pub(super) object: RolloutObjectRef,
    /// False once the latest read no longer lists the object.
    pub(super) current: bool,
    pub(super) entries: Vec<Entry>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Dropped {
    pub(super) entries: usize,
    pub(super) objects: usize,
    pub(super) through: Time,
}

pub(super) struct HistoryView {
    pub(super) total: usize,
    pub(super) latest: Option<(Option<RolloutObjectRef>, Entry)>,
    /// One group per context and UID, the most recently changed first.
    pub(super) groups: Vec<Group>,
    pub(super) watching: Vec<Entry>,
    pub(super) dropped: Option<Dropped>,
}

struct Tracked {
    object: RolloutObjectRef,
    facts: Vec<RolloutFact>,
    seen_at: Time,
    ticket: u64,
}

struct LastRead {
    ticket: u64,
    at: Time,
    /// Whether the next read waits for its watch instead of a timer.
    quiet: bool,
}

struct OpenGap {
    id: u64,
    /// Only a read that started after this proves that the gap is over.
    resume: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::inspector) enum WatchState {
    /// Not connected yet, or the page holds no watch of the object.
    #[default]
    Opening,
    Connected,
    Lost,
    Unavailable(String),
}

struct WatchEvent {
    state: WatchState,
    at: Time,
    /// The newest read that had started by then.
    ticket: u64,
}

struct PendingWatch {
    resource: ResourceSummary,
    events: Vec<WatchEvent>,
}

pub(super) fn same_resource(left: &ResourceSummary, right: &ResourceSummary) -> bool {
    left.cluster == right.cluster
        && left.kind == right.kind
        && left.namespace == right.namespace
        && left.name == right.name
        && left.uid == right.uid
}

/// Whether the read tried `kind` again. One that stops earlier says nothing
/// about it: no replica counts means that the Deployment was not reached, and
/// Pods are listed only for a known new `ReplicaSet`.
fn was_read(kind: &str, diagnosis: &RolloutDiagnosis) -> bool {
    if kind == "Deployment" {
        // Also a finished rollout, which reads nothing else, lists the Deployment it read.
        let mut observed = diagnosis.observed.iter();
        return observed.any(|item| item.object.kind == kind);
    }
    if matches!(
        diagnosis.state,
        RolloutState::Healthy | RolloutState::NotApplicable
    ) {
        return false;
    }
    match kind {
        "Event" => true,
        "Pod" => diagnosis.new_revision.is_some(),
        _ => diagnosis.replicas.is_some(),
    }
}

#[derive(Default)]
pub(in crate::inspector) struct ObservedHistory {
    scope: String,
    tickets: u64,
    /// Reads that started before this belong to a scope that is gone.
    scope_ticket: u64,
    objects: HashMap<ObjectKey, Tracked>,
    entries: VecDeque<Entry>,
    next_id: u64,
    dropped: Option<Dropped>,
    last: Option<LastRead>,
    gap: Option<OpenGap>,
    link: WatchState,
    /// The watch of a resource that no read has placed in this investigation yet, or in another one.
    pending: Option<PendingWatch>,
    sources: BTreeMap<String, String>,
}

impl ObservedHistory {
    /// Clears everything when the workspace reads from somewhere else.
    pub(in crate::inspector) fn set_scope(&mut self, scope: String) {
        if scope != self.scope {
            self.scope = scope;
            self.forget();
        }
    }

    /// Clears everything, and refuses the replies of reads that already started.
    pub(in crate::inspector) fn forget(&mut self) {
        self.scope_ticket = self.tickets;
        self.pending = None;
        self.link = WatchState::Opening;
        self.clear();
    }

    /// Orders reads by when they started. Taken before a read is sent.
    pub(super) fn begin(&mut self) -> u64 {
        self.tickets += 1;
        self.tickets
    }

    /// A view starts reading. Whatever happened since the last read was not watched.
    pub(super) fn open(&mut self) {
        if let Some(last) = &mut self.last {
            last.quiet = false;
        }
    }

    /// The state of the resource watch the page already holds.
    pub(super) fn watch(&mut self, resource: &ResourceSummary, state: WatchState, now: Time) {
        let event = WatchEvent {
            state,
            at: now,
            ticket: self.tickets,
        };
        let held = self.pending.take();
        if self.covers(resource) {
            // No read may follow: a Pod without a rollout is only read when its watch reports a change.
            self.follow(event);
            return;
        }
        let mut pending = held
            .filter(|held| same_resource(&held.resource, resource))
            .unwrap_or_else(|| PendingWatch {
                resource: resource.clone(),
                events: Vec::new(),
            });
        // The first and the last of each state tell what was missed, however often the watch reconnects.
        let same = |held: &WatchEvent| {
            std::mem::discriminant(&held.state) == std::mem::discriminant(&event.state)
        };
        let mut first = true;
        pending
            .events
            .retain(|held| !same(held) || std::mem::take(&mut first));
        pending.events.push(event);
        self.pending = Some(pending);
    }

    /// A read of `resource` failed, so what it would have shown is unknown.
    pub(super) fn failed(&mut self, resource: &ResourceSummary, message: &str, now: Time) {
        let Some(from) = self.last.as_ref().map(|last| last.at) else {
            return;
        };
        if self.covers(resource) {
            let reason = format!("Rollout evidence could not be read: {message}");
            self.interrupt(reason, from, now, self.tickets);
        }
    }

    /// Whether the read added an entry, so what else shows these objects can be older than it.
    pub(super) fn observe(&mut self, ticket: u64, diagnosis: &RolloutDiagnosis, now: Time) -> bool {
        let newest = self.last.as_ref().map_or(0, |last| last.ticket);
        if ticket <= self.scope_ticket || ticket <= newest || diagnosis.observed.is_empty() {
            return false;
        }
        let pending = self.pending.take();
        let mut events = pending.map(|held| held.events).unwrap_or_default();
        if diagnosis
            .observed
            .iter()
            .any(|item| self.objects.contains_key(&ObjectKey::from(&item.object)))
        {
            for event in events {
                self.follow(event);
            }
        } else {
            // Nothing in common with the last objects is another investigation.
            self.clear();
            if let Some(event) = events.pop() {
                self.link = event.state;
            }
        }
        let first_id = self.next_id;
        let last = self.last.as_ref().map(|last| (last.at, last.quiet));
        if self.link == WatchState::Lost {
            // Also for the first read: nothing watches what happens after it.
            let from = last.map_or(now, |(at, _)| at);
            self.interrupt("Live updates were lost.".into(), from, now, self.tickets);
        } else if let Some((at, quiet)) = last
            && !quiet
            && now - at > MAX_SILENCE
        {
            // This read already ends the silence.
            let reason = "KubeCove was not reading these objects.";
            self.interrupt(reason.into(), at, now, 0);
        }
        self.compare_sources(diagnosis, now);
        for item in &diagnosis.observed {
            self.compare(item, ticket, now);
        }
        if self.link != WatchState::Lost
            && let Some(gap) = self.gap.take_if(|gap| ticket > gap.resume)
            && let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == gap.id)
            && let EntryKind::Gap { to, .. } = &mut entry.kind
        {
            *to = Some(now);
        }
        self.last = Some(LastRead {
            ticket,
            at: now,
            quiet: diagnosis.state == RolloutState::NotApplicable,
        });
        self.evict_objects(ticket);
        self.next_id != first_id
    }

    /// The history that `resource` belongs to, or `None` when there is nothing to show.
    pub(super) fn view(&self, resource: &ResourceSummary) -> Option<HistoryView> {
        if !self.covers(resource) || (self.entries.is_empty() && self.dropped.is_none()) {
            return None;
        }
        let last = self.last.as_ref().map(|last| last.ticket);
        let mut order: HashMap<&ObjectKey, usize> = HashMap::new();
        let mut groups: Vec<Group> = Vec::new();
        let mut watching = Vec::new();
        for entry in self.entries.iter().rev() {
            let Some(key) = &entry.object else {
                watching.push(entry.clone());
                continue;
            };
            let Some(tracked) = self.objects.get(key) else {
                continue;
            };
            let index = *order.entry(key).or_insert_with(|| {
                groups.push(Group {
                    object: tracked.object.clone(),
                    current: Some(tracked.ticket) == last,
                    entries: Vec::new(),
                });
                groups.len() - 1
            });
            groups[index].entries.push(entry.clone());
        }
        let latest = self
            .entries
            .iter()
            .rev()
            .find(|entry| !matches!(entry.kind, EntryKind::Source { .. }))
            .map(|entry| {
                let tracked = entry.object.as_ref().and_then(|key| self.objects.get(key));
                (tracked.map(|item| item.object.clone()), entry.clone())
            });
        Some(HistoryView {
            total: self.entries.len(),
            latest,
            groups,
            watching,
            dropped: self.dropped,
        })
    }

    fn clear(&mut self) {
        self.objects.clear();
        self.sources.clear();
        self.entries.clear();
        self.dropped = None;
        self.last = None;
        self.gap = None;
    }

    /// Applies what the watch of an object in this investigation reported.
    fn follow(&mut self, WatchEvent { state, at, ticket }: WatchEvent) {
        let was_lost = self.link == WatchState::Lost;
        self.link = state;
        if self.link == WatchState::Lost {
            self.interrupt("Live updates were lost.".into(), at, at, ticket);
        } else if was_lost && let Some(gap) = &mut self.gap {
            gap.resume = ticket;
        }
        self.compare_watch(at);
    }

    fn covers(&self, resource: &ResourceSummary) -> bool {
        match resource.uid.as_ref().filter(|uid| !uid.is_empty()) {
            Some(uid) => self.objects.contains_key(&ObjectKey {
                cluster: resource.cluster.clone(),
                uid: uid.clone(),
            }),
            None => self.objects.values().any(|Tracked { object, .. }| {
                object.cluster == resource.cluster
                    && object.kind == resource.kind
                    && Some(&object.namespace) == resource.namespace.as_ref()
                    && object.name == resource.name
            }),
        }
    }

    fn interrupt(&mut self, reason: String, from: Time, now: Time, resume: u64) {
        if self.gap.is_some() {
            return;
        }
        let gap = EntryKind::Gap {
            reason,
            from,
            to: None,
        };
        let id = self.push(None, gap, now);
        self.gap = Some(OpenGap { id, resume });
    }

    fn compare(&mut self, item: &RolloutObserved, ticket: u64, now: Time) {
        let key = ObjectKey::from(&item.object);
        let last = self.last.as_ref().map(|last| last.ticket);
        let before = self.objects.insert(
            key.clone(),
            Tracked {
                object: item.object.clone(),
                facts: item.facts.clone(),
                seen_at: now,
                ticket,
            },
        );
        let Some(before) = before else {
            if last.is_some() {
                let created_at = item.created_at.clone();
                self.push(Some(key), EntryKind::First { created_at }, now);
            }
            return;
        };
        // An object the last read did not list was not watched either.
        let watched = self.gap.is_none() && Some(before.ticket) == last;
        let mut fields: Vec<_> = before.facts.iter().map(|fact| fact.field).collect();
        for fact in &item.facts {
            if !fields.contains(&fact.field) {
                fields.push(fact.field);
            }
        }
        for field in fields {
            let of = |facts: &[RolloutFact]| facts.iter().find(|fact| fact.field == field).cloned();
            let (old, new) = (of(&before.facts), of(&item.facts));
            let (from, old_recorded) = old.map_or((None, None), |f| (Some(f.value), f.recorded_at));
            let (to, recorded) = new.map_or((None, None), |f| (Some(f.value), f.recorded_at));
            if from == to {
                continue;
            }
            let change = EntryKind::Change {
                field,
                from,
                to,
                // The time of an earlier change does not describe this one.
                recorded_at: recorded.filter(|time| Some(time) != old_recorded.as_ref()),
                unwatched_since: (!watched).then_some(before.seen_at),
            };
            self.push(Some(key.clone()), change, now);
        }
    }

    fn compare_sources(&mut self, diagnosis: &RolloutDiagnosis, now: Time) {
        let mut sources = self.sources.clone();
        sources.retain(|key, _| key == WATCH_SOURCE || !was_read(key, diagnosis));
        let unread = diagnosis.gaps.iter().filter(|gap| {
            matches!(
                gap.status,
                RolloutGapStatus::Denied | RolloutGapStatus::Failed
            )
        });
        sources.extend(unread.map(|gap| (gap.kind.clone(), gap.message.clone())));
        let before = std::mem::replace(&mut self.sources, sources.clone());
        for (key, message) in &sources {
            if !before.contains_key(key) {
                let message = message.clone();
                self.push(None, EntryKind::Source { message }, now);
            }
        }
        for key in before.keys().filter(|key| !sources.contains_key(*key)) {
            let message = format!("{key} evidence can be read again.");
            self.push(None, EntryKind::Source { message }, now);
        }
        self.compare_watch(now);
    }

    /// Records once that live updates became unavailable, and once that they are back.
    fn compare_watch(&mut self, now: Time) {
        let known = self.sources.contains_key(WATCH_SOURCE);
        let message = match &self.link {
            WatchState::Unavailable(message) if !known => {
                let message = format!("Live updates are unavailable: {message}");
                self.sources.insert(WATCH_SOURCE.into(), message.clone());
                message
            }
            // Only a connected watch proves that live updates are back.
            WatchState::Connected if known => {
                self.sources.remove(WATCH_SOURCE);
                "Live updates are available again.".to_owned()
            }
            _ => return,
        };
        self.push(None, EntryKind::Source { message }, now);
    }

    fn push(&mut self, object: Option<ObjectKey>, kind: EntryKind, at: Time) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.entries.push_back(Entry {
            id,
            at,
            object,
            kind,
        });
        if self.entries.len() > MAX_ENTRIES {
            // A gap that is still open stays, so that a later read can close it.
            let open = self.gap.as_ref().map(|gap| gap.id);
            let oldest = self
                .entries
                .iter()
                .position(|entry| Some(entry.id) != open)
                .and_then(|index| self.entries.remove(index));
            if let Some(old) = oldest {
                self.drop_history(1, 0, old.at);
            }
        }
        id
    }

    fn evict_objects(&mut self, ticket: u64) {
        while self.objects.len() > MAX_OBJECTS {
            let oldest = self
                .objects
                .iter()
                .filter(|(_, item)| item.ticket != ticket)
                .min_by_key(|(_, item)| item.ticket)
                .map(|(key, item)| (key.clone(), item.seen_at));
            let Some((key, seen_at)) = oldest else {
                return;
            };
            self.objects.remove(&key);
            let before = self.entries.len();
            self.entries
                .retain(|entry| entry.object.as_ref() != Some(&key));
            self.drop_history(before - self.entries.len(), 1, seen_at);
        }
    }

    fn drop_history(&mut self, entries: usize, objects: usize, through: Time) {
        let dropped = self.dropped.get_or_insert(Dropped {
            entries: 0,
            objects: 0,
            through,
        });
        dropped.entries += entries;
        dropped.objects += objects;
        dropped.through = dropped.through.max(through);
    }
}

pub(super) const UNWATCHED: &str = "Changed at some point while not watching";
pub(super) const NOT_IN_LATEST_READ: &str = "Not in the latest read";
pub(super) const HISTORY_NOTE: &str = "Kept in memory for this investigation only.";

pub(super) fn entry_text(kind: &EntryKind) -> String {
    match kind {
        EntryKind::First { .. } => "First observed".to_owned(),
        EntryKind::Change {
            field, from, to, ..
        } => {
            let label = match field {
                RolloutFactField::Readiness => "Readiness",
                RolloutFactField::Restarts => "Restarts",
                RolloutFactField::Revision => "Revision",
                RolloutFactField::Images => "Images",
                RolloutFactField::Owner => "Owner",
            };
            let value =
                |value: &Option<String>| value.as_deref().unwrap_or("not reported").to_owned();
            format!("{label} changed from {} to {}", value(from), value(to))
        }
        EntryKind::Gap {
            reason, to: None, ..
        } => format!("Not watching. {reason}"),
        EntryKind::Gap { reason, .. } => format!("Was not watching. {reason}"),
        EntryKind::Source { message } => message.clone(),
    }
}

/// When it was seen and when Kubernetes says it happened, each with its label.
pub(super) fn entry_times(entry: &Entry, time: impl Fn(&str) -> String) -> Vec<String> {
    let at = |value: Time| time(&value.to_rfc3339());
    let observed = format!("KubeCove observed {}", at(entry.at));
    match &entry.kind {
        EntryKind::First { created_at } => {
            let created = created_at.as_deref();
            let created =
                created.map(|value| format!("Kubernetes recorded creation {}", time(value)));
            std::iter::once(observed).chain(created).collect()
        }
        EntryKind::Change {
            recorded_at,
            unwatched_since,
            ..
        } => {
            let seen = unwatched_since.map_or(observed, |since| {
                format!("KubeCove looked {} and {}", at(since), at(entry.at))
            });
            let recorded = recorded_at.as_deref();
            let recorded = recorded.map(|value| format!("Kubernetes recorded {}", time(value)));
            std::iter::once(seen).chain(recorded).collect()
        }
        EntryKind::Gap { from, to, .. } => vec![match to {
            Some(to) => format!("From {} to {}", at(*from), at(*to)),
            None => format!("Since {}", at(*from)),
        }],
        EntryKind::Source { .. } => vec![observed],
    }
}

pub(super) fn dropped_text(dropped: &Dropped) -> String {
    let mut parts = Vec::new();
    match dropped.entries {
        0 => {}
        1 => parts.push("1 older entry".to_owned()),
        count => parts.push(format!("{count} older entries")),
    }
    match dropped.objects {
        0 => {}
        1 => parts.push("1 object".to_owned()),
        count => parts.push(format!("{count} objects")),
    }
    format!(
        "Dropped {} to stay within the limit. Earlier history is incomplete.",
        parts.join(" and ")
    )
}

pub(super) fn unobserved_text(pods: usize) -> String {
    let noun = if pods == 1 { "Pod is" } else { "Pods are" };
    format!("{pods} more {noun} not followed.")
}
