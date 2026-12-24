//! UI panel types.

/// Represents the active panel in the TUI.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    /// Request list panel.
    #[default]
    RequestList,
    /// Request details panel.
    Details,
    /// Help panel.
    Help,
}
