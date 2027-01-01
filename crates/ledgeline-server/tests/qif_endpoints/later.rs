//! Random books that are exported again with more of them reconciled, as a person's
//! are every month.
//!
//! However an export comes, what is reconciled of each account is what its register
//! says in the last one, and no more.

use super::*;
use ledgeline_core::reports::periods::add_days;

/// Set `LEDGELINE_LATER_RUNS` for more, from seed `LEDGELINE_LATER_FIRST` on: 5000
/// take a minute.
///
/// One of the first 14000 fails, for a reason that is accepted (13969). Each register has
/// a split and a plain transfer of one amount on one day, so two entries have one id, and
/// a later mark of one goes to the other.
const LATER_RUNS: u64 = 60;

const ACCOUNTS: [(&str, &str); 2] = [("Checking", CHECKING), ("Savings", SAVINGS)];

/// One record of a register.
struct Row {
    day: usize,
    amount: i64,
    /// The lines that say where it goes.
    to: String,
    is_reconciled: bool,
}

struct Books([Vec<Row>; 2]);

impl Books {
    /// Transfers of few amounts, most of them as many days after each other as their
    /// other halves are late.
    fn of(random: &mut Random) -> Self {
        let mut books = Self(Default::default());
        let step = [0, 1, 7, 7, 14][random.below(5)];
        let lag = [0, 0, 3, step, step][random.below(5)];
        let (sizes, has_splits) = (1 + random.below(2), random.one_in(2));
        for at in 0..2 + random.below(6) {
            let size = 100 * (1 + random.below(sizes) as i64);
            let out = if random.one_in(5) { -size } else { size };
            let own = usize::from(random.one_in(5));
            let other = ACCOUNTS[1 - own].0;
            let day = at * step + usize::from(random.one_in(6));
            let (amount, to) = match has_splits && random.one_in(3) {
                true => (
                    1000 - out,
                    format!("S[{other}]\n${}.00\nSSalary\n$1000.00\n", -out),
                ),
                false => (-out, format!("L[{other}]\n")),
            };
            if !random.one_in(6) {
                books.add(own, day, amount, to);
            }
            if !random.one_in(6) {
                let to = format!("L[{}]\n", ACCOUNTS[own].0);
                books.add(1 - own, day + lag, out, to);
            }
        }
        for rows in &mut books.0 {
            rows.sort_by_key(|row| row.day);
        }
        books
    }

    fn add(&mut self, account: usize, day: usize, amount: i64, to: String) {
        self.0[account].push(Row {
            day,
            amount,
            to,
            is_reconciled: false,
        });
    }

    /// Reconcile more of it: all up to a day, or some here and there.
    fn reconcile(&mut self, random: &mut Random) {
        for rows in &mut self.0 {
            let until = random.below(rows.len() + 1);
            let in_order = random.one_in(2);
            for (at, row) in rows.iter_mut().enumerate() {
                row.is_reconciled |= (in_order && at < until) || (!in_order && random.one_in(4));
            }
        }
    }

    fn file(&self, account: usize) -> String {
        let rows = self.0[account].iter().map(|row| {
            let Row {
                day, amount, to, ..
            } = row;
            let date = add_days("2026-01-03", i64::try_from(*day).expect("small"));
            let mark = if row.is_reconciled { "CX\n" } else { "" };
            format!("D{date}\nT{amount}.00\n{mark}PMoved\n{to}^\n")
        });
        let rows: String = rows.collect();
        match rows.is_empty() {
            true => String::new(),
            false => registers(&[(ACCOUNTS[account].0, &rows)]),
        }
    }

    /// How many records of each account are reconciled, and what they come to.
    fn reconciled(&self, account: usize) -> (usize, i64) {
        let rows = self.0[account].iter().filter(|row| row.is_reconciled);
        rows.fold((0, 0), |(count, sum), row| (count + 1, sum + row.amount))
    }
}

/// How many lines of `account` are reconciled in `tree`'s journal, on a statement or for
/// the next one, and what they come to.
pub(crate) fn reconciled_in(tree: &Tree, account: &str) -> (usize, i64) {
    let journal = sound(tree);
    let checkpoints = ledgeline_core::reconcile::Checkpoints::find(&journal);
    let entries = journal.transactions.iter();
    let lines = entries.flat_map(|entry| entry.postings.iter().map(move |line| (entry, line)));
    let amounts = lines
        .filter(|(_, line)| line.account.0 == account)
        .flat_map(|(entry, line)| line.amounts.iter().map(move |amount| (entry, line, amount)));
    let reconciled = amounts.filter(|(entry, line, amount)| {
        let date = ledgeline_core::assertions::effective_date(entry, line);
        let first = checkpoints.first_from(account, &amount.commodity, date);
        ledgeline_core::accrual::tag_value(&line.tags, "reconciled").is_some()
            || first.is_some_and(|first| {
                checkpoints.on_statement(entry, line, &amount.commodity, &first.date)
            })
    });
    reconciled
        .filter(|(.., amount)| !amount.quantity.is_zero())
        .fold((0, 0), |(count, sum), (.., amount)| {
            let amount: i64 = amount.quantity.normalized().plain().parse().expect("whole");
            (count + 1, sum + amount)
        })
}

/// Whether no entry has the id that is another's own, its first.
fn has_ids_of_its_own(tree: &Tree) -> bool {
    let journal = sound(tree);
    let ids = |entry| ledgeline_core::reimport::ids_of(entry, "id");
    let all: Vec<Vec<&str>> = journal.transactions.iter().map(ids).collect();
    let own: std::collections::HashSet<&str> =
        all.iter().filter_map(|ids| ids.first()).copied().collect();
    !all.iter()
        .flat_map(|ids| ids.iter().skip(1))
        .any(|id| own.contains(id))
}

async fn more_is_reconciled(seed: u64) {
    let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut books = Books::of(&mut random);
    let tree = Tree::with_journal(RECONCILE_ALIASES);
    for _ in 0..3 {
        if random.one_in(2) {
            books.reconcile(&mut random);
        }
        let files = [books.file(0), books.file(1)];
        let files = match random.below(3) {
            0 => files.to_vec(),
            1 => files.into_iter().rev().collect(),
            _ => vec![files.concat()],
        };
        for file in files.iter().filter(|file| !file.is_empty()) {
            import_and_fill(&tree, file).await;
            let said = format!(
                "seed {seed}\n{}\n{}",
                files.join("---\n"),
                tree.journal_text()
            );
            assert!(has_ids_of_its_own(&tree), "{said}");
            for (at, (name, account)) in ACCOUNTS.into_iter().enumerate() {
                if !file.contains(&format!("N{name}\n")) {
                    continue;
                }
                assert_eq!(
                    reconciled_in(&tree, account),
                    books.reconciled(at),
                    "{account}, {said}"
                );
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn a_later_export_reconciles_what_it_says() {
    for_seeds("LEDGELINE_LATER", LATER_RUNS, more_is_reconciled).await;
}
