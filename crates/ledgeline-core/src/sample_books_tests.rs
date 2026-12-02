//! The sample books' shifters, on exactly the formats the generator writes,
//! and the writer's rules for which folders it may replace.

use super::*;

#[test]
fn markdown_dates_move_by_whole_months_with_the_day_clamped() {
    let invoice = "---\ntitle: 2026-03-31 Bluebird Bakery Invoice 1001\ndate: 2026-03-31\n\
                   due_date: 2026-04-15\nsent_date: 2026-03-31\npaid: partial 2026-06-27 $2,000\n\
                   invoicer_phone: +1 (541) 555-0127\n---\n\nPO 4471 for $12,000.\n";
    assert_eq!(
        shift_file("invoices/x.md", invoice, 11),
        "---\ntitle: 2027-02-28 Bluebird Bakery Invoice 1001\ndate: 2027-02-28\n\
         due_date: 2027-03-15\nsent_date: 2027-02-28\npaid: partial 2027-05-27 $2,000\n\
         invoicer_phone: +1 (541) 555-0127\n---\n\nPO 4471 for $12,000.\n"
    );
    // Back in time too, across a year.
    assert_eq!(
        shift_file("customers/x.md", "expires: 2026-01-31\n", -2),
        "expires: 2025-11-30\n"
    );
}

#[test]
fn only_real_dates_on_their_own_move() {
    for text in [
        "ref 12026-01-05",
        "2026-01-051",
        "2026-13-01",
        "2026-02-30",
        "2026-1-05",
        "no dates",
    ] {
        assert_eq!(shift_dates(text, 3, false), text, "{text}");
    }
    // A year-month only in a path.
    assert_eq!(
        shift_dates("month 2026-06 here", 1, false),
        "month 2026-06 here"
    );
    assert_eq!(
        shift_dates("month 2026-06 here", 1, true),
        "month 2026-07 here"
    );
}

#[test]
fn paths_move_their_dates_and_months() {
    assert_eq!(
        shift_path("invoices/2026-03-15 Bluebird Bakery Invoice 1001.md", 10),
        "invoices/2027-01-15 Bluebird Bakery Invoice 1001.md"
    );
    assert_eq!(
        shift_path("time/riley/2026-06.timedot", 7),
        "time/riley/2027-01.timedot"
    );
    assert_eq!(
        shift_path("invoices/tpl/classic.html", 7),
        "invoices/tpl/classic.html"
    );
    assert_eq!(
        shift_path("time/2026-06.timedot", 0),
        "time/2026-06.timedot"
    );
}

#[test]
fn a_timedot_file_keeps_its_weekdays_and_heading_true() {
    let file = "# Time — riley — June 2026\n# Written by Ledgeline; hand edits welcome. Keep two \
                spaces before amounts.\n\n2026-06-23 Tue  ; person: riley\n    \
                clients:bluebird-bakery           3h  ; holiday menu photo shoot, bill: RC-0142\n\n\
                2026-06-30 Tue\n    internal:admin  30m\n";
    assert_eq!(
        shift_file("time/riley/2026-06.timedot", file, 8),
        "# Time — riley — February 2027\n# Written by Ledgeline; hand edits welcome. Keep two \
         spaces before amounts.\n\n2027-02-23 Tue  ; person: riley\n    \
         clients:bluebird-bakery           3h  ; holiday menu photo shoot, bill: RC-0142\n\n\
         2027-02-28 Sun\n    internal:admin  30m\n"
    );
    assert_eq!(
        shift_file("time/2026-06.timedot", "# Time — June 2026\n", -6),
        "# Time — December 2025\n"
    );
}

#[test]
fn a_journal_moves_with_its_recognition_heading() {
    let file = "; ── Harbor Dental · rc1005 · 2026-05-09 Harbor Dental | Invoice 1005\n\
                ~ monthly from 2026-05-09 to 2026-07-10  Harbor Dental Recognized  ; \
                recognition: rc1005, renewal-date: 2026-08-09\n    \
                liabilities:deferred-revenue   $150.00\n    income:consulting\n\n\
                2026-05-09 Harbor Dental | Invoice 1005  ; invoice: 1005, document: invoices/2026-05-09 \
                Harbor Dental Invoice 1005.md, due: 2026-06-08\n    \
                assets:accounts receivable  $830.00\n    income:consulting\n\
                ; free text about 2026-05-09 stays\n";
    let moved = shift_file("recognition.journal", file, 1);
    assert!(
        moved.starts_with("; ── Harbor Dental · rc1005 · 2026-06-09 Harbor Dental"),
        "{moved}"
    );
    assert!(
        moved.contains("~ monthly from 2026-06-09 to 2026-08-10"),
        "{moved}"
    );
    assert!(moved.contains("renewal-date: 2026-09-09"), "{moved}");
    // The invoice's document: tag follows its file's moved name.
    assert!(
        moved.contains(
            "document: invoices/2026-06-09 Harbor Dental Invoice 1005.md, due: 2026-07-08"
        ),
        "{moved}"
    );
    assert!(
        moved.contains("; free text about 2026-05-09 stays"),
        "{moved}"
    );
    // Templates and settings are never touched.
    assert_eq!(
        shift_file("invoices/tpl/a.html", "2026-05-09", 4),
        "2026-05-09"
    );
    assert_eq!(
        shift_file("ledgeline.toml", "x = \"2026-05-09\"", 4),
        "x = \"2026-05-09\""
    );
}

#[test]
fn today_must_be_a_date() {
    for bad in ["", "today", "2026-13-01", "2026-11-1", "2026-11-29T00:00"] {
        assert!(months_until(bad).is_none(), "{bad:?}");
        assert!(
            matches!(files_for(bad), Err(SampleError::BadDate(_))),
            "{bad:?}"
        );
    }
    assert_eq!(months_until(REFERENCE_DATE), Some(0));
    assert_eq!(months_until("2027-01-31"), Some(6));
    assert_eq!(months_until("2026-06-01"), Some(-1));
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .expect("reads")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn a_folder_with_other_books_is_refused_and_untouched() {
    let dir = tempfile::tempdir().expect("temp dir");
    let folder = dir.path();
    std::fs::write(folder.join(MAIN_FILE), "; my real books\n").expect("w");
    std::fs::create_dir(folder.join("invoices")).expect("mkdir");
    assert!(matches!(prepare(folder), Err(SampleError::NotASample)));
    assert_eq!(names(folder), ["books.journal", "invoices"]);
    // A Ledgeline sample's journal beside other books is refused too.
    std::fs::write(folder.join("sample.journal"), "x").expect("w");
    assert!(matches!(prepare(folder), Err(SampleError::NotASample)));
}

#[test]
fn an_earlier_sample_is_cleared_and_the_rest_left() {
    // Ledgeline's earlier sample: no marker, its journal and its projection.
    let dir = tempfile::tempdir().expect("temp dir");
    let folder = dir.path();
    std::fs::write(folder.join("sample.journal"), "x").expect("w");
    std::fs::write(folder.join(crate::SAMPLE_PROJECTION_FILE), "x").expect("w");
    std::fs::write(folder.join("notes.txt"), "mine").expect("w");
    prepare(folder).expect("an earlier Ledgeline sample");
    assert_eq!(names(folder), ["notes.txt"]);
    // The Invoicer's earlier sample, under its own marker.
    std::fs::write(folder.join(INVOICER_MARKER), "x").expect("w");
    std::fs::write(folder.join(MAIN_FILE), "x").expect("w");
    std::fs::create_dir_all(folder.join(".ledgeline-invoicer/undo")).expect("mkdir");
    std::fs::create_dir_all(folder.join("invoices/tpl")).expect("mkdir");
    prepare(folder).expect("an earlier Invoicer sample");
    assert_eq!(names(folder), ["notes.txt"]);
    // An empty folder, or one that doesn't exist yet.
    prepare(&folder.join("new")).expect("created");
    assert!(folder.join("new").is_dir());
}
