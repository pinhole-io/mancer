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

mod file_graph;
mod repo_menu;

use file_graph::{file_groups, graph_section};
use repo_menu::{branch_menu, commit_box, repo_head, repo_key};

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
