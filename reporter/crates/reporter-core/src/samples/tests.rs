use std::collections::BTreeSet;
use std::path::Path;

use super::*;
use crate::Report;

/// `reporter/samples/`, from this crate.
fn samples_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples")
}

#[test]
fn the_checked_in_journals_are_what_the_generators_write() {
    // `just reporter-samples` rewrites them; this fails when they drift.
    for folder in FOLDERS {
        for (path, text) in folder.generated(REFERENCE_DATE) {
            let file = samples_dir().join(folder.id).join(path);
            let on_disk = std::fs::read_to_string(&file)
                .unwrap_or_else(|e| panic!("{}: {e}", file.display()));
            assert!(
                on_disk == text,
                "{}/{path} drifted from its generator: run `just reporter-samples`",
                folder.id
            );
        }
    }
}

#[test]
fn the_embedded_files_are_the_checked_in_ones() {
    for folder in FOLDERS {
        for (path, text) in folder.authored {
            let file = samples_dir().join(folder.id).join(path);
            assert_eq!(
                std::fs::read_to_string(&file).as_deref().ok(),
                Some(*text),
                "{}",
                file.display()
            );
        }
    }
}

#[test]
fn every_report_on_disk_is_in_its_folder_and_the_gallery() {
    let mut on_disk = BTreeSet::new();
    for folder in FOLDERS {
        let reports = samples_dir().join(folder.id).join("reports");
        for entry in std::fs::read_dir(&reports).expect("a reports folder") {
            let name = entry.expect("an entry").file_name();
            let name = name.to_string_lossy();
            if let Some(stem) = name.strip_suffix(".md") {
                on_disk.insert((folder.id, stem.to_string()));
            }
        }
        assert!(
            folder.authored.iter().any(|(p, _)| *p == folder.opens),
            "{} opens on a report it has",
            folder.id
        );
    }
    let in_gallery: BTreeSet<(&str, String)> = GALLERY
        .iter()
        .map(|s| (s.folder, s.id.to_string()))
        .collect();
    assert_eq!(on_disk, in_gallery);
    let ids: BTreeSet<&str> = GALLERY.iter().map(|s| s.id).collect();
    assert_eq!(ids.len(), GALLERY.len(), "gallery ids are unique");
    let embedded: usize = FOLDERS
        .iter()
        .map(|f| {
            f.authored
                .iter()
                .filter(|(p, _)| p.ends_with(".md"))
                .count()
        })
        .sum();
    assert_eq!(embedded, GALLERY.len());
}

#[test]
fn gallery_titles_are_the_reports_own() {
    // Validation and copying are covered by edit's gallery test.
    for sample in GALLERY {
        let report = Report::parse(sample.text);
        assert!(report.is_report(), "{}", sample.id);
        assert_eq!(
            report.frontmatter.title.as_deref(),
            Some(sample.title),
            "{}",
            sample.id
        );
    }
}

#[test]
fn generation_is_deterministic_and_keeps_history() {
    let health = folder("health").expect("health");
    let a = health.files("2026-12-08").expect("files");
    let b = health.files("2026-12-08").expect("files");
    assert_eq!(a, b);
    // A day later, the entries both windows hold are the same.
    let later = health.files("2026-12-09").expect("files");
    let entry = |files: &[(String, String)], date: &str| -> String {
        let text = &files
            .iter()
            .find(|(p, _)| p == "health.journal")
            .expect("journal")
            .1;
        text.split("\n\n")
            .filter(|t| t.starts_with(date))
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    assert_eq!(entry(&a, "2026-11-20"), entry(&later, "2026-11-20"));
    assert!(!entry(&a, "2026-11-20").is_empty());
}

#[test]
fn the_samples_end_today_and_nothing_is_dated_after_it() {
    for today in ["2026-12-08", "2027-03-01", "2028-02-29"] {
        for folder in FOLDERS {
            for (path, text) in folder.files(today).expect("files") {
                if !(path.ends_with(".journal") || path.ends_with(".timedot")) {
                    continue;
                }
                // The money sample's frozen books move by whole months, so
                // their newest entries may be a few days past today.
                if path == "books.journal" {
                    continue;
                }
                let latest = text
                    .lines()
                    .filter_map(|l| l.get(..10))
                    .filter(|d| is_day(d))
                    .max();
                if let Some(latest) = latest {
                    assert!(
                        latest <= today,
                        "{}/{path} as of {today} has {latest}",
                        folder.id
                    );
                }
            }
        }
    }
}

#[test]
fn templates_are_tagged_for_books_and_lifting() {
    let files = |id: &str| {
        folder(id)
            .expect("folder")
            .files(REFERENCE_DATE)
            .expect("files")
    };
    let health = files("health");
    let health = &health[0].1;
    assert_eq!(health.matches("template:Lift A").count(), 1);
    assert_eq!(health.matches("template:Lift B").count(), 1);
    let reading = files("reading");
    let reading = &reading[0].1;
    assert_eq!(reading.matches("template:Book\n").count(), 1);
    assert_eq!(reading.matches("template:Audiobook\n").count(), 1);
}

#[test]
fn a_bad_day_writes_nothing() {
    for bad in ["", "2026-13-01", "2026-02-30", "12/08/2026", "2026-1-01"] {
        assert!(FOLDERS[0].files(bad).is_none(), "{bad}");
    }
}
