//! Stub non-Windows: monitor virtual tidak didukung.
use crate::modes::Mode;
use std::path::Path;

pub fn find_virtual() -> Option<String> {
    None
}
pub fn primary() -> Option<String> {
    None
}
pub fn modes(_: &str) -> Vec<Mode> {
    vec![]
}
pub fn current(_: &str) -> Option<Mode> {
    None
}
pub fn set_mode(_: &str, _: Mode) -> bool {
    false
}
pub fn dxgi_index(_: &str) -> Option<(u32, u32)> {
    None
}
pub fn install_driver(_: &Path) -> Result<(), String> {
    Err("hanya Windows".into())
}
pub fn is_attached(_: &str) -> bool {
    true
}
pub fn describe() -> String {
    String::new()
}
