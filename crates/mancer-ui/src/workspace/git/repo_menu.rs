use super::file_graph::ahead_behind;
use super::*;

pub(super) fn repo_head(
    repo: &GitRepoInfo,
    status: Option<&GitStatus>,
    open: bool,
    busy: bool,
    cx: &mut Context<Desk>,
) -> gpui::Stateful<gpui::Div> {
    let repo_name = repo.repo.clone();
    let branch = status
        .map(|row| row.branch.clone())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "HEAD".to_string());
    let counts = status.map(ahead_behind).unwrap_or_default();
    let dirty = status.map(|row| row.files.len()).unwrap_or(0);
    let kind = match repo.kind {
        GitRepoKind::Root => "root",
        GitRepoKind::Submodule => "submodule",
        GitRepoKind::Nested => "nested",
    };
    let title = if repo.name.is_empty() {
        kind.to_string()
    } else {
        format!("{} · {kind}", repo.name)
    };
    let toggle_repo = repo_name.clone();
    let branch_repo = repo_name.clone();
    let sync_repo = repo_name.clone();
    let menu_repo = repo_name.clone();
    let key = repo_key(&repo.repo);
    let desk_handle = cx.entity();

    let row_id = repo_element_id(&repo.repo);
    let selector = row_id.to_string();
    h_flex()
        .id(row_id)
        .debug_selector(move || selector)
        .w_full()
        .px_2()
        .py_1()
        .items_center()
        .gap_1()
        .child(
            button(format!("git-open-{key}"))
                .label(if open { "v" } else { ">" })
                .small()
                .ghost()
                .on_click(cx.listener(move |desk, _, window, cx| {
                    desk.git_act(GitUi::ToggleRepo(toggle_repo.clone()), window, cx);
                })),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .text_sm()
                .child(title),
        )
        .child(
            button(format!("git-branch-{key}"))
                .label(format!("{branch}{counts}"))
                .small()
                .ghost()
                .disabled(busy)
                .on_click(cx.listener(move |desk, _, window, cx| {
                    desk.git_act(GitUi::Branches(branch_repo.clone()), window, cx);
                })),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(dirty.to_string()),
        )
        .child(
            button(format!("git-sync-{key}"))
                .label("Sync")
                .small()
                .ghost()
                .disabled(busy)
                .on_click(cx.listener(move |desk, _, window, cx| {
                    desk.git_act(GitUi::Sync(sync_repo.clone()), window, cx);
                })),
        )
        .child(overflow_menu(&key, menu_repo, desk_handle))
}

pub(super) fn overflow_menu(key: &str, repo: String, desk: Entity<Desk>) -> impl IntoElement {
    let id = format!("git-more-{key}");
    button(id)
        .label("...")
        .small()
        .ghost()
        .dropdown_menu(move |menu, _, _| {
            let menu = add_menu_item(menu, "Fetch", GitUi::Fetch(repo.clone()), desk.clone());
            let menu = add_menu_item(menu, "Pull", GitUi::Pull(repo.clone()), desk.clone());
            let menu = add_menu_item(menu, "Push", GitUi::Push(repo.clone()), desk.clone());
            let menu = add_menu_item(
                menu,
                "Stage All",
                GitUi::Stage(repo.clone(), Vec::new()),
                desk.clone(),
            );
            add_menu_item(
                menu,
                "Unstage All",
                GitUi::Unstage(repo.clone(), Vec::new()),
                desk.clone(),
            )
        })
}

pub(super) fn add_menu_item(
    menu: gpui_kit::component::menu::PopupMenu,
    label: &'static str,
    action: GitUi,
    desk: Entity<Desk>,
) -> gpui_kit::component::menu::PopupMenu {
    menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
        let action = action.clone();
        desk.update(cx, |desk, cx| desk.git_act(action, window, cx));
    }))
}

pub(super) fn commit_box(
    repo: &GitRepoInfo,
    status: Option<&GitStatus>,
    message: &Entity<TextareaState>,
    desk: &Desk,
    cx: &mut Context<Desk>,
) -> gpui::Div {
    let key = repo_key(&repo.repo);
    let generating = desk.git.generating.contains(&repo.repo);
    let busy = desk.git.busy.contains(&repo.repo);
    let repo_commit = repo.repo.clone();
    let repo_sync = repo.repo.clone();
    let repo_amend = repo.repo.clone();
    let repo_ai = repo.repo.clone();
    let desk_handle = cx.entity();
    let _ = status;
    let ai: AnyElement = if generating {
        div().px_1().child(Spinner::new()).into_any_element()
    } else {
        button(format!("git-ai-{key}"))
            .label("AI")
            .small()
            .ghost()
            .disabled(busy)
            .on_click(cx.listener(move |desk, _, window, cx| {
                desk.git_act(GitUi::Generate(repo_ai.clone()), window, cx);
            }))
            .into_any_element()
    };
    v_flex().px_2().py_1().gap_1().child(
        h_flex()
            .gap_1()
            .items_start()
            .child(div().flex_1().min_w(px(0.)).child(primary_input(
                message.clone(),
                Textarea::new(message).small(),
            )))
            .child(ai)
            .child(
                button(format!("git-commit-{key}"))
                    .label("Commit")
                    .small()
                    .primary()
                    .disabled(busy)
                    .dropdown_menu(move |menu, _, _| {
                        let desk_commit = desk_handle.clone();
                        let desk_sync = desk_handle.clone();
                        let desk_amend = desk_handle.clone();
                        let commit_repo = repo_commit.clone();
                        let sync_repo = repo_sync.clone();
                        let amend_repo = repo_amend.clone();
                        menu.item(PopupMenuItem::new("Commit").on_click(move |_, window, cx| {
                            desk_commit.update(cx, |desk, cx| {
                                desk.git_act(
                                    GitUi::Commit {
                                        repo: commit_repo.clone(),
                                        amend: false,
                                        and_sync: false,
                                    },
                                    window,
                                    cx,
                                );
                            });
                        }))
                        .item(PopupMenuItem::new("Commit and Sync").on_click(
                            move |_, window, cx| {
                                desk_sync.update(cx, |desk, cx| {
                                    desk.git_act(
                                        GitUi::Commit {
                                            repo: sync_repo.clone(),
                                            amend: false,
                                            and_sync: true,
                                        },
                                        window,
                                        cx,
                                    );
                                });
                            },
                        ))
                        .item(PopupMenuItem::new("Amend").on_click(move |_, window, cx| {
                            desk_amend.update(cx, |desk, cx| {
                                desk.git_act(
                                    GitUi::Commit {
                                        repo: amend_repo.clone(),
                                        amend: true,
                                        and_sync: false,
                                    },
                                    window,
                                    cx,
                                );
                            });
                        }))
                    }),
            ),
    )
}

pub(super) fn branch_menu(
    repo: &str,
    key: &str,
    query: &str,
    branch_query: &Entity<InputState>,
    branches: &[GitBranch],
    cx: &mut Context<Desk>,
) -> gpui::Div {
    let needle = query.to_ascii_lowercase();
    let mut column = v_flex().px_2().pb_2().gap_1().child(primary_input(
        branch_query.clone(),
        Input::new(branch_query).small(),
    ));
    let mut shown = 0;
    for branch in branches {
        if !needle.is_empty() && !branch.name.to_ascii_lowercase().contains(&needle) {
            continue;
        }
        if shown == BRANCH_LIMIT {
            break;
        }
        shown += 1;
        let name = branch.name.clone();
        let repo_name = repo.to_string();
        let mark = if branch.current {
            "current"
        } else if branch.remote {
            "remote"
        } else {
            "local"
        };
        column = column.child(
            button(format!("git-checkout-{key}-{shown}"))
                .label(format!("{name} · {mark}"))
                .small()
                .ghost()
                .selected(branch.current)
                .on_click(cx.listener(move |desk, _, window, cx| {
                    desk.git_act(
                        GitUi::Checkout {
                            repo: repo_name.clone(),
                            name: name.clone(),
                            create: false,
                        },
                        window,
                        cx,
                    );
                })),
        );
    }
    let create_repo = repo.to_string();
    let create_name = query.trim().to_string();
    let can_create = valid_git_ref(&create_name);
    column.child(
        button(format!("git-create-{key}"))
            .label("Create branch")
            .small()
            .outline()
            .disabled(!can_create)
            .on_click(cx.listener(move |desk, _, window, cx| {
                desk.git_act(
                    GitUi::Checkout {
                        repo: create_repo.clone(),
                        name: create_name.clone(),
                        create: true,
                    },
                    window,
                    cx,
                );
            })),
    )
}

pub(super) fn commit_row(
    commit: &GitGraphCommit,
    lane_count: u16,
    colors: &[gpui::Hsla],
    repo: &str,
    desk: &Entity<Desk>,
    cx: &mut Context<Desk>,
) -> gpui::Div {
    let sha = commit.sha.clone();
    let repo = repo.to_string();
    let desk = desk.clone();
    let mut refs = h_flex().gap_1().flex_none();
    for (index, name) in commit.refs.iter().enumerate() {
        refs = refs.child(
            div()
                .px_1()
                .rounded_sm()
                .text_xs()
                .bg(cx.theme().secondary)
                .child(name.clone())
                .id(format!("git-ref-{sha}-{index}")),
        );
    }
    h_flex()
        .w_full()
        .px_2()
        .items_center()
        .gap_2()
        .child(super::super::git_graph::lane_mark(
            commit, lane_count, colors,
        ))
        .child(
            div()
                .id(format!("git-commit-{sha}"))
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .text_xs()
                .cursor_pointer()
                .on_click(move |_, window, cx| {
                    let sha = sha.clone();
                    let repo = repo.clone();
                    desk.update(cx, |desk, cx| {
                        desk.git_act(GitUi::DiffCommit { repo, sha }, window, cx);
                    });
                })
                .child(commit.subject.clone()),
        )
        .child(refs)
}

pub(super) fn repo_element_id(repo: &str) -> SharedString {
    if repo.is_empty() {
        "git-repo-root".into()
    } else {
        format!("git-repo-{repo}").into()
    }
}

pub(super) fn repo_key(repo: &str) -> String {
    if repo.is_empty() {
        "root".to_string()
    } else {
        repo.replace('/', "-")
    }
}
