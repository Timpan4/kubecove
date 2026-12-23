//! Table order under a non-default sort, as `sortedResourceRows` and
//! `valueForSort` in `src/features/resources/resourceTableModel.ts` order it.
//! Each visible row gets one packed key: the sorted column's value in the high
//! bits and the row's tie rank, by name and then context rank, in the low 32.
//! One unstable sort of plain integers orders the rows, and the low bits name
//! each row.

use super::{PreparedRows, Visible, order::Lanes};
use crate::collate::Key;
use crate::preferences::ResourceGrouping;
use crate::table_sort::{Column, PrinterSort, Sort, Usage, health_state};
use kubecove_lib::models::{PrinterCell, PrinterColumnType, ResourceSummary};
use std::{cell::Ref, collections::HashMap, sync::Arc};

pub(super) struct AlternateOrder {
    grouping: ResourceGrouping,
    sort: Sort,
    row_revision: u64,
    metrics_revision: u64,
    order: Vec<usize>,
}

/// Per-row sort values fixed at preparation. They read only name, namespace,
/// kind and context, which a watch patch never changes in place: a patch that
/// adds, deletes or renames a row prepares every row again
/// (`PreparedRows::rebuild`).
#[derive(Default)]
pub(super) struct SortColumns {
    /// Rank of the name's numeric collation primary; equal primaries share one.
    name: Vec<u32>,
    /// Unique rank by full non-numeric name collation, then context rank, then
    /// row index: the web's `nameCollator` and context-rank tie-breaks, then
    /// its stable sort. A watch patch appends new rows, so row index alone
    /// would put a new row after a same-named row of a later context.
    ties: Vec<u32>,
    /// The row at each tie rank.
    by_tie: Vec<u32>,
    namespace: Vec<u32>,
    /// Collation rank of each prepared kind.
    kind: Vec<u32>,
    /// Collation rank of each prepared context name.
    context: Vec<u32>,
}

fn index(value: usize) -> u32 {
    u32::try_from(value).expect("row count fits u32")
}

/// Ranks `keys` by collation primary. Equal primaries share a rank.
fn base_ranks(keys: &[Key<'_>]) -> Vec<u32> {
    let mut sorted: Vec<usize> = (0..keys.len()).collect();
    sorted.sort_unstable_by(|&a, &b| keys[a].base_cmp(&keys[b]));
    let mut ranks = vec![0; keys.len()];
    let mut rank = 0;
    for pair in 0..sorted.len() {
        if pair > 0 && keys[sorted[pair - 1]].base_cmp(&keys[sorted[pair]]).is_ne() {
            rank += 1;
        }
        ranks[sorted[pair]] = rank;
    }
    ranks
}

impl SortColumns {
    /// `by_name` lists the rows sorted by full numeric name collation.
    /// `context` holds each row's rank in `contexts`.
    pub(super) fn new(
        rows: &[ResourceSummary],
        names: &[Key<'_>],
        by_name: &[usize],
        kinds: &[(String, usize)],
        context: &[u32],
        contexts: &[String],
    ) -> Self {
        let mut name = vec![0; rows.len()];
        let mut rank = 0;
        for pair in 0..by_name.len() {
            if pair > 0
                && names[by_name[pair - 1]]
                    .base_cmp(&names[by_name[pair]])
                    .is_ne()
            {
                rank += 1;
            }
            name[by_name[pair]] = rank;
        }
        let mut by_tie: Vec<u32> = (0..index(rows.len())).collect();
        {
            let plain: Vec<Key<'_>> = rows.iter().map(|row| Key::new(&row.name, false)).collect();
            // Stable, so equal names in one context keep row order.
            by_tie.sort_by(|&a, &b| {
                let (a, b) = (a as usize, b as usize);
                plain[a]
                    .full_cmp(&plain[b])
                    .then_with(|| context[a].cmp(&context[b]))
            });
        }
        let mut ties = vec![0; rows.len()];
        for (rank, &row) in by_tie.iter().enumerate() {
            ties[row as usize] = index(rank);
        }
        let mut namespace_ids: HashMap<&str, usize> = HashMap::new();
        let mut namespace_keys = Vec::new();
        let namespace: Vec<usize> = rows
            .iter()
            .map(|row| {
                let text = row.namespace.as_deref().unwrap_or("");
                *namespace_ids.entry(text).or_insert_with(|| {
                    namespace_keys.push(Key::new(text, true));
                    namespace_keys.len() - 1
                })
            })
            .collect();
        let namespace_ranks = base_ranks(&namespace_keys);
        let kind_keys: Vec<Key<'_>> = kinds.iter().map(|(kind, _)| Key::new(kind, true)).collect();
        let context_keys: Vec<Key<'_>> = contexts
            .iter()
            .map(|context| Key::new(context, true))
            .collect();
        Self {
            name,
            ties,
            by_tie,
            namespace: namespace
                .into_iter()
                .map(|id| namespace_ranks[id])
                .collect(),
            kind: base_ranks(&kind_keys),
            context: base_ranks(&context_keys),
        }
    }
}

/// `value.total_cmp` order as an unsigned integer.
fn number(value: f64) -> u64 {
    let bits = value.to_bits();
    if bits >> 63 == 1 {
        !bits
    } else {
        bits | 1 << 63
    }
}

/// Collation ranks of text values that a patch can change, ranked when sorted.
/// Each distinct value is collated once.
fn text_ranks<'a>(values: impl Iterator<Item = &'a str>) -> Vec<u64> {
    let mut ids: HashMap<&str, usize> = HashMap::new();
    let mut distinct = Vec::new();
    let values: Vec<usize> = values
        .map(|value| {
            *ids.entry(value).or_insert_with(|| {
                distinct.push(Key::new(value, true));
                distinct.len() - 1
            })
        })
        .collect();
    let ranks = base_ranks(&distinct);
    values.into_iter().map(|id| u64::from(ranks[id])).collect()
}

/// A Kubernetes timestamp, `YYYY-MM-DDTHH:MM:SSZ`, as its digits. Numeric
/// collation compares each digit run by value, so for this fixed layout the
/// digits in order compare as collation does.
fn timestamp(value: &str) -> Option<u64> {
    let bytes = value.as_bytes();
    let layout = b"dddd-dd-ddTdd:dd:ddZ";
    if bytes.len() != layout.len() {
        return None;
    }
    let mut digits = 0u64;
    for (&byte, &expected) in bytes.iter().zip(layout) {
        if expected == b'd' {
            if !byte.is_ascii_digit() {
                return None;
            }
            digits = digits * 10 + u64::from(byte - b'0');
        } else if byte != expected {
            return None;
        }
    }
    Some(digits)
}

fn age(row: &ResourceSummary) -> &str {
    row.created_at.as_deref().unwrap_or(&row.age)
}

/// Each row's cell under a declared column. The rows of one list share their
/// definition, so the column is looked up once for each run of them.
fn printer_cells<'a>(
    rows: impl Iterator<Item = &'a ResourceSummary>,
    sort: &PrinterSort,
) -> impl Iterator<Item = Option<&'a PrinterCell>> {
    let mut found = None;
    rows.map(move |row| {
        let printer = row.printer.as_ref()?;
        let position = match found {
            Some((columns, position)) if Arc::ptr_eq(columns, &printer.columns) => position,
            _ => {
                let position = sort.position(&printer.columns);
                found = Some((&printer.columns, position));
                position
            }
        };
        printer.cells.get(position?)?.as_ref()
    })
}

/// The rank of each integer. A double rounds the larger ones, so they compare as
/// integers. A missing value ranks lowest.
fn integer_ranks<'a>(cells: impl Iterator<Item = Option<&'a PrinterCell>>) -> Vec<u64> {
    let values: Vec<Option<i128>> = cells.map(|cell| cell?.text.parse().ok()).collect();
    let mut distinct = values.clone();
    distinct.sort_unstable();
    distinct.dedup();
    values
        .iter()
        .map(|value| distinct.partition_point(|other| other < value) as u64)
        .collect()
}

/// Declared values as `printerSortNumbers` orders them. A missing value sorts lowest.
fn printer_values<'a>(
    rows: impl Iterator<Item = &'a ResourceSummary>,
    sort: &PrinterSort,
) -> Vec<u64> {
    let cells = printer_cells(rows, sort);
    match sort.column_type {
        PrinterColumnType::Integer => integer_ranks(cells),
        PrinterColumnType::Number => cells
            .map(|cell| {
                number(
                    cell.and_then(|cell| cell.text.parse().ok())
                        .unwrap_or(f64::NEG_INFINITY),
                )
            })
            .collect(),
        PrinterColumnType::Date => cells
            .map(|cell| {
                cell.and_then(|cell| timestamp(cell.time.as_deref()?))
                    .unwrap_or(0)
            })
            .collect(),
        PrinterColumnType::String | PrinterColumnType::Boolean => {
            text_ranks(cells.map(|cell| cell.map_or("", |cell| cell.text.as_str())))
        }
    }
}

/// The sorted column's value for each row in `rows`, ordered as the column sorts.
fn values(
    source: &PreparedRows,
    rows: &[usize],
    column: &Column,
    usage: impl Fn(&ResourceSummary) -> Usage,
) -> Vec<u64> {
    let columns = &source.sort;
    let row = |index: usize| &source.rows[index];
    match column {
        Column::Name => rows.iter().map(|&i| u64::from(columns.name[i])).collect(),
        Column::Namespace => rows
            .iter()
            .map(|&i| u64::from(columns.namespace[i]))
            .collect(),
        Column::Kind => rows
            .iter()
            .map(|&i| u64::from(columns.kind[source.keys[i].kind]))
            .collect(),
        Column::Status => text_ranks(rows.iter().map(|&i| health_state(row(i)))),
        Column::Ready => text_ranks(rows.iter().map(|&i| row(i).ready.as_deref().unwrap_or(""))),
        Column::Restarts => rows
            .iter()
            .map(|&i| number(row(i).restarts.map_or(-1., f64::from)))
            .collect(),
        Column::Cpu => rows
            .iter()
            .map(|&i| number(usage(row(i)).cpu_millicores.unwrap_or(-1.)))
            .collect(),
        Column::Memory => rows
            .iter()
            .map(|&i| number(usage(row(i)).memory_bytes.map_or(-1., |bytes| bytes as f64)))
            .collect(),
        Column::Age => rows
            .iter()
            .map(|&i| timestamp(age(row(i))))
            .collect::<Option<Vec<u64>>>()
            .unwrap_or_else(|| text_ranks(rows.iter().map(|&i| age(row(i))))),
        Column::Context => rows
            .iter()
            .map(|&i| u64::from(columns.context[source.context[i] as usize]))
            .collect(),
        Column::Printer(sort) => printer_values(rows.iter().map(|&i| row(i)), sort),
    }
}

impl Visible {
    pub(crate) fn cached_order(
        &self,
        sort: &Sort,
        grouping: ResourceGrouping,
        metrics_revision: u64,
        usage: impl Fn(&ResourceSummary) -> Usage,
    ) -> Ref<'_, [usize]> {
        let row_revision = match sort.column {
            Column::Status
            | Column::Ready
            | Column::Restarts
            | Column::Age
            | Column::Printer(_) => self.source.revision,
            _ => 0,
        };
        let metrics_revision = if matches!(sort.column, Column::Cpu | Column::Memory) {
            metrics_revision
        } else {
            0
        };
        let cached = self
            .alternate_order
            .borrow()
            .as_ref()
            .is_some_and(|cached| {
                cached.sort == *sort
                    && cached.grouping == grouping
                    && cached.row_revision == row_revision
                    && cached.metrics_revision == metrics_revision
            });
        if !cached {
            let order = self.sorted_order(sort, grouping, usage);
            *self.alternate_order.borrow_mut() = Some(AlternateOrder {
                grouping,
                sort: sort.clone(),
                row_revision,
                metrics_revision,
                order,
            });
        }
        Ref::map(self.alternate_order.borrow(), |cache| {
            cache
                .as_ref()
                .expect("alternate sort cached")
                .order
                .as_slice()
        })
    }

    /// The visible rows in display order under `sort`. Ties keep ascending
    /// name order, as `nameCollator` breaks them on the web, even when the
    /// sort is descending, then context rank.
    pub(crate) fn sorted_order(
        &self,
        sort: &Sort,
        grouping: ResourceGrouping,
        usage: impl Fn(&ResourceSummary) -> Usage,
    ) -> Vec<usize> {
        let _span = crate::frame_profile::scope("table", "sort");
        let source = &*self.source;
        let sequence = if *sort == Sort::default() {
            self.by_name.clone()
        } else {
            let ties = &source.sort.ties;
            let mut keys: Vec<u128> = values(source, &self.indices, &sort.column, usage)
                .into_iter()
                .zip(&self.indices)
                .map(|(value, &row)| {
                    let value = if sort.desc { !value } else { value };
                    u128::from(value) << 32 | u128::from(ties[row])
                })
                .collect();
            keys.sort_unstable();
            let by_tie = &source.sort.by_tie;
            keys.iter()
                .map(|&key| by_tie[(key as u32) as usize] as usize)
                .collect()
        };
        if grouping == ResourceGrouping::Flat
            || (grouping == ResourceGrouping::Owner && !self.grouped_by_gitops)
        {
            return sequence;
        }
        let mut order = Vec::with_capacity(sequence.len());
        super::order::Grouping::default().order(
            &Lanes {
                source,
                grouped: self.grouped_by_gitops,
                owner_only: grouping == ResourceGrouping::Owner,
                preferred: &self.preferred,
                lane_order: &self.lane_order,
            },
            &sequence,
            &mut order,
        );
        order
    }
}
