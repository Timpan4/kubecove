//! The text of the open project: what is on disk, what the previews use, and edits that no preview
//! has used yet. `KubeCove` never writes these files, so an edit lives only here.

use super::text;
use kubecove_lib::models::{
    MANIFEST_PROJECT_MAX_BYTES, MANIFEST_PROJECT_MAX_FILE_BYTES, PlanInputFile,
};
use std::collections::BTreeMap;

pub(super) struct Draft {
    /// As the last read found it on disk. A file that differs from it is edited.
    opened: Vec<PlanInputFile>,
    /// What every preview, comparison and Plan sends.
    files: Vec<PlanInputFile>,
    /// Edits that no preview has used yet.
    edits: BTreeMap<String, String>,
}

/// What changed on disk since the last read.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Reread {
    pub(super) changed: Vec<String>,
    /// Changed files that also have an edit here. The edit stays.
    pub(super) kept: Vec<String>,
}

fn find<'a>(files: &'a [PlanInputFile], path: &str) -> Option<&'a str> {
    let file = files.iter().find(|file| file.path == path)?;
    Some(&file.content)
}

impl Draft {
    pub(super) fn new(files: Vec<PlanInputFile>) -> Self {
        Self {
            opened: files.clone(),
            files,
            edits: BTreeMap::new(),
        }
    }

    pub(super) fn files(&self) -> &[PlanInputFile] {
        &self.files
    }

    pub(super) fn has(&self, path: &str) -> bool {
        find(&self.opened, path).is_some()
    }

    /// The text to edit.
    pub(super) fn text(&self, path: &str) -> Option<&str> {
        let edit = self.edits.get(path).map(String::as_str);
        edit.or_else(|| find(&self.files, path))
    }

    pub(super) fn changed(&self, path: &str) -> bool {
        self.text(path) != find(&self.opened, path)
    }

    pub(super) fn any_changed(&self) -> bool {
        self.files.iter().any(|file| self.changed(&file.path))
    }

    /// Whether a preview is needed before anything uses the edits.
    pub(super) fn pending(&self) -> bool {
        !self.edits.is_empty()
    }

    pub(super) fn edit(&mut self, path: &str, text: &str) {
        match find(&self.files, path) {
            Some(current) if current == text => {
                self.edits.remove(path);
            }
            Some(_) => {
                self.edits.insert(path.to_owned(), text.to_owned());
            }
            None => {}
        }
    }

    /// Goes back to the text on disk, and returns it.
    pub(super) fn discard(&mut self, path: &str) -> Option<String> {
        let opened = find(&self.opened, path)?.to_owned();
        self.edit(path, &opened);
        Some(opened)
    }

    /// Uses the edits from now on, or says why they cannot be used.
    pub(super) fn commit(&mut self) -> Result<(), String> {
        let mut files = self.files.clone();
        for file in &mut files {
            if let Some(edit) = self.edits.get(&file.path) {
                file.content.clone_from(edit);
            }
        }
        limit(&files)?;
        self.files = files;
        self.edits.clear();
        Ok(())
    }

    /// Takes what is on disk now. An edited file keeps its edit, so no work is lost. Nothing
    /// changes on an error.
    pub(super) fn reread(&mut self, read: Vec<PlanInputFile>) -> Result<Reread, String> {
        let changed = text::changed_files(&self.opened, &read);
        let edited = |path: &&String| self.changed(path);
        let kept: Vec<String> = changed.iter().filter(edited).cloned().collect();
        if let Some(gone) = kept.iter().find(|path| find(&read, path).is_none()) {
            return Err(format!(
                "{gone} is no longer on disk, but it has an edit here. Discard the edit first."
            ));
        }
        let mut files = read.clone();
        for file in &mut files {
            let previewed = find(&self.files, &file.path);
            if previewed != find(&self.opened, &file.path)
                && let Some(previewed) = previewed
            {
                previewed.clone_into(&mut file.content);
            }
        }
        limit(&files)?;
        self.opened = read;
        self.files = files;
        self.edits
            .retain(|path, edit| find(&self.files, path).is_some_and(|text| text != edit));
        Ok(Reread { changed, kept })
    }
}

/// The backend refuses a larger project. An edit can grow past the limits of the reader.
fn limit(files: &[PlanInputFile]) -> Result<(), String> {
    let mut total = 0;
    for file in files {
        if file.content.len() > MANIFEST_PROJECT_MAX_FILE_BYTES {
            return Err(format!(
                "{} is larger than {} KiB.",
                file.path,
                MANIFEST_PROJECT_MAX_FILE_BYTES / 1024
            ));
        }
        total += file.path.len() + file.content.len();
    }
    if total > MANIFEST_PROJECT_MAX_BYTES {
        return Err(format!(
            "This project is larger than {} KiB in total.",
            MANIFEST_PROJECT_MAX_BYTES / 1024
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(items: &[(&str, &str)]) -> Vec<PlanInputFile> {
        let file = |(path, content): &(&str, &str)| PlanInputFile {
            path: (*path).into(),
            content: (*content).into(),
        };
        items.iter().map(file).collect()
    }

    #[test]
    fn an_edit_reaches_a_request_only_after_its_preview() {
        let mut draft = Draft::new(files(&[("a", "1"), ("b", "1")]));
        draft.edit("a", "2");
        assert!(draft.pending() && draft.changed("a"));
        assert_eq!(draft.files(), files(&[("a", "1"), ("b", "1")]));
        draft.commit().unwrap();
        assert!(!draft.pending() && draft.changed("a"));
        assert_eq!(draft.files(), files(&[("a", "2"), ("b", "1")]));
        // Going back is an edit too, so the preview of "2" is stale.
        assert_eq!(draft.discard("a").as_deref(), Some("1"));
        assert!(draft.pending() && !draft.changed("a"));
    }

    #[test]
    fn an_edit_that_is_too_large_leaves_the_previewed_files() {
        let mut draft = Draft::new(files(&[("a", "1")]));
        draft.edit("a", &"x".repeat(MANIFEST_PROJECT_MAX_FILE_BYTES + 1));
        assert!(draft.commit().unwrap_err().starts_with("a is larger"));
        assert!(draft.pending());
        assert_eq!(draft.files(), files(&[("a", "1")]));
    }

    #[test]
    fn a_reread_keeps_edits_and_never_drops_one_silently() {
        let mut draft = Draft::new(files(&[("a", "1"), ("b", "1"), ("c", "1")]));
        draft.edit("a", "mine");
        draft.commit().unwrap();
        draft.edit("b", "pending");
        let read = draft
            .reread(files(&[("a", "disk"), ("b", "1"), ("c", "disk")]))
            .unwrap();
        assert_eq!(read.changed, ["a", "c"]);
        assert_eq!(read.kept, ["a"]);
        assert_eq!(
            draft.files(),
            files(&[("a", "mine"), ("b", "1"), ("c", "disk")])
        );
        assert_eq!(draft.text("b"), Some("pending"));

        assert!(draft.reread(files(&[("b", "1")])).is_err());
        assert_eq!(draft.text("a"), Some("mine"));
        assert_eq!(draft.discard("a").as_deref(), Some("disk"));
    }
}
