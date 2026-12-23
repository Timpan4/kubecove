//! The retained log lines, ported from `appendParsedLogBatch` and the
//! filters in `ResourceLogsPane.svelte`. Lines live in arrival order in a ring
//! buffer, so eviction and lookup by arrival index are constant time, and the
//! level counts update with each append instead of rescanning every line.
//! (A `logs/` directory would match `rust/.gitignore`, so this module
//! sits beside `logs.rs`.)

use crate::logs::{MAX_RETAINED_LOG_LINES, ParsedLogLine, inline_log_text, order_key, parse_line};
use kubecove_lib::models::LogLineSource;
use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};

/// A line as it arrived, with its source.
pub type LogEntry = (String, Option<LogLineSource>);

#[derive(Default)]
pub struct LogBuffer {
    lines: VecDeque<ParsedLogLine>,
    /// The arrival index the next line gets; clearing does not reset it, as
    /// `nextLogLineIndex` survives `resetLogLines` in the web.
    next_index: u64,
    /// `levelCounts`, indexed by `LogLevel::index`.
    counts: [usize; 4],
    /// Places a line without a timestamp after the newest one that arrived.
    last_order: i64,
}

impl LogBuffer {
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// The arrival index of the oldest retained line.
    pub fn first_index(&self) -> u64 {
        self.lines
            .front()
            .map_or(self.next_index, |line| line.index)
    }

    pub(crate) fn next_index(&self) -> u64 {
        self.next_index
    }

    pub fn counts(&self) -> [usize; 4] {
        self.counts
    }

    /// `hasLevels`: some retained line has a detected level.
    pub fn has_levels(&self) -> bool {
        self.counts.iter().any(|count| *count > 0)
    }

    /// The retained line with this arrival index.
    pub fn line(&self, index: u64) -> Option<&ParsedLogLine> {
        let offset = index.checked_sub(self.first_index())?;
        self.lines.get(usize::try_from(offset).ok()?)
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.counts = [0; 4];
        self.last_order = 0;
    }

    /// Parses and retains a batch, evicting the oldest lines past
    /// `MAX_RETAINED_LOG_LINES`. Lines a batch drops before parsing still
    /// consume arrival indices. Returns the number of lines that arrived.
    pub fn append(&mut self, batch: Vec<(String, Option<LogLineSource>)>) -> usize {
        let arrived = batch.len();
        let skipped = arrived.saturating_sub(MAX_RETAINED_LOG_LINES);
        self.next_index += skipped as u64;
        for (line, source) in batch.into_iter().skip(skipped) {
            if self.lines.len() == MAX_RETAINED_LOG_LINES
                && let Some(evicted) = self.lines.pop_front()
                && let Some(level) = evicted.structure.level
            {
                self.counts[level.index()] -= 1;
            }
            let parsed = parse_line(&line, source.as_ref(), self.next_index);
            self.next_index += 1;
            if let Some(level) = parsed.structure.level {
                self.counts[level.index()] += 1;
            }
            self.lines.push_back(parsed);
        }
        arrived
    }

    /// Merges a batch of an aggregate stream by time and keeps the newest lines. The index
    /// then follows the order in time. Returns the lines that arrived and, when retained
    /// lines moved, their new index by the old one.
    pub fn append_ordered(&mut self, batch: Vec<LogEntry>) -> (usize, Option<HashMap<u64, u64>>) {
        let arrived = batch.len();
        let batch = self.sort_entries(batch);
        let Some((first, _)) = batch.first() else {
            return (arrived, None);
        };
        let in_order = self.lines.back().is_none_or(|line| line.order <= *first);
        if in_order {
            let orders: Vec<_> = batch.iter().map(|(order, _)| *order).collect();
            self.append(batch.into_iter().map(|(_, entry)| entry).collect());
            for (line, order) in self.lines.iter_mut().rev().zip(orders.into_iter().rev()) {
                line.order = order;
            }
            return (arrived, None);
        }
        let start = self.first_index();
        let mut lines = Vec::from(std::mem::take(&mut self.lines));
        lines.extend(batch.into_iter().map(|(order, (line, source))| {
            let mut parsed = parse_line(&line, source.as_ref(), u64::MAX);
            parsed.order = order;
            parsed
        }));
        lines.sort_by_key(|line| line.order);
        self.next_index = start + lines.len() as u64;
        lines.drain(..lines.len().saturating_sub(MAX_RETAINED_LOG_LINES));
        (arrived, Some(self.restore(lines)))
    }

    /// Drops lines and closes the gaps. Returns each kept line's new index by the old one.
    pub fn retain(&mut self, keep: impl Fn(&ParsedLogLine) -> bool) -> HashMap<u64, u64> {
        let mut lines = Vec::from(std::mem::take(&mut self.lines));
        lines.retain(keep);
        self.restore(lines)
    }

    fn restore(&mut self, mut lines: Vec<ParsedLogLine>) -> HashMap<u64, u64> {
        let first = self.next_index - lines.len() as u64;
        self.counts = [0; 4];
        let mut moved = HashMap::with_capacity(lines.len());
        for (index, line) in (first..).zip(&mut lines) {
            // A line of the batch has no index yet.
            if line.index != u64::MAX {
                moved.insert(line.index, index);
            }
            line.index = index;
            if let Some(level) = line.structure.level {
                self.counts[level.index()] += 1;
            }
        }
        self.lines = lines.into();
        moved
    }

    /// The entries in time order. Entries of the same instant keep their arrival order.
    fn sort_entries(&mut self, batch: Vec<LogEntry>) -> Vec<(i64, LogEntry)> {
        let mut entries: Vec<_> = batch
            .into_iter()
            .map(|entry| {
                let order = order_key(&entry.0).unwrap_or(self.last_order);
                self.last_order = self.last_order.max(order);
                (order, entry)
            })
            .collect();
        entries.sort_by_key(|(order, _)| *order);
        entries
    }

    /// Keeps the newest of the lines held while paused.
    pub fn trim_ordered(&mut self, pending: &mut VecDeque<LogEntry>) {
        let last_order = self.last_order;
        let entries = self.sort_entries(Vec::from(std::mem::take(pending)));
        self.last_order = last_order;
        let skipped = entries.len().saturating_sub(MAX_RETAINED_LOG_LINES);
        pending.extend(entries.into_iter().skip(skipped).map(|(_, entry)| entry));
    }

    /// `visibleLogLines` as arrival indices into `out`: text matches, minus
    /// hidden levels. Unleveled lines stay visible, as in the web.
    pub fn visible(&self, term: &str, hidden: [bool; 4], latest_first: bool, out: &mut Vec<u64>) {
        out.clear();
        self.extend_visible(self.first_index(), term, hidden, latest_first, out);
    }

    /// Adds matches among the retained lines at or after the given arrival index.
    pub(crate) fn extend_visible(
        &self,
        from: u64,
        term: &str,
        hidden: [bool; 4],
        latest_first: bool,
        out: &mut Vec<u64>,
    ) {
        let offset = from.min(self.next_index).saturating_sub(self.first_index());
        let lines = self
            .lines
            .range(usize::try_from(offset).expect("retained log offset fits usize")..);
        let phrase = term.contains(' ');
        // Unquoted logfmt fields already appear in the raw search text.
        let mut token = String::new();
        let shown = |line: &&ParsedLogLine| {
            let structure = &line.structure;
            if structure.level.is_some_and(|level| hidden[level.index()]) {
                return false;
            }
            if term.is_empty() || line.search.contains(term) {
                return true;
            }
            let quoted = line.raw.contains('"');
            if !quoted && !phrase {
                return false;
            }
            let matches = |text: &str| {
                let inline = inline_log_text(text);
                (quoted || matches!(&inline, Cow::Owned(_))) && inline.to_lowercase().contains(term)
            };
            matches(&structure.headline)
                || structure.error.as_deref().is_some_and(matches)
                || (quoted
                    && structure.fields.iter().any(|field| {
                        token.clear();
                        field.write_token(&mut token);
                        if token.is_ascii() {
                            token.make_ascii_lowercase();
                            token.contains(term)
                        } else {
                            token.to_lowercase().contains(term)
                        }
                    }))
        };
        if latest_first {
            out.extend(lines.rev().filter(shown).map(|line| line.index));
        } else {
            out.extend(lines.filter(shown).map(|line| line.index));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Failure modes: eviction must keep level counts and index lookups in
    // step with the retained lines, and an oversized batch must keep only its
    // newest lines.

    fn lines(range: std::ops::Range<usize>, text: &str) -> Vec<(String, Option<LogLineSource>)> {
        range.map(|n| (format!("{text} {n}"), None)).collect()
    }

    #[test]
    fn eviction_keeps_counts_and_lookup_aligned() {
        let mut buffer = LogBuffer::default();
        buffer.append(lines(0..MAX_RETAINED_LOG_LINES, "ERROR boom"));
        buffer.append(lines(0..10, "plain"));
        assert_eq!(buffer.len(), MAX_RETAINED_LOG_LINES);
        assert_eq!(buffer.counts()[0], MAX_RETAINED_LOG_LINES - 10);
        assert_eq!(buffer.first_index(), 10);
        assert!(buffer.line(9).is_none());
        assert_eq!(buffer.line(10).unwrap().index, 10);
        let last = MAX_RETAINED_LOG_LINES as u64 + 9;
        assert_eq!(
            buffer.line(last).unwrap().structure.headline.as_ref(),
            "plain 9"
        );
    }

    #[test]
    fn oversized_batch_keeps_newest_lines() {
        let mut buffer = LogBuffer::default();
        let arrived = buffer.append(lines(0..MAX_RETAINED_LOG_LINES + 5, "line"));
        assert_eq!(arrived, MAX_RETAINED_LOG_LINES + 5);
        assert_eq!(buffer.first_index(), 5);
        assert_eq!(
            buffer.line(5).unwrap().structure.headline.as_ref(),
            "line 5"
        );
    }

    // Failure modes: a late line of another Pod lands at the end, the index map points rows
    // at other lines, and lines that share an instant or carry no timestamp change places.
    #[test]
    fn late_lines_merge_by_time_and_report_where_lines_moved() {
        let entries = |lines: &[&str]| lines.iter().map(|line| ((*line).into(), None)).collect();
        let shown = |buffer: &LogBuffer| -> Vec<(u64, String)> {
            (buffer.first_index()..buffer.next_index())
                .map(|index| {
                    let line = buffer.line(index).unwrap();
                    (line.index, line.structure.headline.to_string())
                })
                .collect()
        };
        let mut buffer = LogBuffer::default();
        let first = entries(&[
            "2026-06-29T10:00:01.5Z a",
            "2026-06-29T10:00:05Z ERROR b",
            "bare",
        ]);
        assert_eq!(buffer.append_ordered(first), (3, None));
        // 10:00:01.25 with an offset, and the same instant as `b`.
        let late = entries(&[
            "2026-06-29T10:00:05.000Z c",
            "2026-06-29T12:00:01.25+02:00 d",
        ]);
        let (arrived, moved) = buffer.append_ordered(late);
        assert_eq!(arrived, 2);
        assert_eq!(moved, Some(HashMap::from([(0, 1), (1, 2), (2, 3)])));
        let names: Vec<_> = shown(&buffer).into_iter().map(|(_, name)| name).collect();
        assert!(names[2].contains('b'), "{names:?}");
        assert_eq!(
            [&names[0], &names[1], &names[3], &names[4]],
            ["d", "a", "bare", "c"]
        );

        let moved = buffer.retain(|line| line.structure.headline.as_ref() != "a");
        assert_eq!(moved, HashMap::from([(0, 1), (2, 2), (3, 3), (4, 4)]));
        assert_eq!(buffer.counts()[0], 1);
        assert_eq!(
            shown(&buffer)
                .iter()
                .map(|(index, _)| *index)
                .collect::<Vec<_>>(),
            [1, 2, 3, 4]
        );
    }

    #[test]
    fn merging_past_the_limit_drops_the_oldest_lines_by_time() {
        let at = |second: usize, text: &str| -> LogEntry {
            let (minute, second) = (second / 60, second % 60);
            (
                format!("2026-06-29T10:{minute:02}:{second:02}Z {text}"),
                None,
            )
        };
        let mut buffer = LogBuffer::default();
        buffer.append_ordered(
            (1..=MAX_RETAINED_LOG_LINES)
                .map(|n| at(n, "kept"))
                .collect(),
        );
        let (_, moved) = buffer.append_ordered(vec![at(0, "too old"), at(500, "late")]);
        assert_eq!(buffer.len(), MAX_RETAINED_LOG_LINES);
        // The first line is evicted with the one that is older than it.
        assert!(!moved.unwrap().contains_key(&0));
        let mut found = Vec::new();
        buffer.visible("too old", [false; 4], false, &mut found);
        assert!(found.is_empty());
        buffer.visible("late", [false; 4], false, &mut found);
        assert_eq!(found.len(), 1);
    }
}
