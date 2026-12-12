//! Hit targets this window draws.

use std::rc::Rc;

use gpui::{App, SharedString, Window, div, prelude::*};
use gpui_kit::ElementId;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};

/// A button with a label. The select cursor is on, and the horizontal padding
/// is one step above the small and extra-small sizes.
pub(crate) fn button(id: impl Into<ElementId>) -> Button {
    Button::new(id).cursor_pointer().px_3()
}

/// An icon button. The box is one step above extra-small, and the cursor is the select hand.
pub(crate) fn icon_button(id: impl Into<ElementId>) -> Button {
    Button::new(id).cursor_pointer().size_6()
}

/// One menu row. The select cursor covers the row, including its padding.
pub(crate) fn menu_item(label: impl Into<SharedString>, enabled: bool) -> PopupMenuItem {
    let label = label.into();
    let mut item = PopupMenuItem::element(move |_, _| {
        div().w_full().child(label.clone()).when(enabled, |row| {
            row.child(div().absolute().inset_0().cursor_pointer())
        })
    });
    if !enabled {
        item = item.disabled(true);
    }
    item
}

/// Turn value and label pairs into menu rows.
pub(crate) fn string_rows(
    rows: impl IntoIterator<Item = (impl Into<SharedString>, impl Into<SharedString>)>,
) -> Vec<(SharedString, SharedString)> {
    rows.into_iter()
        .map(|(value, label)| (value.into(), label.into()))
        .collect()
}

/// Fill a menu with checked rows. Each row uses the select cursor.
pub(crate) fn menu_rows(
    menu: PopupMenu,
    options: &[(SharedString, SharedString)],
    current: &str,
    scrollable: bool,
    on_pick: impl Fn(SharedString, &mut Window, &mut App) + 'static,
) -> PopupMenu {
    let on_pick = Rc::new(on_pick);
    let menu = options.iter().fold(menu, |menu, (value, label)| {
        let checked = value.as_ref() == current;
        let value = value.clone();
        let on_pick = on_pick.clone();
        menu.item(
            menu_item(label.clone(), true)
                .checked(checked)
                .on_click(move |_, window, cx| on_pick(value.clone(), window, cx)),
        )
    });
    menu.scrollable(scrollable)
}
