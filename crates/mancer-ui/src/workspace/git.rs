//! Source Control state and the Changes view.

use crate::control::{button, icon_button};
use std::collections::{HashMap, HashSet};

use gpui::{
    AnyElement, Context, Entity, SharedString, StatefulInteractiveElement as _, Window, div,
    prelude::*, px,
};
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::diff::DiffState;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Selectable as _, Sizable as _, StyledExt as _,
    h_flex, resizable_panel, v_flex, v_resizable,
};
use mancer_protocol::{
    GitBranch, GitChangeKind, GitFileChange, GitGraphCommit, GitRepoInfo, GitRepoKind, GitStatus,
    valid_git_ref,
};

use crate::clipboard::primary_input;
use crate::desk::Desk;

const BRANCH_LIMIT: usize = 40;

pub(crate) struct GitState {
    pub(crate) message: Entity<TextareaState>,
    pub(crate) branch_query: Entity<InputState>,
    pub(crate) diff_state: Entity<DiffState>,
    pub(crate) folder: String,
    pub(crate) repos: Vec<GitRepoInfo>,
    pub(crate) expanded: HashSet<String>,
    pub(crate) status: HashMap<String, GitStatus>,
    pub(crate) branches: HashMap<String, Vec<GitBranch>>,
    pub(crate) branch_open: Option<String>,
    pub(crate) busy: HashSet<String>,
    pub(crate) generating: HashSet<String>,
    pub(crate) drafts: HashMap<String, String>,
    pub(crate) message_repo: Option<String>,
    pub(crate) pending_message: Option<(String, String)>,
    pub(crate) pending_sync: HashSet<String>,
    pub(crate) error: String,
    pub(crate) workspaces_open: bool,
    pub(crate) graph_open: bool,
    pub(crate) graph_repo: Option<String>,
    pub(crate) graph_filter: String,
    pub(crate) commits: Vec<GitGraphCommit>,
    pub(crate) lane_count: u16,
    pub(crate) diff_text: String,
    pub(crate) diff_title: String,
    pub(crate) diff_error: String,
    pub(crate) diff_synced_sig: u64,
    pub(crate) diff_parse_error: Option<String>,
}

impl GitState {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Desk>) -> Self {
        Self {
            message: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(2, 6)
                    .placeholder("Commit message")
            }),
            branch_query: cx
                .new(|cx| InputState::new(window, cx).placeholder("Filter or new branch")),
            diff_state: cx.new(|cx| DiffState::new(Vec::new(), cx)),
            folder: String::new(),
            repos: Vec::new(),
            expanded: HashSet::new(),
            status: HashMap::new(),
            branches: HashMap::new(),
            branch_open: None,
            busy: HashSet::new(),
            generating: HashSet::new(),
            drafts: HashMap::new(),
            message_repo: None,
            pending_message: None,
            pending_sync: HashSet::new(),
            error: String::new(),
            workspaces_open: false,
            graph_open: false,
            graph_repo: None,
            graph_filter: "auto".to_string(),
            commits: Vec::new(),
            lane_count: 0,
            diff_text: String::new(),
            diff_title: String::new(),
            diff_error: String::new(),
            diff_synced_sig: 0,
            diff_parse_error: None,
        }
    }

    pub(crate) fn reset(&mut self, folder: String) {
        self.folder = folder;
        self.repos.clear();
        self.expanded.clear();
        self.status.clear();
        self.branches.clear();
        self.branch_open = None;
        self.busy.clear();
        self.generating.clear();
        self.drafts.clear();
        self.message_repo = None;
        self.pending_message = None;
        self.pending_sync.clear();
        self.error.clear();
        self.workspaces_open = false;
        self.graph_repo = None;
        self.commits.clear();
        self.lane_count = 0;
        self.diff_text.clear();
        self.diff_title.clear();
        self.diff_error.clear();
        self.diff_synced_sig = 0;
        self.diff_parse_error = None;
    }
}

#[derive(Clone)]
pub(crate) enum GitUi {
    ToggleRepo(String),
    Stage(String, Vec<String>),
    Unstage(String, Vec<String>),
    Discard(String, Vec<String>),
    Commit {
        repo: String,
        amend: bool,
        and_sync: bool,
    },
    Generate(String),
    Fetch(String),
    Pull(String),
    Push(String),
    Sync(String),
    Refresh,
    Branches(String),
    Checkout {
        repo: String,
        name: String,
        create: bool,
    },
    DiffFile {
        repo: String,
        path: String,
        staged: bool,
    },
    DiffCommit {
        repo: String,
        sha: String,
    },
    ToggleWorkspaces,
    GraphToggle,
    GraphRepo(String),
    GraphFilter(String),
}

pub(crate) fn git_pane(desk: &mut Desk, _: &mut Window, cx: &mut Context<Desk>) -> AnyElement {
    let repos = desk.git.repos.clone();
    let expanded = desk.git.expanded.clone();
    let query = desk.git.branch_query.read(cx).value().to_string();
    let message = desk.git.message.clone();
    let branch_query = desk.git.branch_query.clone();
    let error = desk.git.error.clone();
    let desk_handle = cx.entity();

    let mut column = v_flex()
        .size_full()
        .bg(cx.theme().background)
        .child(panel_bar(cx));
    if !error.is_empty() {
        column = column.child(
            div()
                .px_2()
                .pt_2()
                .child(Alert::error("git-error", error).small()),
        );
    }
    if repos.is_empty() {
        column = column.child(
            div()
                .p_3()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("No git repository in this folder."),
        );
    }

    let workspaces_open = desk.git.workspaces_open;
    let mut primary = Vec::new();
    let mut workspaces = Vec::new();
    for repo in repos {
        if repo.kind == GitRepoKind::Nested {
            workspaces.push(repo);
        } else {
            primary.push(repo);
        }
    }
    let mut list = v_flex().w_full();
    for repo in &primary {
        list = list.child(repo_block(
            repo,
            expanded.contains(&repo.repo),
            desk,
            &query,
            &message,
            &branch_query,
            cx,
        ));
    }
    if !workspaces.is_empty() {
        list = list.child(workspace_bar(workspaces.len(), workspaces_open, cx));
        if workspaces_open {
            for repo in &workspaces {
                list = list.child(repo_block(
                    repo,
                    expanded.contains(&repo.repo),
                    desk,
                    &query,
                    &message,
                    &branch_query,
                    cx,
                ));
            }
        }
    }
    let changes = div()
        .id("git-change-list")
        .size_full()
        .overflow_y_scroll()
        .child(list);
    let graph = graph_section(desk, &desk_handle, cx);
    // A closed graph is only its header. A resize handle would leave an empty band.
    if desk.git.graph_open {
        column = column.child(
            div().flex_1().min_h(px(0.)).w_full().child(
                v_resizable("git-graph-split")
                    .child(resizable_panel().child(changes))
                    .child(
                        resizable_panel()
                            .size(px(280.))
                            .size_range(px(160.)..px(2400.))
                            .fixed()
                            .child(graph),
                    ),
            ),
        );
    } else {
        column = column
            .child(div().flex_1().min_h(px(0.)).child(changes))
            .child(graph);
    }
    column.into_any_element()
}

fn workspace_bar(count: usize, open: bool, cx: &mut Context<Desk>) -> gpui::Stateful<gpui::Div> {
    let label = if open {
        format!("WORKSPACES  {count}  v")
    } else {
        format!("WORKSPACES  {count}  >")
    };
    h_flex()
        .id("git-workspaces")
        .debug_selector(|| "git-workspaces".to_string())
        .w_full()
        .px_2()
        .py_1()
        .items_center()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            button("git-workspaces-toggle")
                .label(label)
                .small()
                .ghost()
                .on_click(cx.listener(|desk, _, window, cx| {
                    desk.git_act(GitUi::ToggleWorkspaces, window, cx);
                })),
        )
}

fn panel_bar(cx: &mut Context<Desk>) -> gpui::Div {
    h_flex()
        .px_2()
        .pt_2()
        .items_center()
        .justify_between()
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(cx.theme().muted_foreground)
                .child("CHANGES"),
        )
        .child(
            button("git-refresh")
                .label("Refresh")
                .small()
                .ghost()
                .on_click(cx.listener(|desk, _, window, cx| {
                    desk.git_act(GitUi::Refresh, window, cx);
                })),
        )
}

fn repo_block(
    repo: &GitRepoInfo,
    open: bool,
    desk: &Desk,
    query: &str,
    message: &Entity<TextareaState>,
    branch_query: &Entity<InputState>,
    cx: &mut Context<Desk>,
) -> gpui::Div {
    let status = desk.git.status.get(&repo.repo);
    let key = repo_key(&repo.repo);
    let busy = desk.git.busy.contains(&repo.repo);
    let mut block = v_flex()
        .w_full()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(repo_head(repo, status, open, busy, cx));
    if open {
        if desk.git.message_repo.as_deref() == Some(repo.repo.as_str()) {
            block = block.child(commit_box(repo, status, message, desk, cx));
        }
        block = block.child(file_groups(repo, status, cx));
        if desk.git.branch_open.as_deref() == Some(repo.repo.as_str()) {
            let branches = desk
                .git
                .branches
                .get(&repo.repo)
                .cloned()
                .unwrap_or_default();
            block = block.child(branch_menu(
                &repo.repo,
                &key,
                query,
                branch_query,
                &branches,
                cx,
            ));
        }
    }
    block
}

fn repo_head(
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

fn overflow_menu(key: &str, repo: String, desk: Entity<Desk>) -> impl IntoElement {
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

fn add_menu_item(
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

fn commit_box(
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

fn file_groups(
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

fn change_group(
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

fn file_row(repo: &str, file: &GitFileChange, staged: bool, cx: &mut Context<Desk>) -> gpui::Div {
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

fn branch_menu(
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

fn graph_section(state: &Desk, desk: &Entity<Desk>, cx: &mut Context<Desk>) -> gpui::Div {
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

fn filter_button(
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

fn graph_actions(repo: Option<String>, cx: &mut Context<Desk>) -> gpui::Div {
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

fn commit_row(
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
        .child(super::git_graph::lane_mark(commit, lane_count, colors))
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

fn repo_element_id(repo: &str) -> SharedString {
    if repo.is_empty() {
        "git-repo-root".into()
    } else {
        format!("git-repo-{repo}").into()
    }
}

fn repo_key(repo: &str) -> String {
    if repo.is_empty() {
        "root".to_string()
    } else {
        repo.replace('/', "-")
    }
}

fn file_key(path: &str, staged: bool) -> String {
    let side = if staged { "s" } else { "w" };
    format!("{side}-{}", path.replace('/', "-"))
}

fn kind_label(kind: GitChangeKind) -> &'static str {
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

fn ahead_behind(status: &GitStatus) -> String {
    let mut text = String::new();
    if status.ahead > 0 {
        text.push_str(&format!(" +{}", status.ahead));
    }
    if status.behind > 0 {
        text.push_str(&format!(" -{}", status.behind));
    }
    text
}
