//! Hit targets this window draws.

use gpui_kit::ElementId;
use gpui_kit::Styled as _;
use gpui_kit::component::button::Button;

/// A button with a label. The select cursor is on, and the horizontal padding
/// is one step above the small and extra-small sizes.
pub(crate) fn button(id: impl Into<ElementId>) -> Button {
    Button::new(id).cursor_pointer().px_3()
}

/// An icon button. The box is one step above extra-small, and the cursor is the select hand.
pub(crate) fn icon_button(id: impl Into<ElementId>) -> Button {
    Button::new(id).cursor_pointer().size_6()
}
