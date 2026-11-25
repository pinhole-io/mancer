//! File tree, code editor, and terminal panes.

mod editor;
mod highlight;
mod terminal;
mod tree;

pub(crate) use editor::{CodeEditor, EditorEvent};
pub(crate) use terminal::{TerminalEvent, TerminalView};
pub(crate) use tree::{FileTree, view as file_tree};
