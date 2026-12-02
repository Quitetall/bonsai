pub mod helper;

// Upward reach: `core` is the lower layer, so this call breaks the layering rule.
pub fn base() -> u32 {
    crate::app::top()
}
