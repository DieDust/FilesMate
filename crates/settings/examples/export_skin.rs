//! Write a complete, versioned skin fixture to an explicitly supplied new path.
fn main() -> Result<(), String> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or("Usage: export_skin <new-json-path>")?;
    fm_settings::skin::SkinDocument::default().export_new(std::path::Path::new(&path))
}
