use kubecove_lib::models::{DeploymentRevision, StatefulSetRevisions};

pub(super) struct Revision {
    pub name: String,
    pub revision: Option<String>,
    pub description: Option<String>,
    pub created_at: Option<String>,
    pub comparison: Option<String>,
}

#[derive(Default)]
pub(super) struct History {
    pub rows: Vec<Revision>,
    pub rollout: Option<Rollout>,
    pub truncated: bool,
    pub forbidden: bool,
}

pub(super) struct Rollout {
    current: Option<String>,
    update: Option<String>,
}

impl Rollout {
    pub fn status(&self) -> String {
        format!(
            "Current · {} | Update · {}",
            self.current.as_deref().unwrap_or("Unknown"),
            self.update.as_deref().unwrap_or("Unknown")
        )
    }
}

impl History {
    pub fn selection(
        &self,
        selected: Option<&str>,
        comparison: Option<&str>,
    ) -> (Option<String>, Option<String>) {
        let rollout = self.rollout.as_ref();
        let choose = |choice: Option<&str>, default: Option<&str>, exclude: Option<&str>| {
            choice
                .into_iter()
                .chain(default)
                .find(|&name| Some(name) != exclude && self.rows.iter().any(|row| row.name == name))
                .map(str::to_owned)
                .or_else(|| {
                    self.rows
                        .iter()
                        .find(|row| Some(row.name.as_str()) != exclude)
                        .map(|row| row.name.clone())
                })
        };
        let selected = choose(selected, rollout.and_then(|r| r.update.as_deref()), None);
        let comparison = choose(
            comparison,
            rollout.and_then(|r| r.current.as_deref()),
            selected.as_deref(),
        );
        (selected, comparison)
    }
}

impl From<Vec<DeploymentRevision>> for History {
    fn from(items: Vec<DeploymentRevision>) -> Self {
        Self {
            rows: items
                .into_iter()
                .map(|item| Revision {
                    name: item.name,
                    revision: item.revision.map(|n| n.to_string()),
                    description: item.change_cause,
                    created_at: None,
                    comparison: Some(item.pod_template_yaml),
                })
                .collect(),
            ..Self::default()
        }
    }
}

impl From<StatefulSetRevisions> for History {
    fn from(items: StatefulSetRevisions) -> Self {
        Self {
            rollout: Some(Rollout {
                current: items.current_revision,
                update: items.update_revision,
            }),
            truncated: items.truncated,
            forbidden: items.forbidden,
            rows: items
                .revisions
                .into_iter()
                .map(|item| Revision {
                    name: item.name,
                    revision: item.revision,
                    description: None,
                    created_at: item.created_at,
                    comparison: item.images,
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubecove_lib::models::StatefulSetRevision;

    #[test]
    fn rollout_names_take_precedence_over_row_order_but_not_user_choices() {
        let history = History::from(StatefulSetRevisions {
            current_revision: Some("ledger-10".into()),
            update_revision: Some("ledger-12".into()),
            revisions: [13, 12, 11, 10]
                .into_iter()
                .map(|number| StatefulSetRevision {
                    name: format!("ledger-{number}"),
                    revision: Some(number.to_string()),
                    created_at: None,
                    images: None,
                })
                .collect(),
            truncated: false,
            forbidden: false,
        });
        assert_eq!(
            history.selection(None, None),
            (Some("ledger-12".into()), Some("ledger-10".into()))
        );
        assert_eq!(
            history.selection(Some("ledger-11"), Some("ledger-13")),
            (Some("ledger-11".into()), Some("ledger-13".into()))
        );
        assert_eq!(
            history.selection(Some("ledger-10"), Some("gone")),
            (Some("ledger-10".into()), Some("ledger-13".into()))
        );
    }
}
