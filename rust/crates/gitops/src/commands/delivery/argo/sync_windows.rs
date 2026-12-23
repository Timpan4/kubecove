//! Whether an `AppProject`'s sync windows let an Application sync, evaluated as Argo CD v3.6 does
//! in `SyncWindows.Matches` and `SyncWindows.CanSync`, and when that changes.
//!
//! Argo CD never gives its cron library a window's `timeZone`. It adds the UTC offset the zone has
//! at the moment it asks to the clock, then compares wall-clock times. A window therefore ends at
//! the same wall-clock time across a daylight saving change, an hour early or late in elapsed
//! time. A start in the skipped hour counts as past once the clock jumps over it, and a start in
//! the repeated hour opens the window twice.
use super::{cron, glob};
use chrono::{DateTime, NaiveDateTime, SecondsFormat, TimeDelta, Utc};
use jiff::{
    Timestamp,
    tz::{TimeZone, TimeZoneDatabase},
};
use serde_json::Value;

/// How far ahead an allowed time is looked for.
const SEARCH_DAYS: i64 = 366;
/// Window starts and ends examined in that time.
const MAX_CHANGES: usize = 5_000;

/// The fields of an Application that a window can select.
pub(super) struct Selected<'a> {
    pub(super) application: &'a str,
    pub(super) destination_name: &'a str,
    pub(super) destination_server: &'a str,
    pub(super) destination_namespace: &'a str,
}

/// The sync the windows are asked about.
#[derive(Debug, Clone, Copy)]
pub(super) struct Attempt {
    pub(super) manual: bool,
    /// Set for a sync that already runs, which `syncOverrun` can let finish.
    pub(super) started: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Access {
    Allowed,
    Denied,
    /// The answer depends on a window that could not be evaluated.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WindowFact {
    /// Position in `spec.syncWindows`.
    pub(super) index: usize,
    /// `deny window 0 (0 8 * * *, lasts 10h, UTC)`. "Lasts" is the window's length, not what is left.
    pub(super) label: String,
    /// What it does to the sync, or why it could not be evaluated.
    pub(super) reason: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Evaluation {
    pub(super) access: Access,
    /// The windows that deny the sync. Empty unless `access` is `Denied`.
    pub(super) denying: Vec<WindowFact>,
    /// A window Argo CD cannot read denies every sync, which nobody configured on purpose.
    pub(super) invalid: bool,
    /// Matching windows that could not be evaluated, or only with Argo CD's fallback zone.
    pub(super) uncertain: Vec<WindowFact>,
    pub(super) next_allowed: Option<String>,
    /// Why a denied sync has no `next_allowed`.
    pub(super) no_next: Option<String>,
    /// A person could sync now although an automated sync is denied.
    pub(super) manual_allowed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Allow,
    Deny,
}

enum Timing {
    Scheduled(cron::Schedule, TimeDelta, TimeZone),
    /// Argo CD treats a schedule that never starts, such as 30 February, as always active.
    Always,
    /// The zone is not known here, for the reason given.
    Unevaluated(&'static str),
    Invalid(String),
}

struct Window {
    index: usize,
    kind: Kind,
    label: String,
    manual_sync: bool,
    overrun: bool,
    /// Argo CD does not know the zone and reads the window in UTC.
    unknown_zone: bool,
    timing: Timing,
}

/// A time to evaluate, and the moment whose zone offset places the windows around it.
#[derive(Clone, Copy)]
struct Moment {
    time: NaiveDateTime,
    offset_at: NaiveDateTime,
}

impl Moment {
    fn at(time: NaiveDateTime) -> Self {
        Self {
            time,
            offset_at: time,
        }
    }
}

fn timestamp(time: NaiveDateTime) -> Option<Timestamp> {
    Timestamp::from_second(time.and_utc().timestamp()).ok()
}

fn offset(zone: &TimeZone, time: NaiveDateTime) -> TimeDelta {
    timestamp(time).map_or_else(TimeDelta::zero, |time| {
        TimeDelta::seconds(i64::from(zone.to_offset(time).seconds()))
    })
}

/// The next moment after `time` at which the zone may change its offset.
fn next_transition(zone: &TimeZone, time: NaiveDateTime) -> Option<NaiveDateTime> {
    let transition = zone.following(timestamp(time)?).next()?;
    DateTime::from_timestamp(transition.timestamp().as_second(), 0)
        .map(|transition| transition.naive_utc())
        .filter(|transition| *transition > time)
}

impl Window {
    /// `None` when the window could not be evaluated.
    fn active(&self, moment: Moment) -> Option<bool> {
        match &self.timing {
            Timing::Scheduled(schedule, duration, zone) => {
                let local = moment.time + offset(zone, moment.offset_at);
                Some(
                    local
                        .checked_sub_signed(*duration)
                        .and_then(|from| schedule.next(from))
                        .is_none_or(|start| start < local),
                )
            }
            Timing::Always => Some(true),
            Timing::Unevaluated(_) => None,
            // Never asked: one invalid window decides the answer for all of them.
            Timing::Invalid(_) => Some(false),
        }
    }

    /// The next moment after `now` at which this window may open or close.
    fn next_change(&self, now: NaiveDateTime) -> Option<NaiveDateTime> {
        let Timing::Scheduled(schedule, duration, zone) = &self.timing else {
            return None;
        };
        if *duration <= TimeDelta::zero() {
            return None;
        }
        let offset = offset(zone, now);
        let local = now + offset;
        let end = local
            .checked_sub_signed(*duration)
            .and_then(|from| schedule.next(from))
            .and_then(|start| start.checked_add_signed(*duration));
        // Both hold only until the offset changes, and that moves the clock past other times.
        schedule
            .next(local)
            .into_iter()
            .chain(end)
            .map(|local| local - offset)
            .chain(next_transition(zone, now))
            .min()
    }

    /// Windows of one class have the same effect, so one unevaluated window stands for its class.
    fn class(&self) -> u32 {
        u32::from(self.kind == Kind::Deny)
            | u32::from(self.manual_sync) << 1
            | u32::from(self.overrun) << 2
    }

    fn fact(&self, reason: impl Into<String>) -> WindowFact {
        WindowFact {
            index: self.index,
            label: self.label.clone(),
            reason: reason.into(),
        }
    }
}

/// Evaluates `spec.syncWindows` for one Application at `now`.
pub(super) fn evaluate(
    windows: &Value,
    selected: &Selected<'_>,
    attempt: Attempt,
    now: DateTime<Utc>,
) -> Evaluation {
    let now = now.naive_utc();
    let windows: Vec<Window> = windows
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(_, window)| selects(window, selected))
        .filter_map(|(index, window)| parse(index, window, now))
        .collect();
    let access = access(&windows, attempt, Moment::at(now));
    let denying = if access == Access::Denied {
        denying(&windows, attempt.manual, now)
    } else {
        Vec::new()
    };
    let invalid = windows
        .iter()
        .any(|window| matches!(window.timing, Timing::Invalid(_)));
    let uncertain: Vec<_> = windows
        .iter()
        .filter_map(|window| match window.timing {
            Timing::Unevaluated(reason) => Some(window.fact(reason)),
            _ if window.unknown_zone => Some(window.fact(
                "names a time zone that is not in the IANA database, so it is read in UTC as Argo CD does",
            )),
            _ => None,
        })
        .collect();
    let evaluated = !windows
        .iter()
        .any(|window| matches!(window.timing, Timing::Unevaluated(_)));
    let next = if access != Access::Denied {
        Ok(None)
    } else if invalid {
        Err("Argo CD denies every sync until the window is corrected".to_string())
    } else if evaluated {
        next_allowed(&windows, attempt, now).map(Some)
    } else {
        Err("another matching window could not be evaluated".to_string())
    };
    Evaluation {
        manual_allowed: access == Access::Denied
            && !attempt.manual
            && access_at(&windows, true, Moment::at(now)) == Access::Allowed,
        access,
        denying,
        invalid,
        uncertain,
        no_next: next.as_ref().err().cloned(),
        next_allowed: next
            .ok()
            .flatten()
            .map(|time| time.and_utc().to_rfc3339_opts(SecondsFormat::AutoSi, true)),
    }
}

/// `SyncWindows.Matches`: any configured selector with the default operator, all of them with
/// `andOperator`. The order of the checks matters for a window without selectors.
fn selects(window: &Value, selected: &Selected<'_>) -> bool {
    let any = |field: &str, values: &[&str]| -> Option<bool> {
        let patterns = window.get(field)?.as_array()?;
        (!patterns.is_empty()).then(|| {
            patterns
                .iter()
                .filter_map(Value::as_str)
                .any(|pattern| values.iter().any(|value| glob::matches(pattern, value)))
        })
    };
    let destinations: Vec<&str> = [selected.destination_name, selected.destination_server]
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect();
    let selectors = [
        any("applications", &[selected.application]),
        any("clusters", &destinations),
        any("namespaces", &[selected.destination_namespace]),
    ];
    let mut configured = selectors.into_iter().flatten().peekable();
    if configured.peek().is_none() {
        return false;
    }
    if window.get("andOperator").and_then(Value::as_bool) == Some(true) {
        configured.all(|matched| matched)
    } else {
        configured.any(|matched| matched)
    }
}

fn parse(index: usize, window: &Value, now: NaiveDateTime) -> Option<Window> {
    let text = |field: &str| window.get(field).and_then(Value::as_str).unwrap_or("");
    let flag = |field: &str| window.get(field).and_then(Value::as_bool) == Some(true);
    let kind = match text("kind") {
        "allow" => Kind::Allow,
        "deny" => Kind::Deny,
        // Argo CD ignores the effect of any other kind.
        _ => return None,
    };
    let zone = match text("timeZone") {
        "" => "UTC",
        zone => zone,
    };
    let known = time_zone(zone);
    Some(Window {
        index,
        kind,
        label: format!(
            "{} window {index} ({}, lasts {}, {zone})",
            text("kind"),
            text("schedule"),
            text("duration"),
        ),
        manual_sync: flag("manualSync"),
        overrun: flag("syncOverrun"),
        unknown_zone: known.is_none() && zone != CONTROLLER_ZONE,
        timing: if zone == CONTROLLER_ZONE {
            match timing(text("schedule"), text("duration"), TimeZone::UTC, now) {
                Timing::Invalid(reason) => Timing::Invalid(reason),
                _ => Timing::Unevaluated(
                    "is in the Argo CD controller's own time zone, which is not reported",
                ),
            }
        } else {
            timing(
                text("schedule"),
                text("duration"),
                known.unwrap_or(TimeZone::UTC),
                now,
            )
        },
    })
}

/// Go's name for the zone of the machine that runs the controller.
const CONTROLLER_ZONE: &str = "Local";

/// The zone in the bundled IANA database. Go looks names up as file names, so the case counts.
fn time_zone(name: &str) -> Option<TimeZone> {
    if is_utc(name) {
        return Some(TimeZone::UTC);
    }
    TimeZoneDatabase::bundled()
        .get(name)
        .ok()
        .filter(|zone| zone.iana_name() == Some(name))
}

fn timing(schedule: &str, duration: &str, zone: TimeZone, now: NaiveDateTime) -> Timing {
    // The parser also takes a time zone in front of the schedule, on top of `timeZone`.
    let (prefix, fields) = match schedule
        .strip_prefix("CRON_TZ=")
        .or_else(|| schedule.strip_prefix("TZ="))
    {
        Some(rest) => rest.split_once(' ').unwrap_or((rest, "")),
        None => ("UTC", schedule),
    };
    let parsed = cron::Schedule::parse(fields)
        .and_then(|schedule| cron::duration(duration).map(|duration| (schedule, duration)));
    match parsed {
        Err(reason) => Timing::Invalid(reason),
        Ok(_) if !is_utc(prefix) => Timing::Unevaluated(
            "sets a time zone inside its schedule, which KubeCove does not evaluate",
        ),
        Ok((schedule, duration)) => {
            let starts = (now + offset(&zone, now))
                .checked_sub_signed(duration)
                .and_then(|from| schedule.next(from));
            match starts {
                Some(_) => Timing::Scheduled(schedule, duration, zone),
                None => Timing::Always,
            }
        }
    }
}

fn is_utc(zone: &str) -> bool {
    matches!(
        zone.strip_prefix("Etc/").unwrap_or(zone),
        "" | "UTC" | "UCT" | "GMT" | "GMT0" | "Greenwich" | "Universal" | "Zulu"
    )
}

/// `SyncWindows.CanSync` at one moment, for a sync that may have started before it.
fn access(windows: &[Window], attempt: Attempt, moment: Moment) -> Access {
    // Argo CD places the windows around the start with the offset of the moment it asks.
    let started = attempt.started.map_or(Access::Denied, |started| {
        let start = Moment {
            time: started.naive_utc(),
            offset_at: moment.offset_at,
        };
        access_at(windows, attempt.manual, start)
    });
    decide(windows, moment, |active| {
        if allowed(windows, active, attempt.manual) {
            Access::Allowed
        } else if permits_overrun(windows, active) {
            started
        } else {
            Access::Denied
        }
    })
}

/// The answer at one time, without overrun.
fn access_at(windows: &[Window], manual: bool, moment: Moment) -> Access {
    decide(windows, moment, |active| {
        if allowed(windows, active, manual) {
            Access::Allowed
        } else {
            Access::Denied
        }
    })
}

/// `answer` for the windows that are active at `moment`. An unevaluated window counts as open and
/// as closed, and the result is `Unknown` when that makes a difference.
fn decide(
    windows: &[Window],
    moment: Moment,
    answer: impl Fn(&dyn Fn(usize) -> bool) -> Access,
) -> Access {
    if windows
        .iter()
        .any(|window| matches!(window.timing, Timing::Invalid(_)))
    {
        return Access::Denied;
    }
    let active: Vec<Option<bool>> = windows.iter().map(|window| window.active(moment)).collect();
    let assignments = if active.contains(&None) { 1 << 8 } else { 1 };
    let mut answers = (0..assignments).map(|assumed: u32| {
        answer(&|position| {
            active[position].unwrap_or(assumed & (1 << windows[position].class()) != 0)
        })
    });
    let first = answers.next().unwrap_or(Access::Allowed);
    if answers.all(|answer| answer == first) {
        first
    } else {
        Access::Unknown
    }
}

/// Only the windows that deny the sync have to permit an overrun.
fn permits_overrun(windows: &[Window], active: &dyn Fn(usize) -> bool) -> bool {
    let mut denies = windows
        .iter()
        .enumerate()
        .filter(|(position, window)| window.kind == Kind::Deny && active(*position))
        .map(|(_, window)| window)
        .peekable();
    if denies.peek().is_some() {
        return denies.all(|window| window.overrun);
    }
    windows
        .iter()
        .filter(|window| window.kind == Kind::Allow)
        .all(|window| window.overrun)
}

fn allowed(windows: &[Window], active: &dyn Fn(usize) -> bool, manual: bool) -> bool {
    let of = |kind: Kind, open: bool| {
        windows
            .iter()
            .enumerate()
            .filter(|(position, window)| window.kind == kind && active(*position) == open)
            .map(|(_, window)| window)
            .collect::<Vec<_>>()
    };
    let permits_manual =
        |windows: &[&Window]| manual && windows.iter().all(|window| window.manual_sync);
    let denies = of(Kind::Deny, true);
    if !denies.is_empty() {
        return permits_manual(&denies);
    }
    // Allow windows deny every sync outside them.
    let closed = of(Kind::Allow, false);
    !of(Kind::Allow, true).is_empty() || closed.is_empty() || permits_manual(&closed)
}

fn denying(windows: &[Window], manual: bool, now: NaiveDateTime) -> Vec<WindowFact> {
    let invalid: Vec<_> = windows
        .iter()
        .filter_map(|window| match &window.timing {
            Timing::Invalid(reason) => Some(window.fact(format!("is invalid: {reason}"))),
            _ => None,
        })
        .collect();
    if !invalid.is_empty() {
        return invalid;
    }
    let holding = |kind: Kind, open: bool, reason: &str| -> Vec<WindowFact> {
        windows
            .iter()
            .filter(|window| window.kind == kind && window.active(Moment::at(now)) == Some(open))
            .filter(|window| !(manual && window.manual_sync))
            .map(|window| window.fact(reason))
            .collect()
    };
    let denies = holding(Kind::Deny, true, "is active");
    if denies.is_empty() {
        holding(Kind::Allow, false, "is closed")
    } else {
        denies
    }
}

/// The first time after `now` at which every window together allows the sync.
fn next_allowed(
    windows: &[Window],
    attempt: Attempt,
    now: NaiveDateTime,
) -> Result<NaiveDateTime, String> {
    let limit = now + TimeDelta::days(SEARCH_DAYS);
    let mut time = now;
    for _ in 0..MAX_CHANGES {
        let next = windows
            .iter()
            .filter_map(|window| window.next_change(time))
            .min()
            .filter(|next| *next <= limit);
        let Some(next) = next else {
            return Err(format!("no allowed time in the next {SEARCH_DAYS} days"));
        };
        time = next;
        // A window that starts now is active from the next instant, and it can be over within a
        // second.
        let after = Moment::at(time + TimeDelta::nanoseconds(1));
        if access(windows, attempt, after) == Access::Allowed {
            return Ok(time);
        }
    }
    Err("the windows change too often to find an allowed time".to_string())
}

#[cfg(test)]
#[path = "sync_windows_tests.rs"]
mod tests;
