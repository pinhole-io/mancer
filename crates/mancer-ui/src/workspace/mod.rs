//! File tree, code editor, terminal, and git panes.
//!
//! The tree stays in the right dock. An open file is a center tab.

mod editor;
mod file_look;
mod git;
mod git_graph;
mod terminal;
mod tree;

pub(crate) use editor::{CodeEditor, EditorEvent, SaveFile};
pub(crate) use git::{GitState, GitUi, git_pane};
pub(crate) use terminal::{SendInterrupt, TerminalEvent, TerminalView};
pub(crate) use tree::{FileTree, view as file_tree};
