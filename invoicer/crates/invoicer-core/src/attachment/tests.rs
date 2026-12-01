use super::*;
use crate::notes::SiteConfig;
use ledgeline_core::vault::MemVault;
use proptest::prelude::*;

/// `unix`, an absolute Unix path, as this host spells an absolute path: on
/// Windows, on drive `C:` with `\` separators — `/Volumes/…` has no drive
/// there, so it is not absolute and names no file.
pub(crate) fn abs(unix: &str) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(format!("C:{}", unix.replace('/', "\\")))
    } else {
        PathBuf::from(unix)
    }
}

/// The URL path of [`abs`]`(unix)`, from `unix` already percent-encoded:
/// `/C:/…` on Windows.
pub(crate) fn url_path(unix: &str) -> String {
    if cfg!(windows) {
        format!("/C:{unix}")
    } else {
        unix.to_string()
    }
}

/// The `file:` URL of [`abs`]`(unix)`, from `unix` already percent-encoded.
pub(crate) fn file_url(unix: &str) -> String {
    format!("file://{}", url_path(unix))
}

/// A `file:` URL that names no file on this computer: another machine's on
/// Unix. On Windows `file://server/…` is a UNC share, which is local, so
/// there it is a path with no drive.
pub(crate) const NOT_A_LOCAL_FILE_URL: &str = if cfg!(windows) {
    "file:///Volumes/Share/x.pdf"
} else {
    "file://server/x.pdf"
};

#[test]
fn entries_parse_into_their_three_kinds() {
    assert_eq!(
        Attachment::parse(" [[Customer X MSA 2026]] "),
        Ok(Attachment::Note {
            link: "[[Customer X MSA 2026]]".into()
        })
    );
    assert_eq!(
        Attachment::parse("/customers/contracts/SOW 3.pdf"),
        Ok(Attachment::File {
            path: "/customers/contracts/SOW 3.pdf".into()
        })
    );
    assert_eq!(
        Attachment::parse("contracts/SOW 3.pdf"),
        Ok(Attachment::File {
            path: "contracts/SOW 3.pdf".into()
        })
    );
    assert_eq!(
        Attachment::parse("~/Documents/Customer X/MSA.pdf"),
        Ok(Attachment::Outside(OutsidePath::Home(
            "Documents/Customer X/MSA.pdf".into()
        )))
    );
    assert_eq!(
        Attachment::parse(&file_url("/Volumes/Share/Customer%20X%20%23%201/MSA.pdf")),
        Ok(Attachment::Outside(OutsidePath::Absolute(abs(
            "/Volumes/Share/Customer X # 1/MSA.pdf"
        ))))
    );
    assert_eq!(
        Attachment::parse(&format!("FILE://localhost{}", url_path("/tmp/MSA.pdf"))),
        Ok(Attachment::Outside(OutsidePath::Absolute(abs(
            "/tmp/MSA.pdf"
        ))))
    );
}

#[test]
fn entries_that_dont_read_say_why() {
    assert_eq!(Attachment::parse("  "), Err(AttachmentError::Empty));
    assert!(matches!(
        Attachment::parse("a\nb"),
        Err(AttachmentError::NotOneLine(_))
    ));
    assert!(matches!(
        Attachment::parse(NOT_A_LOCAL_FILE_URL),
        Err(AttachmentError::BadFileUrl(_))
    ));
    // A UNC share is a file on this computer on Windows, and only there.
    assert_eq!(
        matches!(
            Attachment::parse("file://server/share/MSA.pdf"),
            Ok(Attachment::Outside(OutsidePath::Absolute(_)))
        ),
        cfg!(windows)
    );
    assert!(matches!(
        Attachment::parse("~/../../etc/passwd"),
        Err(AttachmentError::ClimbsOut(_))
    ));
    assert!(matches!(
        Attachment::parse("~/"),
        Err(AttachmentError::ClimbsOut(_))
    ));
    // Read from a note, a bad one is kept (as a books path) so `check`
    // reports it; an empty one is nothing.
    assert_eq!(
        Attachment::read(NOT_A_LOCAL_FILE_URL),
        Some(Attachment::File {
            path: NOT_A_LOCAL_FILE_URL.into()
        })
    );
    assert_eq!(Attachment::read(""), None);
}

#[test]
fn an_outside_file_is_written_from_home_or_as_a_url() {
    let home = abs("/Users/pat");
    let home = Some(home.as_path());
    let under = Attachment::outside(&abs("/Users/pat/Documents/MSA 2026.pdf"), home);
    assert_eq!(under.entry(), "~/Documents/MSA 2026.pdf");
    assert_eq!(under.name(), "MSA 2026.pdf");
    let elsewhere = Attachment::outside(&abs("/Volumes/Share/Ünïcode #1?.pdf"), home);
    assert_eq!(
        elsewhere.entry(),
        file_url("/Volumes/Share/%C3%9Cn%C3%AFcode%20%231%3F.pdf")
    );
    assert_eq!(elsewhere.name(), "Ünïcode #1?.pdf");
    // A hidden folder is fine outside the books.
    assert_eq!(
        Attachment::outside(&abs("/Users/pat/.private/PO.pdf"), home).entry(),
        "~/.private/PO.pdf"
    );
    // No home folder known: a URL.
    assert!(
        Attachment::outside(&abs("/Users/pat/MSA.pdf"), None)
            .entry()
            .starts_with("file:///")
    );
    // A sibling of the home folder isn't under it.
    assert!(
        Attachment::outside(&abs("/Users/patrick/MSA.pdf"), home)
            .entry()
            .starts_with("file:///")
    );
}

#[test]
fn names_never_show_syntax() {
    let name = |s: &str| Attachment::parse(s).expect("reads").name();
    assert_eq!(name("[[MSA|the MSA]]"), "MSA");
    assert_eq!(name("/c/SOW 3.pdf"), "SOW 3.pdf");
    assert_eq!(name("~/Docs/PO 7.pdf"), "PO 7.pdf");
    assert_eq!(name(&file_url("/tmp/PO%207.pdf")), "PO 7.pdf");
}

#[test]
fn outside_files_resolve_against_the_home_folder() {
    let dir = tempfile::tempdir().expect("tempdir");
    let home = dir.path();
    std::fs::create_dir_all(home.join("Docs")).expect("dir");
    std::fs::write(home.join("Docs/MSA.pdf"), b"%PDF-").expect("writes");
    let vault = MemVault::new().with_file("customers/X.md", "---\ntype: organization\n---\n");
    let site = Site::open(&vault, SiteConfig::default());
    let from = VaultPath::new("customers/X.md").expect("path");
    let there = Attachment::parse("~/Docs/MSA.pdf").expect("reads");
    assert_eq!(
        there.resolve(&from, &site, &vault, Some(home)),
        Some(AttachmentTarget::Outside(home.join("Docs/MSA.pdf")))
    );
    assert_eq!(there.resolve(&from, &site, &vault, None), None, "no home");
    let missing = Attachment::parse("~/Docs/gone.pdf").expect("reads");
    assert_eq!(missing.resolve(&from, &site, &vault, Some(home)), None);
    let url = Attachment::outside(&home.join("Docs/MSA.pdf"), None);
    let view = url.view(&from, &site, &vault, Some(home));
    assert_eq!(view.name, "MSA.pdf");
    assert!(view.found.is_some());
    let json = serde_json::to_value(&view).expect("json");
    assert_eq!(json["kind"], "outside");
    assert_eq!(json["path"], url.entry());
    assert_eq!(
        json["location"],
        home.join("Docs/MSA.pdf").display().to_string()
    );
}

/// One path segment: letters, spaces, punctuation URLs encode, non-ASCII.
fn segment() -> impl Strategy<Value = String> {
    "[a-zA-Z0-9 ._#%?&=+,;@!$'()\\[\\]{}~ÀÉÎõüßñ中文😀-]{1,12}"
        .prop_filter("a real name", |s| s != "." && s != ".." && s.trim() == s)
}

proptest! {
    #[test]
    fn outside_entries_round_trip(parts in proptest::collection::vec(segment(), 1..5), under_home: bool) {
        let home = abs("/Users/someone");
        let home = home.as_path();
        let base = if under_home { home.to_path_buf() } else { abs("/Volumes/Share") };
        let file = parts.iter().fold(base, |p, s| p.join(s));
        let entry = Attachment::outside(&file, Some(home));
        let written = entry.entry();
        prop_assert!(!written.contains('\n'));
        let back = Attachment::parse(&written).expect("its own entry reads");
        prop_assert_eq!(&back, &entry);
        let Attachment::Outside(outside) = back else { panic!("outside") };
        prop_assert_eq!(outside.expand(Some(home)), Some(file));
        prop_assert_eq!(entry.name(), parts.last().cloned().unwrap_or_default());
    }

    #[test]
    fn books_entries_round_trip(parts in proptest::collection::vec(segment(), 1..4)) {
        let written = format!("/{}", parts.join("/"));
        prop_assume!(!written.starts_with("/~") && !parts[0].starts_with("[["));
        let entry = Attachment::parse(&written).expect("reads");
        prop_assert_eq!(entry.entry(), written.trim().to_string());
    }
}
