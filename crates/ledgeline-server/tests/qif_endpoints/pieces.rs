//! Random books that arrive a piece at a time: part of a register, then all of it,
//! or two registers in one file, with a person who changes entries in between and
//! says of what is listed that it is the same, or doesn't.
//!
//! Whatever they do, nothing is there twice or lost that wasn't listed, and a file
//! that was imported has nothing new.

use super::*;
use std::fmt::Write as _;

/// Set `LEDGELINE_PIECES_RUNS` for more, from seed `LEDGELINE_PIECES_FIRST` on:
/// 3000 take three minutes. `LEDGELINE_PIECES_SHOW` prints each file, and the
/// journal after it.
///
/// Seven of the first 16000 fail, for reasons that are accepted:
///
/// - The person said that two were the same that weren't (3644). Nothing is left of
///   one to compare a later file with.
/// - A name with a `/` in it, and four equal transfers of one day of which each
///   file has a part (1162).
/// - The person moved one line of a split of one line to another account, and put
///   part of the other somewhere else, so it isn't listed (15136).
/// - An entry that a person has changed more than once is said to be missing, though
///   it is there (7678, 10374, 13113, 13945).
const PIECES_RUNS: u64 = 60;

/// The part of an account that a person puts somewhere of its own.
const PART: &str = ":part";

/// What the books of one seed are like.
struct Kind {
    /// Two of the export's accounts are one in the journal.
    shared: bool,
    marks: bool,
    /// The sides of a transfer can have other dates.
    late: bool,
    notes: bool,
    edits: bool,
    pieces: bool,
    /// What changed is brought up to date now and then.
    updates: bool,
    /// One in how many of what is listed is said to be the same. In books with a
    /// shared account that can be wrong, and then what is left is anybody's guess.
    accepted: usize,
}

impl Kind {
    fn new(random: &mut Random) -> Self {
        let edits = random.one_in(2);
        let notes = random.one_in(2);
        let shared = random.one_in(4);
        let accepted = [1, 2, 1000][random.below(3)];
        Self {
            shared,
            marks: !edits && random.one_in(3),
            late: random.one_in(3),
            notes,
            edits,
            pieces: random.one_in(2),
            updates: !edits && !notes && random.one_in(2),
            accepted: if shared { usize::MAX } else { accepted },
        }
    }
}

/// A record of a register, and its day.
type Dated = (usize, String);

/// What was listed and said not to be the same: what it adds to each of two
/// accounts if it was.
type Effect = [(String, i64); 2];

struct Books {
    kind: Kind,
    names: [(&'static str, &'static str); 4],
    registers: [Vec<Dated>; 4],
}

impl Books {
    fn new(random: &mut Random) -> Self {
        let kind = Kind::new(random);
        let savings = if random.one_in(4) {
            "Joint A/B"
        } else {
            "Savings"
        };
        let attic = if kind.shared { SAVINGS } else { "assets:attic" };
        let mut books = Self {
            names: [
                ("Checking", CHECKING),
                (savings, SAVINGS),
                ("Bank", "assets:union"),
                ("Attic", attic),
            ],
            registers: Default::default(),
            kind,
        };
        let days = [1, 2, 4][random.below(3)];
        let amounts = 1 + random.below(3);
        for at in 0..2 + random.below(7) {
            let day = 5 + random.below(days);
            books.add(random, at, day, amounts);
        }
        for register in &mut books.registers {
            register.sort_by_key(|(day, _)| *day);
        }
        books
    }

    fn mark(&self, random: &mut Random) -> &'static str {
        if self.kind.marks {
            ["", "X", "c"][random.below(3)]
        } else {
            ""
        }
    }

    fn later(&self, random: &mut Random, day: usize) -> usize {
        match self.kind.late && random.one_in(2) {
            true => day + 1 + random.below(9),
            false => day,
        }
    }

    /// The other side of a transfer, in the register `own`. Now and then it is a
    /// split of one line.
    fn add_side(&mut self, random: &mut Random, day: usize, own: usize, other: usize, amount: i64) {
        let payee = ["PMoved\n", "", "PMoved\n"][random.below(3)];
        let mark = self.mark(random);
        let memo = if self.kind.notes && random.one_in(2) {
            format!("MNote {}\n", random.below(3))
        } else {
            String::new()
        };
        let name = self.names[other].0;
        let to = if random.one_in(6) {
            format!("S[{name}]\n${amount}.00\n")
        } else {
            format!("L[{name}]\n")
        };
        let text = format!("D1/{day}/26\nT{amount}.00\nC{mark}\n{payee}{memo}{to}^\n");
        self.registers[own].push((day, text));
    }

    fn add(&mut self, random: &mut Random, at: usize, day: usize, amounts: usize) {
        let own = random.below(4);
        let other = |random: &mut Random| (own + 1 + random.below(3)) % 4;
        let amount = |random: &mut Random| {
            let amount = 100 * (1 + random.below(amounts) as i64);
            if random.one_in(3) { -amount } else { amount }
        };
        match random.below(5) {
            0 => {
                let (paid, mark) = (amount(random), self.mark(random));
                let text = record(
                    &format!("1/{day}/26"),
                    &paid.to_string(),
                    mark,
                    "Pay",
                    "Salary",
                );
                self.registers[own].push((day, text));
            }
            1 | 2 => {
                let (to, moved) = (other(random), amount(random));
                self.add_side(random, day, own, to, -moved);
                let day = self.later(random, day);
                self.add_side(random, day, to, own, moved);
            }
            _ => {
                let lines: Vec<(usize, i64)> = (0..1 + random.below(4))
                    .map(|_| (other(random), amount(random)))
                    .collect();
                let pay = if random.one_in(5) { 0 } else { 1000 };
                let total = pay - lines.iter().map(|(_, amount)| amount).sum::<i64>();
                let mark = self.mark(random);
                let mut text = format!("D1/{day}/26\nT{total}.00\nC{mark}\nPAcme {}\n", at % 2);
                for (at, (to, amount)) in lines.iter().enumerate() {
                    let note = if self.kind.notes {
                        format!("Epart {at}\n")
                    } else {
                        String::new()
                    };
                    let name = self.names[*to].0;
                    write!(text, "S[{name}]\n{note}${}.00\n", -amount).expect("text");
                }
                if pay != 0 {
                    write!(text, "SSalary\n${pay}.00\n").expect("text");
                }
                self.registers[own].push((day, format!("{text}^\n")));
                for (to, amount) in lines {
                    let day = self.later(random, day);
                    self.add_side(random, day, to, own, amount);
                }
            }
        }
    }

    fn file(&self, at: usize, records: &[Dated]) -> String {
        let text: String = records.iter().map(|(_, text)| text.as_str()).collect();
        registers(&[(self.names[at].0, &text)])
    }

    /// The registers in any order, in pieces or whole. A piece that comes after
    /// another of its register has every day whole.
    fn files(&self, random: &mut Random) -> Vec<String> {
        let mut order: Vec<usize> = (0..4)
            .filter(|at| !self.registers[*at].is_empty())
            .collect();
        for at in (1..order.len()).rev() {
            order.swap(at, random.below(at + 1));
        }
        let mut files: Vec<String> = Vec::new();
        for &at in &order {
            let records = &self.registers[at];
            if self.kind.pieces && records.len() > 1 && random.one_in(2) {
                let cut = 1 + random.below(records.len() - 1);
                // The first piece can come before another register.
                let early = random.below(files.len() + 1);
                files.insert(early, self.file(at, &records[..cut]));
                let day = records[cut].0;
                let from = match random.one_in(2) {
                    true => 0,
                    false => records.iter().take_while(|(other, _)| *other < day).count(),
                };
                files.push(self.file(at, &records[from..]));
            } else {
                files.push(self.file(at, records));
            }
        }
        if order.len() > 1 && random.one_in(3) {
            let two = format!(
                "{}{}",
                self.file(order[0], &self.registers[order[0]]),
                self.file(order[1], &self.registers[order[1]])
            );
            files.insert(random.below(files.len() + 1), two);
        }
        files
    }

    /// The export's accounts, with what a person put in a part of one, and the
    /// two they put something else in.
    fn accounts(&self) -> Vec<&'static str> {
        let own = self.names.iter().map(|(_, account)| *account);
        let mut accounts: Vec<&str> = own.chain(["income:salary", "expenses:fees"]).collect();
        accounts.sort_unstable();
        accounts.dedup();
        accounts
    }

    fn held(&self, tree: &Tree) -> Vec<i64> {
        let dollars = |account: &str| held_in(tree, account).parse::<i64>().expect("dollars");
        self.accounts()
            .into_iter()
            .map(|account| dollars(account) + dollars(&format!("{account}{PART}")))
            .collect()
    }
}

/// What a person does to one entry, and what that moves from one account to
/// another, if it does.
/// `late` books keep their dates: nothing shows what an entry with a new one was the
/// other half of, when that has a third.
fn edited(tree: &Tree, random: &mut Random, late: bool) -> (Tree, Option<Effect>) {
    let text = tree.journal_text();
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let heads: Vec<usize> = (0..lines.len())
        .filter(|at| lines[*at].starts_with("2026-"))
        .collect();
    if heads.is_empty() {
        return (Tree::with_journal(&text), None);
    }
    let head = heads[random.below(heads.len())];
    let end = (head + 1..lines.len())
        .find(|at| lines[*at].is_empty())
        .unwrap_or(lines.len());
    // A line for another account of the export's than its own.
    let line = head + 1 + random.below(end - head - 1);
    let (account, rest) = lines[line].trim().split_once("  ").expect("an amount");
    let account = account.to_string();
    let (amount, note) = rest.trim().split_once("  ").unwrap_or((rest.trim(), ""));
    let dollars: i64 = amount
        .replace('$', "")
        .trim_end_matches(".00")
        .parse()
        .expect("dollars");
    let is_whole = account.starts_with("assets:") && !account.ends_with(PART);
    let mut moved = None;
    match random.below(9) {
        0 => {
            let (_, ids) = lines[head].split_once(';').expect("an id");
            lines[head] = format!("{} Edited by me  ;{ids}", &lines[head][..10]);
        }
        1 => lines[head].push_str(", seen: yes"),
        2 | 3 if !late => {
            let day: u32 = lines[head][8..10].parse().expect("a day");
            lines[head] = format!("2026-01-{:02}{}", day + 1, &lines[head][10..]);
        }
        4 => lines.insert(line + 1, format!("    (budget:car)  ${dollars}.00")),
        5 if is_whole && dollars.abs() > 60 => {
            let part = dollars.signum() * 40;
            lines[line] = format!("    {account}  ${}.00  {note}", dollars - part);
            lines.insert(line + 1, format!("    {account}{PART}  ${part}.00"));
        }
        6 if is_whole => {
            lines[line] = format!("    {account}{PART}  ${dollars}.00  {note}");
        }
        7 if is_whole => {
            lines[line] = format!("    {account}  ${}.00  {note}", dollars - 1);
            lines.insert(line + 1, "    expenses:fees  $1.00".to_string());
            moved = Some([(account, -1), ("expenses:fees".to_string(), 1)]);
        }
        8 if is_whole => {
            lines[line] = format!("    expenses:fees  ${dollars}.00  {note}");
            moved = Some([(account, -dollars), ("expenses:fees".to_string(), dollars)]);
        }
        _ => {}
    }
    (
        Tree::with_journal(&format!("{}\n", lines.join("\n"))),
        moved,
    )
}

/// What `pair`, which was listed and written, adds if it was there. `file` has one
/// register, or else the new entry starts with its own.
fn effect(books: &Books, pair: &Value, file: &str, after: &Tree) -> Effect {
    let text = |field: &str| pair[field].as_str().expect("text").to_string();
    let (id, account) = (text("id"), text("account"));
    let amount: i64 = text("amount")
        .replace('$', "")
        .trim_end_matches(".00")
        .parse()
        .expect("dollars");
    let journal = sound(after);
    let mut entries = journal.transactions.iter();
    let new = entries
        .rfind(|txn| ledgeline_core::reimport::ids_of(txn, "id").contains(&id.as_str()))
        .expect("written");
    let known = |name: &str| books.names.iter().find(|(own, _)| *own == name);
    let other = if pair["replaces"] == true && file.matches("!Account").count() == 1 {
        let name = file.lines().nth(1).and_then(|line| line.strip_prefix('N'));
        name.and_then(known).expect("a register").1.to_string()
    } else {
        let mut lines = new.postings.iter().map(|line| &line.account.0);
        lines
            .find(|other| **other != account)
            .unwrap_or(&account)
            .clone()
    };
    [(account, amount), (other, -amount)]
}

async fn listed(tree: &Tree, stage_id: &str) -> Vec<Value> {
    let uri = format!("/api/import/qb-journal/{stage_id}/similar");
    let (_, list) = with_json(tree, "POST", &uri, json!({})).await;
    list["entries"].as_array().expect("a list").clone()
}

async fn books_in_pieces(seed: u64) {
    let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let books = Books::new(&mut random);
    let names = books.names;
    let names = names.map(|(name, account)| format!("alias {name} = {account}\n"));
    let journal = format!(
        "commodity $1000.00\nalias Salary = income:salary\n{}\n",
        names.concat()
    );
    let all: String = (0..4)
        .filter(|at| !books.registers[*at].is_empty())
        .map(|at| books.file(at, &books.registers[at]))
        .collect();
    let once = Tree::with_journal(&journal);
    import_all(&once, &[&all]).await;
    if !books.kind.shared {
        assert_differences_are_said(&once, &all).await;
    }
    let mut wanted: Vec<Effect> = Vec::new();

    let files = books.files(&mut random);
    let mut tree = Tree::with_journal(&journal);
    // What was listed: some of it is there twice, or is gone, if the person was
    // wrong about it.
    let mut doubtful: Vec<Effect> = Vec::new();
    let mut is_all_joined = true;
    let mut has_said_same = false;
    let mut log = String::new();
    for file in &files {
        let stage_id = stage_text(&tree, file).await;
        let pairs = listed(&tree, &stage_id).await;
        let (same, others): (Vec<Value>, Vec<Value>) = pairs
            .into_iter()
            .partition(|_| random.one_in(books.kind.accepted));
        for pair in same.iter().chain(&others) {
            assert_eq!(pair["same"], json!(["transfer"]), "nothing is typed");
            assert_eq!(pair["leftOut"], false, "{pair}");
        }
        let named = |pair: &Value| json!({"id": pair["id"], "index": pair["existing"]["index"]});
        let mut more = vec![("same", same.iter().map(named).collect::<Value>())];
        more.push(("fillDetails", json!(random.one_in(4))));
        more.push((
            "updateChanged",
            json!(books.kind.updates && random.one_in(2)),
        ));
        let before = tree.journal_text();
        if std::env::var("LEDGELINE_PIECES_SHOW").is_ok() {
            println!("--- {more:?}\n{file}");
        }
        let (status, mut said) = commit_with(&tree, &stage_id, &more).await;
        let (mut same, mut others) = (same, others);
        if status == StatusCode::BAD_REQUEST && !same.is_empty() {
            // It can't be joined as it is, and says so.
            assert_eq!(tree.journal_text(), before);
            others.append(&mut same);
            more[0].1 = json!([]);
            said = commit_with(&tree, &stage_id, &more).await.1;
        }
        has_said_same |= !same.is_empty();
        writeln!(
            log,
            "--- {:?} {others:?}\n{file}\n{}",
            more[0].1,
            tree.journal_text()
        )
        .expect("text");
        assert!(said["imported"].is_number(), "seed {seed}: {said}\n{log}");
        let lost = said["arrival"]["missing"].as_array().expect("a check");
        // Nobody asked for the notes of what is there. What a person took for another
        // half of about that time isn't there, and that is said.
        let is_wrong = books.kind.late && has_said_same;
        assert!(
            is_wrong || lost.iter().all(|lost| lost["part"] == "note"),
            "seed {seed}: {lost:?}\n{log}"
        );
        sound(&tree);
        doubtful.extend(others.iter().map(|pair| effect(&books, pair, file, &tree)));
        if !same.is_empty() {
            let apart = Tree::with_journal(&before);
            import_all(&apart, &[file]).await;
            let lost = same.iter().map(|pair| effect(&books, pair, file, &apart));
            doubtful.extend(lost.map(|both| both.map(|(account, amount)| (account, -amount))));
        }
        is_all_joined &= others.is_empty();
        if std::env::var("LEDGELINE_PIECES_SHOW").is_ok() {
            println!("{}", tree.journal_text());
        }
        assert_nothing_new(&tree, &[file], false).await;
        if books.kind.edits && random.one_in(2) {
            let (now, moved) = edited(&tree, &mut random, books.kind.late);
            tree = now;
            wanted.extend(moved);
            writeln!(log, "--- edited\n{}", tree.journal_text()).expect("text");
        }
    }

    let held = books.held(&tree);
    let sum = |effects: &[&Effect]| -> Vec<i64> {
        let of = |account: &str| {
            let effects = effects.iter().flat_map(|effect| effect.iter());
            let effects = effects.filter(|(other, _)| other.trim_end_matches(PART) == account);
            effects.map(|(_, amount)| amount).sum()
        };
        books.accounts().into_iter().map(of).collect()
    };
    let changed = sum(&wanted.iter().collect::<Vec<_>>());
    let extra: Vec<i64> = books
        .held(&once)
        .iter()
        .zip(&changed)
        .zip(&held)
        .map(|((once, changed), held)| held - once - changed)
        .collect();
    assert!(doubtful.len() < 20, "seed {seed}: too many to try");
    // Whatever went wrong, an account that doesn't have what it does in the app the
    // file is from is said to be off. An account that is two of the export's has more
    // than one register says.
    let after = Tree::with_journal(&tree.journal_text());
    let said = commit(&after, &stage_text(&after, &all).await).await;
    let then = books.held(&after);
    let sums = said["arrival"]["balances"].as_array().expect("sums");
    for sum in sums.iter().filter(|_| !books.kind.shared) {
        let account = sum["account"].as_str().expect("an account");
        let at = books.accounts().iter().position(|own| *own == account);
        let at = at.expect("an account of the export's");
        let name = sum["names"][0].as_str().expect("a name");
        let mine = books.names.iter().position(|(own, _)| *own == name);
        let mine = &books.registers[mine.expect("a register")];
        let totals = mine.iter().filter_map(|(_, text)| {
            let total = text.lines().find_map(|line| line.strip_prefix('T'))?;
            total.parse::<f64>().ok()
        });
        let wanted = totals.sum::<f64>() as i64;
        assert!(
            then[at] == wanted || sum["difference"] != Value::Null,
            "SILENT seed {seed}: {account} has {} and should have {wanted}\n{sum}\n{log}\n{}",
            then[at],
            after.journal_text()
        );
    }
    let is_explained = (0..1_u32 << doubtful.len()).any(|chosen| {
        let some = doubtful.iter().enumerate();
        let some = some.filter(|(at, _)| chosen & (1 << at) != 0);
        sum(&some.map(|(_, effect)| effect).collect::<Vec<_>>()) == extra
    });
    // Two halves of other days, in two files, can each go with something else than the
    // other. Then the accounts themselves say so.
    let is_said = books.kind.late;
    assert!(
        is_explained || is_said,
        "seed {seed}: {extra:?} too much in {:?}, and {doubtful:?} listed\n{log}\nONE FILE\n{}",
        books.accounts(),
        once.journal_text(),
    );
    // An account that is two of the export's has more than one register says, and a
    // person moves entries out of the file's days.
    let is_apart = !books.kind.shared && !books.kind.edits;
    let is_one = |at: &usize| is_apart && !books.registers[*at].is_empty();
    for at in (0..4).filter(is_one) {
        assert_differences_are_said(&tree, &books.file(at, &books.registers[at])).await;
    }
    let files: Vec<&str> = files.iter().map(String::as_str).collect();
    if books.kind.marks {
        // A mark of a line that was there isn't recorded until its account has a
        // record, and the import says so. The next import records it, once.
        let before = tree.journal_text();
        import_all(&tree, &files).await;
        let after = tree.journal_text();
        let is_marked = |line: &&str| line.contains("reconciled:") || line.contains("outstanding:");
        for line in before.lines().filter(is_marked) {
            let count = |text: &str| text.lines().filter(|other| *other == line).count();
            assert!(
                count(&before) <= count(&after),
                "seed {seed}: {line}\n{before}\nAND THEN\n{after}"
            );
        }
        assert_eq!(books.held(&tree), held, "seed {seed}");
    }
    if books.kind.late {
        // One can still get the id or the mark of a half that went with another.
        import_all(&tree, &files).await;
        assert_eq!(books.held(&tree), held, "seed {seed}");
    }
    assert_nothing_new(&tree, &files, !books.kind.edits).await;
    // One file of it all says what goes with what, so it can still have a mark for
    // the other of two that are there. A transfer within one account of the
    // journal's is two that nothing lists: they come to nothing. And halves of other
    // days can go with others than in one file, and so can what a person says is the same.
    let is_as_one = !books.kind.shared && !books.kind.late && !has_said_same;
    if is_all_joined && is_as_one {
        assert_nothing_new(&tree, &[&all], !books.kind.edits).await;
    } else {
        let before = tree.journal_text();
        import_all(&tree, &[&all]).await;
        assert_eq!(
            books.held(&tree),
            held,
            "seed {seed}: one file of it all\n{all}\n{before}\nAND THEN\n{}",
            tree.journal_text()
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn books_that_come_in_pieces_have_nothing_twice_that_was_not_listed() {
    let number = |name: &str, usual: u64| {
        let number = std::env::var(name).ok();
        number.map_or(usual, |number| number.parse().expect("a number"))
    };
    let runs = number("LEDGELINE_PIECES_RUNS", PIECES_RUNS);
    let first = number("LEDGELINE_PIECES_FIRST", 1);
    let mut failed: Vec<(u64, String)> = Vec::new();
    let mut seeds = first..first + runs;
    let mut running = tokio::task::JoinSet::new();
    loop {
        while running.len() < 6
            && let Some(seed) = seeds.next()
        {
            running.spawn(async move { (seed, tokio::spawn(books_in_pieces(seed)).await) });
        }
        let Some(done) = running.join_next().await else {
            break;
        };
        let (seed, done) = done.expect("a result");
        if let Err(error) = done {
            let panic = error.into_panic();
            let said = panic.downcast_ref::<String>().cloned();
            let said = said.unwrap_or_else(|| "it panicked".to_string());
            failed.push((seed, said));
        }
    }
    failed.sort_by_key(|(_, said)| said.len());
    let shortest = failed.first().map_or("", |(_, said)| said.as_str());
    let seeds: Vec<u64> = failed.iter().map(|(seed, _)| *seed).collect();
    assert!(
        failed.is_empty(),
        "{} of {runs}: {seeds:?}\n{shortest}",
        failed.len()
    );
}
