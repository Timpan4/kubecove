use super::*;

pub(super) fn body(state: &Comparison) -> Div {
    if state.reads.loading() {
        return ui::muted(ui::sm("Reading both copies…"));
    }
    let (Some(pair), Some(candidate)) = (
        state.reads.ready(),
        state.chosen.and_then(|index| state.candidates.get(index)),
    ) else {
        let hint = if state.chosen.is_some() {
            "Press Compare to read both copies."
        } else {
            "Choose a copy to compare with."
        };
        return ui::muted(ui::sm(hint));
    };
    outcome(&state.focus, candidate, pair)
}

/// Both copies side by side, then their diff. A diff appears only when both
/// reads succeeded.
fn outcome(focus: &ResourceSummary, candidate: &ResourceSummary, pair: &Pair) -> Div {
    let both = matches!((&pair.left, &pair.right), (Ok(_), Ok(_)));
    let verdict = if pair.identical {
        ui::muted(ui::sm("No differences after normalization.")).into_any_element()
    } else if both {
        div()
            .id("compare-diff")
            .test_support()
            .aria_label("Comparison differences")
            .aria_description(
                pair.diff
                    .iter()
                    .filter(|line| line.kind.changed())
                    .take(6)
                    .map(|line| line.text.as_ref())
                    .collect::<Vec<&str>>()
                    .join("\n"),
            )
            .child(diff_pre("compare-diff-lines", &pair.diff))
            .into_any_element()
    } else {
        ui::muted(ui::sm("No diff: one copy is unavailable.")).into_any_element()
    };
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(12.))
                .child(side_card("compare-focus", "This copy", &pair.left, focus))
                .child(side_card(
                    "compare-selected",
                    "Selected copy",
                    &pair.right,
                    candidate,
                )),
        )
        .child(verdict)
}

/// One copy's identity and read time. The identity comes from the requested
/// object, which a returned copy has already matched.
fn side_card(
    id: &'static str,
    title: &'static str,
    read: &SideRead,
    expected: &ResourceSummary,
) -> gpui_kit::AnyElement {
    let version = read
        .as_ref()
        .ok()
        .map(|side| side.api_version.as_str())
        .or(expected.api_version.as_deref())
        .unwrap_or("Unknown");
    let identity = format!("{} · {version} {}", expected.cluster, expected.kind);
    let name = format!(
        "{} / {}",
        expected.namespace.as_deref().unwrap_or("cluster-scoped"),
        expected.name
    );
    let mut description = format!("{identity}, {name}");
    let card = div()
        .id(id)
        .test_support()
        .aria_label(title)
        .flex_1()
        .min_w(px(220.))
        .flex()
        .flex_col()
        .gap(px(2.))
        .p(px(8.))
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::border())
        .child(ui::medium(ui::xs(title)))
        .child(ui::muted(ui::xs(identity)))
        .child(ui::muted(ui::xs(name)));
    let card = match read {
        Ok(side) => {
            let uid = format!("UID {}", side.uid);
            let time = format!("Read at {}", side.read_at);
            description.push_str(&format!(", {uid}, {time}"));
            card.child(ui::muted(ui::xs(uid)))
                .child(ui::muted(ui::xs(time)))
        }
        Err(error) => {
            let message = error.message();
            description.push_str(", ");
            description.push_str(&message);
            card.child(ui::xs(message).text_color(Tokens::destructive()))
        }
    };
    card.aria_description(description).into_any_element()
}
