use super::meter_row::{choice_row, folder_row};
use super::*;

pub(in super::super) fn open_thread_dialog(desk: Entity<Desk>, window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, move |dialog, _, _| {
        let desk_body = desk.clone();
        let desk_open = desk.clone();
        let desk_close = desk.clone();
        dialog
            .w(px(480.))
            .title("New thread")
            .on_close(move |_, _, cx| {
                desk_close.update(cx, |desk, cx| {
                    desk.cancel_thread_start();
                    cx.notify();
                });
            })
            .content(move |content, _, cx| {
                let body = desk_body.update(cx, |desk, cx| {
                    thread_dialog_body(desk, cx).into_any_element()
                });
                content.child(body)
            })
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().trigger(|button| button.label("Cancel").ghost()))
                    .child(button("thread-open").label("Open").primary().on_click(
                        move |_, window, cx| {
                            desk_open.update(cx, |desk, cx| {
                                desk.confirm_thread_open(window, cx);
                                cx.notify();
                            });
                        },
                    )),
            )
    });
}

pub(super) fn thread_dialog_body(desk: &mut Desk, cx: &mut Context<Desk>) -> impl IntoElement {
    let mode = desk.workspace_mode.clone();
    let remote = desk.workspace_remote;
    let selected_branch = desk.workspace_branch.clone();
    let error = desk.workspace_error.clone();
    let folder = desk.active_folder().map(str::to_owned);
    let base = desk
        .git
        .status
        .get("")
        .map(|status| status.branch.clone())
        .filter(|branch| !branch.is_empty())
        .unwrap_or_else(|| "the current checkout".to_string());
    let branches = desk
        .git
        .branches
        .get("")
        .map(|rows| {
            rows.iter()
                .filter(|branch| !branch.remote && !branch.current)
                .map(|branch| branch.name.clone())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let git_folder = !desk.git.repos.is_empty() || desk.git.status.contains_key("");
    let repos: Vec<(String, String, bool)> = if desk.git.repos.len() < 2 {
        Vec::new()
    } else {
        let explicit = !desk.workspace_repos.is_empty() || desk.git.repos.len() > 8;
        desk.git
            .repos
            .iter()
            .map(|repo| {
                let on = if explicit {
                    desk.workspace_repos.iter().any(|key| key == &repo.repo)
                } else {
                    true
                };
                let name = if repo.name.is_empty() {
                    "root".to_string()
                } else {
                    repo.name.clone()
                };
                (repo.repo.clone(), name, on)
            })
            .collect()
    };

    let mut column = div()
        .id("thread-workspace")
        .w_full()
        .max_h(px(480.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap_2();
    column = column.child(section_label("Folder", cx));
    column = column.child(folder_row(cx, folder.as_deref()));
    column = column.child(section_label("Where should the thread work?", cx));
    column = column.child(choice_row(
        cx,
        "folder",
        "In this folder",
        "Edit the files that are already checked out.",
        &mode,
        true,
    ));
    column = column.child(choice_row(
        cx,
        "branch",
        "On a new branch",
        "Leave this folder unchanged. The thread gets its own copy and a new branch.",
        &mode,
        git_folder || folder.is_none(),
    ));
    column = column.child(choice_row(
        cx,
        "checkout",
        "On an existing branch",
        "The thread gets its own copy of a branch you already have.",
        &mode,
        git_folder || folder.is_none(),
    ));
    if folder.is_some() && !git_folder && !desk.git.error.is_empty() {
        column = column.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("This folder is not a git repository. The thread stays in the folder."),
        );
    }
    if mode == "branch" && git_folder {
        column = column.child(
            div()
                .pl_2()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(format!("The new branch starts from {base}.")),
        );
        column = column.child(
            Checkbox::new("thread-remote")
                .checked(remote)
                .label("Use the latest version on the remote")
                .cursor_pointer()
                .on_click(cx.listener(|desk, _, _, cx| {
                    desk.toggle_workspace_remote();
                    cx.notify();
                })),
        );
    }
    if mode == "checkout" && git_folder {
        if branches.is_empty() {
            column = column.child(
                div()
                    .pl_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("This folder has no other branches."),
            );
        }
        for name in branches {
            let picked = name == selected_branch;
            let choice = name.clone();
            column = column.child(
                button(SharedString::from(format!("thread-branch-{name}")))
                    .label(name)
                    .w_full()
                    .xsmall()
                    .when(picked, |btn| btn.primary())
                    .when(!picked, |btn| btn.outline())
                    .on_click(cx.listener(move |desk, _, _, cx| {
                        desk.select_workspace_branch(choice.clone());
                        cx.notify();
                    })),
            );
        }
    }
    if !repos.is_empty() {
        column = column.child(section_label("Repositories", cx));
        column = column.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("The thread includes each selected repository."),
        );
        for (key, name, on) in repos {
            let repo_key = key.clone();
            column = column.child(
                Checkbox::new(SharedString::from(format!("thread-repo-{key}")))
                    .checked(on)
                    .label(name)
                    .cursor_pointer()
                    .on_click(cx.listener(move |desk, _, _, cx| {
                        desk.toggle_workspace_repo(repo_key.clone());
                        cx.notify();
                    })),
            );
        }
    }
    if !error.is_empty() {
        column = column.child(Alert::error("thread-workspace-error", error));
    }
    column
}

pub(super) fn section_label(text: &'static str, cx: &mut Context<Desk>) -> Div {
    div()
        .pt_1()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}
