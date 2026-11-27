//! File tree, code editor, and terminal panes.

mod editor;
mod terminal;
mod tree;

pub(crate) use editor::{CodeEditor, EditorEvent, SaveFile};
pub(crate) use terminal::{SendInterrupt, TerminalEvent, TerminalView};
pub(crate) use tree::{FileTree, view as file_tree};
