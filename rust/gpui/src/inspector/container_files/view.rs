//! The directory list and the transfer of the Container files section.

use super::super::Inspector;
use super::super::controls::{Variant, button};
use super::super::detail::ResourceDetail;
use super::super::details_tab::{SectionId, section_link};
use super::super::port_forward_rows::xs_button;
use super::super::windowed::Windowed;
use super::super::{area, preferences::format_timestamp, timestamp_text::with_tooltip};
use super::transfer::Transfer;
use super::{ContainerFiles, model};
use crate::focus_reveal::RevealFocusExt;
use crate::preferences::TimestampTimezone;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui::{self, Tone};
use gpui_kit::base::A11yDisabledExt;
use gpui_kit::component::{input::Input, select::Select};
use gpui_kit::{AnyElement, Context, Div, Entity, SharedString, Window, div, prelude::*, px};
use kubecove_lib::models::{
    AppError, AppErrorKind, ContainerFileEntry, ContainerFileKind, ContainerFilesListing,
    ContainerTransferState, MAX_CONTAINER_TRANSFER_BYTES, RbacAccessReviewTarget,
};
use std::rc::Rc;

const ROW_HEIGHT: f32 = 28.;
/// What the detail pane puts around the rows: its border and padding, then those of the section
/// and of the list.
const LIST_INSET: f32 = 53.;
/// Longer lists only build the rows in view. A directory read returns up to 2,000.
const WHOLE_LIST: usize = 100;

/// An error with a title, which assistive technology announces.
pub(super) fn alert(id: &'static str, title: String, message: String) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .role(gpui_kit::Role::Alert)
        .aria_label(title.clone())
        .aria_description(message.clone())
        .flex()
        .flex_col()
        .gap(px(4.))
        .w_full()
        .min_w_0()
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::destructive().opacity(0.4))
        .bg(Tokens::destructive().opacity(0.1))
        .text_color(Tokens::destructive())
        .child(ui::semibold(ui::xs(title)).w_full().min_w_0())
        .child(ui::xs(message).w_full().min_w_0())
}

pub(super) fn busy(id: &'static str, text: String) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .role(gpui_kit::Role::Status)
        .aria_label(text.clone())
        .flex()
        .items_center()
        .gap(px(8.))
        .py(px(8.))
        .child(ui::spinner(14., Tokens::muted_foreground()))
        .child(ui::muted(ui::xs(text)))
}

pub(super) fn section(
    inspector: &Inspector,
    detail: &ResourceDetail,
    files: &ContainerFiles,
    pane_width: f32,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let blocked = if files.replaced(detail) {
        Some("A different Pod has this name now. Open it again to see its files.")
    } else if files.pod.uid.is_none() {
        Some("Files are available once this Pod's details are loaded.")
    } else if files.containers.is_empty() {
        Some("This Pod has no container to read files from.")
    } else {
        None
    };
    let content = match blocked {
        Some(text) => vec![area::note("container-files-blocked", text.to_owned())],
        None => browser(inspector, detail, files, pane_width, cx),
    };
    let transfer = files.transfer.as_ref();
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap(px(12.))
        .children(transfer.map(|transfer| {
            let same = transfer.progress.target.container == files.container;
            transfer_region(transfer, same && blocked.is_none(), cx)
        }))
        .children(content)
        .into_any_element()
}

fn browser(
    inspector: &Inspector,
    detail: &ResourceDetail,
    files: &ContainerFiles,
    pane_width: f32,
    cx: &mut Context<Inspector>,
) -> Vec<AnyElement> {
    let limit = model::size(MAX_CONTAINER_TRANSFER_BYTES);
    let mut about = format!("One transfer can copy up to {limit}.");
    if !files.opened {
        about.insert_str(0, "Browsing runs a read command in the container. ");
    }
    let mut children = vec![
        toolbar(files, cx),
        area::note("container-files-note", about),
    ];
    children.extend(files.problem.clone().map(|message| {
        let title = "Could not pick a file".to_owned();
        alert("container-files-problem", title, message).into_any_element()
    }));
    let loading = inspector
        .loading
        .phase("container-files", files.read.is_some());
    if loading.shown() {
        let text = "Reading the directory".to_owned();
        children.push(busy("container-files-loading", text).into_any_element());
    }
    if let Some(error) = &files.failure {
        children.push(read_error(inspector, detail, files, error, cx));
    }
    if let Some(listing) = &files.listing {
        let timezone = inspector.persisted.preferences.timestamp_timezone;
        let columns = Columns::fitting(pane_width - LIST_INSET);
        children.extend(directory(files, listing, columns, timezone, cx));
    }
    children
}

fn field(label: &'static str, control: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap(px(4.))
        .child(ui::muted(ui::xs(label)))
        .child(control)
}

fn action(
    id: &'static str,
    icon: Option<&str>,
    label: &'static str,
    disabled: bool,
    run: impl Fn(&mut Inspector, &mut Window, &mut Context<Inspector>) + 'static,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    button(Variant::Outline, 28., disabled)
        .children(icon.map(|icon| ui::icon(icon, 14., Tokens::foreground())))
        .child(label)
        .id(id)
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label(label)
        .when(!disabled, |button| {
            button.on_click(cx.listener(move |this, _, window, cx| run(this, window, cx)))
        })
        .a11y_disabled(disabled)
        .into_any_element()
}

fn toolbar(files: &ContainerFiles, cx: &mut Context<Inspector>) -> AnyElement {
    let container = div()
        .id("container-files-container")
        .test_support()
        .aria_label("File container")
        .aria_description(files.container.clone())
        .child(
            Select::new(&files.picker)
                .disabled(files.transferring())
                .id("container-files-picker")
                .h(px(28.))
                .text_xs(),
        );
    let bar = div()
        .flex()
        .flex_wrap()
        .items_end()
        .gap(px(8.))
        .child(field("Container", container).w(px(160.)));
    if !files.opened {
        let browse = |this: &mut Inspector, window: &mut Window, cx: &mut Context<Inspector>| {
            this.open_container_directory("/".to_owned(), window, cx);
        };
        let icon = Some("folder-open");
        return bar
            .child(action(
                "container-files-open",
                icon,
                "Browse files",
                false,
                browse,
                cx,
            ))
            .into_any_element();
    }
    let path = Input::new(&files.path)
        .h(px(28.))
        .text_xs()
        .id("container-files-path")
        .aria_label("Container path");
    let upload_disabled = files.listing.is_none() || !files.can_review();
    bar.child(field("Path", path).flex_1().min_w(px(160.)))
        .child(action(
            "container-files-read",
            None,
            "Read directory",
            files.read.is_some(),
            |this, window, cx| this.read_typed_directory(window, cx),
            cx,
        ))
        .child(action(
            "container-files-upload",
            Some("upload"),
            "Upload file",
            upload_disabled,
            |this, window, cx| this.pick_container_upload(window, cx),
            cx,
        ))
        .into_any_element()
}

/// The read's error. A container without tools links to the debug containers, and a denied read
/// to the permission it needs.
fn read_error(
    inspector: &Inspector,
    detail: &ResourceDetail,
    files: &ContainerFiles,
    error: &AppError,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let title = model::read_error_title(error, &files.requested);
    let next = match error.kind {
        AppErrorKind::UnsupportedOperation => Some(section_link(
            "container-files-debug".to_owned(),
            "Add one under",
            SectionId::DebugContainers,
            &detail.sections.controls,
            cx,
        )),
        AppErrorKind::Forbidden => Some(permission(inspector, files, cx)),
        _ => None,
    };
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(alert("container-files-error", title, error.message.clone()))
        .children(next)
        .into_any_element()
}

fn permission(
    inspector: &Inspector,
    files: &ContainerFiles,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let cluster = files.pod.cluster.clone();
    let target = RbacAccessReviewTarget::Resource {
        verb: "create".to_owned(),
        resource: "pods".to_owned(),
        api_group: String::new(),
        namespace: files.pod.namespace.clone(),
        subresource: Some("exec".to_owned()),
        name: Some(files.pod.name.clone()),
    };
    let explanation =
        inspector.denied_access_explanation("container-files-error", &cluster, &target, cx);
    let label = "Inspect required permission";
    div()
        .flex()
        .flex_col()
        .items_start()
        .child(
            xs_button("key-round", label, false)
                .id("container-files-permission")
                .test_support()
                .role(gpui_kit::Role::Button)
                .aria_label(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.inspect_permission(cluster.clone(), target.clone(), window, cx);
                })),
        )
        .child(explanation)
        .into_any_element()
}

/// The columns that fit beside the name. The list never scrolls sideways, because that hides the
/// download buttons. The review states the size again.
#[derive(Clone, Copy)]
struct Columns {
    kind: bool,
    size: bool,
    modified: bool,
}

impl Columns {
    fn fitting(width: f32) -> Self {
        Self {
            kind: width >= 240.,
            size: width >= 320.,
            modified: width >= 500.,
        }
    }
}

fn columns(
    shown: Columns,
    name: AnyElement,
    kind: AnyElement,
    size: AnyElement,
    modified: AnyElement,
) -> Div {
    let cell = |width: f32, content: AnyElement| div().flex_none().w(px(width)).child(content);
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(ROW_HEIGHT))
        .px(px(8.))
        .child(div().flex_1().min_w_0().child(name))
        .when(shown.kind, |row| row.child(cell(88., kind)))
        .when(shown.size, |row| row.child(cell(64., size)))
        .when(shown.modified, |row| row.child(cell(136., modified)))
}

fn directory(
    files: &ContainerFiles,
    listing: &Rc<ContainerFilesListing>,
    shown: Columns,
    timezone: TimestampTimezone,
    cx: &mut Context<Inspector>,
) -> Vec<AnyElement> {
    let can_review = files.can_review();
    let caption = |text: &'static str| ui::muted(ui::xs(text)).into_any_element();
    let header = columns(
        shown,
        caption("Name"),
        caption("Type"),
        caption("Size"),
        caption("Modified"),
    )
    // The width of the download button.
    .child(div().flex_none().size(px(24.)))
    .border_b_1()
    .border_color(Tokens::border());
    let entity = cx.entity();
    let up = listing
        .parent
        .clone()
        .map(|parent| parent_row(shown, parent, &entity));
    let rows = if listing.entries.len() > WHOLE_LIST {
        let listing = Rc::clone(listing);
        Windowed::uniform_rows(listing.entries.len(), ROW_HEIGHT, move |index, _, _| {
            let entry = &listing.entries[index];
            entry_row(&listing.path, entry, shown, can_review, timezone, &entity)
        })
    } else {
        let row = |entry: &ContainerFileEntry| {
            entry_row(&listing.path, entry, shown, can_review, timezone, &entity)
        };
        div()
            .flex()
            .flex_col()
            .children(listing.entries.iter().map(row))
    };
    let list = div()
        .id("container-files-list")
        .test_support()
        .role(gpui_kit::Role::Group)
        .aria_label(format!("Files in {}", listing.path))
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::border())
        // The opened row goes away, so the list keeps the keyboard focus.
        .track_focus(&files.list_focus)
        .tab_index(0)
        .focus_visible(|list| list.border_color(Tokens::ring()))
        .child(
            div()
                // Another directory starts at its top.
                .id(SharedString::from(format!(
                    "container-files-rows:{}",
                    listing.path
                )))
                .max_h(px(320.))
                .overflow_y_scroll()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(header)
                        .children(up)
                        .child(rows),
                )
                .reveal_focus(),
        );
    let mut children = vec![list.into_any_element()];
    if listing.entries.is_empty() {
        let text = "This directory is empty".to_owned();
        children.push(area::note("container-files-empty", text));
    }
    if listing.truncated {
        let text = "Only the first 2,000 entries are shown".to_owned();
        children.push(area::note("container-files-truncated", text));
    }
    let note = listing.note.clone();
    children.extend(note.map(|text| area::note("container-files-list-note", text)));
    children
}

/// A directory name, which opens it.
fn directory_button(name: &str, path: String, entity: &Entity<Inspector>) -> AnyElement {
    let entity = entity.clone();
    div()
        .id(SharedString::from(format!("container-file-open:{name}")))
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label(name.to_owned())
        .flex()
        .items_center()
        .gap(px(6.))
        .min_w_0()
        .rounded(px(4.))
        .cursor_pointer()
        .hover(|name| name.bg(Tokens::muted()))
        .child(ui::icon("folder", 14., Tokens::muted_foreground()))
        .child(ui::medium(ui::xs(name.to_owned())).truncate())
        .on_click(move |_, window, cx| {
            entity.update(cx, |this, cx| {
                this.open_listed_directory(path.clone(), window, cx);
            });
        })
        .into_any_element()
}

fn parent_row(shown: Columns, parent: String, entity: &Entity<Inspector>) -> AnyElement {
    let blank = || div().into_any_element();
    let name = directory_button("..", parent, entity);
    columns(shown, name, blank(), blank(), blank()).into_any_element()
}

fn entry_row(
    directory: &str,
    entry: &ContainerFileEntry,
    shown: Columns,
    can_review: bool,
    timezone: TimestampTimezone,
    entity: &Entity<Inspector>,
) -> AnyElement {
    let kind = model::kind(entry.kind);
    let muted = |text: String| ui::muted(ui::xs(text)).truncate().into_any_element();
    let name = if entry.kind == ContainerFileKind::Directory {
        directory_button(&entry.name, model::child(directory, &entry.name), entity)
    } else {
        // Lines up with the names behind a folder icon.
        ui::xs(entry.name.clone())
            .pl(px(20.))
            .truncate()
            .into_any_element()
    };
    // A narrow pane cuts the name, and the copy depends on the right one.
    let name = with_tooltip(
        format!("container-file-name:{}", entry.name),
        Some(entry.name.clone()),
        name,
    );
    let modified = entry.modified_at.as_deref().map(|value| {
        format_timestamp(value, timezone, "%Y-%m-%d %H:%M").unwrap_or_else(|| value.to_owned())
    });
    let download = if model::downloadable(entry.kind) {
        download_button(&entry.name, can_review, entity)
    } else {
        div().flex_none().size(px(24.)).into_any_element()
    };
    columns(
        shown,
        name,
        muted(kind.to_owned()),
        muted(entry.size.map(model::size).unwrap_or_default()),
        muted(modified.unwrap_or_default()),
    )
    .child(download)
    .id(SharedString::from(format!("container-file:{}", entry.name)))
    .test_support()
    .role(gpui_kit::Role::Group)
    .aria_label(entry.name.clone())
    .aria_description(kind)
    .into_any_element()
}

fn download_button(name: &str, enabled: bool, entity: &Entity<Inspector>) -> AnyElement {
    let entity = entity.clone();
    let label = format!("Download {name}");
    let entry = name.to_owned();
    button(Variant::Ghost, 24., !enabled)
        .w(px(24.))
        .px(px(0.))
        .child(ui::icon("download", 14., Tokens::foreground()))
        .id(SharedString::from(format!(
            "container-file-download:{name}"
        )))
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label(label)
        .when(enabled, |button| {
            button.on_click(move |_, window, cx| {
                entity.update(cx, |this, cx| {
                    this.review_container_download(&entry, window, cx);
                });
            })
        })
        .a11y_disabled(!enabled)
        .into_any_element()
}

fn tone(state: ContainerTransferState) -> Tone {
    match state {
        ContainerTransferState::Copying
        | ContainerTransferState::Verifying
        | ContainerTransferState::Cancelled => Tone::Neutral,
        ContainerTransferState::Completed => Tone::Success,
        ContainerTransferState::Failed => Tone::Error,
        ContainerTransferState::Unconfirmed => Tone::Warning,
    }
}

/// `readable` says whether the section can still read the transfer's directory.
fn transfer_region(transfer: &Transfer, readable: bool, cx: &mut Context<Inspector>) -> AnyElement {
    let progress = &transfer.progress;
    let title = model::transfer_title(progress);
    let status = model::transfer_status(progress);
    let detail = model::transfer_detail(progress).map(str::to_owned);
    // A copy without a matching checksum is complete but not proven, which color must not hide.
    let unverified = progress
        .verification
        .as_ref()
        .is_some_and(|item| !item.verified);
    let tone = if unverified {
        Tone::Warning
    } else {
        tone(progress.state)
    };
    let action = match &transfer.run {
        Some(run) => Some(cancel_button(run.stopping(), cx)),
        None if readable && progress.state == ContainerTransferState::Unconfirmed => {
            Some(check_button(model::parent(&progress.path).to_owned(), cx))
        }
        None => None,
    };
    let warnings = progress.warnings.iter().enumerate().map(|(index, text)| {
        ui::xs(text.clone())
            .w_full()
            .min_w_0()
            .id(SharedString::from(format!(
                "container-transfer-warning:{index}"
            )))
            .test_support()
            .aria_label(text.clone())
    });
    div()
        .id("container-transfer")
        .test_support()
        .role(gpui_kit::Role::Group)
        .aria_label("Transfer")
        .flex()
        .flex_col()
        .min_w_0()
        .gap(px(8.))
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::border())
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(
                    ui::medium(ui::xs(title.clone()))
                        .min_w_0()
                        .id("container-transfer-title")
                        .test_support()
                        .aria_label(title),
                )
                .child(
                    ui::status_badge(tone, status.clone())
                        .id("container-transfer-status")
                        .test_support()
                        .role(gpui_kit::Role::Status)
                        .aria_label(status),
                ),
        )
        .child(area::note(
            "container-transfer-container",
            format!("Container {}", progress.target.container),
        ))
        .children(detail.map(|text| {
            ui::xs(text.clone())
                .w_full()
                .min_w_0()
                .id("container-transfer-detail")
                .test_support()
                .aria_label(text)
        }))
        .children(warnings)
        .when(transfer.run.is_some(), |region| {
            let text = "Leaving this Pod cancels the transfer.".to_owned();
            region.child(area::note("container-transfer-note", text))
        })
        .children(action.map(|action| div().flex().child(action)))
        .into_any_element()
}

fn cancel_button(cancelling: bool, cx: &mut Context<Inspector>) -> AnyElement {
    button(Variant::Outline, 24., cancelling)
        .id("container-transfer-cancel")
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label("Cancel transfer")
        .child("Cancel transfer")
        .when(!cancelling, |button| {
            button.on_click(cx.listener(|this, _, _, cx| this.cancel_container_transfer(cx)))
        })
        .a11y_disabled(cancelling)
        .into_any_element()
}

/// An unconfirmed upload is never sent again. The directory shows whether the file is there.
fn check_button(directory: String, cx: &mut Context<Inspector>) -> AnyElement {
    let label = "Read the directory again";
    button(Variant::Outline, 24., false)
        .id("container-transfer-check")
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label(label)
        .child(label)
        .on_click(cx.listener(move |this, _, window, cx| {
            this.open_container_directory(directory.clone(), window, cx);
        }))
        .into_any_element()
}
