/// Split direction of a legacy view container. Layout geometry itself lives in
/// the session layout tree / Scene; only the split direction enum remains here
/// for callers that request a view split.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Horizontal,
    Vertical,
    // could explore stacked/tabbed
}
