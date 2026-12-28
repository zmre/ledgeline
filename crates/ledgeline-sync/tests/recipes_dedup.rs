//! The bundled recipes' rules files and their commented-out `dedup uid` line.

mod common;

use ledgeline_core::import::engine::read_from_disk;
use ledgeline_core::rules::id_line;

/// Every bundled rules file with the line can have it turned on for the user.
#[test]
fn every_bundled_id_line_can_be_turned_on() {
    let folders = std::fs::read_dir(common::crate_dir().join("recipes")).expect("recipes");
    let rules: Vec<_> = folders
        .flatten()
        .filter_map(|folder| std::fs::read_dir(folder.path()).ok())
        .flat_map(Iterator::flatten)
        .map(|file| file.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "rules"))
        .collect();
    let mut with_line = 0;
    for path in &rules {
        let text = std::fs::read_to_string(path).expect("rules");
        if text.lines().any(|line| line == "# dedup uid %id") {
            with_line += 1;
            let found = id_line::commented_out(path, &text, &mut read_from_disk);
            assert!(found.is_some(), "{}", path.display());
        }
    }
    assert!(with_line >= 17, "{with_line} of {}", rules.len());
}
