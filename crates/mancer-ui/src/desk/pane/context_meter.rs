use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ContextLevel {
    Normal,
    Warning,
    Danger,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ContextMeterDisplay {
    pub(super) percent: u8,
    pub(super) fill_ratio: f32,
    pub(super) level: ContextLevel,
    pub(super) label: SharedString,
    pub(super) tooltip: SharedString,
}
