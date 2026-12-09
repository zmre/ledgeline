//! The reading sample: one entry per finished book, per plan 59's model:
//! `(reading:books) 1 book` plus its length in pages or minutes, tagged with
//! `author:` and `format:`. Fourteen months back from today; the latest
//! print book and the latest audiobook are entry templates.

use std::fmt::Write as _;

use super::common::{Day, Rng, header, postings};

const SALT: u64 = 0x5245_4144; // "READ"

/// Invented titles and authors.
const BOOKS: [(&str, &str); 30] = [
    ("The Salt Orchard", "Imogen Vale"),
    ("A Map of Quiet Rivers", "T. R. Okafor"),
    ("Winter at Hollin Pass", "Marta Ilves"),
    ("The Clockmaker's Daughter-in-Law", "Imogen Vale"),
    ("Small Engines", "Dev Raman"),
    ("Notes from the Lighthouse", "Ada Whitcombe"),
    ("The Long Field", "T. R. Okafor"),
    ("Paper Boats", "Lucia Ferro"),
    ("Every Bird in the Valley", "Sam Achterberg"),
    ("The Copper Year", "Marta Ilves"),
    ("How Cities Breathe", "Dev Raman"),
    ("A Brief History of Ladders", "Ada Whitcombe"),
    ("The Ninth Lantern", "Kofi Asante-Bell"),
    ("Second Harvest", "Imogen Vale"),
    ("Under the Glass Roof", "Lucia Ferro"),
    ("The Quiet Machine", "Kofi Asante-Bell"),
    ("Tidewater", "Sam Achterberg"),
    ("The Orchard Keeper's Ledger", "T. R. Okafor"),
    ("Moths and Other Lights", "Ada Whitcombe"),
    ("Iron and Linen", "Marta Ilves"),
    ("Thinking in Rooms", "Dev Raman"),
    ("The Last Ferry North", "Lucia Ferro"),
    ("Saltwater Grammar", "Kofi Asante-Bell"),
    ("A Year of Small Repairs", "Sam Achterberg"),
    ("The Fen Letters", "Imogen Vale"),
    ("Counting Stones", "T. R. Okafor"),
    ("The Weather Inside", "Ada Whitcombe"),
    ("Blue Hour", "Lucia Ferro"),
    ("The Patient Garden", "Marta Ilves"),
    ("Field Notes on Silence", "Kofi Asante-Bell"),
];

/// About two books a month, over fourteen months.
const DAYS: i64 = 425;

pub(crate) fn reading_journal(today: &str) -> String {
    let end = Day::of(today);
    let start = end.minus(DAYS - 1);
    let year_start = format!("{}-01-01", &today[..4]);
    let mut out = header(
        "Reading: one entry per finished book (plan 59's model).",
        today,
    );
    let _ = write!(
        out,
        "\ncommodity 1. book\ncommodity 1. page\ncommodity 1. min\n\n\
         account reading:books     ; track: sum, unit: book, tags: format author\n\
         account reading:pages     ; track: sum, unit: page\n\
         account reading:minutes   ; track: sum, unit: min\n\n\
         ; The goal: two dozen books a year.\n\
         ~ yearly from {year_start}\n    (reading:books)  24 book\n"
    );

    // Finish days: every 9 to 20 days, walking back from a few days ago.
    let mut finished: Vec<Day> = Vec::new();
    let mut day = end.minus(3);
    while day > start {
        finished.push(day);
        let mut rng = Rng::day(SALT, day.0);
        day = day.minus(rng.range(9, 20));
    }
    finished.reverse();
    let entries: Vec<(Day, &str, &str, &str, String)> = finished
        .iter()
        .map(|&d| {
            let mut rng = Rng::day(SALT ^ 0xB00C, d.0);
            let (title, author) = BOOKS[(d.0.rem_euclid(BOOKS.len() as i64)) as usize];
            let format = *rng.pick(&["paper", "paper", "ebook", "audio", "audio"]);
            let length = if format == "audio" {
                format!("{} min", rng.range(28, 72) * 10)
            } else {
                format!("{} page", rng.range(18, 52) * 10)
            };
            (d, title, author, format, length)
        })
        .collect();
    let last_paper = entries.iter().rposition(|e| e.3 == "paper");
    let last_audio = entries.iter().rposition(|e| e.3 == "audio");
    for (i, (d, title, author, format, length)) in entries.iter().enumerate() {
        let template = if Some(i) == last_paper {
            ", template:Book"
        } else if Some(i) == last_audio {
            ", template:Audiobook"
        } else {
            ""
        };
        let _ = write!(
            out,
            "\n{} {title}  ; author:{author}, format:{format}{template}\n",
            d.iso()
        );
        let account = if *format == "audio" {
            "(reading:minutes)"
        } else {
            "(reading:pages)"
        };
        postings(
            &mut out,
            &[
                ("(reading:books)".into(), "1 book".into()),
                (account.into(), length.clone()),
            ],
        );
    }
    out
}
