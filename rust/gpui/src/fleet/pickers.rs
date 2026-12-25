//! The "Show group" and "Baseline context" selects.

use super::model::Grouping;
use crate::inspector::Inspector;
use gpui_kit::component::IndexPath;
use gpui_kit::component::searchable_list::SearchableListItem;
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectState};
use gpui_kit::{
    AnyElement, AppContext, Context, Entity, SharedString, Subscription, Window, div, prelude::*,
    px,
};

const ALL: &str = "all";

/// Keyed apart from its title, because a user can name a group like one of the page's own options.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Choice {
    key: SharedString,
    title: SharedString,
}

impl SearchableListItem for Choice {
    type Value = SharedString;
    fn value(&self) -> &SharedString {
        &self.key
    }
    fn title(&self) -> SharedString {
        self.title.clone()
    }
}

type Choices = SelectState<SearchableVec<Choice>>;

#[derive(Default, PartialEq, Eq)]
struct Options {
    choices: Vec<Choice>,
    selected: Option<usize>,
}

struct Picker {
    state: Entity<Choices>,
    /// What `state` was last filled with.
    options: Options,
}

impl Picker {
    fn new(window: &mut Window, cx: &mut Context<Inspector>) -> Self {
        Self {
            state: cx.new(|cx| SelectState::new(SearchableVec::new(Vec::new()), None, window, cx)),
            options: Options::default(),
        }
    }

    fn fill(&mut self, options: Options, window: &mut Window, cx: &mut Context<Inspector>) {
        if self.options == options {
            return;
        }
        self.state.update(cx, |state, cx| {
            state.set_items(SearchableVec::new(options.choices.clone()), window, cx);
            state.set_selected_index(options.selected.map(IndexPath::new), window, cx);
        });
        self.options = options;
    }
}

pub(super) struct Pickers {
    group: Picker,
    baseline: Picker,
    _subscriptions: [Subscription; 2],
}

impl Pickers {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Inspector>) -> Self {
        let group = Picker::new(window, cx);
        let baseline = Picker::new(window, cx);
        let on_group = cx.subscribe_in(&group.state, window, |this, _, event, _, cx| {
            if let SelectEvent::Confirm(Some(key)) = event {
                this.fleet.shown_group = (key.as_ref() != ALL).then(|| key.to_string());
                cx.notify();
            }
        });
        let on_baseline = cx.subscribe_in(&baseline.state, window, |this, _, event, _, cx| {
            if let SelectEvent::Confirm(Some(context)) = event {
                this.fleet.baseline = Some(context.to_string());
                cx.notify();
            }
        });
        Self {
            group,
            baseline,
            _subscriptions: [on_group, on_baseline],
        }
    }
}

impl Inspector {
    fn fleet_group_options(&self) -> Options {
        let groups = self.fleet_groups();
        let shown = self.fleet.shown_group.as_deref();
        let found = groups
            .iter()
            .position(|group| Some(group.key.as_str()) == shown);
        let all = Choice {
            key: ALL.into(),
            title: "All contexts".into(),
        };
        let choices = std::iter::once(all).chain(groups.into_iter().map(|group| Choice {
            key: group.key.into(),
            title: group.label.into(),
        }));
        Options {
            choices: choices.collect(),
            selected: Some(found.map_or(0, |index| index + 1)),
        }
    }

    fn fleet_baseline_options(&self) -> Options {
        let choices: Vec<_> = self
            .fleet
            .contexts
            .iter()
            .filter(|slot| slot.report().is_some())
            .map(|slot| {
                let name = SharedString::from(slot.context.clone());
                Choice {
                    key: name.clone(),
                    title: name,
                }
            })
            .collect();
        let baseline = self.fleet.baseline.as_deref();
        let selected = choices
            .iter()
            .position(|choice| Some(choice.key.as_ref()) == baseline);
        Options { choices, selected }
    }

    /// Fills the selects after this frame when their options changed.
    pub(super) fn sync_fleet_pickers(&self, window: &mut Window, cx: &mut Context<Self>) {
        let pickers = &self.fleet.pickers;
        if self.fleet_group_options() == pickers.group.options
            && self.fleet_baseline_options() == pickers.baseline.options
        {
            return;
        }
        cx.defer_in(window, |this, window, cx| {
            let group = this.fleet_group_options();
            let baseline = this.fleet_baseline_options();
            let pickers = &mut this.fleet.pickers;
            pickers.group.fill(group, window, cx);
            pickers.baseline.fill(baseline, window, cx);
            cx.notify();
        });
    }

    /// "Show group", which filters what is shown. Without a grouping there is nothing to choose.
    pub(super) fn fleet_group_select(&self) -> Option<AnyElement> {
        (self.fleet.grouping != Grouping::None).then(|| {
            select(
                &self.fleet.pickers.group,
                "fleet-show-group",
                "Show group",
                "All contexts",
            )
        })
    }

    pub(super) fn fleet_baseline_select(&self) -> AnyElement {
        select(
            &self.fleet.pickers.baseline,
            "fleet-baseline",
            "Baseline context",
            "Choose a baseline",
        )
    }
}

fn select(
    picker: &Picker,
    id: &'static str,
    label: &'static str,
    placeholder: &'static str,
) -> AnyElement {
    // The select's root fills its parent, and its own width sizes only the box inside it.
    div()
        .w(px(208.))
        .max_w_full()
        .child(
            Select::new(&picker.state)
                .id(id)
                .accessibility_label(label)
                .placeholder(placeholder)
                .h(px(28.))
                .w_full()
                .text_xs(),
        )
        .into_any_element()
}
