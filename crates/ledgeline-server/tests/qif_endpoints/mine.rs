//! Random books that somebody kept by hand, or that the bank filled, before the files
//! of the same accounts came.
//!
//! Whatever is in them, an import changes nothing of theirs that it didn't ask about,
//! keeps every `id:` and balance check they have, and says it when an account doesn't
//! have what it does in the app the file is from.

use super::*;
use std::collections::HashMap;
use std::fmt::Write as _;

/// Set `LEDGELINE_MINE_RUNS` for more, from seed `LEDGELINE_MINE_FIRST` on: 3000 take
/// four minutes.
///
/// One of the first 3000 fails, for a reason that is accepted (2289): a paycheck that
/// was typed a day after the last day in the file, and has the id of its transfer from
/// an earlier file. It is there twice, and nothing says so until the next file.
const MINE_RUNS: u64 = 60;

const CARD: &str = "liabilities:card";

/// What the export calls each account, and the journal.
const OWN: [(&str, &str); 3] = [("Checking", CHECKING), ("Savings", SAVINGS), ("Card", CARD)];

/// An entry of the person's or the bank's, in dollars.
struct Mine {
    day: usize,
    head: String,
    lines: Vec<(String, i64)>,
}

#[derive(Default)]
struct Books {
    registers: [String; 3],
    /// What the records of each come to.
    totals: [i64; 3],
    mine: Vec<Mine>,
}

impl Books {
    fn new(random: &mut Random) -> Self {
        let mut books = Self::default();
        for at in 0..2 + random.below(5) {
            let day = 5 + random.below(6);
            books.add(random, at, day);
        }
        books.mine.sort_by_key(|entry| entry.day);
        books
    }

    /// `text` after what each register's record has: its day and its total.
    fn record(&mut self, own: usize, day: usize, total: i64, text: &str) {
        self.totals[own] += total;
        write!(self.registers[own], "D1/{day}/26\nT{total}.00\n{text}^\n").expect("text");
    }

    /// Money that comes into one account, some of it put in others, as its registers
    /// have it, and then as a person has, if they do.
    fn add(&mut self, random: &mut Random, at: usize, day: usize) {
        let own = random.below(3);
        let pay = [0, 1000, -60][random.below(3)];
        let count = if pay == 0 { 1 } else { random.below(3) };
        let parts: Vec<(usize, i64)> = (0..count)
            .map(|nth| {
                let to = (own + 1 + (nth + random.below(2)) % 2) % 3;
                (to, 100 * (1 + random.below(2) as i64))
            })
            .collect();
        let rest = pay - parts.iter().map(|(_, amount)| amount).sum::<i64>();
        let (category, account) = if pay < 0 {
            ("Food", "expenses:food")
        } else {
            ("Salary", "income:salary")
        };
        let payee = format!("Acme {}", at % 2);
        let what = match parts.as_slice() {
            [] => format!("P{payee}\nL{category}\n"),
            [(to, _)] if pay == 0 => format!("P{payee}\nL[{}]\n", OWN[*to].0),
            parts => {
                let splits = parts
                    .iter()
                    .map(|(to, amount)| format!("S[{}]\n${}.00\n", OWN[*to].0, -amount));
                let splits: String = splits.collect();
                format!("P{payee}\n{splits}S{category}\n${pay}.00\n")
            }
        };
        self.record(own, day, rest, &what);
        for (to, amount) in &parts {
            let back = format!("PMoved\nL[{}]\n", OWN[own].0);
            self.record(*to, day, *amount, &back);
        }

        let day = day + usize::from(random.one_in(5));
        let payee = if random.one_in(3) { "Mine" } else { &payee };
        let bank = |random: &mut Random, nth: usize| match random.one_in(3) {
            true => format!("  ; id:FIT-{at}-{nth}"),
            false => String::new(),
        };
        let names = OWN.map(|(_, account)| account.to_string());
        match random.below(4) {
            0 => {}
            // All of it, now and then with a part in an account of its own.
            1 | 2 => {
                let mut lines = vec![(names[own].clone(), rest)];
                // Two of one account aren't both divided: nobody could tell them apart.
                let is_twice = parts.len() > 1 && parts.iter().all(|(to, _)| *to == parts[0].0);
                for (to, amount) in &parts {
                    match random.below(4) + 2 * usize::from(is_twice) {
                        0 => lines.push((format!("{}:car", names[*to]), *amount)),
                        1 => {
                            lines.push((format!("{}:car", names[*to]), 60));
                            lines.push((format!("{}:roof", names[*to]), amount - 60));
                        }
                        _ => lines.push((names[*to].clone(), *amount)),
                    }
                }
                if pay != 0 {
                    lines.push((account.to_string(), -pay));
                }
                let head = format!("{payee}{}", bank(random, 0));
                self.mine.push(Mine { day, head, lines });
            }
            // Each account's by itself, or some of them.
            _ => {
                let all = std::iter::once((own, rest)).chain(parts);
                for (nth, (to, amount)) in all.enumerate() {
                    if amount == 0 || random.one_in(4) {
                        continue;
                    }
                    let other = ["income:salary", "unknown"][random.below(2)].to_string();
                    let lines = vec![(names[to].clone(), amount), (other, -amount)];
                    let head = format!("{payee}{}", bank(random, nth));
                    self.mine.push(Mine { day, head, lines });
                }
            }
        }
    }

    /// The person's entries, now and then with what an account comes to after one.
    fn journal(&self, random: &mut Random) -> String {
        let mut held: HashMap<&str, i64> = HashMap::new();
        let mut text = format!("{RECONCILE_ALIASES}alias Card = {CARD}\n");
        for Mine { day, head, lines } in &self.mine {
            write!(text, "\n2026-01-{day:02} {head}\n").expect("text");
            for (account, amount) in lines {
                let sum = held.entry(account).or_default();
                *sum += amount;
                let check = match random.one_in(8) {
                    true => format!(" = ${sum}.00"),
                    false => String::new(),
                };
                writeln!(text, "    {account}  ${amount}.00{check}").expect("text");
            }
        }
        text
    }

    /// One file of all of it, or one for each account, in any order.
    fn files(&self, random: &mut Random) -> Vec<String> {
        let own = (0..3).filter(|at| !self.registers[*at].is_empty());
        let mut files: Vec<String> = own
            .map(|at| registers(&[(OWN[at].0, &self.registers[at])]))
            .collect();
        for at in (1..files.len()).rev() {
            files.swap(at, random.below(at + 1));
        }
        if random.one_in(3) {
            vec![files.concat()]
        } else {
            files
        }
    }
}

/// What a person wrote of `text` that no import may take out: the ids, and what they
/// say that an account holds.
fn kept(text: &str) -> Vec<&str> {
    let words = text.split([' ', ',', '\n', ';']);
    let mut ids: Vec<&str> = words.filter(|word| word.starts_with("id:FIT-")).collect();
    let checks = text.lines().filter_map(|line| line.split_once(" = $"));
    ids.extend(checks.map(|(_, check)| check.split_whitespace().next().unwrap_or(check)));
    ids.sort_unstable();
    ids
}

async fn books_of_ones_own(seed: u64) {
    let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let books = Books::new(&mut random);
    let mine = books.journal(&mut random);
    let files = books.files(&mut random);
    // The person answers nothing, says that all that is listed is the same, or some.
    let answers = random.below(3);
    let tree = Tree::with_journal(&mine);
    sound(&tree);
    // Whether they said that one is the same which would be added.
    let mut has_said_same = false;
    let mut log = format!("seed {seed}, answers {answers}\n{mine}");
    for file in &files {
        let before = tree.journal_text();
        let listed = listed_in(&tree, file).await;
        let is_same = |pair: &&Value| match answers {
            0 => pair["leftOut"] == true,
            1 => true,
            _ => pair["leftOut"] == true || random.one_in(2),
        };
        let same = listed.iter().filter(is_same);
        let same: Vec<&Value> = same.collect();
        let named = |pair: &&Value| json!({"id": pair["id"], "index": pair["existing"]["index"]});
        let same_ids: Value = same.iter().map(named).collect();
        let stage_id = stage_text(&tree, file).await;
        let (status, said) = commit_with(&tree, &stage_id, &[("same", same_ids)]).await;
        let after = tree.journal_text();
        write!(log, "--- {same:#?}\n{file}\n{after}").expect("text");
        if status != StatusCode::OK {
            // A balance that the person wrote can't be true any more, or two of the
            // file's are said to be one.
            assert_eq!(status, StatusCode::BAD_REQUEST, "{said}\n{log}");
            assert_eq!(after, before, "{log}");
            return;
        }
        sound(&tree);
        assert_eq!(kept(&after), kept(&mine), "{log}");
        has_said_same |= same.iter().any(|pair| pair["leftOut"] != true);
        if !has_said_same {
            let was = typed::without_new_ids(&mine);
            let is = typed::without_new_ids(&after);
            let entries: Vec<&str> = is.split("\n\n").map(str::trim_end).collect();
            for entry in was.split("\n\n").map(str::trim_end) {
                assert!(
                    entries.contains(&entry),
                    "{entry}\nIS GONE OR CHANGED\n{log}"
                );
            }
        }
        let sums = said["arrival"]["balances"].as_array().expect("sums");
        for sum in sums {
            let account = sum["account"].as_str().expect("an account");
            let at = OWN.iter().position(|(_, own)| *own == account);
            let at = at.expect("an account of the export's");
            let held: i64 = ["", ":car", ":roof"]
                .map(|part| held_in(&tree, &format!("{account}{part}")))
                .iter()
                .map(|held| held.parse::<i64>().expect("dollars"))
                .sum();
            assert!(
                held == books.totals[at] || sum["message"] != "",
                "SILENT: {account} has {held} and should have {}\n{sum}\n{log}",
                books.totals[at]
            );
        }
        let arrived = &said["arrival"]["transactions"]["missing"];
        assert_eq!(arrived, 0, "{said}\n{log}");
    }
    let files: Vec<&str> = files.iter().map(String::as_str).collect();
    // One that they took for another of the same day and amount is left to add.
    for file in files.into_iter().filter(|_| !has_said_same) {
        let left = listed_in(&tree, file).await;
        let new = new_in(&tree, file).await;
        assert_eq!(new, 0, "{left:#?}\n{file}\n{log}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_a_person_has_stays_as_they_have_it() {
    let number = |name: &str, usual: u64| {
        let number = std::env::var(name).ok();
        number.map_or(usual, |number| number.parse().expect("a number"))
    };
    let runs = number("LEDGELINE_MINE_RUNS", MINE_RUNS);
    let first = number("LEDGELINE_MINE_FIRST", 1);
    let mut failed: Vec<(u64, String)> = Vec::new();
    for seed in first..first + runs {
        if let Err(error) = tokio::spawn(books_of_ones_own(seed)).await {
            let said = error.into_panic().downcast_ref::<String>().cloned();
            failed.push((seed, said.unwrap_or_else(|| "it panicked".to_string())));
        }
    }
    let seeds: Vec<u64> = failed.iter().map(|(seed, _)| *seed).collect();
    let shortest = failed
        .iter()
        .map(|(_, said)| said)
        .min_by_key(|said| said.len());
    assert!(
        failed.is_empty(),
        "{} of {runs}: {seeds:?}\n{}",
        failed.len(),
        shortest.map_or("", String::as_str)
    );
}
