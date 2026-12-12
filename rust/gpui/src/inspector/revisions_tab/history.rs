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
    pub status: Option<String>,
    pub truncated: bool,
    pub forbidden: bool,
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
            status: Some(format!(
                "Current · {} | Update · {}",
                items.current_revision.as_deref().unwrap_or("Unknown"),
                items.update_revision.as_deref().unwrap_or("Unknown")
            )),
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
