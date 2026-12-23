//! Splits the scheduler's `0/N nodes are available` message into its reasons.
use crate::models::SchedulerReason;

/// The node total and reasons of `message`, or `None` unless every part has the known form.
///
/// Known form: `0/5 nodes are available: 2 Insufficient cpu, 3 node(s) had untolerated taint
/// {key: value}. preemption: ...`. The preemption part repeats nodes and is left to the raw text.
pub(super) fn parse(message: &str) -> Option<(u32, Vec<SchedulerReason>)> {
    let (nodes, rest) = message
        .strip_prefix("0/")?
        .split_once(" nodes are available: ")?;
    let nodes = nodes.parse().ok()?;
    let body = rest
        .split_once(" preemption: ")
        .map_or(rest, |(body, _)| body)
        .trim_end();
    let body = body.strip_suffix('.').unwrap_or(body);

    let mut parts: Vec<&str> = Vec::new();
    let mut start = 0;
    let mut depth = 0_i32;
    for (index, character) in body.char_indices() {
        match character {
            '{' | '(' | '[' => depth += 1,
            '}' | ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(&body[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    parts.push(&body[start..]);

    let reasons = parts
        .into_iter()
        .map(|part| {
            let (count, text) = part.trim().split_once(' ')?;
            let count: u32 = count.parse().ok()?;
            // A second sentence means the text continues past the reason.
            let known = !text.is_empty() && !text.contains(". ") && (1..=nodes).contains(&count);
            known.then(|| SchedulerReason {
                nodes: count,
                text: text.to_string(),
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some((nodes, reasons))
}
