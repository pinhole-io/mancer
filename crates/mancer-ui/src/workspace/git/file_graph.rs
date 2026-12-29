use super::repo_menu::commit_row;
use super::*;

pub(super) fn file_groups(
    repo: &GitRepoInfo,
    status: Option<&GitStatus>,
    cx: &mut Context<Desk>,
) -> gpui::Div {
    let Some(status) = status else {
        return div()
            .px_3()
            .pb_2()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child("Loading changes.");
    };
    let staged: Vec<GitFileChange> = status
        .files
        .iter()
        .filter(|file| file.staged)
        .cloned()
        .collect();
    let unstaged: Vec<GitFileChange> = status
        .files
        .iter()
        .filter(|file| !file.staged)
        .cloned()
        .collect();
    let mut column = v_flex().w_full().pb_1();
    if status.truncated {
        column = column.child(
            div()
                .px_3()
                .text_xs()
                .text_color(cx.theme().warning)
                .child("The file list is truncated."),
        );
    }
    column = column.child(change_group(
        &repo.repo,
        "Staged Changes",
        &staged,
        true,
        cx,
    ));
    column.child(change_group(&repo.repo, "Changes", &unstaged, false, cx))
}

pub(super) fn change_group(
    repo: &str,
    title: &str,
    files: &[GitFileChange],
    staged: bool,
    cx: &mut Context<Desk>,
) -> gpui::Div {
    if files.is_empty() {
        return div();
    }
    let repo_name = repo.to_string();
    let key = repo_key(repo);
    let mut header = h_flex()
        .w_full()
        .px_3()
        .pt_1()
        .items_center()
        .justify_between()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(format!("{title} ({})", files.len())),
        );
    if !staged {
        header = header.child(
            button(format!("git-stage-all-{key}"))
                .label("+")
                .small()
                .ghost()
                .tooltip("Stage all changes")
                .on_click(cx.listener(move |desk, _, window, cx| {
                    desk.git_act(GitUi::Stage(repo_name.clone(), Vec::new()), window, cx);
                })),
        );
    }
    let mut column = v_flex().w_full().child(header);
    for file in files {
        column = column.child(file_row(repo, file, staged, cx));
    }
    column
}

pub(super) fn file_row(
    repo: &str,
    file: &GitFileChange,
    staged: bool,
    cx: &mut Context<Desk>,
) -> gpui::Div {
    let key = format!("{}-{}", repo_key(repo), file_key(&file.path, staged));
    let path = file.path.clone();
    let repo_diff = repo.to_string();
    let path_diff = path.clone();
    let repo_action = repo.to_string();
    let path_action = path.clone();
    let label = match &file.old_path {
        Some(old) => format!("{} → {path}", old),
        None => path.clone(),
    };
    h_flex()
        .w_full()
        .px_3()
        .items_center()
        .gap_1()
        .child(
            div()
                .id(format!("git-file-{key}"))
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .text_xs()
                .cursor_pointer()
                .on_click(cx.listener(move |desk, _, window, cx| {
                    desk.git_act(
                        GitUi::DiffFile {
                            repo: repo_diff.clone(),
                            path: path_diff.clone(),
                            staged,
                        },
                        window,
                        cx,
                    );
                }))
                .child(format!("{} {label}", kind_label(file.kind))),
        )
        .child(if staged {
            button(format!("git-unstage-{key}"))
                .label("Unstage")
                .small()
                .ghost()
                .on_click(cx.listener(move |desk, _, window, cx| {
                    desk.git_act(
                        GitUi::Unstage(repo_action.clone(), vec![path_action.clone()]),
                        window,
                        cx,
                    );
                }))
                .into_any_element()
        } else {
            let discard_repo = repo.to_string();
            let discard_path = file.path.clone();
            h_flex()
                .gap_1()
                .child(
                    button(format!("git-stage-{key}"))
                        .label("Stage")
                        .small()
                        .ghost()
                        .on_click(cx.listener(move |desk, _, window, cx| {
                            desk.git_act(
                                GitUi::Stage(repo_action.clone(), vec![path_action.clone()]),
                                window,
                                cx,
                            );
                        })),
                )
                .child(
                    button(format!("git-discard-{key}"))
                        .label("Discard")
                        .small()
                        .ghost()
                        .on_click(cx.listener(move |desk, _, window, cx| {
                            desk.git_act(
                                GitUi::Discard(discard_repo.clone(), vec![discard_path.clone()]),
                                window,
                                cx,
                            );
                        })),
                )
                .into_any_element()
        })
}

pub(super) fn graph_section(
    state: &Desk,
    desk: &Entity<Desk>,
    cx: &mut Context<Desk>,
) -> gpui::Div {
    let open = state.git.graph_open;
    let graph_repo = state.git.graph_repo.clone();
    let filter = state.git.graph_filter.clone();
    let repos = &state.git.repos;
    let status = &state.git.status;
    let commits = &state.git.commits;
    let lane_count = state.git.lane_count;
    let colors = [
        cx.theme().primary,
        cx.theme().success,
        cx.theme().info,
        cx.theme().warning,
        cx.theme().danger,
    ];
    let mut section = v_flex()
        .w_full()
        .border_t_1()
        .border_color(cx.theme().border)
        .child(
            button("git-graph-toggle")
                .label(if open { "GRAPH  v" } else { "GRAPH  >" })
                .small()
                .ghost()
                .on_click(cx.listener(|desk, _, window, cx| {
                    desk.git_act(GitUi::GraphToggle, window, cx);
                })),
        );
    if !open {
        return section;
    }
    section = section.size_full().min_h(px(0.));
    let mut tools = h_flex().px_2().gap_1().flex_wrap();
    for repo in repos {
        let selected = graph_repo.as_deref() == Some(repo.repo.as_str());
        if repo.kind == GitRepoKind::Nested && !state.git.workspaces_open && !selected {
            continue;
        }
        let name = if repo.name.is_empty() {
            "root".to_string()
        } else {
            repo.name.clone()
        };
        let repo_key_name = repo.repo.clone();
        tools = tools.child(
            button(format!("git-graph-repo-{}", repo_key(&repo.repo)))
                .label(name)
                .small()
                .ghost()
                .selected(selected)
                .on_click(cx.listener(move |desk, _, window, cx| {
                    desk.git_act(GitUi::GraphRepo(repo_key_name.clone()), window, cx);
                })),
        );
    }
    tools = tools
        .child(filter_button("Auto", "auto", &filter, cx))
        .child(filter_button("All", "all", &filter, cx));
    if let Some(repo) = graph_repo.as_deref()
        && let Some(row) = status.get(repo)
        && valid_git_ref(&row.branch)
    {
        let filter_name = format!("branch:{}", row.branch);
        let label = row.branch.clone();
        tools = tools.child(filter_button(&label, &filter_name, &filter, cx));
    }
    section = section.child(
        tools
            .child(div().flex_1())
            .child(graph_actions(graph_repo.clone(), cx)),
    );
    let mut rows = div()
        .id("git-graph-rows")
        .w_full()
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .flex()
        .flex_col();
    for commit in commits {
        rows = rows.child(commit_row(
            commit,
            lane_count,
            &colors,
            graph_repo.as_deref().unwrap_or(""),
            desk,
            cx,
        ));
    }
    if commits.is_empty() {
        rows = rows.child(
            div()
                .px_3()
                .py_2()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("No commits in this view."),
        );
    }
    section.child(rows)
}

pub(super) fn filter_button(
    label: &str,
    filter: &str,
    current: &str,
    cx: &mut Context<Desk>,
) -> impl IntoElement {
    let next = filter.to_string();
    let id = format!("git-graph-filter-{filter}");
    button(id)
        .label(label.to_string())
        .small()
        .ghost()
        .selected(current == filter)
        .on_click(cx.listener(move |desk, _, window, cx| {
            desk.git_act(GitUi::GraphFilter(next.clone()), window, cx);
        }))
}

pub(super) fn graph_actions(repo: Option<String>, cx: &mut Context<Desk>) -> gpui::Div {
    let repo = repo.unwrap_or_default();
    let fetch = repo.clone();
    let pull = repo.clone();
    let push = repo.clone();
    h_flex()
        .gap_1()
        .child(
            icon_button("git-graph-fetch")
                .icon(IconName::RotateCw)
                .small()
                .ghost()
                .tooltip("Fetch")
                .accessibility_label("Fetch")
                .on_click(cx.listener(move |desk, _, window, cx| {
                    desk.git_act(GitUi::Fetch(fetch.clone()), window, cx);
                })),
        )
        .child(
            icon_button("git-graph-pull")
                .icon(IconName::ArrowDown)
                .small()
                .ghost()
                .tooltip("Pull")
                .accessibility_label("Pull")
                .on_click(cx.listener(move |desk, _, window, cx| {
                    desk.git_act(GitUi::Pull(pull.clone()), window, cx);
                })),
        )
        .child(
            icon_button("git-graph-push")
                .icon(IconName::ArrowUp)
                .small()
                .ghost()
                .tooltip("Push")
                .accessibility_label("Push")
                .on_click(cx.listener(move |desk, _, window, cx| {
                    desk.git_act(GitUi::Push(push.clone()), window, cx);
                })),
        )
        .child(
            icon_button("git-graph-refresh")
                .icon(IconName::RefreshCw)
                .small()
                .ghost()
                .tooltip("Refresh")
                .accessibility_label("Refresh")
                .on_click(cx.listener(|desk, _, window, cx| {
                    desk.git_act(GitUi::Refresh, window, cx);
                })),
        )
}

pub(super) fn file_key(path: &str, staged: bool) -> String {
    let side = if staged { "s" } else { "w" };
    format!("{side}-{}", path.replace('/', "-"))
}

pub(super) fn kind_label(kind: GitChangeKind) -> &'static str {
    match kind {
        GitChangeKind::Added => "A",
        GitChangeKind::Modified => "M",
        GitChangeKind::Deleted => "D",
        GitChangeKind::Renamed => "R",
        GitChangeKind::Copied => "C",
        GitChangeKind::Untracked => "U",
        GitChangeKind::Conflict => "!",
        GitChangeKind::TypeChange => "T",
    }
}

pub(super) fn ahead_behind(status: &GitStatus) -> String {
    let mut text = String::new();
    if status.ahead > 0 {
        text.push_str(&format!(" +{}", status.ahead));
    }
    if status.behind > 0 {
        text.push_str(&format!(" -{}", status.behind));
    }
    text
}
