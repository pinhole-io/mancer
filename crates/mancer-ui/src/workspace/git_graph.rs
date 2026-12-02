//! Lane marks for one commit row. The daemon already computed the columns.

use gpui::{Hsla, div, prelude::*, px};
use mancer_protocol::GitGraphCommit;

const LANE: f32 = 12.;
const ROW: f32 = 22.;

pub(crate) fn lane_mark(commit: &GitGraphCommit, lane_count: u16, colors: &[Hsla]) -> gpui::Div {
    let columns = lane_count.max(commit.column.saturating_add(1));
    let mut canvas = div()
        .relative()
        .w(px(f32::from(columns) * LANE + 4.))
        .h(px(ROW))
        .flex_none();
    for rail in &commit.rails {
        canvas = canvas.child(rail_bar(*rail, colors));
    }
    for edge in &commit.edges {
        canvas = canvas.child(edge_bar(edge.from_column, edge.to_column, colors));
    }
    canvas.child(commit_node(commit.column, colors))
}

fn rail_bar(column: u16, colors: &[Hsla]) -> gpui::Div {
    div()
        .absolute()
        .left(px(f32::from(column) * LANE + 5.))
        .top(px(0.))
        .w(px(2.))
        .h(px(ROW))
        .bg(color_at(colors, column))
}

fn edge_bar(from_column: u16, to_column: u16, colors: &[Hsla]) -> gpui::Div {
    let start = from_column.min(to_column);
    let span = from_column.abs_diff(to_column);
    div()
        .absolute()
        .left(px(f32::from(start) * LANE + 5.))
        .top(px(10.))
        .w(px(f32::from(span) * LANE))
        .h(px(2.))
        .bg(color_at(colors, to_column))
}

fn commit_node(column: u16, colors: &[Hsla]) -> gpui::Div {
    div()
        .absolute()
        .left(px(f32::from(column) * LANE + 2.))
        .top(px(7.))
        .w(px(8.))
        .h(px(8.))
        .rounded_full()
        .bg(color_at(colors, column))
}

fn color_at(colors: &[Hsla], column: u16) -> Hsla {
    let Some(first) = colors.first().copied() else {
        return Hsla {
            h: 0.,
            s: 0.,
            l: 0.5,
            a: 1.,
        };
    };
    colors
        .get(usize::from(column) % colors.len())
        .copied()
        .unwrap_or(first)
}
