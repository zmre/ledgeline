//! The hledger journal parser.
//!
//! Parses the journal format the fixtures and real journals exercise:
//! `account`/`commodity`/`decimal-mark`/`P`/`include` directives, comment lines
//! and `comment`/`end comment` blocks, and transactions with statuses, codes,
//! descriptions, comments/tags, multi-space account/amount separation, costs
//! (`@`/`@@`), balance assertions (`=`), and single-posting amount inference.
//!
//! Periodic (`~`) rule blocks are parsed into [`model::PeriodicTransaction`]s
//! and stored on `Journal.periodic_transactions` (they feed the budget report),
//! but are still kept out of `Journal.transactions` — hledger's `/transactions`
//! (`jtxns`) likewise excludes periodic and auto-generated postings, so wire
//! parity is preserved. Auto-posting (`=`) and `comment` blocks remain skipped.
//!
//! `include` follows hledger: a relative path is read from the including
//! file's own directory, and `../shared/rules.journal`, `/data/x.journal` and
//! `~/x.journal` reach files OUTSIDE the main journal's folder (#157). Such a
//! file is named by an [outside](crate::vault::VaultPath#outside-paths) vault
//! path — its spelling relative to the folder — and read only by a vault that
//! follows it out on purpose: the desktop's
//! ([`crate::vault::LocalVault::for_journal`]; see the
//! [vault docs](crate::vault#links-out-of-the-root-desktop-only)), exactly as
//! it follows a **symlink** in the folder that leads out. Everywhere else (a
//! phone, an in-memory vault) it is refused, saying so — the phone then asks
//! the user to locate it.
//!
//! What hledger would also read, and Ledgeline does not: a network or device
//! path (`//server/share/x`, `\\?\…` — on Windows resolving one sends the
//! user's credentials to that server), a hidden location (`~/.ssh/…`,
//! `.git/config`), a system location (`/etc`, `C:\Windows`) at any step of a
//! link chain, and anything that is not a regular file (a FIFO would hang the
//! read). The text of an outside file never reaches an error
//! ([`conceal_outside`]) — a journal that names `/etc/passwd` must not turn
//! into a file-read oracle. Cycles and nesting depth are bounded too — see
//! [`admit_include`].
//!
//! Every file is read through a [`Vault`] ([`parse_journal_in`]): an `include`
//! is placed lexically inside the vault, its symlinks resolved by
//! [`Vault::canonicalize`], and read with [`Vault::read_pinned`] — so a caller
//! gets back the exact bytes parsed and their [`Revision`]. The text-only entry
//! points ([`parse_journal`], [`parse_journal_with_overrides`]) build the vault
//! from the journal's own directory; nothing here consults the process's
//! working directory.
//!
//! `Y` sets the default year for yearless dates; every transaction/`P` date is
//! normalized to ISO `YYYY-MM-DD` (accepting `-`/`/`/`.` separators) and
//! validated against the calendar, leap years included. Directives that would
//! silently change results if ignored (anything unrecognized) are still
//! rejected with a clear error rather than misparsed.
//!
//! # `alias` is applied, as hledger 2 applies it
//!
//! `alias`/`end aliases` are parsed into [`model::AliasDirective`]s on
//! `Journal.aliases`, in file order, with their scope resolved, and they are
//! APPLIED to every account name read while they are in force, as hledger 2.0
//! applies them: newest first, before the `apply account`
//! parent, account `alias:` tags included. [`account_aliases`] holds the rules
//! and the one place the regex form's dialect differs from hledger's.
//!
//! Until hledger 2, Ledgeline declined to apply them: the `/REGEX/` form is
//! POSIX ERE in hledger and Rust's `regex` is a different dialect, and a
//! near-miss reimplementation would be a silent wrong answer. Every book being
//! read the way hledger 2 reads it reversed that, so the differences are
//! bridged where they can be and reported where they can't: a pattern
//! Ledgeline cannot compile, or an alias that cannot be applied, is a
//! strict-syntax finding and the name stays as written.
//!
//! [`crate::aliases`] still forwards the directives to `hledger import`, which
//! does not apply a journal's aliases to a CSV by itself.
//!
//! # What is an error, and what is a diagnostic
//!
//! A [`ParseError`] means the journal cannot be READ. It aborts the parse, so it
//! is reserved for input with no sensible interpretation — a date that does not
//! exist, an amount that is not a number, an `include` cycle.
//!
//! An unbalanced transaction is NOT one of those. It is a diagnostic: see
//! [`check_transaction_balances`], and [`crate::assertions`] for the same
//! decision about a failed balance assertion. The journal always opens, and both
//! surface through the wire's `diagnostics` array
//! ([`crate::wire::journal_to_diagnostics`]).
//!
//! One hledger behaviour is reproduced despite being a trap: a `comment` block
//! with no `end comment` silently swallows the rest of the file. Erroring would
//! make a journal hledger loads refuse to open — see the parity test in
//! `tests/parse_fixes.rs`.

mod account_aliases;
mod csv_include;
mod directives;
pub(crate) use directives::{account_block_line, account_comment_line};
mod expr;
mod fast_trim;
mod glob_walk;
mod lots;
mod semantics;
pub(crate) use semantics::settle_after_lots;
pub(crate) use semantics::unit_alias_rates;

use account_aliases::AliasRule;
pub use account_aliases::CliAliases;
pub(crate) use csv_include::CsvConversions;
pub use csv_include::DataSource;
use fast_trim::FastTrim;
use glob_walk::{GlobMatches, walk_glob};

use crate::decimal::{Dec, DecError, MAX_PARSE_PLACES};
use crate::model::{
    AccountDeclaration, AccountName, AliasDirective, Amount, AmountStyle, Anchor, AssertRule,
    AutoAmount, AutoPosting, AutoPostingRule, BalanceAssertion, Commodity, CommodityAlias,
    CommoditySide, Cost, CostKind, DataFile, DigitGroups, FindingKind, Journal, Lot, LotNotation,
    ParseFinding, PeriodExpr, PeriodKind, PeriodSpec, PeriodicTransaction, Posting, PostingType,
    ReadUnder, SourcePos, Status, Tindex, Transaction,
};
use crate::time::{TimeFormat, timeclock, timedot};
use crate::vault::{LocalVault, MemVault, Revision, Vault, VaultError, VaultPath};
use directives::DataFormat;
use std::cell::RefCell;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use thiserror::Error;

/// Errors produced while parsing a journal.
#[derive(Debug, Error, PartialEq, Eq, Clone)]
pub enum ParseError {
    /// A decimal literal failed to parse or overflowed.
    #[error("decimal error: {0}")]
    Decimal(#[from] DecError),
    /// An amount token could not be split into commodity + quantity.
    #[error("malformed amount: '{0}'")]
    MalformedAmount(String),
    /// A directive line was structurally invalid.
    #[error("malformed directive: '{0}'")]
    MalformedDirective(String),
    /// A date could not be parsed/normalized (bad components, or yearless with
    /// no `Y` default-year directive in effect).
    #[error("malformed date: {0}")]
    MalformedDate(String),
    /// A directive keyword we do not (yet) support was encountered.
    #[error("unsupported directive: '{0}'")]
    UnsupportedDirective(String),
    /// An `include`d file could not be read.
    #[error("include error: {0}")]
    Include(String),
    /// An `include` (or a journal a host names, [`admit_named_journal`])
    /// refused by a guard before anything was read — see [`IncludeRefusal`].
    /// Reads exactly as [`ParseError::Include`] does; the kind is what a host
    /// words its own message from, rather than matching this text.
    #[error("include error: {message}")]
    IncludeRefused {
        refusal: IncludeRefusal,
        message: String,
    },
    /// More than one posting in a transaction omitted its amount.
    #[error("transaction on line {0} has more than one posting with no amount")]
    MultipleElidedPostings(u32),
    /// A balance assignment hledger refuses: one on a posting with its own
    /// `date:`, or one on an account an `=` auto-posting rule posts to. The
    /// message is hledger's ([`crate::assignments`]).
    #[error("{0}")]
    BalanceAssignment(String),
    /// A stray, non-transaction indented line appeared at the top level.
    #[error("unexpected indented line (expected a transaction, directive, or blank line)")]
    UnexpectedIndent(u32),
    /// A located wrapper: an underlying error at a specific file + line, with
    /// the line's text, so diagnostics point at the exact source — crucially,
    /// naming which `include`d file the problem is in.
    ///
    /// An empty `line_text` prints no snippet line at all: that is how an
    /// error about a file outside the journal folder reads, whose text is
    /// never shown ([`conceal_outside`]).
    ///
    /// `refusal` keeps the [`IncludeRefusal`] of a located
    /// [`ParseError::IncludeRefused`], which its `message` only spells out.
    #[error("{source_name}:{line}: {message}{}", snippet(*line, line_text))]
    Located {
        source_name: String,
        line: u32,
        line_text: String,
        message: String,
        refusal: Option<IncludeRefusal>,
    },
}

/// Which guard refused an `include` — or a journal a host names
/// ([`admit_named_journal`]) — before anything was read (#157). Carried by
/// [`ParseError::IncludeRefused`] and a [`ParseError::Located`] wrapping one
/// ([`ParseError::include_refusal`]), so a host can say why in its own words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IncludeRefusal {
    /// A hidden location: a file or folder whose name starts with `.`, in the
    /// folder or reached out of it ([`crate::vault::hidden_beyond`]).
    Hidden,
    /// A system location (`/etc`, `/usr`, `C:\Windows`, …) at the target or
    /// at any hop of a link chain ([`crate::vault::system_location`]).
    System,
    /// A network share or a device path (`\\server\…`, `//server/…`,
    /// `\\?\…`, `/net/…`; [`crate::vault::network_or_device`]).
    Network,
    /// Not a regular file: a pipe, a socket or a device.
    NotRegularFile,
    /// Names a file hledger reads beyond a linked folder, which the folder has
    /// no name for: written inside a file outside the folder
    /// ([`place_from_linked`]), or climbing out of a link with `..`
    /// ([`place_written`]).
    BeyondLinkedFolder,
    /// Outside the folder, on a vault that does not follow links out (a
    /// phone's, an in-memory one): the file can't be read there at all.
    NotFollowed,
}

impl ParseError {
    /// The guard that refused an `include`, when that is what this error is
    /// (located or not); `None` for every other error.
    #[must_use]
    pub fn include_refusal(&self) -> Option<IncludeRefusal> {
        match self {
            Self::IncludeRefused { refusal, .. } => Some(*refusal),
            Self::Located { refusal, .. } => *refusal,
            _ => None,
        }
    }
}

/// The `    15 | text` line under a [`ParseError::Located`] message, or nothing
/// when there is no text to quote.
fn snippet(line: u32, line_text: &str) -> String {
    if line_text.is_empty() {
        String::new()
    } else {
        format!("\n    {line} | {line_text}")
    }
}

/// Hard cap on `include` nesting depth. hledger 1.52 imposes no depth limit at
/// all, but unbounded recursion here is a stack overflow (`SIGABRT`, not a
/// catchable panic), so a cap is required. 20 is far beyond any real journal
/// layout and, because the error aborts the whole parse immediately, it also
/// bounds a "billion laughs" include bomb to ~20 file reads.
const MAX_INCLUDE_DEPTH: usize = 20;

/// Hard cap on the total number of `include`d files in one parse. Depth alone
/// still permits a wide fan-out bomb (a binary tree of depth 19 is ~500k
/// parses); this bounds the total work regardless of shape. Generous relative
/// to real journals, which split into tens of files, not thousands.
const MAX_INCLUDE_FILES: usize = 1000;

/// Hard cap on the number of digit-group sizes kept in an [`AmountStyle`].
///
/// **Why a cap at all.** A `commodity` directive's style is cloned into every
/// amount of that commodity (see [`parse_amount`]), so the group vector is
/// retained once per *amount* while the directive that declared it is charged
/// once against the file size. `commodity $1,1,…,1.00` with 20k separators
/// across 2k postings turned a 127 KB journal into 80 MB of retained group
/// entries, and the ratio grows with both factors without bound.
///
/// **Why 39 loses nothing.** Group sizes describe the INTEGER digits, and every
/// quantity the engine can hold is an `i128` mantissa — 39 decimal digits at the
/// very widest, since `i128::MAX` is `1.7 × 10^38`. A renderer walks the sizes
/// right-to-left consuming at least one digit each (`groupDigits` in
/// `web/src/lib/domain/money.ts` stops outright on a non-positive size), so it
/// runs out of digits before it can reach a 40th entry. Real groupings are one
/// or two entries: `[3]` for thousands, `[3,2]` for the Indian lakh.
const MAX_DIGIT_GROUPS: usize = 39;

/// Canonical display style per commodity, built from `commodity` directives (or
/// first occurrence).
type Styles = HashMap<Commodity, AmountStyle>;

/// The context needed to parse an amount token: the known commodity styles, the
/// journal-wide default decimal mark (from a `decimal-mark` directive), and the
/// default commodity + style (from a `D` directive) applied to bare numbers.
/// `Copy` so it threads cheaply through the parse helpers.
#[derive(Clone, Copy)]
struct AmountCtx<'a> {
    styles: &'a Styles,
    default_mark: Option<char>,
    default_commodity: Option<&'a (Commodity, AmountStyle)>,
    /// Styles declared OUTSIDE this text — a projection scenario reads its
    /// main journal's `commodity` directives through this — consulted only
    /// after the text's own declarations and only when it sets no
    /// `decimal-mark` of its own. See [`parse_journal_with_styles`].
    inherited: &'a Styles,
    /// The `Y`/`apply year` default year, for a yearless Ledger lot date.
    default_year: Option<i32>,
    /// Where amount-level [`Note`]s go (a decimal mark hledger 2 would refuse,
    /// say); the line is stamped by whoever knows it.
    notes: &'a RefCell<Vec<Note>>,
}

/// A finding noticed while reading one line, before it is placed: see
/// [`ParseFinding`], which it becomes.
#[derive(Debug)]
struct Note {
    /// The 1-based line, once a caller that knows it has stamped it.
    line: Option<u32>,
    kind: FindingKind,
    message: String,
}

impl AmountCtx<'_> {
    /// Record a strict-syntax finding on the line being read.
    fn note(&self, message: String) {
        self.notes.borrow_mut().push(Note {
            line: None,
            kind: FindingKind::Strict,
            message,
        });
    }

    /// Stamp `line` on every note recorded since `from` that has no line yet.
    fn stamp(&self, from: usize, line: u32) {
        for note in self.notes.borrow_mut().iter_mut().skip(from) {
            note.line.get_or_insert(line);
        }
    }

    fn note_count(&self) -> usize {
        self.notes.borrow().len()
    }
}

/// How an account name read on the current line becomes the journal's
/// account: the aliases in force, then the `apply account` parent (hledger 2's
/// order; [`account_aliases`]).
struct AccountNaming<'a> {
    aliases: &'a [AliasRule],
    prefix: Option<String>,
}

impl AccountNaming<'_> {
    /// `written` as the journal names it. An alias that can't be applied
    /// (hledger 2 refuses the journal) leaves the name unaliased, with why.
    fn name(&self, written: &str) -> (String, Option<String>) {
        let (aliased, problem) = match account_aliases::apply(self.aliases, written) {
            Ok(aliased) => (aliased, None),
            Err(problem) => (written.to_string(), Some(problem)),
        };
        let named = match &self.prefix {
            Some(prefix) => format!("{prefix}:{aliased}"),
            None => aliased,
        };
        (named, problem)
    }
}

/// Whether `decl` gives its account `type: G`.
fn declares_gain(decl: &AccountDeclaration) -> bool {
    decl.tags.iter().any(|(name, value)| {
        name == "type" && matches!(value.trim().to_lowercase().as_str(), "g" | "gain" | "gains")
    })
}

/// Mutable accumulators shared across the top-level file and any `include`d
/// files, so transaction indices and declarations continue seamlessly.
struct Ctx<'v> {
    /// Where every `include` is read from, and confined to.
    vault: &'v dyn Vault,
    /// In-memory replacements for files, by vault path: the editor's
    /// reparse-to-validate input. A file present here is never read.
    overrides: Option<&'v HashMap<VaultPath, String>>,
    /// The main file's vault path and the key it is recorded under. The key is
    /// [`Vault::key`] for every caller but the text-only wrappers, which keep
    /// the key they always recorded (see [`resolve_source_file`]).
    main: VaultPath,
    main_key: PathBuf,
    /// Every file read from the vault during this parse, in first-read order,
    /// with exactly the bytes parsed and their [`Revision`].
    sources: Vec<ParsedSource>,
    styles: Styles,
    /// See [`AmountCtx::inherited`].
    inherited: Styles,
    default_decimal_mark: Option<char>,
    default_commodity: Option<(Commodity, AmountStyle)>,
    default_year: Option<i32>,
    commodity_styles: Vec<(Commodity, AmountStyle)>,
    commodity_tags: Vec<(Commodity, Vec<(String, String)>)>,
    accounts: Vec<AccountDeclaration>,
    /// Account name → its index in [`Self::accounts`], so a repeated
    /// `account` directive merges into the first ([`Self::declare`]).
    account_index: HashMap<String, usize>,
    /// The accounts declared `type: G` so far, in the order of
    /// [`Self::accounts`], which hledger 2 sets aside when balancing a
    /// disposal ([`balance_postings`]). Every transaction reads it.
    gain_accounts: Arc<[String]>,
    aliases: Vec<AliasDirective>,
    /// Indices into [`Self::aliases`] of the aliases in force **right here**.
    ///
    /// hledger's aliases are positional and file-scoped, so this is a stack
    /// discipline rather than a set: an `include` inherits the current scope
    /// (aliases flow inward), and the scope is restored when that file returns
    /// (they never flow back out). `end aliases` clears it. Verified against
    /// hledger 1.52 in all three directions.
    alias_scope: Vec<usize>,
    /// The aliases in force right here, compiled, in declaration order: the
    /// `alias` directives of [`Self::alias_scope`] plus every account `alias:`
    /// tag, with the same scope ([`account_aliases`]).
    alias_rules: Vec<AliasRule>,
    prices: crate::price_table::PriceTableBuilder,
    transactions: Vec<Transaction>,
    /// Transactions from timedot/timeclock sources: see
    /// [`Journal::time_transactions`].
    time_transactions: Vec<Transaction>,
    periodic_transactions: Vec<PeriodicTransaction>,
    auto_rules: Vec<AutoPostingRule>,
    /// Every source file read so far (main + `include`s), in first-read order and
    /// deduplicated, as resolved absolute paths. Feeds [`Journal::source_files`].
    source_files: Vec<PathBuf>,
    /// The main journal file's own directory: an `include` is placed relative
    /// to the including file, and a hidden entry is judged below this. See
    /// [`admit_include`].
    include_root: VaultPath,
    /// The canonical paths of the files on the current `include` stack — the
    /// ancestors of the file being parsed, NOT including that file itself. A
    /// stack (rather than a global visited set) so a diamond include resolves
    /// like hledger's: including the same file from two different branches is
    /// legal and parses it twice.
    include_stack: Vec<VaultPath>,
    /// How many `include`s have been admitted so far, capped by
    /// [`MAX_INCLUDE_FILES`].
    includes_admitted: usize,
    /// The MAIN file's leading comment, if it opens with one. Set once, by the
    /// first [`parse_source`] call; `include`d files never touch it. Feeds
    /// [`Journal::leading_comment`] — see [`leading_comment`].
    leading_comment: Option<String>,
    tindex: u32,
    /// Whether time sources become [`Self::time_transactions`]. Off for a
    /// time book's own read ([`parse_time_rollup`]), which parses every time
    /// file losslessly itself and wants each one recorded, not refused.
    build_time: bool,
    commodity_aliases: Vec<CommodityAlias>,
    /// See [`Journal::declared_commodities`].
    declared_commodities: Vec<Commodity>,
    assert_rules: Vec<AssertRule>,
    findings: Vec<ParseFinding>,
    /// Amount-level notes not yet placed as findings.
    notes: RefCell<Vec<Note>>,
    /// For each open `apply year`, the default year it replaced (hledger 2
    /// restores it at `end apply year`).
    apply_years: Vec<Option<i32>>,
    /// Each open `apply account`'s parent, outermost first.
    account_prefixes: Vec<String>,
    /// The CSV data converted so far ([`csv_include`]).
    csv: CsvConversions,
    /// Every CSV data and rules file read or looked for, in first-read
    /// order, and the same files as [`Journal::data_files`] lists them.
    data: Vec<DataSource>,
    data_files: Vec<DataFile>,
}

impl<'v> Ctx<'v> {
    fn new(
        vault: &'v dyn Vault,
        main: &VaultPath,
        main_key: PathBuf,
        overrides: Option<&'v HashMap<VaultPath, String>>,
    ) -> Self {
        Ctx {
            vault,
            overrides,
            include_root: main.parent().unwrap_or_default(),
            main: main.clone(),
            main_key,
            sources: Vec::new(),
            styles: HashMap::new(),
            inherited: HashMap::new(),
            default_decimal_mark: None,
            default_commodity: None,
            default_year: None,
            commodity_styles: Vec::new(),
            commodity_tags: Vec::new(),
            accounts: Vec::new(),
            account_index: HashMap::new(),
            gain_accounts: Arc::default(),
            aliases: Vec::new(),
            alias_scope: Vec::new(),
            alias_rules: Vec::new(),
            prices: crate::price_table::PriceTableBuilder::default(),
            transactions: Vec::new(),
            time_transactions: Vec::new(),
            periodic_transactions: Vec::new(),
            auto_rules: Vec::new(),
            source_files: Vec::new(),
            include_stack: Vec::new(),
            includes_admitted: 0,
            leading_comment: None,
            tindex: 0,
            build_time: true,
            commodity_aliases: Vec::new(),
            declared_commodities: Vec::new(),
            assert_rules: Vec::new(),
            findings: Vec::new(),
            notes: RefCell::new(Vec::new()),
            apply_years: Vec::new(),
            account_prefixes: Vec::new(),
            csv: CsvConversions::default(),
            data: Vec::new(),
            data_files: Vec::new(),
        }
    }

    /// The journal read, with hledger 2's journal-wide commodity semantics
    /// applied ([`semantics`]).
    fn into_journal(self, source_name: &str) -> Result<Journal, ParseError> {
        // Every commodity whose amounts were read with a declared style: the
        // journal's own, or one lent by the journal it is read beside.
        let declared: HashSet<Commodity> = self
            .styles
            .keys()
            .chain(self.inherited.keys())
            .cloned()
            .collect();
        let mut journal = Journal {
            source_name: source_name.to_string(),
            source_files: self.source_files,
            data_files: self.data_files,
            transactions: self.transactions,
            time_transactions: self.time_transactions,
            periodic_transactions: self.periodic_transactions,
            auto_rules: self.auto_rules,
            accounts: self
                .accounts
                .into_iter()
                .map(settle_repeated_type)
                .collect(),
            aliases: self.aliases,
            commodity_styles: self.commodity_styles,
            commodity_tags: self.commodity_tags,
            commodity_aliases: self.commodity_aliases,
            declared_commodities: {
                let mut seen = std::collections::HashSet::new();
                self.declared_commodities
                    .into_iter()
                    .filter(|commodity| seen.insert(commodity.clone()))
                    .collect()
            },
            assert_rules: self.assert_rules,
            findings: self.findings,
            prices: self.prices.finish(),
            default_commodity: self.default_commodity.map(|(commodity, _style)| commodity),
            decimal_mark: self.default_decimal_mark,
            leading_comment: self.leading_comment,
            joined_types: None,
        };
        semantics::finish(&mut journal, &declared)?;
        // After `finish`, so an assignment reads canonical commodities.
        if crate::assignments::resolve_journal(&mut journal)? {
            // hledger settles its styles again once it has balanced, with
            // the assigned amounts and the legs inferred beside them.
            semantics::settle_again(&mut journal, &declared);
        }
        Ok(journal)
    }

    /// Record an `account` directive. A repeat of an account declared
    /// already is legal in hledger and merged into the first: its tags and
    /// aliases join the first's, and the directive itself is kept in
    /// [`AccountDeclaration::repeats`] (hledger 2.0 and 1.52: `accounts
    /// --declared` lists the account once, at its first position, and every
    /// declaration's tags match). [`settle_repeated_type`] then picks the
    /// type, once every directive is in.
    fn declare(&mut self, decl: AccountDeclaration) {
        let gain = declares_gain(&decl);
        if let Some(&at) = self.account_index.get(&decl.name.0) {
            let first = &mut self.accounts[at];
            first.tags.extend(decl.tags.iter().cloned());
            first.aliases.extend(decl.aliases.iter().cloned());
            first.repeats.push(decl);
        } else {
            self.account_index
                .insert(decl.name.0.clone(), self.accounts.len());
            self.accounts.push(decl);
        }
        if gain {
            self.gain_accounts = self
                .accounts
                .iter()
                .filter(|decl| declares_gain(decl))
                .map(|decl| decl.name.0.clone())
                .collect();
        }
    }

    /// The context an amount on the current line is read in.
    fn amount_ctx(&self) -> AmountCtx<'_> {
        AmountCtx {
            styles: &self.styles,
            default_mark: self.default_decimal_mark,
            default_commodity: self.default_commodity.as_ref(),
            inherited: &self.inherited,
            default_year: self.default_year,
            notes: &self.notes,
        }
    }

    /// The `apply account` parent in force, if any (`a:b` for nested blocks).
    fn account_prefix(&self) -> Option<String> {
        (!self.account_prefixes.is_empty()).then(|| self.account_prefixes.join(":"))
    }

    /// How an account name read here becomes the journal's.
    fn naming(&self) -> AccountNaming<'_> {
        AccountNaming {
            aliases: &self.alias_rules,
            prefix: self.account_prefix(),
        }
    }

    /// Turn every note recorded so far into a [`ParseFinding`] in
    /// `source_file`, unstamped ones at `line`, attached to `transaction`.
    fn place_notes(&mut self, source_file: &Path, line: u32, transaction: Option<usize>) {
        let notes = std::mem::take(&mut *self.notes.borrow_mut());
        self.findings
            .extend(notes.into_iter().map(|note| ParseFinding {
                kind: note.kind,
                source_file: source_file.to_path_buf(),
                line: note.line.unwrap_or(line),
                transaction,
                account: None,
                message: note.message,
            }));
    }

    /// Record a finding directly (one not raised while reading an amount).
    fn find(&mut self, kind: FindingKind, source_file: &Path, line: u32, message: String) {
        self.findings.push(ParseFinding {
            kind,
            source_file: source_file.to_path_buf(),
            line,
            transaction: None,
            account: None,
            message,
        });
    }
}

/// The absolute key a journal file is addressed by when it is named by a path
/// rather than a vault: canonicalized when it exists on disk, else the path as
/// given (so an in-memory source with a placeholder name still resolves to a
/// stable key). The text-only entry points ([`parse_journal`],
/// [`parse_journal_with_overrides`]) record the main file under this key, which
/// for any journal that exists is exactly the [`Vault::key`] a [`LocalVault`]
/// would give it.
pub(crate) fn resolve_source_file(path: impl AsRef<Path>) -> PathBuf {
    let path = path.as_ref();
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// One source file a vault parse read, as it was read.
#[derive(Debug, Clone)]
pub struct ParsedSource {
    /// Where it is in the vault.
    pub path: VaultPath,
    /// The exact text parsed, and the revision of those bytes. `None` when the
    /// text did not come from storage — it was an override, or the caller's.
    pub read: Option<(String, Revision)>,
    /// The time format it was read as (an `include` prefix or its
    /// extension), or `None` for a journal.
    pub time_format: Option<TimeFormat>,
}

/// A journal parsed through a vault ([`parse_journal_in`]), with every source
/// file it read.
///
/// The sources are what lets a caller that goes on to *write* those files (the
/// editor) pin the write to exactly the bytes that were parsed, instead of
/// reading every file a second time and hoping it had not changed in between.
#[derive(Debug, Clone)]
pub struct ParsedJournal {
    pub journal: Journal,
    /// Main file first, then each `include`d file in first-read order; a file
    /// included twice (a diamond) appears once, as first read.
    pub sources: Vec<ParsedSource>,
    /// Every CSV data and rules file its `include`s read or looked for, in
    /// first-read order ([`Journal::data_files`] with their revisions).
    pub data: Vec<DataSource>,
    /// The conversions, for the editor to parse its own edits of the same
    /// journal with ([`parse_reusing`]).
    pub(crate) conversions: CsvConversions,
}

/// Parse the journal whose main file is `main` in `vault`, reading every
/// `include` through the vault and confining it to `main`'s directory.
///
/// A file whose vault path is a key in `overrides` is parsed from that text and
/// never read; every other file is read with [`Vault::read_pinned`], and its
/// text and [`Revision`] come back in [`ParsedJournal::sources`].
///
/// Source files are recorded under [`Vault::key`]; the journal's `source_name`
/// is the main file's key.
///
/// # Errors
/// [`ParseError::Include`] when the main file cannot be read (including
/// [`crate::vault::VaultError::NotDownloaded`]), and every error
/// [`parse_journal`] reports.
pub fn parse_journal_in(
    vault: &dyn Vault,
    main: &VaultPath,
    overrides: &HashMap<VaultPath, String>,
) -> Result<ParsedJournal, ParseError> {
    let main_key = vault.key(main);
    let source_name = main_key.to_string_lossy().into_owned();
    parse_in(vault, main, main_key, &source_name, overrides)
}

/// [`parse_journal_in`] with the main file's recorded key and `source_name`
/// chosen by the caller — the editor keeps whatever spelling the journal was
/// opened with, exactly as [`parse_journal`] does.
pub(crate) fn parse_in(
    vault: &dyn Vault,
    main: &VaultPath,
    main_key: PathBuf,
    source_name: &str,
    overrides: &HashMap<VaultPath, String>,
) -> Result<ParsedJournal, ParseError> {
    let conversions = CsvConversions::default();
    parse_reusing(vault, main, main_key, source_name, overrides, conversions)
}

/// [`parse_in`] with CSV data an earlier parse of the same journal already
/// converted: read again, it would only be slower, and a file rewritten in
/// between would make a journal nobody has seen.
pub(crate) fn parse_reusing(
    vault: &dyn Vault,
    main: &VaultPath,
    main_key: PathBuf,
    source_name: &str,
    overrides: &HashMap<VaultPath, String>,
    conversions: CsvConversions,
) -> Result<ParsedJournal, ParseError> {
    refuse_data_file(vault, main)?;
    let (text, revision) = match overrides.get(main) {
        Some(text) => (std::borrow::Cow::Borrowed(text.as_str()), None),
        None => {
            let (text, revision) = read_source(vault, main)
                .map_err(|e| ParseError::Include(format!("could not read {source_name}: {e}")))?;
            (std::borrow::Cow::Owned(text), Some(revision))
        }
    };
    let mut ctx = Ctx::new(vault, main, main_key, Some(overrides));
    ctx.csv = conversions;
    // A main file that is itself outside the folder — a journal a host named
    // by a path or a link out of it ([`admit_named_journal`]) — keeps its text
    // out of errors, as an included one does. The desktop opens its journal
    // by its real path ([`crate::vault::LocalVault::for_journal`]), so there
    // the main file is never one.
    let main_outside = main.is_outside() || linked_out(main, &ctx).is_some();
    parse_source(&text, source_name, main, &mut ctx).map_err(|error| {
        if main_outside {
            conceal_outside(error, source_name)
        } else {
            error
        }
    })?;
    let main_read = match (text, revision) {
        (std::borrow::Cow::Owned(text), Some(revision)) => Some((text, revision)),
        _ => None,
    };
    let sources = std::iter::once(ParsedSource {
        path: main.clone(),
        read: main_read,
        time_format: TimeFormat::of_path(main.as_str()),
    })
    .chain(std::mem::take(&mut ctx.sources))
    .collect();
    Ok(ParsedJournal {
        data: std::mem::take(&mut ctx.data),
        conversions: std::mem::take(&mut ctx.csv),
        journal: ctx.into_journal(source_name)?,
        sources,
    })
}

/// Parse a time roll-up: [`parse_journal_in`], except that time
/// files are only read and recorded in [`ParsedJournal::sources`] (with their
/// format), never turned into transactions or refused for a bad line: the
/// time book parses each one losslessly itself and reports its lines as
/// findings. Directives (`account` declarations above all) and journal
/// syntax are read and checked as usual.
pub(crate) fn parse_time_rollup(
    vault: &dyn Vault,
    main: &VaultPath,
) -> Result<ParsedJournal, ParseError> {
    let main_key = vault.key(main);
    let source_name = main_key.to_string_lossy().into_owned();
    let (text, revision) = read_source(vault, main)
        .map_err(|e| ParseError::Include(format!("could not read {source_name}: {e}")))?;
    let mut ctx = Ctx::new(vault, main, main_key, None);
    ctx.build_time = false;
    parse_source(&text, &source_name, main, &mut ctx)?;
    let sources = std::iter::once(ParsedSource {
        path: main.clone(),
        read: Some((text, revision)),
        time_format: TimeFormat::of_path(main.as_str()),
    })
    .chain(std::mem::take(&mut ctx.sources))
    .collect();
    Ok(ParsedJournal {
        data: std::mem::take(&mut ctx.data),
        conversions: std::mem::take(&mut ctx.csv),
        journal: ctx.into_journal(&source_name)?,
        sources,
    })
}

/// Read one source file as UTF-8 with its revision.
///
/// Non-UTF-8 content is an error, never a lossy decode — the editor reads
/// through here, and a lossy decode would later write mojibake back over the
/// original. A bare "stream did not contain valid UTF-8" reads as an
/// unexplained failure to open the user's books (a `£` or a `ñ` in a Latin-1
/// payee is enough), so the message says what to do about it.
fn read_source(vault: &dyn Vault, path: &VaultPath) -> Result<(String, Revision), String> {
    let (bytes, revision) = vault
        .read_pinned(path, None)
        .map_err(|error| read_failure(&error))?;
    let text = String::from_utf8(bytes).map_err(|_| {
        "the file is not valid UTF-8. Ledgeline reads and writes UTF-8 journals only; convert \
         it first (e.g. `iconv -f latin1 -t utf-8`) so no character is silently rewritten"
            .to_string()
    })?;
    Ok((text, revision))
}

/// Why a source could not be read, without the vault error's own path prefix
/// (every caller names the file itself).
fn read_failure(error: &VaultError) -> String {
    match error {
        VaultError::NotFound { .. } => "No such file or directory".to_string(),
        VaultError::NotDownloaded { .. } => {
            "the file is not downloaded to this device yet".to_string()
        }
        VaultError::Io { source, .. } => source.to_string(),
        other => std::io::Error::from(other.kind()).to_string(),
    }
}

/// The vault a text-only entry point resolves `include`s through, and the main
/// file's place in it.
///
/// A journal that is named by an absolute path (or one that exists) is a
/// [`LocalVault`] rooted at its real directory — the same vault the desktop
/// opens it with. A name with no real directory (an in-memory placeholder such
/// as `"test.journal"`) gets an EMPTY vault: its `include`s resolve nowhere,
/// rather than against whatever the process's working directory happens to be.
pub(crate) fn vault_for_source_name(source_name: &str) -> (Box<dyn Vault>, VaultPath) {
    let path = Path::new(source_name);
    if let Ok((vault, main)) = LocalVault::for_journal(path)
        && vault.root().is_absolute()
    {
        return (Box::new(vault), main);
    }
    let main = path
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .and_then(|name| VaultPath::root().child(name).ok())
        .unwrap_or_else(|| VaultPath::new("journal").unwrap_or_default());
    (Box::new(MemVault::with_root("")), main)
}

/// Parse `text` (the contents of the journal at `source_name`) into a balanced
/// [`Journal`]. `include`d files are resolved relative to `source_name`'s real
/// directory and confined to it; a `source_name` with no real directory
/// includes nothing (see [`vault_for_source_name`]).
pub fn parse_journal(text: &str, source_name: &str) -> Result<Journal, ParseError> {
    parse_seeded(text, source_name, |_| {})
}

/// [`parse_journal`], with `seed` setting up the context first.
fn parse_seeded(
    text: &str,
    source_name: &str,
    seed: impl FnOnce(&mut Ctx<'_>),
) -> Result<Journal, ParseError> {
    let (vault, main) = vault_for_source_name(source_name);
    let mut ctx = Ctx::new(&*vault, &main, resolve_source_file(source_name), None);
    seed(&mut ctx);
    parse_source(text, source_name, &main, &mut ctx)?;
    ctx.into_journal(source_name)
}

/// [`parse_journal`], with `inherited` commodity styles in force as though a
/// file that included this one had declared them first.
///
/// What a projection scenario needs from its main journal: hledger reads
/// `$11,344` as 11.344 in a file with no `commodity $1,000.00` of its own
/// (a lone comma followed by three digits is a decimal mark to it), and a
/// sibling `-f main.journal` does NOT lend its directives. Read as the user
/// means it — the way `include main.journal` would — a scenario's amounts
/// follow the main journal's declared styles. The scenario's own `commodity`
/// and `decimal-mark` directives still win. Verified against hledger 1.52,
/// 2026-10-28.
///
/// # Errors
/// As [`parse_journal`].
pub fn parse_journal_with_styles(
    text: &str,
    source_name: &str,
    inherited: &[(Commodity, AmountStyle)],
) -> Result<Journal, ParseError> {
    parse_seeded(text, source_name, |ctx| {
        ctx.inherited = inherited.iter().cloned().collect();
    })
}

/// How a journal reads an amount written into it, and so what a writer must
/// render one in: its declared commodity styles (`commodity` and `D`
/// directives), its `decimal-mark` directive and its `D` default commodity.
/// Rendered with `.` regardless, `*0.1` reads as `1` under `decimal-mark ,`
/// and `1500.50 EUR` as `150050 EUR` under `commodity 1.000,00 EUR`, in this
/// parser and in hledger 1.52 alike (verified 2026-10-28).
#[derive(Debug, Clone, Copy, Default)]
pub struct JournalStyles<'a> {
    /// Declared commodity styles, in declaration order.
    pub declared: &'a [(Commodity, AmountStyle)],
    /// The `decimal-mark` directive's mark.
    pub decimal_mark: Option<char>,
    /// The `D` directive's commodity, which a bare number adopts.
    pub default_commodity: Option<&'a Commodity>,
}

impl<'a> JournalStyles<'a> {
    /// The styles an amount written where `rule` stands is read with: only the
    /// directives above it count.
    #[must_use]
    pub fn at_rule(rule: &'a AutoPostingRule) -> Self {
        Self::under(&rule.read_under)
    }

    /// The styles in force under `under`'s directives.
    #[must_use]
    pub fn under(under: &'a ReadUnder) -> Self {
        Self {
            declared: &under.commodity_styles,
            decimal_mark: under.decimal_mark,
            default_commodity: under.default_commodity.as_ref(),
        }
    }

    /// The styles an amount written at the end of `journal` itself is read
    /// with.
    #[must_use]
    pub fn of(journal: &'a Journal) -> Self {
        Self {
            declared: &journal.commodity_styles,
            decimal_mark: journal.decimal_mark,
            default_commodity: journal.default_commodity.as_ref(),
        }
    }

    /// `commodity`'s declared style; the last declaration wins, as it does
    /// in the parser.
    #[must_use]
    pub fn declared_style(&self, commodity: &Commodity) -> Option<&'a AmountStyle> {
        self.declared
            .iter()
            .rev()
            .find(|(declared, _)| declared == commodity)
            .map(|(_, style)| style)
    }

    /// The decimal mark an amount in `commodity` (empty for a bare number) is
    /// read with, in [`parse_amount`]'s order: the declared mark of the
    /// commodity (the `D` commodity for a bare number), then the
    /// `decimal-mark` directive's. `.` when none applies, which the parser
    /// infers from a lone mark anyway.
    #[must_use]
    pub fn decimal_mark_for(&self, commodity: &Commodity) -> char {
        let style = match self.default_commodity {
            Some(default) if commodity.0.is_empty() => self.declared_style(default),
            _ => self.declared_style(commodity),
        };
        style
            .and_then(|style| style.decimal_mark)
            .or(self.decimal_mark)
            .unwrap_or('.')
    }
}

/// [`parse_journal`] of `text` read as though it followed `styles`'
/// directives in the same file — how an amount written into that journal
/// will be read, so a writer can check its text means what it rendered.
/// For a whole file read BESIDE a journal, use [`parse_journal_with_styles`]:
/// there the file's own `decimal-mark` outranks an inherited style, and here
/// it would not.
///
/// # Errors
/// As [`parse_journal`].
pub fn parse_journal_under(
    text: &str,
    source_name: &str,
    styles: &JournalStyles<'_>,
) -> Result<Journal, ParseError> {
    parse_seeded(text, source_name, |ctx| {
        ctx.styles = styles.declared.iter().cloned().collect();
        ctx.default_decimal_mark = styles.decimal_mark;
        ctx.default_commodity = styles.default_commodity.and_then(|commodity| {
            styles
                .declared_style(commodity)
                .map(|style| (commodity.clone(), style.clone()))
        });
    })
}

/// Parse the journal rooted at `main_source_name`, resolving `include`s from an
/// in-memory `overrides` map before falling back to disk.
///
/// Any file whose resolved absolute path (see [`resolve_source_file`]) is a key
/// in `overrides` is read from that map; every other file (the main file
/// included) is read from disk exactly as [`parse_journal`] would. The path
/// form of [`parse_journal_in`], kept for callers that hold paths.
pub fn parse_journal_with_overrides(
    main_source_name: &str,
    overrides: &HashMap<PathBuf, String>,
) -> Result<Journal, ParseError> {
    let (vault, main) = vault_for_source_name(main_source_name);
    let main_key = resolve_source_file(main_source_name);
    let by_vault_path: HashMap<VaultPath, String> = overrides
        .iter()
        .filter_map(|(key, text)| {
            let resolved = resolve_source_file(key);
            let path = if resolved == main_key {
                Some(main.clone())
            } else {
                crate::vault::place_native(&*vault, &resolved)
            };
            path.map(|path| (path, text.clone()))
        })
        .collect();
    parse_in(&*vault, &main, main_key, main_source_name, &by_vault_path)
        .map(|parsed| parsed.journal)
}

/// Refuse a main file that is CSV data or a rules file, by its own name or by
/// that of the file it links to. hledger picks how to read a file by its
/// extension, so handed one it would read what this parser never looked at,
/// and run the command of a rules file's `source | …`.
///
/// Asked where books are opened, not of [`parse_journal`]'s text: the entries
/// an import makes from `bank.csv` are parsed under that name.
fn refuse_data_file(vault: &dyn Vault, main: &VaultPath) -> Result<(), ParseError> {
    let is_data = |name: &str| directives::data_extension(name).is_some();
    let leads_to_data = || {
        real_location(vault, main)
            .and_then(|real| Some(is_data(real.file_name()?.to_str()?)))
            .unwrap_or_default()
    };
    if is_data(main.as_str()) || leads_to_data() {
        return Err(ParseError::Include(format!(
            "{main} is CSV data or a rules file, not a journal; include it from a journal instead"
        )));
    }
    Ok(())
}

/// Parse one source (the top file or an included one, at `source` in the
/// vault) into `ctx`: as a time file when its extension names a time format
/// (`hledger -f day.timedot` reads it as one), else as a journal.
fn parse_source(
    text: &str,
    source_name: &str,
    source: &VaultPath,
    ctx: &mut Ctx,
) -> Result<(), ParseError> {
    match TimeFormat::of_path(source.as_str()) {
        Some(format) => parse_time_source(text, source_name, source, format, ctx),
        None => parse_journal_source(text, source_name, source, ctx),
    }
}

/// The key `source` is recorded under, recorded in `ctx.source_files` (main or
/// `include`d) so the whole dependency set is known for live-reload watching,
/// even for directive-only includes. Deduplicated to stay stable if the same
/// file is included more than once.
fn record_source(source: &VaultPath, ctx: &mut Ctx) -> PathBuf {
    let source_file = if *source == ctx.main {
        ctx.main_key.clone()
    } else {
        ctx.vault.key(source)
    };
    if !ctx.source_files.contains(&source_file) {
        ctx.source_files.push(source_file.clone());
    }
    source_file
}

/// Parse one journal source into `ctx`.
fn parse_journal_source(
    text: &str,
    source_name: &str,
    source: &VaultPath,
    ctx: &mut Ctx,
) -> Result<(), ParseError> {
    // Are we the MAIN file? Every parse starts with an empty `source_files`, and
    // `record_source` is the first thing that ever writes to it, so "nothing
    // recorded yet" is exactly "this is the top-level file". Read BEFORE it.
    let is_main_file = ctx.source_files.is_empty();
    let source_file = record_source(source, ctx);
    // PARSE-9: a UTF-8 BOM is not `char::is_whitespace`, so `trim_start` left it
    // attached to the first token and the first-char dispatch below fell through
    // to `other =>` — failing the WHOLE file with
    // `unsupported directive: '\u{feff}2024-01-01'`. hledger strips it per source
    // file, and Windows/Excel-exported journals routinely carry one. Stripped
    // here (not in `parse_journal`) so an `include`d file is covered too.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    // Retain the main file's opening comment for `crate::title`. AFTER the BOM
    // strip above, or a Windows-exported journal's title would silently begin
    // with U+FEFF. `include`d files deliberately do not contribute: the title
    // names the journal the user opened, and an included file's header describes
    // that file alone.
    if is_main_file {
        ctx.leading_comment = leading_comment(text);
    }
    let lines: Vec<&str> = text.lines().collect();
    // `apply` blocks are file-scoped: whatever this file leaves open closes
    // when it ends (hledger 2), so remember how deep the stacks were.
    let apply_years_depth = ctx.apply_years.len();
    let prefixes_depth = ctx.account_prefixes.len();
    // The run of comment lines directly above the next transaction: its
    // first line, while nothing but comment lines has followed it.
    let mut comment_run: Option<usize> = None;

    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let line_no = to_u32(i + 1);
        let trimmed = line.fast_trim_start();

        if trimmed.is_empty() {
            comment_run = None;
            i += 1;
            continue;
        }
        let Some(first) = trimmed.chars().next() else {
            i += 1;
            continue;
        };
        if matches!(first, ';' | '#' | '*') {
            // A comment line (`;`/`#`/`*`); hledger allows these to be indented,
            // so this check must precede the stray-indent guard below.
            comment_run.get_or_insert(i);
            i += 1;
            continue;
        }
        let preceding = comment_run.take();
        if line.starts_with([' ', '\t']) {
            // A non-comment indented line only ever appears inside a transaction
            // or block directive (both consumed wholesale); reaching here means a
            // stray posting or an unsupported indented subdirective.
            return Err(locate(
                source_name,
                line_no,
                line,
                ParseError::UnexpectedIndent(line_no),
            ));
        }
        if first.is_ascii_digit() {
            ctx.tindex += 1;
            let gain_accounts = Arc::clone(&ctx.gain_accounts);
            let (mut txn, next) = parse_transaction(
                &lines,
                i,
                ctx.tindex,
                ctx.amount_ctx(),
                source_name,
                &source_file,
                &ctx.naming(),
                &gain_accounts,
            )?;
            // hledger 2 attaches the comment lines directly above, as written.
            txn.preceding_comment = preceding
                .map(|from| lines[from..i].iter().map(|l| format!("{l}\n")).collect())
                .unwrap_or_default();
            let index = ctx.transactions.len();
            ctx.place_notes(&source_file, line_no, Some(index));
            ctx.transactions.push(txn);
            i = next;
            continue;
        }

        // `=QUERY` with no space is an auto-posting rule too: hledger reads
        // `=revenue:other` exactly as `= revenue:other` (verified, 1.52), so
        // it must not fall through to "unsupported directive" and refuse the
        // whole file. Likewise `~monthly` with no space is a periodic rule,
        // as hledger reads it.
        let keyword = if trimmed.starts_with('=') {
            "="
        } else if trimmed.starts_with('~') {
            "~"
        } else {
            trimmed.split_whitespace().next().unwrap_or("")
        };
        match keyword {
            "account" => {
                let mut decl = parse_account_directive(trimmed, line_no, &source_file)
                    .map_err(|e| locate(source_name, line_no, line, e))?;
                // hledger reads the `;` lines directly under the directive as
                // the rest of its comment, tags and all; the rest of the
                // indented block is subdirectives (`directives::account_block`).
                let (comment_lines, subdirectives) = directives::account_block(&lines, i);
                for comment in &lines[i + 1..=i + comment_lines] {
                    if let Some(content) = directives::account_comment_line(comment) {
                        append_comment_line(&mut decl.comment, &mut decl.tags, content);
                    }
                }
                // hledger 2's `alias:` tag, wherever in the comment, then the
                // `alias NAME` subdirectives, which it also reads as `alias:`
                // tags, inherited by the account's postings like any other.
                decl.aliases = decl
                    .tags
                    .iter()
                    .filter(|(key, value)| key == "alias" && !value.is_empty())
                    .map(|(_, value)| value.clone())
                    .collect();
                let from_subdirectives = directives::subdirective_aliases(&subdirectives);
                decl.tags.extend(
                    from_subdirectives
                        .iter()
                        .map(|alias| ("alias".to_string(), alias.clone())),
                );
                decl.aliases.extend(from_subdirectives);
                decl.comment_lines = to_u32(comment_lines);
                let next = i + 1 + comment_lines + subdirectives.len();
                decl.subdirectives = subdirectives;
                if let Some(problem) = empty_account_part(&decl.name.0) {
                    ctx.findings.push(ParseFinding {
                        kind: FindingKind::Strict,
                        source_file: source_file.clone(),
                        line: line_no,
                        transaction: None,
                        account: Some(decl.name.0.clone()),
                        message: problem,
                    });
                }
                // The account's own `alias:` names stand for it as written,
                // before any alias or parent applies (hledger 2).
                let written = decl.name.0.clone();
                let (name, problem) = ctx.naming().name(&written);
                if let Some(problem) = problem {
                    ctx.find(FindingKind::Strict, &source_file, line_no, problem);
                }
                decl.name = AccountName(name);
                ctx.alias_rules.extend(
                    decl.aliases
                        .iter()
                        .map(|alias| AliasRule::plain(alias, &written)),
                );
                ctx.declare(decl);
                i = next;
                continue;
            }
            "commodity" => {
                let (commodity, mut style, mut tags) = parse_commodity_directive(trimmed)
                    .map_err(|e| locate(source_name, line_no, line, e))?;
                // As with `account`, hledger reads the `;` lines directly
                // under the directive as the rest of its comment, tags and
                // `alias:` tags included. The rest of the indented block is
                // subdirectives: `format AMOUNT` sets the style, others are
                // ignored.
                let (comment_lines, subdirectives) = directives::account_block(&lines, i);
                for comment in &lines[i + 1..=i + comment_lines] {
                    if let Some(content) = directives::account_comment_line(comment) {
                        tags.extend(parse_tags(content));
                    }
                }
                // hledger refuses a `format` under a directive that already
                // gave a style, or one for another commodity; Ledgeline reads
                // on with the directive's own style and flags the line.
                let styled_inline = style.is_some();
                if styled_inline
                    && let Some(spec) = directive_spec(trimmed, "commodity")
                    && lacks_decimal_mark(spec, ctx.default_decimal_mark)
                {
                    ctx.find(
                        FindingKind::Strict,
                        &source_file,
                        line_no,
                        NO_DECIMAL_MARK.to_string(),
                    );
                }
                for (offset, sub) in subdirectives.iter().enumerate() {
                    let Some(spec) = directives::format_subdirective(sub) else {
                        continue;
                    };
                    let problem = match parse_commodity_style_spec(spec) {
                        _ if styled_inline => Some(format!(
                            "{} already has a format on its directive line; hledger \
                             refuses a format subdirective as well",
                            commodity.0
                        )),
                        Ok((declared, format)) if declared == commodity => {
                            style = Some(format);
                            lacks_decimal_mark(spec, ctx.default_decimal_mark)
                                .then(|| NO_DECIMAL_MARK.to_string())
                        }
                        Ok((declared, _)) => Some(format!(
                            "this format is for {}, not {}; hledger refuses it",
                            declared.0, commodity.0
                        )),
                        Err(_) => Some(format!("hledger can't read this format: {spec}")),
                    };
                    if let Some(problem) = problem {
                        let sub_line = line_no + to_u32(1 + comment_lines + offset);
                        ctx.find(FindingKind::Strict, &source_file, sub_line, problem);
                    }
                }
                let next = i + 1 + comment_lines + subdirectives.len();
                ctx.declared_commodities.push(commodity.clone());
                for alias in directives::commodity_aliases(&commodity, &tags) {
                    if let Some(problem) = semantics::alias_problem(&ctx.commodity_aliases, &alias)
                    {
                        ctx.find(FindingKind::Strict, &source_file, line_no, problem);
                    }
                    ctx.commodity_aliases.push(alias);
                }
                // A symbol-only `commodity $` declares no style (its amounts
                // style themselves); a full spec establishes the canonical style.
                if let Some(style) = style {
                    ctx.styles.insert(commodity.clone(), style.clone());
                    ctx.commodity_styles.push((commodity.clone(), style));
                }
                if let Some(problem) = crate::holdings::commodities::currency_tag_problem(
                    &commodity,
                    &tags,
                    &ctx.commodity_tags,
                ) {
                    ctx.find(FindingKind::CommodityTag, &source_file, line_no, problem);
                }
                if !tags.is_empty() {
                    ctx.commodity_tags.push((commodity, tags));
                }
                i = next;
                continue;
            }
            "decimal-mark" => {
                ctx.default_decimal_mark = Some(
                    parse_decimal_mark_directive(trimmed)
                        .map_err(|e| locate(source_name, line_no, line, e))?,
                );
            }
            "P" => {
                let (date, commodity, price) =
                    parse_price_directive(trimmed, ctx.amount_ctx(), ctx.default_year)
                        .map_err(|e| locate(source_name, line_no, line, e))?;
                ctx.prices.push(&date, &commodity, &price, &source_file);
            }
            // `D AMOUNT` declares the default commodity + its style; bare-number
            // amounts adopt both. It also establishes that commodity's style,
            // like a `commodity` directive.
            "D" => {
                let (commodity, style) = parse_default_commodity_directive(trimmed)
                    .map_err(|e| locate(source_name, line_no, line, e))?;
                if directive_spec(trimmed, "D")
                    .is_some_and(|spec| lacks_decimal_mark(spec, ctx.default_decimal_mark))
                {
                    ctx.find(
                        FindingKind::Strict,
                        &source_file,
                        line_no,
                        NO_DECIMAL_MARK.to_string(),
                    );
                }
                ctx.styles.insert(commodity.clone(), style.clone());
                ctx.commodity_styles
                    .push((commodity.clone(), style.clone()));
                ctx.default_commodity = Some((commodity, style));
            }
            "include" => {
                let target =
                    include_target(trimmed).map_err(|e| locate(source_name, line_no, line, e))?;
                let at = csv_include::At {
                    source,
                    source_file: &source_file,
                    line: line_no,
                };
                // Confinement, cycle and budget checks all run BEFORE a file is
                // read, so a rejected include never has its contents echoed back
                // through a parse error (SEC-6's read oracle).
                if target.foreign_prefix {
                    csv_include::foreign_prefix(&at, ctx);
                } else if is_glob(&target.path) {
                    let matched = expand_glob(&target, &at, ctx)
                        .map_err(|e| locate(source_name, line_no, line, e))?;
                    for Matched { named, file } in matched {
                        match target.format.of(named.as_str()) {
                            FileFormat::Data(format) => {
                                csv_include::include_matched(named, file, format, &at, ctx)
                                    .map_err(|e| locate(source_name, line_no, line, e))?;
                            }
                            FileFormat::Journal(format) => {
                                include_file(
                                    &file,
                                    format,
                                    source,
                                    source_name,
                                    line_no,
                                    line,
                                    ctx,
                                )?;
                            }
                        }
                    }
                } else {
                    match target.format.of(&target.path) {
                        FileFormat::Data(format) => {
                            csv_include::include_named(&target.path, format, &at, ctx)
                                .map_err(|e| locate(source_name, line_no, line, e))?;
                        }
                        FileFormat::Journal(_) => {
                            let path = admit_include(&target.path, source, ctx)
                                .map_err(|e| locate(source_name, line_no, line, e))?;
                            let format = target.format.time_format(path.as_str());
                            include_file(&path, format, source, source_name, line_no, line, ctx)?;
                        }
                    }
                }
            }
            "alias" => {
                let alias = parse_alias_directive(trimmed, line_no, &source_file)
                    .map_err(|e| locate(source_name, line_no, line, e))?;
                let rule = if alias.regex {
                    AliasRule::regex(&alias.pattern, &alias.replacement)
                } else {
                    Ok(AliasRule::plain(&alias.pattern, &alias.replacement))
                };
                match rule {
                    Ok(rule) => ctx.alias_rules.push(rule),
                    // hledger refuses the journal; Ledgeline reads on without it.
                    Err(problem) => ctx.find(FindingKind::Strict, &source_file, line_no, problem),
                }
                ctx.alias_scope.push(ctx.aliases.len());
                ctx.aliases.push(alias);
            }
            "apply" => {
                match directives::apply_directive(trimmed)
                    .map_err(|e| locate(source_name, line_no, line, e))?
                {
                    directives::Apply::Year(year) => {
                        ctx.apply_years.push(ctx.default_year);
                        ctx.default_year = Some(year);
                    }
                    directives::Apply::Account(parent) => ctx.account_prefixes.push(parent),
                    directives::Apply::Ignored => {}
                }
            }
            // `end aliases`, `end apply account|year|fixed|tag`, `end tag` —
            // and nothing else; a bare `end` or `end apply` is an error in
            // hledger 2 as well.
            "end" => match directives::end_directive(trimmed)
                .map_err(|e| locate(source_name, line_no, line, e))?
            {
                directives::End::Aliases => close_alias_scope(ctx, &source_file),
                directives::End::ApplyYear => match ctx.apply_years.pop() {
                    Some(year) if ctx.apply_years.len() >= apply_years_depth => {
                        ctx.default_year = year;
                    }
                    popped => {
                        // Opened by an including file: not this file's to close.
                        if let Some(year) = popped {
                            ctx.apply_years.push(year);
                        }
                        ctx.find(
                            FindingKind::Strict,
                            &source_file,
                            line_no,
                            "end apply year has no matching apply year (hledger 2 refuses this)"
                                .to_string(),
                        );
                    }
                },
                directives::End::ApplyAccount => {
                    if ctx.account_prefixes.len() > prefixes_depth {
                        ctx.account_prefixes.pop();
                    } else {
                        ctx.find(
                            FindingKind::Strict,
                            &source_file,
                            line_no,
                            "end apply account has no matching apply account (hledger 2 \
                             refuses this)"
                                .to_string(),
                        );
                    }
                }
                directives::End::Ignored => {}
            },
            "assert" => {
                let (rule, next) = directives::assert_rule(&lines, i, &source_file)
                    .map_err(|e| locate(source_name, line_no, line, e))?;
                ctx.assert_rules.push(rule);
                i = next;
                continue;
            }
            // Declarations with no effect on transaction parsing.
            "payee" | "tag" => {}
            // Ledger directives hledger reads and ignores (its manual's "Other
            // Ledger directives"); `python` takes an indented block with it.
            k if directives::is_ignored_ledger_directive(k) => {
                i = directives::skip_indented_block(&lines, i);
                continue;
            }
            // A periodic (`~`) rule: parse it into `periodic_transactions` (for
            // the budget report) but keep it out of `transactions`/`jtxns`.
            "~" => {
                let (periodic, next) = parse_periodic_transaction(
                    &lines,
                    i,
                    ctx.amount_ctx(),
                    source_name,
                    &source_file,
                    &ctx.naming(),
                )?;
                ctx.periodic_transactions.push(periodic);
                ctx.place_notes(&source_file, line_no, None);
                i = next;
                continue;
            }
            // An `= QUERY` auto-posting rule: parsed into `auto_rules`, never
            // into `transactions` (hledger-web's `/transactions` omits them
            // too). Where a rule applies is the caller's business — see
            // `AutoPostingRule`.
            "=" => {
                let (mut rule, next) = parse_auto_rule(
                    &lines,
                    i,
                    ctx.amount_ctx(),
                    source_name,
                    &source_file,
                    &ctx.naming(),
                )?;
                // Styles are only ever added, so as many as the last rule's are
                // the same ones, shared.
                let commodity_styles = ctx
                    .auto_rules
                    .last()
                    .map(|last| &last.read_under.commodity_styles)
                    .filter(|styles| styles.len() == ctx.commodity_styles.len())
                    .map_or_else(|| ctx.commodity_styles.as_slice().into(), Arc::clone);
                rule.read_under = ReadUnder {
                    commodity_styles,
                    decimal_mark: ctx.default_decimal_mark,
                    default_commodity: ctx
                        .default_commodity
                        .as_ref()
                        .map(|(commodity, _)| commodity.clone()),
                };
                ctx.auto_rules.push(rule);
                ctx.place_notes(&source_file, line_no, None);
                i = next;
                continue;
            }
            "comment" => {
                i = skip_comment_block(&lines, i);
                continue;
            }
            k if is_year_directive(k) => {
                let year = parse_year_directive(trimmed)
                    .map_err(|e| locate(source_name, line_no, line, e))?;
                ctx.default_year = Some(year);
            }
            other => {
                return Err(locate(
                    source_name,
                    line_no,
                    line,
                    ParseError::UnsupportedDirective(other.to_string()),
                ));
            }
        }
        // A directive line may have raised amount notes (`P`, say).
        ctx.place_notes(&source_file, line_no, None);
        i += 1;
    }
    // Close what this file left open, restoring the year in force before its
    // outermost open `apply year`.
    if ctx.apply_years.len() > apply_years_depth {
        ctx.default_year = ctx.apply_years[apply_years_depth];
        ctx.apply_years.truncate(apply_years_depth);
    }
    ctx.account_prefixes.truncate(prefixes_depth);
    Ok(())
}

/// A journal source's LEADING COMMENT: the text of its first non-empty line
/// when that line is a comment, with the marker and the whitespace around it
/// stripped. `None` when the file is empty or opens with anything else.
///
/// hledger's line-comment markers are `;`, `#` and `*`, and a comment line may
/// be indented — the same three the parse loop dispatches on. The whole leading
/// RUN of them is stripped, so the common `;;;;` banner and the org-mode `****`
/// heading reduce to their text instead of keeping a stray marker.
///
/// The parse loop otherwise discards comments outright. This one is kept because
/// it is where a journal names itself; [`crate::title`] turns it into the title
/// the UI shows, and owns every judgement about whether it reads as one. Nothing
/// is rejected here — this reports what the file says, not what it means.
fn leading_comment(text: &str) -> Option<String> {
    let first = text.lines().find(|line| !line.trim().is_empty())?;
    let trimmed = first.trim_start();
    if !trimmed.starts_with([';', '#', '*']) {
        return None;
    }
    Some(
        trimmed
            .trim_start_matches([';', '#', '*'])
            .trim()
            .to_string(),
    )
}

/// Convert a `usize` line/column index to `u32`, saturating (line counts here
/// never approach `u32::MAX`).
fn to_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Attach source location (file, line, and the line's text) to an error, unless
/// it already carries one — so the innermost `include` location wins.
fn locate(source_name: &str, line: u32, line_text: &str, err: ParseError) -> ParseError {
    if matches!(err, ParseError::Located { .. }) {
        return err;
    }
    ParseError::Located {
        source_name: source_name.to_string(),
        line,
        line_text: line_text.to_string(),
        message: err.to_string(),
        refusal: err.include_refusal(),
    }
}

// ---------------------------------------------------------------------------
// Directives
// ---------------------------------------------------------------------------

/// Split an `account` directive's body into the account NAME and any trailing
/// comment, by hledger's rule rather than at the first `;`.
///
/// Verified against the hledger 1.52 binary, not read off the manual:
///
/// ```text
/// account two:space  ; type: A    -> name "two:space",         tag APPLIED
/// account one:space ; type: A     -> name "one:space ; type: A", tag IGNORED
/// account a:b is here  ; type: A  -> name "a:b is here",       tag APPLIED
/// account tab:name<TAB>; type: A  -> name "tab:name ; type: A", tag IGNORED
/// account two:words  junk         -> parse ERROR
/// ```
///
/// An account name may contain SINGLE spaces, so nothing but a run of two or
/// more whitespace characters can end one — the same rule that separates a
/// posting's account from its amount, and the reason a lone tab is part of the
/// name (normalized to a space) while a space-then-tab is a separator.
///
/// Splitting at the first `;`, as [`split_comment`] does for the directives
/// whose value cannot contain spaces, is wrong here and wrong INVISIBLY: it
/// turns `account a:b ; type: A` into a declaration of the account literally
/// named `a:b ; type: A`, which matches no posting and carries no type. The
/// journal parses, the report is simply missing an account, and nothing says so.
///
/// Returns `None` when the text after the separator is neither empty nor a
/// comment — hledger rejects that outright ("expecting ';', end of input, or
/// newline") and so do we.
///
/// The third element of the tuple is the byte offset, relative to `body`,
/// where the separator run begins (or `body.len()` when there is none) —
/// `pub(crate)` so [`crate::accounts`] can locate exactly where a
/// declaration's comment starts without re-deriving this whitespace-run
/// grammar a second time, which is the kind of silent divergence the doc
/// comment above already records one instance of.
pub(crate) fn split_account_name(body: &str) -> Option<(String, Option<&str>, usize)> {
    let mut run_start: Option<usize> = None;
    let mut separator: Option<usize> = None;
    for (at, ch) in body.char_indices() {
        if ch == ' ' || ch == '\t' {
            match run_start {
                // The second consecutive whitespace ends the name, which stops
                // at the FIRST character of the run.
                Some(start) => {
                    separator = Some(start);
                    break;
                }
                None => run_start = Some(at),
            }
        } else {
            run_start = None;
        }
    }

    let tail = separator.unwrap_or(body.len());
    let (name_part, rest) = match separator {
        Some(at) => (&body[..at], body[at..].trim_start()),
        None => (body, ""),
    };
    // A lone tab inside the name reads as a space, matching how hledger prints
    // the account back.
    let name = name_part.replace('\t', " ").trim().to_string();
    if name.is_empty() {
        return None;
    }
    match rest.strip_prefix(';') {
        Some(comment) => Some((name, Some(comment), tail)),
        None if rest.is_empty() => Some((name, None, tail)),
        None => None,
    }
}

/// hledger's precedence among the `type:` codes of an account declared more
/// than once: the highest wins, whichever directive says it. hledger 2.0 and
/// 1.52 both keep the declared types in a map keyed by type and read it back
/// in its key order, so the later key wins: `type: C` then `type: A` is Cash,
/// `type: L` then `type: E` is Equity, `type: X` then `type: A` is Expense.
/// Its key order is `A L E R X C V G U M`. A spelling hledger does not read
/// (our plurals, `income`) ranks as the type it means. `None`: not a type.
fn hledger_type_rank(value: &str) -> Option<u8> {
    use crate::reports::account_types::{AccountType, parse_account_type_tag};
    let key = value.trim().to_lowercase();
    match key.as_str() {
        "u" | "unrealisedgain" => return Some(8),
        "m" | "imbalance" => return Some(9),
        _ => {}
    }
    Some(match parse_account_type_tag(&key)? {
        AccountType::Asset => 0,
        AccountType::Liability => 1,
        AccountType::Equity => 2,
        AccountType::Revenue => 3,
        AccountType::Expense => 4,
        AccountType::Cash => 5,
        AccountType::Conversion => 6,
        AccountType::Gain => 7,
    })
}

/// For an account declared more than once, move the `type:` tag hledger takes
/// to the front of the merged tags' `type:` tags, so every reader that takes
/// the first `type:` tag (`account_types::account_decls_from` and the rest)
/// gets hledger's answer. Each directive counts with its own first `type:`
/// tag (hledger reads `type: A, type: L` on one line as Asset); among the
/// directives, the highest [`hledger_type_rank`] wins, the earliest on a tie.
/// Nothing else moves; an account declared once is returned as it was.
fn settle_repeated_type(mut decl: AccountDeclaration) -> AccountDeclaration {
    if decl.repeats.is_empty() {
        return decl;
    }
    let is_type = |(key, _): &(String, String)| key == "type";
    // Each directive's own tags sit in the merged list one after another, the
    // first directive's first.
    let own_len = decl.tags.len() - decl.repeats.iter().map(|r| r.tags.len()).sum::<usize>();
    let mut offsets = vec![0];
    offsets.extend(decl.repeats.iter().scan(own_len, |at, repeat| {
        let start = *at;
        *at += repeat.tags.len();
        Some(start)
    }));
    let lengths = std::iter::once(own_len).chain(decl.repeats.iter().map(|r| r.tags.len()));
    let mut winner: Option<(u8, usize)> = None;
    for (start, len) in offsets.iter().copied().zip(lengths) {
        let Some(at) = decl.tags[start..start + len].iter().position(is_type) else {
            continue;
        };
        let Some(rank) = hledger_type_rank(&decl.tags[start + at].1) else {
            continue;
        };
        if winner.is_none_or(|(best, _)| rank > best) {
            winner = Some((rank, start + at));
        }
    }
    let first = decl.tags.iter().position(is_type);
    if let (Some((_, from)), Some(to)) = (winner, first)
        && from != to
    {
        let tag = decl.tags.remove(from);
        decl.tags.insert(to, tag);
    }
    decl
}

/// `later`, another file's declaration of the account `first` declares,
/// added to it: its tags after the first's, except that the `type:` tag
/// hledger takes of the two comes first ([`hledger_type_rank`]), as in
/// [`settle_repeated_type`].
pub(crate) fn join_declarations(first: &mut AccountDeclaration, later: AccountDeclaration) {
    let own_type = |decl: &AccountDeclaration| {
        decl.tags
            .iter()
            .find(|(key, _)| key == "type")
            .map(|tag| (hledger_type_rank(&tag.1), tag.clone()))
    };
    if let Some((rank, tag)) = own_type(&later)
        && rank > own_type(first).and_then(|(rank, _)| rank)
    {
        first.tags.insert(0, tag);
    }
    first.tags.extend(later.tags.iter().cloned());
    first.aliases.extend(later.aliases.iter().cloned());
    first.repeats.push(later);
}

fn parse_account_directive(
    line: &str,
    line_no: u32,
    source_file: &Path,
) -> Result<AccountDeclaration, ParseError> {
    let after = line
        .strip_prefix("account")
        .ok_or_else(|| ParseError::MalformedDirective(line.to_string()))?
        .trim_start();
    let (name, comment, _tail) = split_account_name(after)
        .ok_or_else(|| ParseError::MalformedDirective(line.to_string()))?;
    let (comment_text, tags) = build_comment(comment);
    // hledger 2's `alias:` tag: another name for this account.
    let aliases = tags
        .iter()
        .filter(|(key, value)| key == "alias" && !value.is_empty())
        .map(|(_, value)| value.clone())
        .collect();
    Ok(AccountDeclaration {
        name: AccountName(name),
        tags,
        comment: comment_text,
        comment_lines: 0,
        subdirectives: Vec::new(),
        aliases,
        repeats: Vec::new(),
        // `account` directives are always top-level, so the keyword sits at
        // column 1 (hledger reports the same).
        position: SourcePos {
            line: line_no,
            column: 1,
        },
        source_file: source_file.to_path_buf(),
    })
}

/// Parse an `alias OLD = NEW` or `alias /REGEX/ = REPLACEMENT` directive.
///
/// Both forms are hledger's, and the split rules below are the binary's, checked
/// against hledger 1.52 rather than read off the manual:
///
/// - **The plain form splits at the FIRST `=`.** `alias a = b = c` maps `a` to
///   the account literally named `b = c`.
/// - **The regex form does NOT.** `alias /a=b/ = c` is a regex containing an
///   equals sign; the closing delimiter is the first unescaped `/`, and only
///   after it does the `=` separate the replacement. `alias /a\/b/ = c` really
///   does match the account `a/b`, so `\/` is an escape, not a terminator.
/// - **Both sides are whitespace-trimmed, and NEITHER is comment-stripped.**
///   `alias a = b ; note` declares the account `b ; note`.
/// - **A line with no `=` is a hard error in hledger**, so it is one here.
///   Accepting it would let a journal hledger refuses open here and report
///   numbers hledger never would.
///
/// An empty pattern or replacement is *not* rejected: hledger takes them, and
/// `parse` refusing a file hledger reads is the failure this parser cares most
/// about. Such an alias is simply never forwarded — see
/// [`crate::aliases::forward`].
fn parse_alias_directive(
    line: &str,
    line_no: u32,
    source_file: &Path,
) -> Result<AliasDirective, ParseError> {
    let malformed = || ParseError::MalformedDirective(line.to_string());
    let after = line
        .strip_prefix("alias")
        .ok_or_else(malformed)?
        .trim_start();
    let (pattern, replacement, regex) = match after.strip_prefix('/') {
        Some(rest) => {
            let close = unescaped_slash(rest).ok_or_else(malformed)?;
            let value = rest[close + 1..]
                .trim_start()
                .strip_prefix('=')
                .ok_or_else(malformed)?;
            (&rest[..close], value, true)
        }
        None => {
            let (name, value) = after.split_once('=').ok_or_else(malformed)?;
            (name, value, false)
        }
    };
    Ok(AliasDirective {
        pattern: pattern.trim().to_string(),
        replacement: replacement.trim().to_string(),
        regex,
        source_file: source_file.to_path_buf(),
        position: SourcePos {
            line: line_no,
            column: 1,
        },
        ended: false,
    })
}

/// The byte offset of the first `/` in `text` that is not preceded by a
/// backslash — a regex alias's closing delimiter.
pub(crate) fn unescaped_slash(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            // Skip the escaped character whatever it is, so `\\/` closes and
            // `\/` does not.
            b'\\' => i += 2,
            b'/' => return Some(i),
            _ => i += 1,
        }
    }
    None
}

/// Apply an `end aliases`: every alias in force is out of scope from here.
///
/// Only the ones declared in **this** file are marked
/// [`ended`](AliasDirective::ended). An inherited alias from an including file
/// is merely out of scope for the rest of this file — it resumes in its own file
/// after the `include` returns, which the caller restores.
fn close_alias_scope(ctx: &mut Ctx, source_file: &Path) {
    ctx.alias_rules.clear();
    for index in ctx.alias_scope.drain(..) {
        if let Some(alias) = ctx.aliases.get_mut(index)
            && alias.source_file == source_file
        {
            alias.ended = true;
        }
    }
}

/// The commodity a `commodity` directive line declares, if it is one.
#[must_use]
pub fn commodity_directive_symbol(line: &str) -> Option<Commodity> {
    parse_commodity_directive(line.trim_end())
        .ok()
        .map(|(commodity, _, _)| commodity)
}

/// Parse a `commodity` directive into its commodity, optional style (absent for
/// a symbol-only `commodity $`), and comment tags.
#[allow(clippy::type_complexity)]
fn parse_commodity_directive(
    line: &str,
) -> Result<(Commodity, Option<AmountStyle>, Vec<(String, String)>), ParseError> {
    let after = line
        .strip_prefix("commodity")
        .ok_or_else(|| ParseError::MalformedDirective(line.to_string()))?
        .trim_start();
    let (_, comment) = split_comment(after);
    let spec = directive_spec(line, "commodity").unwrap_or_default();
    let (_comment_text, tags) = build_comment(comment);
    if spec.is_empty() {
        return Err(ParseError::MalformedDirective(line.to_string()));
    }
    // A symbol-only spec (no number, e.g. `commodity $`) declares the commodity
    // without a style; a full spec (`commodity $1,000.00`) yields both.
    match parse_commodity_style_spec(spec) {
        Ok((commodity, style)) => Ok((commodity, Some(style), tags)),
        // A symbol alone, quoted or not (`commodity "PEPE24478"`).
        Err(_) => Ok((
            Commodity(
                split_quoted_commodity(spec)
                    .filter(|(_, rest)| rest.trim().is_empty())
                    .map_or_else(|| spec.to_string(), |(name, _)| name),
            ),
            None,
            tags,
        )),
    }
}

/// Parse a `D AMOUNT` default-commodity directive into its commodity + style.
fn parse_default_commodity_directive(line: &str) -> Result<(Commodity, AmountStyle), ParseError> {
    let spec = directive_spec(line, "D")
        .ok_or_else(|| ParseError::MalformedDirective(line.to_string()))?;
    parse_commodity_style_spec(spec)
}

/// The amount a `commodity` or `D` directive line writes: what follows
/// `keyword`, without its comment, trimmed. `None` when the line isn't one.
fn directive_spec<'a>(line: &'a str, keyword: &str) -> Option<&'a str> {
    let after = line.strip_prefix(keyword)?.trim_start();
    Some(split_comment(after).0.trim())
}

/// What hledger says of a `commodity` or `D` directive, or a `format`
/// subdirective, whose number has no decimal mark ([`lacks_decimal_mark`]).
const NO_DECIMAL_MARK: &str = "hledger refuses a commodity format with no decimal mark; include a decimal point or decimal comma";

/// Whether hledger reads no decimal mark in the number of `spec`, a
/// `commodity`/`D`/`format` amount, and so refuses it: with a
/// `decimal-mark` in force (`mark`) only that character is one, else a `.`
/// or `,` anywhere is. Verified on hledger 2.0.99 and 1.52: `commodity $1000`
/// is refused, and so is `commodity $1000.00` under `decimal-mark ,`, while
/// `commodity $1,000` reads a decimal comma and is accepted.
fn lacks_decimal_mark(spec: &str, mark: Option<char>) -> bool {
    split_commodity_spec(spec).is_ok_and(|(_, number, _, _)| match mark {
        Some(mark) => !number.contains(mark),
        None => !number.contains(['.', ',']),
    })
}

/// Parse a commodity + amount-style specimen (e.g. `$1,000.00`, `1.000,00 EUR`)
/// into the commodity symbol and its canonical display style.
fn parse_commodity_style_spec(spec: &str) -> Result<(Commodity, AmountStyle), ParseError> {
    let (commodity, number, side, spaced) = split_commodity_spec(spec)?;
    let (decimal_mark, digit_groups, precision) = analyze_number(&number, None);
    let style = AmountStyle {
        side,
        spaced,
        decimal_mark,
        digit_groups,
        // The same cap an amount's precision gets, which is its parsed
        // `places`. A directive is nothing BUT a style, so this is the one
        // precision that never went through `Dec::parse`: one long run of
        // zeros here set the width every amount in the commodity laid out to.
        precision: precision.min(MAX_PARSE_PLACES),
    };
    Ok((Commodity(commodity), style))
}

/// Parse a `decimal-mark .` / `decimal-mark ,` directive into its mark char.
fn parse_decimal_mark_directive(line: &str) -> Result<char, ParseError> {
    let after = line
        .strip_prefix("decimal-mark")
        .ok_or_else(|| ParseError::MalformedDirective(line.to_string()))?;
    let (spec, _comment) = split_comment(after);
    match spec.trim() {
        "." => Ok('.'),
        "," => Ok(','),
        _ => Err(ParseError::MalformedDirective(line.to_string())),
    }
}

/// An `include` directive's target.
struct IncludeTarget {
    /// The path (or glob) exactly as written, after any format prefix — which
    /// is what diagnostics quote, so a rejected include never discloses a path
    /// the journal did not already name (e.g. a symlink's target).
    path: String,
    format: IncludeFormat,
    /// It starts with a data prefix hledger does not read here
    /// ([`directives::foreign_data_prefix`]).
    foreign_prefix: bool,
}

/// The format an `include`'s prefix names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IncludeFormat {
    /// No prefix: each file's extension decides.
    Unnamed,
    /// `journal:`, which makes a `.csv` file a journal.
    Journal,
    Time(TimeFormat),
    Data(DataFormat),
}

/// How an included file is read.
enum FileFormat {
    /// As a journal, or in a time format.
    Journal(Option<TimeFormat>),
    Data(DataFormat),
}

impl IncludeFormat {
    /// How the file at `path` is read.
    fn of(self, path: &str) -> FileFormat {
        match (self, directives::data_extension(path)) {
            (Self::Data(format), _) | (Self::Unnamed, Some(format)) => FileFormat::Data(format),
            _ => FileFormat::Journal(self.time_format(path)),
        }
    }

    /// The time format the file at `path` is read in, if any.
    fn time_format(self, path: &str) -> Option<TimeFormat> {
        match self {
            Self::Time(format) => Some(format),
            _ => TimeFormat::of_path(path),
        }
    }

    /// Whether everything the glob `pattern` matches is read as data.
    fn matches_only_data(self, pattern: &str) -> bool {
        matches!(self.of(pattern), FileFormat::Data(_))
    }
}

/// The target of an `include [FORMAT:]PATH` directive: the prefixes hledger
/// 2 reads there are `timedot:`, `timeclock:`, `journal:`, `csv:`, `ssv:` and
/// `tsv:`.
fn include_target(line: &str) -> Result<IncludeTarget, ParseError> {
    let after = line
        .strip_prefix("include")
        .ok_or_else(|| ParseError::MalformedDirective(line.to_string()))?;
    let (path_part, _comment) = split_comment(after);
    let written = path_part.trim();
    let time = [TimeFormat::Timedot, TimeFormat::Timeclock]
        .into_iter()
        .find_map(|format| {
            let rest = written.strip_prefix(format.name())?.strip_prefix(':')?;
            Some((IncludeFormat::Time(format), rest))
        });
    let (format, path) = time
        .or_else(|| Some((IncludeFormat::Journal, written.strip_prefix("journal:")?)))
        .or_else(|| {
            directives::data_prefix(written)
                .map(|(format, rest)| (IncludeFormat::Data(format), rest))
        })
        .unwrap_or((IncludeFormat::Unnamed, written));
    if path.is_empty() {
        return Err(ParseError::MalformedDirective(line.to_string()));
    }
    refuse_unread_glob(path)?;
    Ok(IncludeTarget {
        path: path.to_string(),
        format,
        foreign_prefix: directives::foreign_data_prefix(written),
    })
}

/// Read and parse one admitted `include` target at `path` (as `format`, or a
/// journal), recording it in `ctx.sources`.
fn include_file(
    path: &VaultPath,
    format: Option<TimeFormat>,
    source: &VaultPath,
    source_name: &str,
    line_no: u32,
    line: &str,
    ctx: &mut Ctx,
) -> Result<(), ParseError> {
    let key = ctx.vault.key(path);
    let (included, revision) = match ctx.overrides.and_then(|map| map.get(path)) {
        Some(text) => (std::borrow::Cow::Borrowed(text.as_str()), None),
        None => {
            let (text, revision) = read_source(ctx.vault, path).map_err(|e| {
                locate(
                    source_name,
                    line_no,
                    line,
                    ParseError::Include(format!("{}: {e}", key.display())),
                )
            })?;
            (std::borrow::Cow::Owned(text), Some(revision))
        }
    };
    // The slot is taken now, so sources stay in first-read order; the text
    // moves into it once the nested parse is done with it. A file read twice
    // (a diamond) keeps its first read.
    let slot = (!ctx.sources.iter().any(|source| source.path == *path)).then(|| {
        ctx.sources.push(ParsedSource {
            path: path.clone(),
            read: None,
            time_format: format,
        });
        ctx.sources.len() - 1
    });
    // Push the INCLUDING file so the nested parse sees its own full ancestor
    // chain; pop unconditionally to keep the stack accurate if the caller ever
    // recovers from the error.
    ctx.include_stack.push(source.clone());
    // Aliases flow INTO an include and never back out (verified against hledger
    // 1.52), so the nested parse inherits this scope and the parent's is
    // restored whatever it did with it — including an `end aliases`, which kills
    // the parent's aliases only within the child.
    let outer_scope = ctx.alias_scope.clone();
    let outer_rules = ctx.alias_rules.clone();
    let key_name = key.to_string_lossy();
    // Outside the main journal's folder — followed out of the vault, or in
    // the vault beside the folder (a phone granted the folder above it) — the
    // file's text never reaches an error.
    let outside = !path.starts_with(&ctx.include_root) || linked_out(path, ctx).is_some();
    let nested = match format {
        Some(format) => parse_time_source(&included, &key_name, path, format, ctx),
        None => parse_journal_source(&included, &key_name, path, ctx),
    }
    .map_err(|error| {
        if outside {
            conceal_outside(error, &key_name)
        } else {
            error
        }
    });
    ctx.alias_scope = outer_scope;
    ctx.alias_rules = outer_rules;
    ctx.include_stack.pop();
    if let (Some(slot), std::borrow::Cow::Owned(text), Some(revision)) = (slot, included, revision)
    {
        ctx.sources[slot].read = Some((text, revision));
    }
    nested
}

/// Refuse glob syntax hledger reads and [`glob_match`] doesn't, which would
/// match other files here than there: a range of numbers (`<1-9>`) and a `[`
/// inside brackets (`[[:alpha:]]`). hledger refuses unclosed brackets too.
fn refuse_unread_glob(path: &str) -> Result<(), ParseError> {
    if directives::has_number_range(path) {
        return Err(ParseError::Include(format!(
            "'{path}': hledger reads <…> here as a range of numbers, which Ledgeline doesn't; \
             name the files, or use [0-9]"
        )));
    }
    for segment in path.split('/') {
        let chars: Vec<char> = segment.chars().collect();
        let mut from = 0;
        while let Some(open) = chars[from..].iter().position(|&c| c == '[') {
            let open = from + open;
            let Some(close) = class_end(&chars, open) else {
                return Err(ParseError::Include(format!(
                    "'{path}': the [ is never closed, and hledger reads it as the start of a set \
                     of characters"
                )));
            };
            if chars[open + 1..close].contains(&'[') {
                return Err(ParseError::Include(format!(
                    "'{path}': Ledgeline doesn't read a [ inside brackets, such as [[:alpha:]]; \
                     name the characters, as in [a-zA-Z]"
                )));
            }
            from = close + 1;
        }
    }
    Ok(())
}

/// Whether an `include` target is a glob: `*`, `?` or `[`, as hledger's.
fn is_glob(path: &str) -> bool {
    path.contains(['*', '?', '['])
}

/// The most directories a glob `include` may walk, and the most entries it
/// reads from any one of them: bounds a `**` over a huge tree.
const MAX_GLOB_DIRS: usize = 10_000;

/// Expand a glob `include` (relative to the including file's directory) into
/// the files it matches, each admitted like a plain include
/// ([`admit_include`]), sorted by path for a stable order.
///
/// The pattern may leave the folder as a plain include may
/// (`include ../shared/*.journal`, an absolute or `~/` pattern — verified
/// against hledger 2.0, 2026-12-05), within the same walk budget
/// ([`MAX_GLOB_DIRS`]).
///
/// `*` and `?` match within one path segment, `[...]` is a character class,
/// and a `**` segment matches any number of directories, zero included:
/// `include time/**/*.timedot` (verified against hledger 1.52). Links are
/// followed as hledger follows them, under the guards of an include by name;
/// [`glob_walk`] has the details. Whatever hledger would read and those guards
/// refuse is a finding ([`FindingKind::IncludeSkipped`]), and the rest is read.
/// The including file itself never matches, nor does a link to it (hledger
/// skips them too); no match at all is an error, as in hledger ("No files were
/// matched by: …"), or a finding when only CSV data could have matched.
fn expand_glob(
    target: &IncludeTarget,
    at: &csv_include::At<'_>,
    ctx: &mut Ctx,
) -> Result<Vec<Matched>, ParseError> {
    let as_written = target.path.as_str();
    let includer = at.source;
    let pattern = admissible_spelling(as_written, ctx.vault)?;
    let segments = glob_segments_of(&pattern, cfg!(windows));
    let literal = segments
        .iter()
        .position(|segment| is_glob(segment))
        .unwrap_or(segments.len());
    // The literal directories before the first wildcard, placed as a plain
    // include would be — outside the folder too (`../shared/*.journal`), and
    // from a file reached through a link out, where hledger walks (the
    // directory that file really sits in; see [`place_from_linked`]).
    let mut base_written = segments[..literal].join("/");
    if pattern.starts_with(['/', '\\']) {
        base_written.insert(0, '/');
    }
    let base = place_include(&base_written, as_written, includer, ctx)?;
    // An outside folder is followed before it is walked, under the same
    // guards as a file. A vault that cannot read it (a phone) still walks, so
    // the folder is recorded for the user to locate, and says so below.
    let unreadable = if base.is_outside() {
        match ctx.vault.follow_link_out(&base) {
            Ok(_) => false,
            Err(VaultError::OutsideRoot { .. }) => true,
            Err(refused) => return Err(outside_refusal(&refused, as_written, true)),
        }
    } else {
        false
    };
    let GlobMatches { files, skipped } = walk_glob(
        ctx.vault,
        &ctx.include_root,
        base.clone(),
        &segments[literal..],
    )?;
    let is_read = !files.is_empty() || !skipped.is_empty();
    for why in &skipped {
        report_skipped(why, at, ctx);
    }
    if !is_read {
        if unreadable {
            return Err(outside_refusal(
                &VaultError::OutsideRoot {
                    path: base.to_string(),
                },
                as_written,
                true,
            ));
        }
        let none = ParseError::Include(format!("No files were matched by: {as_written}"));
        return if target.format.matches_only_data(&pattern) {
            csv_include::refused(none, at, ctx).map(|()| Vec::new())
        } else {
            Err(none)
        };
    }
    // By where it really is too, which only a vault with local paths can say.
    let here = real_location(ctx.vault, includer);
    let is_includer = |file: &VaultPath| {
        file == includer || (here.is_some() && real_location(ctx.vault, file) == here)
    };
    let others: Vec<VaultPath> = files.into_iter().filter(|f| !is_includer(f)).collect();
    others
        .into_iter()
        .map(|named| {
            let file = admit_placed(named.clone(), named.as_str(), includer, ctx)?;
            Ok(Matched { named, file })
        })
        .collect()
}

/// A file a glob matched, admitted.
struct Matched {
    /// The name it was reached by, which says how it is read.
    named: VaultPath,
    /// The file, links resolved.
    file: VaultPath,
}

/// Record why something a glob `include` matches isn't read.
fn report_skipped(why: &ParseError, at: &csv_include::At<'_>, ctx: &mut Ctx) {
    let outside = !at.source.starts_with(&ctx.include_root) || linked_out(at.source, ctx).is_some();
    let why = if outside {
        "which is not shown, because this file is outside the journal folder".to_string()
    } else {
        without_prefix(why)
    };
    ctx.find(
        FindingKind::IncludeSkipped,
        at.source_file,
        at.line,
        format!(
            "hledger may read more here than Ledgeline does: {why}. Any transactions in it are \
             missing here"
        ),
    );
}

/// An include error's message without the `include error: ` in front.
fn without_prefix(error: &ParseError) -> String {
    let text = error.to_string();
    text.strip_prefix("include error: ")
        .map_or(text.clone(), str::to_string)
}

/// Whether the relative `path` matches the relative glob `pattern`, segment
/// by segment, a `**` segment matching any number of segments (zero
/// included): what [`expand_glob`] would match if the file existed. Used to
/// tell whether a roll-up's `include` covers a file not yet written.
pub(crate) fn glob_path_match(pattern: &str, path: &str) -> bool {
    let pattern = glob_segments_of(pattern, cfg!(windows));
    let path: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    glob_segments(&pattern, &path)
}

/// A glob `include` pattern's segments, split where hledger splits it.
///
/// hledger compiles the pattern with the Glob library, whose tokenizer treats
/// a character as a separator exactly when `System.FilePath.isPathSeparator`
/// does: `/` everywhere, and `\` as well on Windows only. It has no escape
/// character at all, so `\` is never "escape the next `*`". On Unix, then, `\`
/// is an ordinary file-name character (no vault file can hold one, so such a
/// pattern matches nothing, as hledger finds nothing for a name nobody has);
/// on Windows `include sub\*.journal` is `sub` / `*.journal`. `windows` is a
/// parameter so both readings are tested on every host.
fn glob_segments_of(pattern: &str, windows: bool) -> Vec<&str> {
    pattern
        .split(|c| c == '/' || (windows && c == '\\'))
        .filter(|s| !s.is_empty())
        .collect()
}

fn glob_segments(pattern: &[&str], path: &[&str]) -> bool {
    match pattern.split_first() {
        None => path.is_empty(),
        Some((&"**", rest)) => (0..=path.len()).any(|skip| glob_segments(rest, &path[skip..])),
        Some((first, rest)) => path.split_first().is_some_and(|(name, tail)| {
            !name.starts_with('.') && glob_match(first, name) && glob_segments(rest, tail)
        }),
    }
}

/// Whether `name` matches one glob segment: `*` any run, `?` any one
/// character, `[abc]`/`[a-z]`/`[!x]` a class.
///
/// With one place to go back to, the last `*`, so the time is bounded by the
/// two lengths multiplied: a pattern comes out of a file.
fn glob_match(pattern: &str, name: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let name: Vec<char> = name.chars().collect();
    let (mut at, mut read) = (0, 0);
    // Where the last `*` was, and how much of `name` it has taken.
    let mut star: Option<(usize, usize)> = None;
    while read < name.len() {
        if pattern.get(at) == Some(&'*') {
            star = Some((at, read));
            at += 1;
        } else if let Some(next) = matches_one(&pattern, at, name[read]) {
            at = next;
            read += 1;
        } else if let Some((star_at, taken)) = star {
            star = Some((star_at, taken + 1));
            at = star_at + 1;
            read = taken + 1;
        } else {
            return false;
        }
    }
    pattern[at..].iter().all(|&c| c == '*')
}

/// Where `pattern` goes on after matching `c` with what is at `at`, which is
/// no `*`. `None` when that doesn't match.
fn matches_one(pattern: &[char], at: usize, c: char) -> Option<usize> {
    let close = match pattern.get(at)? {
        '?' => return Some(at + 1),
        '[' => class_end(pattern, at),
        _ => None,
    };
    let Some(close) = close else {
        return (pattern[at] == c).then_some(at + 1);
    };
    let (negated, class) = match &pattern[at + 1..close] {
        ['!' | '^', class @ ..] => (true, class),
        class => (false, class),
    };
    let mut hit = false;
    let mut rest = class;
    while let Some((&first, tail)) = rest.split_first() {
        rest = match tail {
            ['-', last, tail @ ..] => {
                hit |= (first..=*last).contains(&c);
                tail
            }
            _ => {
                hit |= first == c;
                tail
            }
        };
    }
    (hit != negated).then_some(close + 1)
}

/// Where the brackets opened at `open` close. A `]` right after the `[`, or
/// after its `!`, is one of the characters.
fn class_end(pattern: &[char], open: usize) -> Option<usize> {
    let start = open + 1 + usize::from(matches!(pattern.get(open + 1), Some('!' | '^')));
    pattern
        .iter()
        .skip(start + 1)
        .position(|&c| c == ']')
        .map(|at| start + 1 + at)
}

/// Place a path a file *wrote* (an `include` target, a rules file's `source`)
/// in the vault, relative to `base`, the writing file's own directory.
/// `as_written` is what an error quotes.
///
/// The name is worked out from the text alone ([`place_by_text`]), and hledger
/// is handed the text and leaves `..` to the OS. `link/../x` is then beside
/// what the link leads to, not beside the link, so checking one file would let
/// hledger read another. Such a path is refused, on a vault whose files
/// hledger can open.
///
/// # Errors
/// [`IncludeRefusal::BeyondLinkedFolder`] for that; [`ParseError::Include`]
/// for a path that can't be named at all.
pub(crate) fn place_written(
    vault: &dyn Vault,
    base: &VaultPath,
    written: &str,
    as_written: &str,
) -> Result<VaultPath, ParseError> {
    if !is_home_spelling(written)
        && vault.local_path(&VaultPath::root()).is_some()
        && crate::vault::climbs_out_of_link(&vault.key(base).join(written))
    {
        return Err(climbs_out_of_link(as_written));
    }
    place_by_text(vault, base, written).ok_or_else(|| unplaceable(as_written))
}

/// [`place_written`]'s name for `written`, **lexically**, or `None` when it
/// cannot be named at all.
///
/// An absolute value, or one that climbs out with `..`, cannot be an inside
/// [`VaultPath`] as written. It is resolved against the vault's keys (the
/// deepest existing ancestor canonicalized, on a vault with real directories)
/// and kept as an inside path if it lands back inside — `include
/// /books/2026.journal` from `/books/main.journal` is an ordinary journal —
/// and otherwise named by an [outside](crate::vault::VaultPath#outside-paths)
/// path, which only a vault that follows it can read. A home-relative
/// spelling (`~/x`, unexpanded because the vault knows no home) is outside as
/// written. Nothing here consults the process's working directory.
///
/// Callers that must stay inside the vault (a rules file's `source`) confine
/// the result ([`confine`]), which refuses every outside path.
fn place_by_text(vault: &dyn Vault, base: &VaultPath, written: &str) -> Option<VaultPath> {
    // `~/x` is hledger's home directory, never a folder named `~` — it is
    // still a spelling here only on a vault with no home to expand it with.
    if is_home_spelling(written) {
        return VaultPath::from_spelling(written)
            .ok()
            .filter(VaultPath::is_outside);
    }
    let absolute = Path::new(written).is_absolute();
    if !absolute && let Ok(path) = base.join(written) {
        // An outside spelling that climbs back into the folder
        // (`../2026/x.journal` from `../shared/`) is the inside file.
        if path.is_outside()
            && let Some(inside) = crate::vault::place_native(vault, &vault.key(&path))
        {
            return Some(inside);
        }
        return Some(path);
    }
    let native = if absolute {
        PathBuf::from(written)
    } else {
        vault.key(base).join(written)
    };
    let normalized = crate::vault::lexically_normalize(&native);
    crate::vault::place_native(vault, &normalized)
        .or_else(|| VaultPath::reaching(vault.root(), &normalized).ok())
}

/// Whether `written` is `~` or starts `~/` — hledger's home directory.
fn is_home_spelling(written: &str) -> bool {
    written.strip_prefix('~').is_some_and(|rest| {
        rest.is_empty() || rest.starts_with('/') || (cfg!(windows) && rest.starts_with('\\'))
    })
}

/// `path` with every symlink resolved, when that lands inside `root`; `None`
/// otherwise. A path whose tail does not exist yet has its deepest existing
/// ancestor resolved (see [`crate::vault::canonicalize_existing_prefix`]), so
/// a not-yet-created file under a directory link out of the tree is still
/// outside.
///
/// The containment test, named once: the `include` guard (SEC-6), the
/// import-rules discovery guard and the create-path guard ([`resolve_new_in`])
/// all ask it, so they cannot drift apart. Callers own the error message,
/// because what may be disclosed differs by caller.
pub fn confine(vault: &dyn Vault, root: &VaultPath, path: &VaultPath) -> Option<VaultPath> {
    crate::vault::canonicalize_existing_prefix(vault, path)
        .ok()
        .filter(|resolved| resolved.starts_with(root))
}

/// Why [`resolve_new_in`] refused, one variant per guard it applies.
///
/// Callers map this onto their own refusal type, because what may be *told* to
/// a client differs by feature and the split matters: [`OutsideRoot`] and
/// [`DirectoryMissing`] are the two that could answer a question about the
/// filesystem, so a caller must collapse them into the same sentence every
/// other resolution failure returns. [`Exists`] is safe to report as itself —
/// it is only reachable for a confined, non-hidden, listable name below the
/// root, which is the exact set the feature's own index already publishes.
///
/// [`OutsideRoot`]: NewPathRefusal::OutsideRoot
/// [`DirectoryMissing`]: NewPathRefusal::DirectoryMissing
/// [`Exists`]: NewPathRefusal::Exists
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NewPathRefusal {
    /// Not a shape a scan could ever have produced, or one it would skip: a
    /// traversal, a hidden component, a skipped directory, a name the feature
    /// does not list.
    Malformed,
    /// Resolves outside `root`.
    OutsideRoot,
    /// The directory it would go in is not there, is not a directory, or is
    /// reached through a symlink. **No directory is ever created.**
    DirectoryMissing,
    /// Something is already at that name, of any file type, symlinks included.
    Exists,
}

/// Where a **new** file called `id` would go below `root` in `vault` — the one
/// place in this crate a caller's string is joined onto a root.
///
/// # Why this exists at all, given a discovery scan
///
/// A scan can only ever return a file it already found, which is the whole of
/// its security value and is exactly why it cannot serve a *create*: the file
/// is not there yet, so there is nothing to match against. `root.join(id)` is
/// unavoidable, so it happens here, once, beside [`confine`] — for the same
/// reason `confine` itself was extracted. Two features need this chain, and a
/// second hand-rolled copy of it is exactly the near-duplicate that gets one of
/// its copies fixed and not the other.
///
/// # The guards, in order, and what each is for
///
/// 1. **Shape** ([`NewPathRefusal::Malformed`]) — before any storage call, and
///    deliberately a *second* copy of the question the HTTP layer's own
///    `validate_id` asks. This function does not get to assume its caller
///    checked: a `..` reaching a `join` is the whole traversal bug class.
/// 2. **Discoverability** ([`NewPathRefusal::Malformed`]) — no component may be
///    hidden or in `skip_dirs`, and the final name must satisfy `name_ok`,
///    because a scan skips exactly those. Creating a file the scan will never
///    list would write something the user cannot then open.
/// 3. **Confinement** ([`NewPathRefusal::OutsideRoot`]) — [`confine`], the same
///    function `include` is held to, which resolves the deepest existing
///    ancestor's links and re-appends the rest.
/// 4. **A real parent directory, reached without a symlink**
///    ([`NewPathRefusal::DirectoryMissing`]) — two tests, and it takes both.
///    Comparing `confine`'s output against the path as joined refuses a link
///    anywhere in the id (a canonical path has no links left in it to see),
///    exactly as a scan refuses one, and catches a case-folding filesystem
///    rewriting a component; [`Vault::stat`], which never follows a link, then
///    requires the parent to be a real directory. No directory is ever created.
/// 5. **Nothing there already** ([`NewPathRefusal::Exists`]).
///
/// Guard 5 is **not** what makes the create safe, and must not be relied on as
/// if it were: it expires the moment it returns. The write itself has to be
/// exclusive ([`Vault::create_new`]), and every caller performs it that way —
/// this is the courtesy that produces a good error message, and the create is
/// what produces the guarantee.
///
/// The [`VaultPath`] that comes back is deliberately naked. Each caller wraps it
/// in its own unforgeable newtype (`RulesPath`, `ProjectionPath`), which is what
/// carries "you may only write to a path that was resolved" into the write
/// path; this function cannot mint one and should not be able to.
///
/// # Errors
/// [`NewPathRefusal`], one variant per guard above.
pub fn resolve_new_in(
    vault: &dyn Vault,
    root: &VaultPath,
    id: &str,
    max_depth: usize,
    skip_dirs: &[&str],
    name_ok: fn(&str) -> bool,
) -> Result<VaultPath, NewPathRefusal> {
    let parts: Vec<&str> = id.split('/').collect();
    let well_formed = !id.is_empty()
        && parts.len() <= max_depth + 1
        && parts.iter().all(|part| {
            !part.is_empty()
                && *part != "."
                && *part != ".."
                && !part.starts_with('.')
                && !part.contains('\\')
                && !part.contains(':')
                && !crate::text::has_ascii_control(part)
                // A name Windows cannot hold, refused on every platform: the
                // books folder may be opened on one later.
                && crate::vault::portability_problem(part).is_none()
        })
        // Every directory component must be one the scan would descend into,
        // and the file name one it would list. See guard 2.
        && parts[..parts.len() - 1]
            .iter()
            .all(|part| !skip_dirs.contains(part))
        && parts.last().is_some_and(|name| name_ok(name));
    if !well_formed {
        return Err(NewPathRefusal::Malformed);
    }

    // THE join. Everything above is what earns it.
    let candidate = root.join(id).map_err(|_| NewPathRefusal::Malformed)?;
    let Some(resolved) = confine(vault, root, &candidate) else {
        return Err(NewPathRefusal::OutsideRoot);
    };
    // **A symlink anywhere in the id is refused**, and this is the test that
    // does it: `confine` resolves links, so a `linked/x` whose `linked` points
    // elsewhere in the root comes back as the target — somewhere the id does
    // not name, and therefore somewhere the scan lists under a DIFFERENT id,
    // so the user could not open what they had just created.
    if resolved != candidate {
        return Err(NewPathRefusal::DirectoryMissing);
    }
    let Some(parent) = resolved.parent() else {
        return Err(NewPathRefusal::DirectoryMissing);
    };
    // Belt and braces after the comparison above, with a `stat` that never
    // follows a link.
    if !vault.is_dir(&parent) {
        return Err(NewPathRefusal::DirectoryMissing);
    }
    match vault.stat(&resolved) {
        Ok(None) => Ok(resolved),
        // Present, or unreadable in a way that is not "absent". Either way this
        // is not a name a create may have.
        _ => Err(NewPathRefusal::Exists),
    }
}

/// The first HIDDEN component of `path` below `root` — the one thing an
/// `include` may not reach into, on top of confinement.
///
/// # Why only hidden entries
/// `rules::discovery` skips two classes when it scans this same directory:
/// hidden entries, and a `SKIP_DIRS` list of routinely-enormous tool
/// directories. Only the first belongs here, and the difference is what
/// each class holds rather than where it sits. A dot-entry in a journal
/// directory is `.git/config`, `.env`, `.netrc`, `.ssh/` — credentials, and the
/// whole reason this guard exists. `build/`, `dist/`, `target/` and `vendor/`
/// hold none of that; for a *scan* they are a cost worth avoiding, but an
/// `include` is a path the user typed deliberately, so refusing
/// `include build/2026.journal` would be a regression that buys no security.
///
/// # Measured below the root, never on it
/// A journal that lives in `~/.finance` or `~/.config/ledgeline` is an ordinary
/// choice, and the user naming their own journal directory is not the case this
/// guards — an `include` reaching sideways into a hidden sibling of their
/// journals is. Components are read from the RESOLVED path, so a symlink
/// pointing into `.git` is caught after resolution rather than by its spelling.
fn hidden_component<'a>(path: &'a VaultPath, root: &VaultPath) -> Option<&'a str> {
    // A file in the vault beside the journal's folder (a phone granted the
    // folder above it) is judged on every segment.
    let skip = if path.starts_with(root) {
        root.segments().count()
    } else {
        0
    };
    path.segments()
        .skip(skip)
        .find(|name| name.starts_with('.'))
}

/// Decide whether an `include` target may be parsed, returning its resolved
/// vault path. Refuses, in order:
///
/// 1. **Network and device paths**, judged on the text before anything touches
///    the filesystem ([`crate::vault::network_or_device`]): on Windows merely
///    resolving `\\server\share\x` sends the user's credentials to that
///    server. `~user/x` is refused as hledger refuses it.
/// 2. **A file outside the folder the vault does not follow** — every vault but
///    the desktop's, which says it can't be read on this device (a phone then
///    asks for it to be located). The desktop follows it under the guards of
///    a symlink out ([`admit_linked_out`]): never into a hidden or a system
///    location, never a FIFO, socket or device.
/// 3. **Hidden entries** inside the folder. Journals routinely live inside a
///    git repo, so the tree contains `.git/config`, `.env` and `.netrc`;
///    `include .git/config` would be read and — because
///    [`ParseError::Located`] quotes the first line that failed to parse —
///    echoed back to stderr and the GUI error dialog. Refusing BEFORE the read
///    is what makes the refusal disclose nothing.
/// 4. **Cycles** (SEC-4) — the target is the including file itself or one of its
///    ancestors, compared by real location for a file outside the folder (two
///    spellings of one file). Unbounded recursion here overflows the stack,
///    which aborts the process with `SIGABRT` and cannot be caught.
/// 5. **Depth / total-file budget** — bounds an acyclic include bomb, which
///    cycle detection alone does not.
///
/// The text of a file outside the folder never reaches an error
/// ([`conceal_outside`]).
fn admit_include(
    as_written: &str,
    includer: &VaultPath,
    ctx: &mut Ctx,
) -> Result<VaultPath, ParseError> {
    let written = admissible_spelling(as_written, ctx.vault)?;
    let lexical = place_include(&written, as_written, includer, ctx)?;
    admit_placed(lexical, as_written, includer, ctx)
}

/// `as_written` as hledger would open it, with `~` expanded — or why it is
/// refused before any filesystem call: a network or device path
/// ([`crate::vault::network_or_device`]), as written or once expanded.
fn admissible_spelling(as_written: &str, vault: &dyn Vault) -> Result<String, ParseError> {
    if crate::vault::network_or_device(as_written) {
        return Err(network_refused(as_written));
    }
    let expanded = expand_home(as_written, vault)?;
    if crate::vault::network_or_device(&expanded) {
        return Err(network_refused(as_written));
    }
    Ok(expanded)
}

/// `~` in an `include`, expanded as hledger 2.0 expands it (verified
/// 2026-12-05 with `HOME` pointed at a fixture): `~` and `~/x` are the home
/// directory; `~user/x` is an error ("~USERNAME in paths is not supported").
/// On a vault that knows no home ([`Vault::home_dir`]: a phone) the spelling is
/// kept, and [`place_written`] names it home-relative.
fn expand_home(as_written: &str, vault: &dyn Vault) -> Result<String, ParseError> {
    if !as_written.starts_with('~') {
        return Ok(as_written.to_string());
    }
    if !is_home_spelling(as_written) {
        return Err(ParseError::Include(format!(
            "'{as_written}': ~USERNAME in paths is not supported (hledger refuses it too); \
             write the home folder as ~/"
        )));
    }
    let Some(home) = vault.home_dir() else {
        return Ok(as_written.to_string());
    };
    let rest = as_written[1..].trim_start_matches(['/', '\\']);
    let expanded = if rest.is_empty() {
        home
    } else {
        home.join(rest)
    };
    expanded
        .to_str()
        .map(str::to_string)
        .ok_or_else(|| unplaceable(as_written))
}

/// Where hledger reads `written` (already `~`-expanded) when `includer`
/// includes it: beside the file it really is when that file was reached
/// through a link or a path out of the folder ([`place_from_linked`]), else
/// lexically beside its spelling ([`place_written`]).
fn place_include(
    written: &str,
    as_written: &str,
    includer: &VaultPath,
    ctx: &Ctx,
) -> Result<VaultPath, ParseError> {
    match linked_out(includer, ctx) {
        Some(linked) => place_from_linked(written, as_written, includer, &linked.target, ctx),
        None => place_written(
            ctx.vault,
            &includer.parent().unwrap_or_default(),
            written,
            as_written,
        ),
    }
}

/// `path`'s [`LinkedOut`](crate::vault::LinkedOut) when it is a file reached
/// through a link that leads out of the tree, or an outside path, and the
/// vault follows it; `None` for everything else (an ordinary in-tree file
/// above all).
fn linked_out(path: &VaultPath, ctx: &Ctx) -> Option<crate::vault::LinkedOut> {
    ctx.vault.follow_link_out(path).ok().flatten()
}

/// Where `path` really is on disk, every link resolved (the deepest existing
/// ancestor, when the tail is missing) — `None` for a vault with no local
/// paths, which cannot hold a link out in the first place.
fn real_location(vault: &dyn Vault, path: &VaultPath) -> Option<PathBuf> {
    vault
        .local_path(path)
        .map(|native| crate::vault::canonicalize_deepest(&native))
}

/// Place an `include` written inside a file outside the folder — reached
/// through a link out of the tree, or by an outside path (`linked`, whose real
/// location is `target`) — **where hledger places it**, or not at all.
///
/// hledger resolves a relative `include` against the directory the including
/// file REALLY sits in, not the directory its link sits in. Verified against
/// hledger 2.0 (2026-12-04): with `linked.journal -> /else/x.journal`, an
/// `include y.journal` in `x.journal` reads `/else/y.journal`; with
/// `books -> /else/books`, an `include ../other.journal` in
/// `books/2026.journal` reads `/else/other.journal`. And for a file reached by
/// a path (2026-12-05): `../../shared/rules.journal`'s own
/// `include sub/inner.journal` reads `shared/sub/inner.journal`. Placing it
/// beside the spelling when that is a different file would read a DIFFERENT
/// file than hledger — a silent wrong answer — so:
///
/// 1. hledger's target is worked out on disk (`target`'s directory joined with
///    what was written, links resolved);
/// 2. when that lands inside the tree, it is that in-tree file, named
///    canonically like any other include;
/// 3. when it is outside, the spelling beside the includer's own (inside, or
///    outside for a file reached by a path) stands in for it only if it
///    resolves to the very same place — true below a directory link
///    (`books/q1.journal` beside `books/2026.journal`), for a sibling the user
///    has linked into the folder too, and for every include in a file reached
///    by a path, unless a linked folder lies on the way. A vault with no local
///    paths (a phone) cannot tell: an outside spelling is taken as it is, and
///    asked for by it;
/// 4. otherwise it is refused: the file hledger reads has no name from the
///    folder that does not name a link's target.
fn place_from_linked(
    written: &str,
    as_written: &str,
    linked: &VaultPath,
    target: &Path,
    ctx: &Ctx,
) -> Result<VaultPath, ParseError> {
    let candidate = place_by_text(ctx.vault, &linked.parent().unwrap_or_default(), written);
    if is_home_spelling(written) {
        // No home to resolve against (a phone): the spelling is all there is.
        return candidate.ok_or_else(|| unplaceable(as_written));
    }
    let real_dir = target.parent().unwrap_or(target);
    let native = real_dir.join(written);
    if crate::vault::climbs_out_of_link(&native) {
        return Err(climbs_out_of_link(as_written));
    }
    let wanted = crate::vault::canonicalize_deepest(&crate::vault::lexically_normalize(&native));
    if let Some(inside) = crate::vault::place_native(ctx.vault, &wanted) {
        return Ok(inside);
    }
    candidate
        .filter(|path| match real_location(ctx.vault, path) {
            Some(real) => real == wanted,
            None => path.is_outside(),
        })
        .ok_or_else(|| unreachable_from_link(as_written))
}

/// The refusal for an `include` inside a file outside the folder that names a
/// file only reachable beyond a linked folder ([`place_from_linked`]).
fn unreachable_from_link(as_written: &str) -> ParseError {
    ParseError::IncludeRefused {
        refusal: IncludeRefusal::BeyondLinkedFolder,
        message: format!(
            "'{as_written}' is included from a file outside the journal folder, and the file \
             hledger reads for it lies beyond a linked folder, where Ledgeline cannot name it \
             from the journal folder; include it by a path that does not pass through a link, \
             or link it into the journal folder"
        ),
    }
}

/// The refusal for a path that climbs out of a link with `..`
/// ([`place_written`]).
fn climbs_out_of_link(as_written: &str) -> ParseError {
    ParseError::IncludeRefused {
        refusal: IncludeRefusal::BeyondLinkedFolder,
        message: format!(
            "'{as_written}' uses `..` to leave a linked folder, and hledger then reads from \
             beside the folder the link leads to, not beside the link; write the path without \
             going through the link"
        ),
    }
}

/// The refusal for an `include` that names no file at all: a name no path
/// can hold, or a relative path with no folder to resolve it from.
fn unplaceable(as_written: &str) -> ParseError {
    ParseError::Include(format!(
        "'{as_written}' is not a path Ledgeline can read an include from"
    ))
}

/// The refusal for a network or device path ([`admissible_spelling`]).
fn network_refused(as_written: &str) -> ParseError {
    ParseError::IncludeRefused {
        refusal: IncludeRefusal::Network,
        message: format!(
            "'{as_written}' is a network or device path, which includes may not read; copy \
             the file to this computer and include it from there"
        ),
    }
}

/// The refusal for an `include` that resolves into a hidden entry inside the
/// folder ([`hidden_component`]).
fn hidden_refused(as_written: &str, hidden: &str) -> ParseError {
    ParseError::IncludeRefused {
        refusal: IncludeRefusal::Hidden,
        message: format!(
            "'{as_written}' resolves into the hidden entry '{hidden}', which includes may not \
             read; a hidden entry is not a journal file"
        ),
    }
}

/// What a [`ParseError::Located`] about a file outside the journal folder
/// says in place of `message`: a content-free description of the kind of
/// problem, chosen by the message's fixed prefix (each [`ParseError`]
/// variant's own), plus why nothing more is shown.
///
/// The prefix is the only part of a message that is ours rather than the
/// file's, so it is the only part that may survive. An include gets its own
/// guidance, because the likeliest reason an `include` inside an outside file
/// fails is one the user can fix: a refused one says which guard refused it
/// (`refusal`, which carries no text of the file's).
fn concealed_message(message: &str, refusal: Option<IncludeRefusal>) -> String {
    let refused = refusal.map(|refusal| match refusal {
        IncludeRefusal::Hidden => {
            "an include on this line could not be followed: it leads into a hidden location \
             (a folder or file whose name starts with '.')"
        }
        IncludeRefusal::System => {
            "an include on this line could not be followed: it leads into a system location \
             (such as /etc, /usr or C:\\Windows)"
        }
        IncludeRefusal::Network => {
            "an include on this line could not be followed: it leads to a network or device path"
        }
        IncludeRefusal::NotRegularFile => {
            "an include on this line could not be followed: it is not a regular file (a pipe, \
             socket or device)"
        }
        IncludeRefusal::BeyondLinkedFolder => {
            "an include on this line could not be followed: the file hledger reads for it lies \
             beyond a linked folder, where Ledgeline cannot name it from the journal folder; \
             include it by a path that does not pass through a link, or link it into the \
             journal folder"
        }
        IncludeRefusal::NotFollowed => {
            "an include on this line could not be followed: it is outside the folder, and \
             files outside the shared folder can't be read on this device"
        }
    });
    let what = if let Some(refused) = refused {
        refused
    } else if message.starts_with("include error: this included file forms a cycle") {
        "an include on this line forms a cycle (a file that includes itself, perhaps by \
         another name)"
    } else if message.starts_with("include error:") {
        "an include on this line could not be followed (the file it names is missing or \
         can't be read, or it is not a path Ledgeline reads includes from)"
    } else if message.starts_with("malformed amount:") || message.starts_with("decimal error:") {
        "an amount on this line does not parse"
    } else if message.starts_with("malformed date:") {
        "a date on this line does not parse"
    } else if message.starts_with("malformed directive:")
        || message.starts_with("unsupported directive:")
    {
        "a directive on this line does not parse"
    } else {
        "this line does not parse"
    };
    format!("{what}; its text is not shown because the file is outside the journal folder")
}

/// An error from parsing `source_name`, a file outside the folder (reached
/// through a link out of the tree, or by an outside path), with that file's
/// text taken out of it.
///
/// The text of a file outside the journal folder never reaches an error: an
/// include may point at something that is not a journal at all, and the first
/// line that fails to parse would otherwise be quoted to stderr, the GUI's
/// error dialog and the HTTP client — the read oracle SEC-6 closed. So both
/// the snippet AND the message go: a message carries text too
/// (`malformed amount: '<text>'`), and no list of "safe" messages would stay
/// true as messages are added. The file and line number stay, which is what
/// the user needs to find it.
///
/// Only an error located IN this file is rewritten: one from a deeper file
/// was already judged by its own include (an in-tree file keeps its text; an
/// outside one was concealed there). Anything unlocated names the file alone.
fn conceal_outside(error: ParseError, source_name: &str) -> ParseError {
    match error {
        ParseError::Located {
            source_name: name,
            line,
            message,
            refusal,
            ..
        } if name == source_name => ParseError::Located {
            source_name: name,
            line,
            line_text: String::new(),
            message: concealed_message(&message, refusal),
            refusal,
        },
        located @ ParseError::Located { .. } => located,
        _ => ParseError::Include(format!(
            "{source_name}: the file could not be read; the reason is not shown because \
             the file is outside the journal folder"
        )),
    }
}

/// [`admit_include`]'s checks after the lexical placement: the target
/// followed out of the folder ([`admit_linked_out`]) when it is outside or a
/// link leads it there, else its links resolved; then hidden entries, cycles
/// and budgets.
fn admit_placed(
    lexical: VaultPath,
    as_written: &str,
    includer: &VaultPath,
    ctx: &mut Ctx,
) -> Result<VaultPath, ParseError> {
    let (path, target) = resolve_placed(ctx.vault, lexical, as_written)?;
    // A file outside the tree had its hidden components judged by the vault,
    // below the directory it shares with the root ([`crate::vault::hidden_beyond`]).
    if target.is_none()
        && let Some(hidden) = hidden_component(&path, &ctx.include_root)
    {
        return Err(hidden_refused(as_written, hidden));
    }
    // An outside file has no canonical in-tree name, so two spellings of it
    // (two links, a link and a `..` path) are one file: a cycle through them
    // is caught by comparing where each ancestor really is.
    let same_file =
        |ancestor: &VaultPath| target.is_some() && real_location(ctx.vault, ancestor) == target;
    if path == *includer
        || ctx.include_stack.contains(&path)
        || same_file(includer)
        || ctx.include_stack.iter().any(same_file)
    {
        return Err(ParseError::Include(format!(
            "this included file forms a cycle: {}",
            ctx.vault.key(&path).display()
        )));
    }
    if ctx.include_stack.len() + 1 > MAX_INCLUDE_DEPTH {
        return Err(ParseError::Include(format!(
            "include nesting deeper than {MAX_INCLUDE_DEPTH} levels at '{as_written}'"
        )));
    }
    ctx.includes_admitted += 1;
    if ctx.includes_admitted > MAX_INCLUDE_FILES {
        return Err(ParseError::Include(format!(
            "more than {MAX_INCLUDE_FILES} included files in one journal"
        )));
    }
    Ok(path)
}

/// Where `lexical`, a placed include, really is: its in-tree name with links
/// resolved, or — when it is outside the folder or a link leads it there —
/// the name it was reached by and its target, once the vault has followed it
/// out under its guards ([`admit_linked_out`]).
fn resolve_placed(
    vault: &dyn Vault,
    lexical: VaultPath,
    as_written: &str,
) -> Result<(VaultPath, Option<PathBuf>), ParseError> {
    if lexical.is_outside() {
        let target = admit_linked_out(&lexical, as_written, vault)?;
        // An outside spelling that leads back into the folder (through a
        // link out there) is that inside file, by its inside name.
        if let Some(inside) = crate::vault::place_native(vault, &target) {
            return resolve_placed(vault, inside, as_written);
        }
        return Ok((lexical, Some(target)));
    }
    match crate::vault::canonicalize_existing_prefix(vault, &lexical) {
        Ok(resolved) => Ok((resolved, None)),
        // Named inside the tree, resolving outside it: a symlink leads out.
        Err(VaultError::OutsideRoot { .. }) => {
            let target = admit_linked_out(&lexical, as_written, vault)?;
            Ok((lexical, Some(target)))
        }
        Err(VaultError::NetworkTarget { .. }) => Err(network_refused(as_written)),
        // The vault could not say (a permission error part-way down, say):
        // the name as written is already inside, and the read reports the
        // rest.
        Err(_) => Ok((lexical, None)),
    }
}

/// Where a journal a host names by a path the user wrote — Ledgeline
/// Reporter's frontmatter `journal:` — is read, judged exactly as
/// an `include` of `written` in a file in `base` would be: `~` expanded
/// against [`Vault::home_dir`]; `../x`, an absolute path and a link out of the
/// folder followed only by a vault that follows links out
/// ([`crate::vault::LocalVault::following_links_out`]), and then never into a
/// hidden, system or network location nor to anything but a regular file;
/// a hidden entry inside the folder refused too. The returned path is what
/// [`parse_journal_in`] then reads — on the same vault, which has followed it.
///
/// Neither existence nor the file's kind is checked here beyond the guards:
/// a missing file is the read's error, as it is for an `include`.
///
/// # Errors
/// [`ParseError::IncludeRefused`] for a guard ([`ParseError::include_refusal`]
/// says which); [`ParseError::Include`] for a spelling no path can hold.
pub fn admit_named_journal(
    vault: &dyn Vault,
    base: &VaultPath,
    written: &str,
) -> Result<VaultPath, ParseError> {
    let expanded = admissible_spelling(written, vault)?;
    let lexical = place_written(vault, base, &expanded, written)?;
    let (path, target) = resolve_placed(vault, lexical, written)?;
    if target.is_none()
        && let Some(hidden) = hidden_component(&path, &VaultPath::root())
    {
        return Err(hidden_refused(written, hidden));
    }
    Ok(path)
}

/// Admit `lexical`, a file outside the folder — an outside path, or a name
/// inside the tree that leads out of it through a symlink — returning where it
/// really is, or say why not, without naming the target.
///
/// Followed only on a vault that follows links out (the desktop's), never
/// into a hidden, system or network location and never to anything but a
/// regular file; see the
/// [vault docs](crate::vault#links-out-of-the-root-desktop-only). Elsewhere the
/// refusal says what the limit is rather than sounding like an attack: on a
/// phone the shared folder is all there is to read.
fn admit_linked_out(
    lexical: &VaultPath,
    as_written: &str,
    vault: &dyn Vault,
) -> Result<PathBuf, ParseError> {
    match vault.follow_link_out(lexical) {
        Ok(Some(linked)) => Ok(linked.target),
        // It resolved inside after all (changed under us).
        Ok(None) => Err(ParseError::Include(format!(
            "'{as_written}' changed while the journal was being read; read it again"
        ))),
        Err(refused) => Err(outside_refusal(&refused, as_written, lexical.is_outside())),
    }
}

/// Why a file (or, for a glob, a folder) outside the journal folder is not
/// read, as an include error naming only what the journal wrote.
/// `by_path` says whether it was reached by a path (`../x`) rather than a link.
fn outside_refusal(refused: &VaultError, as_written: &str, by_path: bool) -> ParseError {
    let leads = if by_path { "leads" } else { "is a link" };
    let refusal = match refused {
        VaultError::HiddenTarget { .. } => IncludeRefusal::Hidden,
        VaultError::SystemTarget { .. } => IncludeRefusal::System,
        VaultError::NetworkTarget { .. } => IncludeRefusal::Network,
        error if error.is_not_regular_file() => IncludeRefusal::NotRegularFile,
        _ => IncludeRefusal::NotFollowed,
    };
    let message = match refused {
        VaultError::HiddenTarget { .. } => format!(
            "'{as_written}' {leads} into a hidden location (a folder or file whose name \
             starts with '.'), which includes may not read; a hidden location is not a \
             journal file"
        ),
        VaultError::SystemTarget { .. } => format!(
            "'{as_written}' {leads} into a system location (such as /etc, /usr or \
             C:\\Windows), which includes may not read; a system location is not a journal file"
        ),
        VaultError::NetworkTarget { .. } => format!(
            "'{as_written}' {leads} to a network or device path, which includes may not \
             read; copy the file to this computer and include it from there"
        ),
        error if error.is_not_regular_file() => format!(
            "'{as_written}' is not a regular file (a pipe, socket or device), which \
             includes may not read"
        ),
        _ if by_path => format!(
            "'{as_written}' is outside the journal folder, and files outside the shared \
             folder can't be read on this device; locate it, or move it into the folder to \
             read it here"
        ),
        _ => format!(
            "'{as_written}' is a link to a file outside the journal folder, and linked files \
             outside the shared folder can't be read on this device; move the file into the \
             folder to read it here"
        ),
    };
    ParseError::IncludeRefused { refusal, message }
}

/// Parse a timedot or timeclock source into `ctx.time_transactions`, as
/// hledger reads one: a cleared transaction per
/// timedot date line, its description and tags, and an unbalanced virtual
/// posting per entry (per letter, for a letters entry) in hours, in no
/// commodity — or the `D` default commodity in force, as hledger applies it;
/// a transaction per day of each closed timeclock session, in `h`.
///
/// The quantities are exact, as hledger 2 reads them (1.52 rounded them to
/// 0.01 h), and the account aliases in force apply to their accounts.
/// A timeclock session still open at the end of the file is left out (hledger
/// clocks it to now; a journal parse has no clock). A line hledger refuses
/// fails the parse, as it fails hledger's.
fn parse_time_source(
    text: &str,
    source_name: &str,
    source: &VaultPath,
    format: TimeFormat,
    ctx: &mut Ctx,
) -> Result<(), ParseError> {
    let source_file = record_source(source, ctx);
    if !ctx.build_time {
        return Ok(());
    }
    let refuse = |finding: &crate::time::Finding, line_text: &str| ParseError::Located {
        source_name: source_name.to_string(),
        line: finding.line,
        line_text: line_text.to_string(),
        message: finding.message.clone(),
        refusal: None,
    };
    let (commodity, style) = match (&ctx.default_commodity, format) {
        (Some((commodity, style)), TimeFormat::Timedot) => (commodity.clone(), style.clone()),
        (_, TimeFormat::Timedot) => (Commodity(String::new()), time_style(CommoditySide::Left)),
        (_, TimeFormat::Timeclock) => {
            (Commodity("h".to_string()), time_style(CommoditySide::Right))
        }
    };
    let aliases = ctx.alias_rules.clone();
    // hledger 2 keeps a duration exact and styles it by its own places
    // ([`crate::time::TimeQty::hledger_hours`]).
    let posting = |account: &str,
                   quantity: crate::time::TimeQty,
                   comment: &str,
                   tags: Vec<(String, String)>| {
        let (hours, precision) = quantity.hledger_hours();
        // The aliases in force reach time entries too (hledger 2); one that
        // can't apply leaves the name as written.
        let aliased =
            account_aliases::apply(&aliases, account).unwrap_or_else(|_| account.to_string());
        Posting {
            account_as_written: (aliased != account).then(|| account.to_string()),
            status: Status::Unmarked,
            ptype: PostingType::Virtual,
            account: AccountName(aliased),
            amounts: vec![Amount {
                commodity_as_written: None,
                commodity: commodity.clone(),
                quantity: hours,
                style: AmountStyle {
                    precision,
                    ..style.clone()
                },
                cost: None,
                lot: None,
            }],
            balance_assertion: None,
            date: None,
            date2: None,
            comment: stored_comment(comment),
            tags,
            generated: None,
            elided: false,
            lot: None,
            lot_marks: crate::model::LotMarks::default(),
        }
    };
    match format {
        TimeFormat::Timedot => {
            let file = timedot::parse(text);
            if let Some(error) = file
                .findings
                .iter()
                .find(|f| f.severity == crate::time::Severity::Error)
            {
                let line = &file.lines[(error.line as usize).saturating_sub(1)];
                return Err(refuse(error, line.content(text)));
            }
            for (start, end) in file.days() {
                let Some(day) = file.date_line(start) else {
                    continue;
                };
                let postings: Vec<Posting> = file
                    .postings()
                    .filter(|p| p.entry.day == start)
                    .map(|p| {
                        // The line's comment, then its continuation lines'
                        // (fact 4), one per line as hledger prints them.
                        let mut comment = p
                            .entry
                            .comment
                            .iter()
                            .chain(&p.entry.continued)
                            .cloned()
                            .collect::<Vec<_>>()
                            .join("\n");
                        let mut tags: Vec<(String, String)> = p
                            .entry
                            .tags
                            .iter()
                            .filter(|(name, _)| name != "t")
                            .cloned()
                            .collect();
                        if let Some(letter) = p.letter {
                            if !comment.is_empty() {
                                comment.push_str(", ");
                            }
                            comment.push_str(&format!("t:{letter}"));
                            tags.push(("t".to_string(), letter.to_string()));
                        }
                        posting(&p.entry.account, p.quantity, &comment, tags)
                    })
                    .collect();
                if postings.is_empty() {
                    continue;
                }
                let last = end.saturating_sub(1).min(file.lines.len() - 1);
                ctx.time_transactions.push(Transaction {
                    account_prefix: None,
                    index: Tindex(ctx.tindex),
                    date: day.date.clone(),
                    date2: None,
                    status: Status::Cleared,
                    code: String::new(),
                    description: day.description.clone(),
                    comment: stored_comment(
                        &day.comment
                            .iter()
                            .chain(&day.continued)
                            .cloned()
                            .collect::<Vec<_>>()
                            .join("\n"),
                    ),
                    preceding_comment: String::new(),
                    tags: day.tags.clone(),
                    postings,
                    source_span: (
                        SourcePos {
                            line: file.lines[start].number,
                            column: 1,
                        },
                        SourcePos {
                            line: file.lines[last].number + 1,
                            column: 1,
                        },
                    ),
                    source_file: source_file.clone(),
                });
            }
        }
        TimeFormat::Timeclock => {
            let file = timeclock::parse(text);
            if let Some(error) = file
                .findings
                .iter()
                .find(|f| f.severity == crate::time::Severity::Error)
            {
                let line = &file.lines[(error.line as usize).saturating_sub(1)];
                return Err(refuse(error, &text[line.start..line.end]));
            }
            for session in file.sessions.iter().filter(|s| s.end.is_some()) {
                let description = session.description_or_times(None);
                let first = file.lines[session.in_line].number;
                let last = session.out_line.map_or(first, |at| file.lines[at].number);
                for (date, quantity) in session.segments(None) {
                    ctx.time_transactions.push(Transaction {
                        account_prefix: None,
                        index: Tindex(ctx.tindex),
                        date,
                        date2: None,
                        status: Status::Cleared,
                        code: String::new(),
                        description: description.clone(),
                        comment: stored_comment(&session.comments.join("\n")),
                        preceding_comment: String::new(),
                        tags: session.tags.clone(),
                        postings: vec![posting(&session.account, quantity, "", Vec::new())],
                        source_span: (
                            SourcePos {
                                line: first,
                                column: 1,
                            },
                            SourcePos {
                                line: last + 1,
                                column: 1,
                            },
                        ),
                        source_file: source_file.clone(),
                    });
                }
            }
        }
    }
    Ok(())
}

/// The style hledger shows time in: the commodity (if any) on `side` with no
/// space. Two places here; each amount takes its own from
/// [`crate::time::TimeQty::hledger_hours`].
fn time_style(side: CommoditySide) -> AmountStyle {
    AmountStyle {
        side,
        spaced: false,
        decimal_mark: Some('.'),
        digit_groups: None,
        precision: 2,
    }
}

/// A comment as [`Transaction::comment`] stores one: its text and a trailing
/// newline, or empty.
fn stored_comment(text: &str) -> String {
    if text.trim().is_empty() {
        String::new()
    } else {
        format!("{}\n", text.trim())
    }
}

/// A `P` line's date, commodity and price. The caller adds the source file as
/// it pushes the price into its table.
fn parse_price_directive(
    line: &str,
    amt: AmountCtx,
    default_year: Option<i32>,
) -> Result<(String, String, Amount), ParseError> {
    let malformed = || ParseError::MalformedDirective(line.to_string());
    let (date, commodity, rest) = split_price_line(line).ok_or_else(malformed)?;
    // A `;` comment may follow the price, as on any directive.
    let (price_str, _comment) = split_comment(rest);
    let price_str = price_str.fast_trim();
    if price_str.is_empty() {
        return Err(malformed());
    }
    let price = parse_amount(price_str, amt)?;
    Ok((normalize_date(date, default_year)?, commodity, price))
}

/// A `P` line split into its date as written, its commodity, and the rest: the
/// price and any comment. `None` for a line that is not one.
#[must_use]
pub fn split_price_line(line: &str) -> Option<(&str, String, &str)> {
    let rest = line.fast_trim_start().strip_prefix('P')?;
    let (date, rest) = next_token(rest)?;
    // hledger allows an optional clock time after the date
    // (`P DATE [HH:MM[:SS]] COMMODITY PRICE`); only the day is retained, matching
    // hledger's date-only market prices.
    let rest = match next_token(rest) {
        Some((token, after_time)) if is_time_token(token) => after_time,
        _ => rest,
    };
    // PARSE-9: the commodity used to be taken as a whitespace-delimited token,
    // which split a quoted symbol (`"green apples"` became `"green`) and left
    // the rest of the name in front of the price.
    let (commodity, rest) = split_price_commodity(rest)?;
    Some((date, commodity, rest))
}

/// The next whitespace-delimited token in `text`, plus the remainder after it.
fn next_token(text: &str) -> Option<(&str, &str)> {
    let text = text.fast_trim_start();
    if text.is_empty() {
        return None;
    }
    let end = text.find(char::is_whitespace).unwrap_or(text.len());
    Some((&text[..end], &text[end..]))
}

/// The commodity symbol at the start of a `P` directive's remainder: either a
/// double-quoted name (which may contain spaces) or a plain token.
fn split_price_commodity(text: &str) -> Option<(String, &str)> {
    let text = text.fast_trim_start();
    if text.starts_with('"') {
        return split_quoted_commodity(text);
    }
    next_token(text).map(|(token, rest)| (token.to_string(), rest))
}

/// Whether a token is a clock time (`HH:MM` / `HH:MM:SS`) rather than a
/// commodity symbol — used to skip the optional time in a `P` directive.
/// (Unquoted commodity symbols never contain `:`.)
fn is_time_token(token: &str) -> bool {
    token.contains(':') && token.chars().all(|c| c.is_ascii_digit() || c == ':')
}

/// Whether a keyword is a `Y` default-year directive (`Y 2026` or `Y2026`).
fn is_year_directive(keyword: &str) -> bool {
    keyword == "Y"
        || (keyword.len() > 1
            && keyword.starts_with('Y')
            && keyword[1..].bytes().all(|b| b.is_ascii_digit()))
}

/// Parse a `Y YEAR` / `YYEAR` default-year directive into its year.
fn parse_year_directive(line: &str) -> Result<i32, ParseError> {
    let after = line
        .strip_prefix('Y')
        .ok_or_else(|| ParseError::MalformedDirective(line.to_string()))?;
    let (spec, _comment) = split_comment(after);
    spec.trim()
        .parse::<i32>()
        .map_err(|_| ParseError::MalformedDirective(line.to_string()))
}

/// Normalize a journal date to ISO `YYYY-MM-DD`: accept `-`/`/`/`.` separators,
/// zero-pad the components, and expand a yearless `MM-DD` date using
/// `default_year` (from a `Y` directive). hledger emits all dates in this form.
/// Whether `value` is a real calendar date written exactly `YYYY-MM-DD`: the
/// shape an editor writes, judged by the same calendar check the parser
/// applies to a journal's own dates ([`normalize_date`], PARSE-6).
pub(crate) fn is_iso_date(value: &str) -> bool {
    let shaped = value.len() == 10
        && value.bytes().enumerate().all(|(at, byte)| match at {
            4 | 7 => byte == b'-',
            _ => byte.is_ascii_digit(),
        });
    shaped && normalize_date(value, None).is_ok_and(|date| date == value)
}

pub(crate) fn normalize_date(token: &str, default_year: Option<i32>) -> Result<String, ParseError> {
    // At most four components matter (a fourth means malformed); no `Vec`.
    let mut split = token.split(['-', '/', '.']);
    let comps: [Option<&str>; 4] = std::array::from_fn(|_| split.next());
    let (year, month, day) = match comps {
        [Some(year), Some(month), Some(day), None] => (
            parse_date_part(year, token)?,
            parse_date_part(month, token)?,
            parse_date_part(day, token)?,
        ),
        [Some(month), Some(day), None, None] => {
            let year = default_year.ok_or_else(|| {
                ParseError::MalformedDate(format!(
                    "'{token}' has no year and no `Y` default-year directive is in effect"
                ))
            })?;
            (
                year,
                parse_date_part(month, token)?,
                parse_date_part(day, token)?,
            )
        }
        _ => return Err(ParseError::MalformedDate(format!("'{token}'"))),
    };
    // PARSE-6: the day must be valid FOR ITS MONTH. A blanket `1..=31` accepted
    // `2024-02-30`, `2023-02-29` and `2024-04-31` — all three of which hledger
    // rejects ("This is not a valid date, please fix it.") — and the bogus ISO
    // string then flowed into period bucketing, sorting and every date-filtered
    // report, where `2026-02-31` silently rolls forward to March 3.
    if !(1..=12).contains(&month) || !(1..=days_in_month(year, month)).contains(&day) {
        return Err(ParseError::MalformedDate(format!("'{token}'")));
    }
    Ok(iso_date(year, month, day))
}

/// `YYYY-MM-DD`, exactly as `format!("{year:04}-{month:02}-{day:02}")` writes
/// it, without the formatting machinery for the usual four-digit year: this
/// runs for every entry and price directive a journal holds. `month` and `day`
/// are already validated (1-12, 1-31); a year outside `0..=9999` (negative,
/// or five digits) takes the `format!` path so its spelling is unchanged.
fn iso_date(year: i32, month: i32, day: i32) -> String {
    let (Ok(year @ 0..=9999), Ok(month), Ok(day)) =
        (u16::try_from(year), u8::try_from(month), u8::try_from(day))
    else {
        return format!("{year:04}-{month:02}-{day:02}");
    };
    // `% 10` keeps each value below 10, so the narrowing never fails.
    let digit = |value: u16| char::from(b'0' + u8::try_from(value % 10).unwrap_or(0));
    let mut out = String::with_capacity(10);
    for place in [1000, 100, 10, 1] {
        out.push(digit(year / place));
    }
    out.push('-');
    out.push(digit(u16::from(month) / 10));
    out.push(digit(u16::from(month)));
    out.push('-');
    out.push(digit(u16::from(day) / 10));
    out.push(digit(u16::from(day)));
    out
}

/// The number of days in `month` (1-12) of `year`. `0` for an out-of-range
/// month, so a containment test against it is always false.
fn days_in_month(year: i32, month: i32) -> i32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// The proleptic Gregorian leap-year rule hledger's `Data.Time` calendar uses.
fn is_leap_year(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// Parse a single numeric date component (year/month/day).
fn parse_date_part(part: &str, token: &str) -> Result<i32, ParseError> {
    part.trim()
        .parse::<i32>()
        .map_err(|_| ParseError::MalformedDate(format!("'{token}'")))
}

/// Advance past a `comment` ... `end comment` block, returning the index after
/// the terminating line (or end of input).
///
/// PARSE-9: an UNTERMINATED block therefore swallows the rest of the file, and
/// every transaction after it vanishes from every report. That is deliberate
/// parity — hledger 1.52 does exactly the same and exits 0 (verified) — because
/// erroring instead would make a journal hledger loads refuse to open here. It
/// cannot be a diagnostic either: the wire contract has exactly two rules,
/// `unbalanced` and `assertion`. Pinned by a test in `tests/parse_fixes.rs` so
/// the behaviour is at least deliberate rather than accidental.
fn skip_comment_block(lines: &[&str], start: usize) -> usize {
    let mut j = start + 1;
    while j < lines.len() {
        if lines[j].trim() == "end comment" {
            return j + 1;
        }
        j += 1;
    }
    j
}

/// Parse a `~ PERIODEXPR  [DESCRIPTION]` periodic rule and its indented
/// postings, returning the rule and the index of the first following line.
///
/// The postings are parsed and balanced exactly like a normal transaction's
/// (reusing [`parse_posting`]/[`balance_entry`]), so an elided balancing
/// posting is inferred and unbalanced-virtual `(account)` postings are excluded
/// from balancing. A rule holding a balance assignment is left unbalanced:
/// each generated occurrence is resolved at its own date
/// ([`crate::assignments::resolve_occurrences`]). The period expression and description must be separated by
/// two-or-more spaces (matching hledger, which errors with "a double space is
/// required between period expression and description/comment"); the expression
/// itself is read by the infallible [`parse_period_spec`], so a rule can no
/// longer refuse the whole journal.
fn parse_periodic_transaction(
    lines: &[&str],
    start: usize,
    amt: AmountCtx,
    source_name: &str,
    source_file: &Path,
    naming: &AccountNaming,
) -> Result<(PeriodicTransaction, usize), ParseError> {
    let default_year = amt.default_year;
    let notes_from = amt.note_count();
    let header_no = to_u32(start + 1);
    let header_line = lines[start];
    let after_tilde = header_line
        .trim_start()
        .strip_prefix('~')
        .unwrap_or("")
        .trim_start();
    let (main, header_comment) = split_comment(after_tilde);
    // hledger requires a two-space gap between the period expression and the
    // description; `split_account_amount` splits on exactly that.
    let (period_part, desc_part) = split_account_amount(main.trim());
    let period = parse_period_spec(period_part.trim());
    let description = desc_part.trim().to_string();
    if !header_comment.is_some_and(|comment| comment.contains(')'))
        && let Some(problem) = unclosed_code(&description)
    {
        amt.note(problem);
        amt.stamp(notes_from, header_no);
    }
    // The rule's OWN comment, built exactly as `parse_header` builds a
    // transaction's, so `; growth: 3%/yr` tags the same way in both places.
    let (mut comment, mut tags) = build_comment(header_comment);

    let mut raw_postings: Vec<RawPosting> = Vec::new();
    let mut j = start + 1;
    while j < lines.len() {
        let line = lines[j];
        if line.trim().is_empty() || !line.starts_with([' ', '\t']) {
            break;
        }
        // PARSE-7: as in a real transaction, a comment-only line belongs to the
        // preceding posting, or to the rule itself while no posting has been
        // seen. Verified against hledger 1.52: `print --forecast` emits a
        // pre-posting comment line above the forecast transaction's first
        // posting and a post-posting one below it, i.e. exactly this split.
        if let Some(content) = comment_line_content(line) {
            match raw_postings.last_mut() {
                Some(posting) => {
                    append_comment_line(&mut posting.comment, &mut posting.tags, content);
                }
                None => append_comment_line(&mut comment, &mut tags, content),
            }
            j += 1;
            continue;
        }
        let posting_no = to_u32(j + 1);
        let posting = parse_posting(line, posting_no, amt, naming)
            .map_err(|e| locate(source_name, posting_no, line, e))?;
        raw_postings.push(posting);
        j += 1;
    }
    // A periodic rule's postings carry no transaction date, so a yearless
    // `date:` posting tag inherits only the `Y` default year.
    resolve_posting_dates(&mut raw_postings, default_year, lines, source_name)?;
    // hledger 2 rounds a rule's expression to its own places.
    round_expressions(&mut raw_postings, ExprScope::Own);

    // Recorded BEFORE balancing fills it in (see `PeriodicTransaction::elided`).
    let elided = raw_postings.iter().position(|posting| {
        posting.ptype == PostingType::Regular
            && posting.amount.is_none()
            && !posting.is_assignment()
    });
    // An assignment's date check waits for the forecast, as hledger's does: a
    // rule is only refused once it generates a transaction.
    let set_aside = vec![false; raw_postings.len()];
    let postings = balance_entry(raw_postings, header_no, &set_aside)
        .map_err(|e| locate(source_name, header_no, header_line, e))?;
    // `j` is the index of the first line the rule did NOT consume, so its
    // 1-based number is already "the line after the last one" — the same
    // end-exclusive convention `parse_transaction` builds by hand.
    let source_span = (
        SourcePos {
            line: header_no,
            column: 1,
        },
        SourcePos {
            line: to_u32(j + 1),
            column: 1,
        },
    );
    Ok((
        PeriodicTransaction {
            period,
            description,
            comment,
            tags,
            postings,
            elided,
            source_span,
            source_file: source_file.to_path_buf(),
        },
        j,
    ))
}

/// Parse an `= QUERY` auto-posting rule and its indented postings, returning
/// the rule and the index of the first following line.
///
/// Unlike a `~` rule, the postings are NOT balanced here: an amount may be a
/// multiplier of a posting that does not exist yet, so balancing is
/// [`crate::auto`]'s job, per matched posting. A comment-only line belongs to
/// the preceding posting, or to the rule while no posting has been seen, as in
/// a transaction.
fn parse_auto_rule(
    lines: &[&str],
    start: usize,
    amt: AmountCtx,
    source_name: &str,
    source_file: &Path,
    naming: &AccountNaming,
) -> Result<(AutoPostingRule, usize), ParseError> {
    let header_no = to_u32(start + 1);
    let header = lines[start].trim_start();
    // `=QUERY` and `= QUERY` alike (hledger reads both).
    let (query_text, header_comment) = split_comment(header.strip_prefix('=').unwrap_or(""));
    let (mut comment, mut tags) = build_comment(header_comment);
    let mut postings: Vec<AutoPosting> = Vec::new();
    let mut j = start + 1;
    while j < lines.len() {
        let line = lines[j];
        if line.trim().is_empty() || !line.starts_with([' ', '\t']) {
            break;
        }
        if let Some(content) = comment_line_content(line) {
            match postings.last_mut() {
                Some(posting) => {
                    append_comment_line(&mut posting.comment, &mut posting.tags, content)
                }
                None => append_comment_line(&mut comment, &mut tags, content),
            }
            j += 1;
            continue;
        }
        let line_no = to_u32(j + 1);
        let mut posting = parse_auto_posting(line, line_no, amt)
            .map_err(|e| locate(source_name, line_no, line, e))?;
        let (account, problem) = naming.name(&posting.account);
        if let Some(problem) = problem {
            amt.note(problem);
            amt.stamp(amt.note_count() - 1, line_no);
        }
        posting.account = account;
        postings.push(posting);
        j += 1;
    }
    let raw: String = lines[start..j]
        .iter()
        .map(|line| format!("{line}\n"))
        .collect();
    Ok((
        AutoPostingRule {
            query: crate::query::Query::parse(query_text),
            postings,
            comment,
            tags,
            raw,
            source_span: (
                SourcePos {
                    line: header_no,
                    column: 1,
                },
                SourcePos {
                    line: to_u32(j + 1),
                    column: 1,
                },
            ),
            source_file: source_file.to_path_buf(),
            read_under: ReadUnder::default(),
        },
        j,
    ))
}

/// One posting line of an `=` rule: the posting grammar of
/// [`parse_posting`], with the amount read as an [`AutoAmount`].
fn parse_auto_posting(line: &str, line_no: u32, amt: AmountCtx) -> Result<AutoPosting, ParseError> {
    let (main, comment) = split_comment(line);
    let (comment, tags) = build_comment(comment);
    let trimmed = main.trim_start();
    let (status, after_status) = if let Some(r) = trimmed.strip_prefix('*') {
        (Status::Cleared, r.trim_start())
    } else if let Some(r) = trimmed.strip_prefix('!') {
        (Status::Pending, r.trim_start())
    } else {
        (Status::Unmarked, trimmed)
    };
    let (account_part, amount_part) = split_account_amount(after_status);
    let (ptype, account) = posting_type_and_account(account_part.trim());
    let expr = amount_part.trim();
    // No amount before a balance (`= $5`, `* = $5`) is an assignment, which
    // hledger reads and only `--auto` refuses.
    let read = |text: &str,
                amt: AmountCtx|
     -> Result<(Option<Amount>, Option<BalanceAssertion>), ParseError> {
        let (amount, assertion) = parse_amount_and_assertion(text, main, line_no, amt)?;
        Ok((amount.map(ReadAmount::finish_own), assertion))
    };
    let (amount, balance_assertion) = if expr.is_empty() {
        (AutoAmount::Inferred, None)
    } else if let Some(factor) = expr.strip_prefix('*') {
        let factor = factor.trim();
        match read(factor, amt)? {
            (None, assertion) => (AutoAmount::Inferred, assertion),
            (Some(parsed), assertion) => {
                // The product is re-denominated only when the factor WRITES a
                // commodity, so the parsed symbol decides — not the text's shape
                // (`*1e2`, `*0.1 @ 2 EUR` and `*0.5 = $5` keep the matched commodity
                // and cost) and not the `D` commodity a bare number adopts. Verified
                // against hledger 1.52, 2026-10-28.
                let written = if amt.default_commodity.is_some() {
                    let undefaulted = AmountCtx {
                        default_commodity: None,
                        ..amt
                    };
                    read(factor, undefaulted)?
                        .0
                        .map_or_else(|| parsed.commodity.clone(), |amount| amount.commodity)
                } else {
                    parsed.commodity.clone()
                };
                let scale = AutoAmount::Scale {
                    factor: parsed.quantity,
                    commodity: (!written.0.is_empty()).then_some(parsed),
                };
                (scale, assertion)
            }
        }
    } else {
        let (fixed, assertion) = read(expr, amt)?;
        (
            fixed.map_or(AutoAmount::Inferred, AutoAmount::Fixed),
            assertion,
        )
    };
    Ok(AutoPosting {
        status,
        ptype,
        account,
        amount,
        balance_assertion,
        comment,
        tags,
    })
}

// ---------------------------------------------------------------------------
// Period expressions
// ---------------------------------------------------------------------------

/// The largest `every N …` multiplier this parser will accept.
///
/// The cap exists for one reason only: `0` must never reach the occurrence walk,
/// because a zero step is an infinite loop. A ceiling is thrown in beside the
/// floor because a five-digit multiplier is not a recurrence anyone wrote on
/// purpose, and an expression we refuse merely locks its rule rather than
/// refusing the journal.
const MAX_PERIOD_MULTIPLIER: u32 = 1000;

/// Read a periodic rule's period expression. **Infallible.**
///
/// The grammar is hledger 1.52's, verified by driving `print --forecast` and
/// `bal -M --budget` over scratch journals. Anything it does not recognise —
/// including the forms hledger itself rejects — becomes
/// [`PeriodKind::Unsupported`] with [`PeriodSpec::raw`] intact. That is the whole
/// point: a period expression is one line of one rule, and a journal that
/// hledger opens must open here too.
///
/// The shape is hledger's `[INTERVAL] [in] [PERIOD]` — see [`read_period`] for
/// how the two halves are told apart and [`parse_bounds`] for every PERIOD
/// form. With no interval words the expression is a single occurrence.
///
/// Shared, rather than copied, for [`crate::periodic`], whose scan must reach the
/// *same* verdict about a header as this parse does — a block's ordinal is joined
/// against `Journal::periodic_transactions` by position, so two readings that
/// disagreed about whether a line is a rule would land an edit on the wrong one.
/// It used to be a hand-kept copy of the five-word match, with a doc comment
/// asking the next maintainer to keep them in step. Sharing the function is the
/// version of that request which cannot be forgotten.
///
/// It is `pub` for the same reason one step further out: the projections run
/// endpoint takes a scenario in a request BODY, where a period arrives as the
/// words a user typed rather than as bytes already read from a file. Parsing
/// those words here is what guarantees a projected line fires on the days the
/// same line would fire on once it is saved to disk and read back — the
/// alternative is a second grammar at the HTTP boundary, which is the one place
/// a divergence would be invisible to `tests/budget_golden.rs`.
#[must_use]
pub fn parse_period_spec(raw: &str) -> PeriodSpec {
    let raw = raw.trim();
    // Case is not significant to hledger, but `raw` keeps the original bytes.
    let lower = raw.to_ascii_lowercase();
    let tokens: Vec<&str> = lower.split_whitespace().collect();
    let (kind, bounds) = read_period(&tokens).map_or(
        (PeriodKind::Unsupported, Bounds::default()),
        |(_, kind, bounds)| (kind, bounds),
    );
    PeriodSpec {
        raw: raw.to_string(),
        kind,
        start: bounds.start,
        end: bounds.end,
    }
}

/// How many leading whitespace-separated words of `raw` are its INTERVAL
/// words — everything before the bounds clause — or `None` when the
/// expression is not one [`parse_period_spec`] understands.
///
/// The same cut [`parse_period_spec`] makes, exposed so
/// [`PeriodSpec::interval_words`] can slice the original text at exactly the
/// place the parser did. A bounds clause no longer always starts with
/// `from`/`to` (`monthly in 2027`, `monthly 2027-01..2027-04`), so a scan for
/// those two words would cut in the wrong place.
#[must_use]
pub(crate) fn period_head_len(raw: &str) -> Option<usize> {
    let lower = raw.to_ascii_lowercase();
    let tokens: Vec<&str> = lower.split_whitespace().collect();
    read_period(&tokens).map(|(head, ..)| head)
}

/// The `[start, end)` a `date:` query names (`date:2026`, `date:2026-01-02`,
/// `date:2026-01..2026-04`, `date:from 2026-03`) — the bounds grammar of a
/// period expression with no interval words, where a single date covers its
/// whole span. `None` when it is not one this engine reads. Public for the
/// assistant's data tools, which take a period the same way.
#[must_use]
pub fn date_query_bounds(text: &str) -> Option<(Option<String>, Option<String>)> {
    let lower = text.to_ascii_lowercase();
    let tokens: Vec<&str> = lower.split_whitespace().collect();
    let bounds = parse_bounds(&tokens, true)?;
    (bounds.start.is_some() || bounds.end.is_some()).then_some((bounds.start, bounds.end))
}

/// The span `[start, end)` of one absolute smart date written as a single
/// token (`2026`, `2026-03`, `2026-03-05`, `20260305`, `2026q2`; `-`, `/` and
/// `.` separate), or `None`. The date grammar period bounds use, shared with
/// the report-options interpreter so the two cannot read a date differently.
pub(crate) fn absolute_date_span(token: &str) -> Option<(String, String)> {
    smart_date(token).map(|date| (iso_ymd(date.start), iso_ymd(date.end)))
}

/// The interval words of a period expression (`monthly`, `every 2 weeks`,
/// `biweekly`, `every 15th day of month`, …), read as a periodic rule reads
/// them; `None` when they aren't interval words. Shared with the
/// report-options interpreter.
pub(crate) fn interval_words(tokens: &[&str]) -> Option<PeriodKind> {
    parse_interval_words(tokens)
}

/// A period expression's bounds, ISO `YYYY-MM-DD`. `end` is EXCLUSIVE.
#[derive(Debug, Default)]
struct Bounds {
    start: Option<String>,
    end: Option<String>,
}

/// Split `tokens` into interval words and a bounds clause, and read both.
///
/// hledger's grammar is `[INTERVAL] [in] [PERIOD]`, but nothing marks where
/// the interval ends: `monthly 2027` is "monthly, during 2027", while
/// `every 1000 days` is all interval. So every cut is tried, LONGEST interval
/// first, and the first one under which both halves read is the answer. The
/// two grammars barely overlap — a bound's date always has a four-digit
/// year, an interval's numbers are multipliers and ordinals — so in practice
/// exactly one cut reads.
///
/// With no interval words at all the expression is a single occurrence
/// ([`PeriodKind::Once`]): `~ 2027-03-01`, `~ from D to D2`, `~ 2027q2`.
fn read_period(tokens: &[&str]) -> Option<(usize, PeriodKind, Bounds)> {
    (0..=tokens.len()).rev().find_map(|cut| {
        let (head, tail) = tokens.split_at(cut);
        let bounds = parse_bounds(tail, !head.is_empty())?;
        let kind = if head.is_empty() {
            PeriodKind::Once
        } else {
            parse_interval_words(head)?
        };
        Some((cut, kind, bounds))
    })
}

/// The bounds clause, in the forms hledger 1.52 accepts (each verified with
/// `print --forecast` on 2026-10-27):
///
/// - a single `D`, meaning the whole span that date names: `2027` is the
///   year, `2027-03` the month, `2027q2` the quarter. `in D` is the same;
/// - `D1..D2` or `D1-D2` as one token, or `D1 to D2`, `D1 .. D2`, `D1 - D2`;
/// - `from D` / `since D`, where `D` may itself be a joined range, or
///   `from D1 to D2` (or `..`, `-` for `to`);
/// - `to D`, `until D`, `.. D` or `- D`: an end with no start.
///
/// `until` is ONLY the last form: hledger rejects `from D until D2` and
/// `D until D2`. And `in` takes only a single date — `in D1..D2` is an error
/// there too.
///
/// Every `to` is EXCLUSIVE and uses its date's START (`to 2027q3` ends on
/// 2027-07-01).
///
/// `bounded_span` says whether a single `D` sets an end too. Under an
/// interval it must — `monthly 2027-03` fires once, in March — but a bare
/// `~ 2027-03` is a one-off whose date is its own start, and has always
/// been read with no end.
///
/// `None` — the whole expression is unsupported — for anything else,
/// including a bound with an unreadable date. Refusing is the safe reading:
/// a bound we misread would silently move every occurrence.
fn parse_bounds(tokens: &[&str], bounded_span: bool) -> Option<Bounds> {
    // `to` between two dates; `until` is not one of them.
    let is_to = |token: &str| matches!(token, "to" | ".." | "-");
    let bounds = |start: Option<&SmartDate>, end: Option<&SmartDate>| Bounds {
        start: start.map(|date| iso_ymd(date.start)),
        end: end.map(|date| iso_ymd(date.start)),
    };
    let span = |date: SmartDate| Bounds {
        start: Some(iso_ymd(date.start)),
        end: bounded_span.then(|| iso_ymd(date.end)),
    };
    match tokens {
        [] => Some(Bounds::default()),
        ["in", only] => smart_date(only).map(span),
        [only] => match period_range(only)? {
            (date, Some(to)) => Some(bounds(Some(&date), Some(&to))),
            (date, None) => Some(span(date)),
        },
        ["from" | "since", from] => {
            let (date, to) = period_range(from)?;
            Some(bounds(Some(&date), to.as_ref()))
        }
        ["from" | "since", from, to_word, to] if is_to(to_word) => {
            Some(bounds(Some(&smart_date(from)?), Some(&smart_date(to)?)))
        }
        ["to" | "until" | ".." | "-", to] => Some(bounds(None, Some(&smart_date(to)?))),
        [from, to_word, to] if is_to(to_word) => {
            Some(bounds(Some(&smart_date(from)?), Some(&smart_date(to)?)))
        }
        _ => None,
    }
}

/// One date as a period bound writes it: where it starts, and where the span
/// it names ends (exclusive), as `(year, month, day)`. Kept as numbers and
/// formatted only when used: most bounds never need their end, and the
/// formatting was a fifth of parsing a file of `~ monthly from … to …` rules
/// (the recognition file).
#[derive(Debug)]
struct SmartDate {
    start: (i32, i32, i32),
    end: (i32, i32, i32),
}

/// `(year, month, day)` as ISO `YYYY-MM-DD`: exactly
/// `format!("{year:04}-{month:02}-{day:02}")`, without the formatter for the
/// in-range case every parsed date is in.
pub(crate) fn iso_ymd((year, month, day): (i32, i32, i32)) -> String {
    if !(0..=9999).contains(&year) || !(0..=99).contains(&month) || !(0..=99).contains(&day) {
        return format!("{year:04}-{month:02}-{day:02}");
    }
    let digit = |value: i32| char::from(b'0' + u8::try_from(value % 10).unwrap_or(0));
    let mut out = String::with_capacity(10);
    out.extend([
        digit(year / 1000),
        digit(year / 100),
        digit(year / 10),
        digit(year),
        '-',
        digit(month / 10),
        digit(month),
        '-',
        digit(day / 10),
        digit(day),
    ]);
    out
}

/// A token holding one date, or two joined by `..` or `-` (`2027-01..2027-04`,
/// `2027-01-2027-04` — hledger reads both, verified).
///
/// A whole-token date is tried first, so `2027-01-15` is a day and never
/// `2027-01` to `15`; a dash split also needs a full four-digit year on its
/// right, which is what keeps the two readings apart.
fn period_range(token: &str) -> Option<(SmartDate, Option<SmartDate>)> {
    if let Some(date) = smart_date(token) {
        return Some((date, None));
    }
    if let Some((from, to)) = token.split_once("..") {
        return Some((smart_date(from)?, Some(smart_date(to)?)));
    }
    token.match_indices('-').find_map(|(at, _)| {
        Some((
            smart_date(&token[..at])?,
            Some(smart_date(&token[at + 1..])?),
        ))
    })
}

/// A date as a period bound writes it, with the span it names:
///
/// - `YYYY` — the year;
/// - `YYYY-MM`, or six digits `YYYYMM` — the month;
/// - `YYYY-MM-DD`, or eight digits `YYYYMMDD` — the day;
/// - `YYYYqN` — the quarter.
///
/// `-`, `/` and `.` all separate. hledger expands `from 2027` to `2027-01-01`
/// and `to 2027-06` to `2027-06-01` (both verified), i.e. a bound is its
/// span's first day.
///
/// Deliberately **not** [`normalize_date`]. That function reads a
/// two-component token as a yearless `MM-DD` against the `Y` default year —
/// the right reading for a transaction date and the wrong one here, because
/// hledger reads `from 2027-01` as January 2027, not as the 1st of some other
/// year. The year must therefore be written in full, which is also what
/// disambiguates the two. Relative dates (`jan`, `this year`, `q4`) are
/// refused: a projection must not change meaning overnight.
fn smart_date(token: &str) -> Option<SmartDate> {
    fn number(text: &str) -> Option<i32> {
        text.parse::<i32>().ok()
    }
    let all_digits = token.bytes().all(|byte| byte.is_ascii_digit());
    let (year, month, day, months) = if let Some((year, quarter)) = token.split_once('q') {
        let quarter = number(quarter).filter(|q| (1..=4).contains(q))?;
        (four_digit_year(year)?, quarter * 3 - 2, None, 3)
    } else if all_digits && token.len() == 6 {
        (four_digit_year(&token[..4])?, number(&token[4..])?, None, 1)
    } else if all_digits && token.len() == 8 {
        let day = number(&token[6..])?;
        (
            four_digit_year(&token[..4])?,
            number(&token[4..6])?,
            Some(day),
            0,
        )
    } else {
        // Up to three components, read without collecting them.
        let mut parts = token.split(['-', '/', '.']);
        match (parts.next(), parts.next(), parts.next(), parts.next()) {
            (Some(year), None, _, _) => (four_digit_year(year)?, 1, None, 12),
            (Some(year), Some(month), None, _) => (four_digit_year(year)?, number(month)?, None, 1),
            (Some(year), Some(month), Some(day), None) => (
                four_digit_year(year)?,
                number(month)?,
                Some(number(day)?),
                0,
            ),
            _ => return None,
        }
    };
    if !(1..=12).contains(&month) {
        return None;
    }
    if let Some(day) = day
        && !(1..=days_in_month(year, month)).contains(&day)
    {
        return None;
    }
    let start = (year, month, day.unwrap_or(1));
    let end = match day {
        // A day's span ends on the next day.
        Some(day) if day < days_in_month(year, month) => (year, month, day + 1),
        Some(_) => add_months(year, month, 1),
        None => add_months(year, month, months),
    };
    Some(SmartDate { start, end })
}

/// Four ASCII digits, as a year in `1..=9999`. Four, always: it is what tells
/// `2027-01` (a month) apart from a yearless `MM-DD`, and it is what hledger's
/// own period grammar requires.
fn four_digit_year(text: &str) -> Option<i32> {
    (text.len() == 4 && text.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| text.parse::<i32>().ok())
        .flatten()
        .filter(|year| (1..=9999).contains(year))
}

/// The first day of the month `months` after `year`-`month`.
fn add_months(year: i32, month: i32, months: i32) -> (i32, i32, i32) {
    let index = year * 12 + (month - 1) + months;
    (index.div_euclid(12), index.rem_euclid(12) + 1, 1)
}

/// The interval half of a period expression — everything before the bounds.
fn parse_interval_words(tokens: &[&str]) -> Option<PeriodKind> {
    let every = |unit, multiplier| Some(PeriodKind::Every { unit, multiplier });
    match tokens {
        ["daily"] => every(PeriodExpr::Daily, 1),
        ["weekly"] => every(PeriodExpr::Weekly, 1),
        ["monthly"] => every(PeriodExpr::Monthly, 1),
        ["quarterly"] => every(PeriodExpr::Quarterly, 1),
        ["yearly"] => every(PeriodExpr::Yearly, 1),
        // hledger's own synonyms, verified to step by two units each.
        ["biweekly"] | ["fortnightly"] => every(PeriodExpr::Weekly, 2),
        ["bimonthly"] => every(PeriodExpr::Monthly, 2),
        ["every", rest @ ..] => parse_every(rest),
        _ => None,
    }
}

/// The words after `every`: the forms of hledger's "More complex report
/// intervals" and "Multiple weekday intervals", each verified against 1.52.
///
/// `of month` / `of year` are optional where hledger makes them optional
/// (`every 15th day`, `every 3rd mon`, `every 1st apr`), and required nowhere.
fn parse_every(tokens: &[&str]) -> Option<PeriodKind> {
    match tokens {
        [word] => every_word(word),
        [first, second] => every_pair(first, second),
        [nth, "day", "of", "week"] => ordinal(nth, 7).map(|weekday| PeriodKind::Anchored {
            unit: PeriodExpr::Weekly,
            anchor: Anchor::Weekday(weekday),
        }),
        [nth, what, "of", "month"] => monthly_anchor(nth, what),
        [first, second, "of", "year"] => annual(first, second),
        [month_and_day, "of", "year"] => {
            month_day(month_and_day).map(|(month, day)| PeriodKind::Annual { month, day })
        }
        _ => None,
    }
}

/// `every UNIT`, `every WEEKDAY`, `every weekday` / `every weekendday`,
/// `every mon,wed,fri`, `every MM/DD`.
fn every_word(word: &str) -> Option<PeriodKind> {
    if let Some(unit) = period_unit(word) {
        return Some(PeriodKind::Every {
            unit,
            multiplier: 1,
        });
    }
    let weekly = |anchor| {
        Some(PeriodKind::Anchored {
            unit: PeriodExpr::Weekly,
            anchor,
        })
    };
    if let Some(weekday) = weekday_number(word) {
        return weekly(Anchor::Weekday(weekday));
    }
    match word {
        // hledger's documented shorthands for `mon,tue,wed,thu,fri` and
        // `sat,sun`.
        "weekday" => return weekly(Anchor::Weekdays(0b001_1111)),
        "weekendday" => return weekly(Anchor::Weekdays(0b110_0000)),
        _ => {}
    }
    if word.contains(',') {
        let mask = word
            .split(',')
            .map(|day| weekday_number(day).map(|weekday| 1u8 << (weekday - 1)))
            .try_fold(0u8, |mask, bit| bit.map(|bit| mask | bit))?;
        return weekly(Anchor::Weekdays(mask));
    }
    // `every 12/25`: one occurrence a year on a fixed month/day.
    month_day(word).map(|(month, day)| PeriodKind::Annual { month, day })
}

/// Two words after `every`: a multiplied unit (`every 2 weeks`), a monthly
/// anchor without its optional `of month` (`every 15th day`, `every 3rd mon`),
/// or a yearly one without `of year` (`every 1st apr`, `every apr 1st`).
fn every_pair(first: &str, second: &str) -> Option<PeriodKind> {
    if let Some(multiplier) = period_multiplier(first) {
        // `every 2 weeks` and `every 1 weeks`, never `every 2 week`: hledger
        // takes only the plural after a count, 1 included, and only the
        // singular without one (2.0.99, 2026-12-28).
        return second
            .strip_suffix('s')
            .and_then(period_unit)
            .map(|unit| PeriodKind::Every { unit, multiplier });
    }
    monthly_anchor(first, second).or_else(|| annual(first, second))
}

/// `Nth day` or `Nth WEEKDAY`, of each month.
fn monthly_anchor(nth: &str, what: &str) -> Option<PeriodKind> {
    let monthly = |anchor| {
        Some(PeriodKind::Anchored {
            unit: PeriodExpr::Monthly,
            anchor,
        })
    };
    if what == "day" {
        return monthly(Anchor::DayOfMonth(ordinal(nth, 31)?));
    }
    let weekday = weekday_number(what)?;
    // Five is the most any weekday can occur in a month.
    monthly(Anchor::NthWeekday {
        nth: ordinal(nth, 5)?,
        weekday,
    })
}

/// `Nth MONTHNAME` or `MONTHNAME Nth`: once a year.
///
/// A day past the month's end is accepted, as
/// hledger accepts it: `every 30th feb` fires on the date February 1st plus
/// 29 days lands on. [`crate::reports::budget`] reproduces that.
fn annual(first: &str, second: &str) -> Option<PeriodKind> {
    let (nth, month) = match month_number(second) {
        Some(month) => (first, month),
        None => (second, month_number(first)?),
    };
    let day = ordinal(nth, 31)?;
    Some(PeriodKind::Annual { month, day })
}

/// One of the five units, in the singular.
fn period_unit(word: &str) -> Option<PeriodExpr> {
    Some(match word {
        "day" => PeriodExpr::Daily,
        "week" => PeriodExpr::Weekly,
        "month" => PeriodExpr::Monthly,
        "quarter" => PeriodExpr::Quarterly,
        "year" => PeriodExpr::Yearly,
        _ => return None,
    })
}

/// The `N` of `every N units`. Zero is refused — see [`MAX_PERIOD_MULTIPLIER`].
fn period_multiplier(word: &str) -> Option<u32> {
    word.parse::<u32>()
        .ok()
        .filter(|n| (1..=MAX_PERIOD_MULTIPLIER).contains(n))
}

/// An ordinal (`15th`, `3rd`, `1st`), bounded by `max`. hledger rejects a bare
/// number in every place one goes (`every 15 day of month`, `every 1 apr`).
fn ordinal(word: &str, max: u32) -> Option<u32> {
    strip_ordinal_suffix(word)?
        .parse::<u32>()
        .ok()
        .filter(|n| (1..=max).contains(n))
}

fn strip_ordinal_suffix(word: &str) -> Option<&str> {
    ["st", "nd", "rd", "th"]
        .iter()
        .find_map(|suffix| word.strip_suffix(*suffix))
}

/// A weekday name or its three-letter abbreviation, as an ISO number
/// (1 = Monday), matching `reports::periods`' convention.
pub(crate) fn weekday_number(word: &str) -> Option<u32> {
    Some(match word {
        "mon" | "monday" => 1,
        "tue" | "tuesday" => 2,
        "wed" | "wednesday" => 3,
        "thu" | "thursday" => 4,
        "fri" | "friday" => 5,
        "sat" | "saturday" => 6,
        "sun" | "sunday" => 7,
        _ => return None,
    })
}

/// A month name or its three-letter abbreviation, as 1-12.
fn month_number(word: &str) -> Option<u32> {
    Some(match word {
        "jan" | "january" => 1,
        "feb" | "february" => 2,
        "mar" | "march" => 3,
        "apr" | "april" => 4,
        "may" => 5,
        "jun" | "june" => 6,
        "jul" | "july" => 7,
        "aug" | "august" => 8,
        "sep" | "september" => 9,
        "oct" | "october" => 10,
        "nov" | "november" => 11,
        "dec" | "december" => 12,
        _ => return None,
    })
}

/// The `12/25` of `every 12/25` — a month and a day, with no year.
///
/// The day must exist in that month in SOME year: hledger rejects
/// `every 2/30` and `every 4/31` but takes `every 2/29` (all verified), which
/// it fires on March 1st in a non-leap year.
fn month_day(token: &str) -> Option<(u32, u32)> {
    let (month, day) = token.split_once(['/', '-', '.'])?;
    let month = month.parse::<u32>().ok().filter(|m| (1..=12).contains(m))?;
    let day = day.parse::<u32>().ok()?;
    // 2000 is a leap year, so February admits its 29th.
    let longest = u32::try_from(days_in_month(2000, i32::try_from(month).ok()?)).ok()?;
    (1..=longest).contains(&day).then_some((month, day))
}
// ---------------------------------------------------------------------------
// Transactions
// ---------------------------------------------------------------------------

/// Parsed transaction header fields.
struct Header {
    date: String,
    date2: Option<String>,
    status: Status,
    code: String,
    description: String,
    comment: String,
    tags: Vec<(String, String)>,
}

/// A posting before amount inference (its amount may be `None` if elided).
struct RawPosting {
    status: Status,
    ptype: PostingType,
    account: String,
    /// The account as the line writes it, when aliases or the `apply
    /// account` parent changed it ([`Posting::account_as_written`]).
    account_as_written: Option<String>,
    amount: Option<Amount>,
    balance_assertion: Option<BalanceAssertion>,
    date: Option<String>,
    date2: Option<String>,
    comment: String,
    tags: Vec<(String, String)>,
    /// 1-based line the posting itself was written on. Kept because its dates
    /// can only be resolved once every following continuation comment line has
    /// been merged (PARSE-7), by which point the line is no longer in hand.
    line: u32,
    /// Set when the amount was an expression: its result is rounded once the
    /// whole entry has been read ([`round_expressions`]).
    expr: Option<ExprFacts>,
}

impl RawPosting {
    /// A balance assignment as written: no amount, only an assertion
    /// ([`Posting::is_balance_assignment`]).
    fn is_assignment(&self) -> bool {
        self.amount.is_none() && self.balance_assertion.is_some()
    }
}

// The declared gain accounts are the one input not about the text itself.
#[allow(clippy::too_many_arguments)]
fn parse_transaction(
    lines: &[&str],
    start: usize,
    tindex: u32,
    amt: AmountCtx,
    source_name: &str,
    source_file: &Path,
    naming: &AccountNaming,
    gain_accounts: &[String],
) -> Result<(Transaction, usize), ParseError> {
    let default_year = amt.default_year;
    let notes_from = amt.note_count();
    let header_no = to_u32(start + 1);
    let header =
        parse_header(lines[start]).map_err(|e| locate(source_name, header_no, lines[start], e))?;
    let date = normalize_date(&header.date, default_year)
        .map_err(|e| locate(source_name, header_no, lines[start], e))?;
    // A yearless secondary date (`2014/1/1=1/2`), like a posting's yearless
    // `date:`/`date2:` tag (`3/4`), takes the primary date's year, ahead of
    // any `Y` directive: hledger reads `2014/12/31=1/2` as 2014-01-02.
    let txn_year = iso_year(&date);
    let date2 = header
        .date2
        .as_deref()
        .map(|d| normalize_date(d, txn_year))
        .transpose()
        .map_err(|e| locate(source_name, header_no, lines[start], e))?;

    if let Some(problem) = unclosed_code(after_date(lines[start])) {
        amt.note(problem);
        amt.stamp(notes_from, header_no);
    }

    let mut header = header;
    let mut raw_postings: Vec<RawPosting> = Vec::new();
    let mut last_body_line = header_no;
    let mut j = start + 1;
    while j < lines.len() {
        let line = lines[j];
        if line.fast_trim().is_empty() || !line.starts_with([' ', '\t']) {
            break;
        }
        last_body_line = to_u32(j + 1);
        // PARSE-7: an indented comment-only line inside the body used to be
        // dropped outright, losing its text AND its tags. hledger attaches it to
        // the preceding posting, or to the transaction itself while no posting
        // has been seen — which is what makes a `subscription: false` override
        // written on its own line work.
        if let Some(content) = comment_line_content(line) {
            match raw_postings.last_mut() {
                Some(posting) => {
                    append_comment_line(&mut posting.comment, &mut posting.tags, content);
                }
                None => append_comment_line(&mut header.comment, &mut header.tags, content),
            }
            j += 1;
            continue;
        }
        let posting_no = last_body_line;
        let posting = parse_posting(line, posting_no, amt, naming)
            .map_err(|e| locate(source_name, posting_no, line, e))?;
        raw_postings.push(posting);
        j += 1;
    }
    // Only now is each posting's comment complete, so only now can its `date:`/
    // `date2:` tags and `[DATE=DATE2]` brackets be read (either may be written
    // on a continuation line).
    resolve_posting_dates(&mut raw_postings, txn_year, lines, source_name)?;
    // An expression's `*`/`/` result rounds to the ENTRY's places.
    round_expressions(&mut raw_postings, ExprScope::Entry);

    // hledger refuses an assignment on a posting with its own date: which
    // running balance would it read?
    if let Some(dated) = raw_postings
        .iter()
        .find(|posting| posting.is_assignment() && posting.date.is_some())
    {
        let line_text = lines.get(dated.line as usize - 1).copied().unwrap_or("");
        return Err(locate(
            source_name,
            dated.line,
            line_text,
            ParseError::BalanceAssignment(crate::assignments::DATED_ASSIGNMENT.to_string()),
        ));
    }
    let set_aside = amountless_gains(&raw_postings, gain_accounts);
    let postings = balance_entry(raw_postings, header_no, &set_aside)
        .map_err(|e| locate(source_name, header_no, lines[start], e))?;
    let source_span = (
        SourcePos {
            line: header_no,
            column: 1,
        },
        // hledger's end position is the line after the last line the transaction
        // consumed — a trailing comment line included.
        SourcePos {
            line: last_body_line.saturating_add(1),
            column: 1,
        },
    );

    let transaction = Transaction {
        index: Tindex(tindex),
        date,
        date2,
        status: header.status,
        code: header.code,
        description: header.description,
        comment: header.comment,
        preceding_comment: String::new(),
        tags: header.tags,
        postings,
        account_prefix: naming.prefix.clone(),
        source_span,
        source_file: source_file.to_path_buf(),
    };
    Ok((transaction, j))
}

/// The text after `;` on an indented comment-ONLY line, or `None` when the line
/// is not one. Comment text is stored trimmed, as [`build_comment`] stores an
/// inline comment.
fn comment_line_content(line: &str) -> Option<&str> {
    line.fast_trim_start()
        .strip_prefix(';')
        .map(FastTrim::fast_trim)
}

/// Append a continuation comment line's `content` to an accumulating
/// comment/tag pair (PARSE-7).
///
/// hledger models a comment as its lines joined by `\n` with a trailing `\n`,
/// where the FIRST line is the same-line comment — empty when there was none.
/// So a lone continuation line on a posting with no inline comment yields a
/// LEADING newline (`"\nsubscription: false\n"`, exactly what hledger emits),
/// while one following an inline comment simply extends it
/// (`"own: x\nmore: y\n"`).
fn append_comment_line(comment: &mut String, tags: &mut Vec<(String, String)>, content: &str) {
    if comment.is_empty() {
        comment.push('\n');
    }
    comment.push_str(content);
    comment.push('\n');
    tags.extend(parse_tags(content));
}

/// Resolve every posting's `date`/`date2` from its now-complete comment.
///
/// Errors are located at the posting's own line: a bad date may have arrived on
/// a continuation line, but the posting is the unambiguous anchor for it.
fn resolve_posting_dates(
    postings: &mut [RawPosting],
    txn_year: Option<i32>,
    lines: &[&str],
    source_name: &str,
) -> Result<(), ParseError> {
    for posting in postings.iter_mut() {
        let line_text = lines
            .get(posting.line.saturating_sub(1) as usize)
            .copied()
            .unwrap_or_default();
        let (date, date2) = posting_dates(&posting.comment, &posting.tags, txn_year)
            .map_err(|e| locate(source_name, posting.line, line_text, e))?;
        posting.date = date;
        posting.date2 = date2;
    }
    Ok(())
}

fn parse_header(line: &str) -> Result<Header, ParseError> {
    let (main, comment) = split_header_comment(line);
    let (comment_text, tags) = build_comment(comment);

    let rest = main.fast_trim();
    let (date_token, after_date) = match rest.find(char::is_whitespace) {
        Some(pos) => (&rest[..pos], rest[pos..].fast_trim_start()),
        None => (rest, ""),
    };
    let (date, date2) = split_date(date_token);

    let (status, code, description) = split_status_code(after_date);
    Ok(Header {
        date,
        date2,
        status,
        code,
        description: description.to_string(),
        comment: comment_text,
        tags,
    })
}

/// A header's text after its date (or a `~` rule's after its period): the
/// `*`/`!` mark, the `(CODE)`, and the description, trimmed.
pub(crate) fn split_status_code(text: &str) -> (Status, String, &str) {
    let (status, after_status, opened) = split_status(text);
    match opened.and_then(|code| code.split_once(')')) {
        Some((code, description)) => (status, code.to_string(), description.fast_trim()),
        None => (status, String::new(), after_status.fast_trim()),
    }
}

/// A header's `*`/`!` mark, the text after it, and what follows the `(` when
/// that text opens a code.
///
/// After a mark the `(` needs a space before it: hledger reads `*(x) y` as
/// the description `(x) y`.
fn split_status(text: &str) -> (Status, &str, Option<&str>) {
    let (status, rest) = if let Some(rest) = text.strip_prefix('*') {
        (Status::Cleared, rest)
    } else if let Some(rest) = text.strip_prefix('!') {
        (Status::Pending, rest)
    } else {
        return (Status::Unmarked, text, text.strip_prefix('('));
    };
    let after = rest.fast_trim_start();
    let opened = after.strip_prefix('(').filter(|_| after.len() < rest.len());
    (status, after, opened)
}

/// What `text` (a header after its date or period, its comment included)
/// leaves open when it starts a `(CODE` with no `)`. hledger refuses the whole
/// journal over one; here the `(` is read as part of the description.
pub(crate) fn unclosed_code(text: &str) -> Option<String> {
    let (_, header, opened) = split_status(text);
    opened.filter(|code| !code.contains(')')).map(|_| {
        format!(
            "\"{}\" starts a transaction code that is never closed: add the ), or put () in \
             front to make it part of the description (hledger refuses this).",
            split_comment(header).0.fast_trim_end()
        )
    })
}

/// The text of a transaction's header line after its date.
fn after_date(line: &str) -> &str {
    let line = line.fast_trim_start();
    line.find(char::is_whitespace)
        .map_or("", |end| line[end..].fast_trim_start())
}

/// [`split_comment`] for a transaction's header line, whose code may hold a
/// `;`: hledger reads `2026-01-05 (a;b) Shop` as the code `a;b`.
///
/// `pub(crate)` for the editor, like [`split_comment`].
pub(crate) fn split_header_comment(line: &str) -> (&str, Option<&str>) {
    let (before, comment) = split_comment(line);
    // Only a code still open at the first `;` can hold it.
    let code_end = comment
        .filter(|_| {
            split_status(after_date(before))
                .2
                .is_some_and(|code| !code.contains(')'))
        })
        .and_then(|comment| comment.find(')'))
        .map(|close| before.len() + 1 + close);
    match code_end {
        None => (before, comment),
        Some(code_end) => match line[code_end..].find(';') {
            Some(semi) => (&line[..code_end + semi], Some(&line[code_end + semi + 1..])),
            None => (line, None),
        },
    }
}

fn split_date(token: &str) -> (String, Option<String>) {
    match token.split_once('=') {
        Some((primary, secondary)) => (primary.to_string(), Some(secondary.to_string())),
        None => (token.to_string(), None),
    }
}

/// Parse one posting line. Its `date`/`date2` are left unresolved — see
/// [`resolve_posting_dates`], which fills them in once any continuation comment
/// lines have been merged.
///
/// `naming` applies the aliases in force, then the `apply account` parent, to
/// the account, as hledger 2 does. The name as written is kept beside it when the two differ
/// ([`Posting::account_as_written`]), so an editor can write it back.
fn parse_posting(
    line: &str,
    line_no: u32,
    amt: AmountCtx,
    naming: &AccountNaming,
) -> Result<RawPosting, ParseError> {
    let notes_from = amt.note_count();
    let (main, comment) = split_comment(line);
    let (comment_text, tags) = build_comment(comment);

    let trimmed = main.fast_trim_start();
    let (status, after_status) = if let Some(r) = trimmed.strip_prefix('*') {
        (Status::Cleared, r.fast_trim_start())
    } else if let Some(r) = trimmed.strip_prefix('!') {
        (Status::Pending, r.fast_trim_start())
    } else {
        (Status::Unmarked, trimmed)
    };

    let (account_part, amount_part) = split_account_amount(after_status);
    let (ptype, written_account) = posting_type_and_account(account_part.fast_trim());
    if let Some(problem) = empty_account_part(&written_account) {
        amt.note(problem);
    }
    let amount_expr = amount_part.fast_trim();

    let (read, balance_assertion) = if amount_expr.is_empty() {
        (None, None)
    } else {
        parse_amount_and_assertion(amount_expr, main, line_no, amt)?
    };
    let (mut amount, expr) = match read {
        Some(read) => (Some(read.amount), read.expr),
        None => (None, None),
    };
    // hledger 2 reads a final `{…}` account part as the posting's lot.
    let account = match amount.as_mut() {
        Some(amount) => lot_subaccount(written_account, amount, amt)?,
        None => written_account,
    };
    let (named, problem) = naming.name(&account);
    if let Some(problem) = problem {
        amt.note(problem);
    }
    amt.stamp(notes_from, line_no);

    Ok(RawPosting {
        status,
        ptype,
        account_as_written: (named != account).then_some(account),
        account: named,
        amount,
        balance_assertion,
        date: None,
        date2: None,
        comment: comment_text,
        tags,
        line: line_no,
        expr,
    })
}

/// hledger 2's complaint about an account name with an empty part (`a::b`,
/// `:a`, `b:`), or `None` when it has none. Ledgeline still reads the name.
fn empty_account_part(name: &str) -> Option<String> {
    (!name.is_empty() && name.split(':').any(str::is_empty)).then(|| {
        format!(
            "account name \"{name}\" has an empty part. Account names can't begin or end with \
             :, or contain :: (hledger 2 refuses this)."
        )
    })
}

/// A lot subaccount (`assets:broker:{2026-01-15, $50}`), which hledger 2
/// reads as the annotation `10 AAPL {2026-01-15, $50}` on the parent account:
/// the lot moves onto `amount` and the parent is returned. A name whose final
/// `{…}` part is not a complete lot (date and cost, label if any) stays as
/// written, with a finding, since hledger 2 refuses it.
fn lot_subaccount(
    account: String,
    amount: &mut Amount,
    amt: AmountCtx,
) -> Result<String, ParseError> {
    let Some((parent, inner)) = account
        .strip_suffix('}')
        .and_then(|rest| rest.rsplit_once(":{"))
    else {
        return Ok(account);
    };
    let complete = lots::LotText::braces(inner)
        .and_then(|text| lots::build_lot(text, amount.quantity, amt).ok())
        .filter(|lot| lot.date.is_some() && lot.cost.is_some())
        .map(|mut lot| {
            // hledger reads the name as it now writes one, without digit
            // group marks (hledger #2882), so the basis keeps none.
            if let Some(cost) = lot.cost.as_mut() {
                cost.amount.style.digit_groups = None;
                cost.basis.style.digit_groups = None;
                cost.basis_literal_style.digit_groups = None;
            }
            lot
        });
    match complete {
        Some(mut lot) if amount.lot.is_none() => {
            lot.notation = LotNotation::Subaccount;
            amount.lot = Some(Box::new(lot));
            Ok(parent.to_string())
        }
        // Written both ways, the two merge (hledger 2's
        // `journalInferBasisFromAccountNames`): the subaccount fills in what
        // the annotation leaves out, and what both say must agree. The line
        // keeps its spelling ([`Posting::account_as_written`]).
        Some(named) => match merge_lot(amount.lot.as_deref_mut(), named) {
            Ok(()) => {
                // Both said the same: the subaccount alone holds it all.
                if let Some(lot) = amount.lot.as_deref_mut() {
                    lot.notation = LotNotation::Subaccount;
                }
                Ok(parent.to_string())
            }
            Err(problem) => {
                amt.note(problem);
                Ok(account)
            }
        },
        // To hledger the final part of `a:{b:c}` is `c}`, which is no lot at all.
        None if inner.contains(':') => Ok(account),
        None => {
            amt.note(format!(
                "{}\nA final account name part enclosed in {{ }} must be a valid lot subaccount \
                 name.\n(account name \"{account}\"; hledger 2 refuses this)",
                lots::subaccount_problem(inner)
            ));
            Ok(account)
        }
    }
}

/// Fill `annotation`'s missing parts from a lot subaccount's, or say which
/// part they disagree on, in hledger 2's words.
fn merge_lot(annotation: Option<&mut Lot>, named: Lot) -> Result<(), String> {
    let Some(annotation) = annotation else {
        return Ok(());
    };
    let conflict = |part: &str, from_name: &str, from_amount: &str| {
        format!(
            "conflicting cost basis {part}: account name has {from_name} but amount has {from_amount}\nThe lot subaccount name and the amount's lot annotation must agree."
        )
    };
    if let (Some(a), Some(b)) = (&named.date, &annotation.date)
        && a != b
    {
        return Err(conflict("date", a, b));
    }
    if let (Some(a), Some(b)) = (&named.label, &annotation.label)
        && a != b
    {
        return Err(conflict("label", a, b));
    }
    if let (Some(a), Some(b)) = (&named.cost, &annotation.cost)
        && (a.basis.commodity != b.basis.commodity || a.basis.quantity != b.basis.quantity)
    {
        return Err(conflict(
            "cost",
            &crate::lots::show_amount(&a.amount),
            &crate::lots::show_amount(&b.amount),
        ));
    }
    if annotation.date.is_none() {
        annotation.date = named.date;
    }
    if annotation.label.is_none() {
        annotation.label = named.label;
    }
    if annotation.cost.is_none() {
        annotation.cost = named.cost;
    }
    Ok(())
}

/// Classify a posting's account field by its wrapping brackets and return the
/// bare account name: `(a)` -> unbalanced virtual, `[a]` -> balanced virtual,
/// anything else (including parens/brackets in the middle) -> regular.
fn posting_type_and_account(account: &str) -> (PostingType, String) {
    if let Some(inner) = account.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        (PostingType::Virtual, inner.fast_trim().to_string())
    } else if let Some(inner) = account.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        (PostingType::BalancedVirtual, inner.fast_trim().to_string())
    } else {
        (PostingType::Regular, account.to_string())
    }
}

/// A posting's `(date, date2)`, read from its complete comment: the `date:` /
/// `date2:` tags first, then hledger's bracket shorthand as a fallback.
pub(crate) fn posting_dates(
    comment: &str,
    tags: &[(String, String)],
    txn_year: Option<i32>,
) -> Result<(Option<String>, Option<String>), ParseError> {
    let (bracket_date, bracket_date2) = bracket_posting_dates(comment, txn_year)?;
    Ok((
        posting_date_tag(tags, "date", txn_year)?.or(bracket_date),
        posting_date_tag(tags, "date2", txn_year)?.or(bracket_date2),
    ))
}

/// The ISO-normalized value of the first posting comment tag named `key`
/// (`date`/`date2`), or `None` when absent. Yearless values take `txn_year`.
fn posting_date_tag(
    tags: &[(String, String)],
    key: &str,
    txn_year: Option<i32>,
) -> Result<Option<String>, ParseError> {
    match tags.iter().find(|(k, _)| k == key) {
        Some((_, value)) => Ok(Some(normalize_date(value.fast_trim(), txn_year)?)),
        None => Ok(None),
    }
}

/// hledger's bracket posting-date shorthand, written anywhere in a posting
/// comment: `[DATE]`, `[=DATE2]` or `[DATE=DATE2]` (PARSE-9).
///
/// Only the `date:`/`date2:` tag spellings were recognised before, so a posting
/// written the bracket way kept the transaction's date and was bucketed in the
/// wrong period by every periodic report.
///
/// A bracketed group that isn't written like a date ([`is_bracket_date`]) is
/// prose (`; see [note]`, `; item [2]`) and is ignored exactly as hledger
/// ignores it — but one that is must parse, so `[2024-02-30]` is the same hard
/// error hledger raises. The brackets stay in the stored comment text, and
/// produce no tag, matching hledger.
fn bracket_posting_dates(
    comment: &str,
    txn_year: Option<i32>,
) -> Result<(Option<String>, Option<String>), ParseError> {
    for group in bracketed_groups(comment).filter(|group| is_bracket_date(group)) {
        let (primary, secondary) = match group.split_once('=') {
            Some((primary, secondary)) => (primary, secondary),
            None => (group, ""),
        };
        let date = optional_date(primary, txn_year)?;
        let date2 = optional_date(secondary, txn_year)?;
        if date.is_some() || date2.is_some() {
            return Ok((date, date2));
        }
    }
    Ok((None, None))
}

/// Whether hledger takes the text between `[` and `]` in a posting's comment
/// for a date: digits and date marks only, with at least one digit and one
/// separator. `[2]` and `[=]` are prose.
///
/// `pub(crate)` for [`crate::journal_text`], which keeps prose from being read
/// as a date by this same rule.
pub(crate) fn is_bracket_date(group: &str) -> bool {
    let separator = |c: char| matches!(c, '-' | '/' | '.');
    group
        .chars()
        .all(|c| c.is_ascii_digit() || separator(c) || c == '=')
        && group.contains(|c: char| c.is_ascii_digit())
        && group.contains(separator)
}

/// Normalize `token` unless it is empty (the `[=DATE2]` / `[DATE=]` halves).
fn optional_date(token: &str, txn_year: Option<i32>) -> Result<Option<String>, ParseError> {
    if token.is_empty() {
        return Ok(None);
    }
    normalize_date(token, txn_year).map(Some)
}

/// Each `[...]`-bracketed group in `text`, in order, without its brackets.
fn bracketed_groups(text: &str) -> impl Iterator<Item = &str> {
    text.split('[')
        .skip(1)
        .filter_map(|rest| rest.split_once(']').map(|(inner, _)| inner))
}

/// The year component of an ISO `YYYY-MM-DD` date string.
pub(crate) fn iso_year(date: &str) -> Option<i32> {
    date.split('-').next().and_then(|year| year.parse().ok())
}

fn parse_amount_and_assertion(
    expr: &str,
    main: &str,
    line_no: u32,
    amt: AmountCtx,
) -> Result<(Option<ReadAmount>, Option<BalanceAssertion>), ParseError> {
    let Some(eq) = assertion_start(expr) else {
        return Ok((Some(read_amount(expr, amt)?), None));
    };
    let amount_str = expr[..eq].fast_trim();
    let after = &expr[eq..]; // starts with '='
    let total = after.starts_with("==");
    let after = after.trim_start_matches('=');
    let inclusive = after.starts_with('*');
    let assertion_str = after.trim_start_matches('*').fast_trim();

    // PARSE-9: an asserted amount may carry a cost (`= 10 AAA @ $5.00`),
    // which hledger accepts and records on `baamount.acost`. Routing the
    // assertion text through `parse_amount` instead rejected the whole
    // journal with `malformed amount: '10 AAA @ $5.00'`. (The cost plays no
    // part in evaluating the assertion — see `crate::assertions`.)
    let assertion_amount = read_amount(assertion_str, amt)?.finish_own();
    // The `=`'s column in the whole posting line. `expr` is a slice of
    // `main`, so its offset is plain pointer arithmetic.
    let offset = (expr.as_ptr() as usize).saturating_sub(main.as_ptr() as usize);
    let column = main
        .get(..offset + eq)
        .map_or(1, |before| to_u32(before.chars().count() + 1));
    // PARSE-9: `    a       = $150.00` — the reconcile-to-statement idiom —
    // is a posting with NO amount, only an assertion. It used to fail the
    // whole journal with `malformed amount: ''`; it is an elided posting,
    // and the balancing pass infers its amount like any other.
    let amount = if amount_str.is_empty() {
        None
    } else {
        Some(read_amount(amount_str, amt)?)
    };
    let assertion = BalanceAssertion {
        amount: assertion_amount,
        inclusive,
        total,
        position: SourcePos {
            line: line_no,
            column,
        },
    };
    Ok((amount, Some(assertion)))
}

/// The byte offset of the `=` that starts a balance assertion: the first one
/// outside a lot annotation (`{=$50}` is Ledger's fixed lot price) and quotes.
fn assertion_start(expr: &str) -> Option<usize> {
    let mut in_quote = false;
    let mut depth = 0usize;
    for (at, ch) in expr.char_indices() {
        match ch {
            '"' => in_quote = !in_quote,
            '{' if !in_quote => depth += 1,
            '}' if !in_quote => depth = depth.saturating_sub(1),
            '=' if !in_quote && depth == 0 => return Some(at),
            _ => {}
        }
    }
    None
}

/// A posting amount as read, before an expression's result is rounded.
struct ReadAmount {
    amount: Amount,
    /// Set when it was written as an amount expression.
    expr: Option<ExprFacts>,
}

/// What [`round_expressions`] needs to know about an amount expression.
#[derive(Debug)]
struct ExprFacts {
    /// A `*` or `/` was applied, so the result rounds to the entry's places.
    rounds: bool,
    /// Each amount literal's commodity and written places.
    literals: Vec<(Commodity, u32)>,
}

impl ReadAmount {
    /// The amount, an expression's result rounded to its OWN places — how
    /// hledger 2 rounds in periodic and auto-posting rules, and in an
    /// assertion, where there is no entry to take places from.
    fn finish_own(self) -> Amount {
        let mut amount = self.amount;
        if let Some(facts) = self.expr.filter(|facts| facts.rounds) {
            let places = own_places(&facts, &amount.commodity);
            round_to(&mut amount, places);
        }
        amount
    }
}

/// The most places `facts` wrote in `commodity` (0 for none).
fn own_places(facts: &ExprFacts, commodity: &Commodity) -> u32 {
    facts
        .literals
        .iter()
        .filter(|(written, _)| written == commodity)
        .map(|(_, places)| *places)
        .max()
        .unwrap_or(0)
}

/// Round an expression result half-to-even to `places` (never padding) and
/// show it at `places`, as hledger 2 does.
fn round_to(amount: &mut Amount, places: u32) {
    amount.quantity = amount.quantity.rounded_even(places);
    amount.style.precision = places;
}

/// Where an expression's `*`/`/` result takes its places from.
#[derive(Clone, Copy)]
enum ExprScope {
    /// A transaction: the most places written in that commodity anywhere in
    /// the entry (expression literals and balance assignments included, costs
    /// and plain numbers not).
    Entry,
    /// A periodic or auto-posting rule: the expression's own places.
    Own,
}

/// Round every expression posting in one entry, per `scope`.
fn round_expressions(postings: &mut [RawPosting], scope: ExprScope) {
    if postings
        .iter()
        .all(|posting| posting.expr.as_ref().is_none_or(|facts| !facts.rounds))
    {
        return;
    }
    let mut entry: HashMap<Commodity, u32> = HashMap::new();
    if matches!(scope, ExprScope::Entry) {
        let mut widen = |commodity: &Commodity, places: u32| {
            let slot = entry.entry(commodity.clone()).or_insert(places);
            *slot = (*slot).max(places);
        };
        for posting in postings.iter() {
            match (&posting.expr, &posting.amount, &posting.balance_assertion) {
                (Some(facts), _, _) => {
                    for (commodity, places) in &facts.literals {
                        widen(commodity, *places);
                    }
                }
                (None, Some(amount), _) => widen(&amount.commodity, amount.style.precision),
                (None, None, Some(assignment)) => {
                    widen(
                        &assignment.amount.commodity,
                        assignment.amount.style.precision,
                    );
                }
                (None, None, None) => {}
            }
        }
    }
    for posting in postings.iter_mut() {
        let (Some(facts), Some(amount)) = (&posting.expr, posting.amount.as_mut()) else {
            continue;
        };
        if !facts.rounds {
            continue;
        }
        let places = entry
            .get(&amount.commodity)
            .copied()
            .unwrap_or_else(|| own_places(facts, &amount.commodity));
        round_to(amount, places);
    }
}

/// Read a posting amount: `AMOUNT [LOT] [@ COST | @@ COST]`, where AMOUNT and
/// COST may be expressions and LOT is any of hledger's or Ledger's lot
/// annotations (see [`lots`]). The lot is kept as a [`crate::model::Lot`],
/// separate from the cost: `10 AAPL {$5.00}` has a lot and NO cost, and a
/// written `@` is kept as written beside it.
fn read_amount(text: &str, amt: AmountCtx) -> Result<ReadAmount, ParseError> {
    let (rest, lot_text) = lots::split_lot_text(text)?;
    let (primary_text, cost) = match lots::top_level_at(&rest) {
        Some(at) => {
            let after = &rest[at + 1..];
            match after.strip_prefix('@') {
                Some(total) => (&rest[..at], Some((CostKind::Total, total))),
                None => (&rest[..at], Some((CostKind::Unit, after))),
            }
        }
        None => (rest.as_str(), None),
    };
    let primary = read_value(primary_text.fast_trim(), amt)?;
    let mut amount = primary.amount;
    if let Some((kind, cost_text)) = cost {
        let mut cost_amount = read_cost_value(cost_text.fast_trim(), amt)?;
        if kind == CostKind::Total {
            // hledger stores a total-cost (@@) amount at its natural scale
            // (trailing zeros stripped), while keeping the as-written display
            // precision.
            cost_amount.quantity = cost_amount.quantity.normalized();
        }
        amount.cost = Some(Box::new(Cost {
            kind,
            amount: cost_amount,
            inferred: false,
        }));
    }
    if !lot_text.is_empty() {
        amount.lot = Some(Box::new(lots::build_lot(lot_text, amount.quantity, amt)?));
    }
    Ok(ReadAmount {
        amount,
        expr: primary.expr,
    })
}

/// One amount written on its own, as a journal posting would read it, with
/// `decimal_mark` in force when given: the CSV rules engine reads each amount
/// value this way (as hledger reads CSV amounts with its journal amount
/// parser). The `bool` is whether it was an amount expression, which the
/// caller writes into the generated entry as text so the entry rounds it.
pub(crate) fn read_standalone_amount(
    text: &str,
    decimal_mark: Option<char>,
) -> Result<(Amount, bool), ParseError> {
    let styles = Styles::new();
    let inherited = Styles::new();
    let notes = RefCell::new(Vec::new());
    let amt = AmountCtx {
        styles: &styles,
        default_mark: decimal_mark,
        default_commodity: None,
        inherited: &inherited,
        default_year: None,
        notes: &notes,
    };
    let read = read_amount(text, amt)?;
    Ok((read.amount, read.expr.is_some()))
}

/// One amount, or an amount expression when it is not one: a plain amount is
/// always tried first, so every amount that parsed before hledger 2 parses
/// exactly as it did.
fn read_value(text: &str, amt: AmountCtx) -> Result<ReadAmount, ParseError> {
    let notes_from = amt.note_count();
    let plain_error = match parse_amount(text, amt) {
        Ok(amount) => return Ok(ReadAmount { amount, expr: None }),
        Err(error) => error,
    };
    // Whatever the failed attempt noted, the next one notes again.
    amt.notes.borrow_mut().truncate(notes_from);
    if let Ok(evaluated) = expr::evaluate(text, amt) {
        return Ok(ReadAmount {
            amount: evaluated.amount,
            expr: Some(ExprFacts {
                rounds: evaluated.rounds,
                literals: evaluated.literals,
            }),
        });
    }
    amt.notes.borrow_mut().truncate(notes_from);
    paren_commodity(text, amt)
        .map(|amount| ReadAmount { amount, expr: None })
        .ok_or(plain_error)
}

/// A cost: one amount, or an exact expression ([`expr::evaluate_cost`]).
fn read_cost_value(text: &str, amt: AmountCtx) -> Result<Amount, ParseError> {
    let notes_from = amt.note_count();
    parse_amount(text, amt).or_else(|plain_error| {
        amt.notes.borrow_mut().truncate(notes_from);
        expr::evaluate_cost(text, amt).map_err(|_| plain_error)
    })
}

/// hledger 1's reading of `(A) 10`, an unquoted commodity symbol in
/// parentheses, which hledger 2 refuses because `(` opens an amount
/// expression. Read the hledger 1 way, with a finding.
fn paren_commodity(text: &str, amt: AmountCtx) -> Option<Amount> {
    let close = text.strip_prefix('(')?.find(')')? + 1;
    let (symbol, rest) = (&text[..=close], &text[close + 1..]);
    if symbol.contains(char::is_whitespace) || rest.fast_trim().is_empty() {
        return None;
    }
    let amount = parse_amount(&format!("\"{symbol}\"{rest}"), amt).ok()?;
    amt.note(format!(
        "hledger 2 reads `(` as the start of an amount expression, so it refuses `{}`; \
         quote the commodity: \"{symbol}\"{rest}",
        text.fast_trim()
    ));
    Some(amount)
}

/// Parse a single commodity+quantity token, applying the commodity's canonical
/// style (with as-written precision). Undeclared commodities honor a journal
/// `decimal-mark` default before falling back to literal inference.
fn parse_amount(token: &str, amt: AmountCtx) -> Result<Amount, ParseError> {
    let (symbol, number, side, spaced) = split_commodity_number(token)?;
    if let Some(problem) = amt
        .default_mark
        .and_then(|mark| decimal_mark_problem(&number, mark))
    {
        amt.note(problem);
    }

    // A bare number adopts the default commodity and its full style (including
    // its precision) from a `D` directive, if one is in effect. Its decimal
    // mark follows the same order as any other amount: the commodity's
    // declared style (a later `commodity` directive outranks the `D`
    // specimen), then the `decimal-mark` directive, then the literal itself.
    // A `D` specimen with no mark (`D 1000 EUR`) used to force `.`, so
    // `1,50` under `decimal-mark ,` read as 150.
    if symbol.is_empty()
        && let Some((commodity, style)) = amt.default_commodity
    {
        let declared = amt.styles.get(commodity).unwrap_or(style);
        let decimal_mark = declared
            .decimal_mark
            .or(style.decimal_mark)
            .or(amt.default_mark)
            .or_else(|| analyze_number(&number, None).0);
        let quantity = Dec::parse_with_mark(&number, decimal_mark)?;
        return Ok(Amount {
            commodity_as_written: None,
            commodity: commodity.clone(),
            quantity,
            style: style.clone(),
            cost: None,
            lot: None,
        });
    }

    let commodity = Commodity(symbol);
    // The text's own declaration first; then one inherited from outside it,
    // unless the text set its own `decimal-mark` (which then outranks a style
    // it never saw).
    let canonical = amt.styles.get(&commodity).or_else(|| {
        amt.default_mark
            .is_none()
            .then(|| amt.inherited.get(&commodity))
            .flatten()
    });
    // Infer the literal's own mark/groups first: it is both the last resort for
    // the decimal mark and (for an undeclared commodity) the display style.
    // PARSE-3 — this inference used to be computed only for the style and then
    // thrown away for parsing, so `1,50 CHF` read as 150 instead of 1.50.
    let (inferred_mark, inferred_groups, _) = analyze_number(&number, amt.default_mark);
    let decimal_mark = canonical
        .and_then(|style| style.decimal_mark)
        .or(amt.default_mark)
        .or(inferred_mark);
    let quantity = Dec::parse_with_mark(&number, decimal_mark)?;
    let precision = quantity.places;

    let style = match canonical {
        Some(style) => AmountStyle {
            side: style.side,
            spaced: style.spaced,
            decimal_mark: style.decimal_mark,
            digit_groups: style.digit_groups.clone(),
            precision,
        },
        None => {
            // Undeclared commodity: the literal's own format, with no decimal
            // mark when it has none (`$1`). A `decimal-mark` directive only
            // says how to read the number, so under `decimal-mark ,` the
            // style of `2 AAA` still has no mark, as hledger records it. Once
            // the whole journal is read, every amount of the commodity takes
            // the one style hledger settles from all of them, a missing mark
            // included (`semantics::settle_style`).
            AmountStyle {
                side,
                spaced,
                decimal_mark: inferred_mark.filter(|mark| number.contains(*mark)),
                digit_groups: inferred_groups,
                precision,
            }
        }
    };

    Ok(Amount {
        commodity_as_written: None,
        commodity,
        quantity,
        style,
        cost: None,
        lot: None,
    })
}

/// hledger 2's complaint about a number that contradicts the `decimal-mark`
/// directive in force, or `None`. hledger 1 read these silently (`1.2.34` as
/// `1234`); hledger 2 refuses the journal. Ledgeline reads them the hledger 1
/// way and reports this instead.
fn decimal_mark_problem(number: &str, mark: char) -> Option<String> {
    let other = if mark == '.' { ',' } else { '.' };
    let marks = number.matches(mark).count();
    if marks > 1 {
        return Some(format!(
            "invalid number {number}: the decimal mark is declared to be '{mark}', so it can \
             appear only once (hledger 2 refuses this)"
        ));
    }
    match (number.rfind(mark), number.rfind(other)) {
        (Some(at), Some(other_at)) if other_at > at => Some(format!(
            "invalid number {number}: the decimal mark is declared to be '{mark}', but this \
             number's decimal mark is '{other}' (hledger 2 refuses this)"
        )),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Amount inference (balancing)
// ---------------------------------------------------------------------------

/// One commodity's running balance while inferring an elided posting: the
/// signed total, the maximum contributing precision, and the display style of
/// the first contributing amount. Any inferred leg adopts that style (its
/// side/spacing/mark/groups), so a right-side or grouped commodity infers
/// correctly instead of defaulting to a bare left-side style.
struct CommoditySum {
    commodity: Commodity,
    total: Dec,
    precision: u32,
    style: AmountStyle,
}

/// Fill in the single elided posting (if any) so the transaction balances per
/// commodity, then finalize all postings.
///
/// Real and balanced-virtual (`[a]`) postings balance within their own separate
/// groups; an unbalanced virtual (`(a)`) posting is excluded from balancing (and
/// only ever keeps an explicit amount here).
/// The amountless real postings hledger 2 would set aside as a disposal's
/// gain postings, when there is more than one amountless posting: those on a
/// Gain-typed account (declared, or named like `revenues:gain`), in an entry
/// with a lot annotation or a priced amount. hledger fills them in after lot
/// matching ([`crate::lots`]); with any other amountless posting left over the
/// entry is refused as before.
fn amountless_gains(raw: &[RawPosting], gain_accounts: &[String]) -> Vec<bool> {
    let amountless = |p: &RawPosting| {
        p.ptype == PostingType::Regular && p.amount.is_none() && !p.is_assignment()
    };
    let none = vec![false; raw.len()];
    if raw.iter().filter(|p| amountless(p)).count() < 2 {
        return none;
    }
    let lotish = raw
        .iter()
        .filter_map(|p| p.amount.as_ref())
        .any(|a| a.lot.is_some() || a.cost.is_some());
    if !lotish {
        return none;
    }
    let gain = |account: &str| {
        crate::lots::is_gain_account_name(account)
            || gain_accounts.iter().any(|declared| {
                account == declared
                    || account
                        .strip_prefix(declared.as_str())
                        .is_some_and(|rest| rest.starts_with(':'))
            })
    };
    let marks: Vec<bool> = raw
        .iter()
        .map(|p| amountless(p) && gain(&p.account))
        .collect();
    let left = raw
        .iter()
        .zip(&marks)
        .filter(|(p, marked)| amountless(p) && !**marked)
        .count();
    if left <= 1 { marks } else { none }
}

fn balance_postings_setting_aside(
    raw: Vec<RawPosting>,
    line_no: u32,
    set_aside: &[bool],
) -> Result<Vec<Posting>, ParseError> {
    if !set_aside.contains(&true) {
        return balance_postings(raw, line_no);
    }
    let (aside, rest): (Vec<_>, Vec<_>) = raw
        .into_iter()
        .zip(set_aside.iter().copied())
        .enumerate()
        .partition(|(_, (_, aside))| *aside);
    let order: Vec<usize> = rest.iter().map(|(at, _)| *at).collect();
    let mut balanced: Vec<(usize, Posting)> = order
        .into_iter()
        .zip(balance_postings(
            rest.into_iter().map(|(_, (p, _))| p).collect(),
            line_no,
        )?)
        .collect();
    for (at, (posting, _)) in aside {
        balanced.push((at, finalize_posting(posting, &[])?));
    }
    balanced.sort_by_key(|(at, _)| *at);
    Ok(balanced.into_iter().map(|(_, posting)| posting).collect())
}

/// Balance one entry (a transaction or a `~` rule): [`balance_postings`],
/// with `set_aside` postings and every balance assignment kept out of it.
///
/// An assignment's amount depends on the running balance where the entry
/// falls, so in an entry holding one nothing can be inferred yet: its elided
/// legs are left EMPTY, for [`crate::assignments`] to fill in once the
/// balance is known (hledger defers the same entries to its assertion pass).
/// Balancing the rest still refuses a second amountless posting in a group,
/// as hledger does.
fn balance_entry(
    raw: Vec<RawPosting>,
    line_no: u32,
    set_aside: &[bool],
) -> Result<Vec<Posting>, ParseError> {
    let assigned: Vec<bool> = raw.iter().map(RawPosting::is_assignment).collect();
    if !assigned.contains(&true) {
        return balance_postings_setting_aside(raw, line_no, set_aside);
    }
    let set_aside: Vec<bool> = assigned
        .iter()
        .zip(set_aside)
        .map(|(assigned, aside)| *assigned || *aside)
        .collect();
    let mut postings = balance_postings_setting_aside(raw, line_no, &set_aside)?;
    for posting in postings.iter_mut().filter(|posting| posting.elided) {
        posting.amounts.clear();
    }
    Ok(postings)
}

/// Infer each balancing group's `pending` leg from the group's other
/// postings, as the parser infers an elided one: the one re-inference shared
/// by [`semantics`] (after converting an entry's amounts) and
/// [`crate::assignments`] (once an entry's assignments are known).
pub(crate) fn infer_elided(
    postings: &mut [Posting],
    pending: impl Fn(&Posting) -> bool,
) -> Result<(), ParseError> {
    for group in [PostingType::Regular, PostingType::BalancedVirtual] {
        let Some(at) = postings
            .iter()
            .position(|posting| posting.ptype == group && pending(posting))
        else {
            continue;
        };
        let sums: Vec<CommoditySum> = group_sums_of(
            postings.iter().map(|posting| {
                (
                    posting.ptype,
                    (!pending(posting)).then_some(&posting.amounts[..]),
                )
            }),
            group,
            0,
        )?;
        postings[at].amounts = inferred_amounts(&sums)?;
    }
    Ok(())
}

fn balance_postings(raw: Vec<RawPosting>, line_no: u32) -> Result<Vec<Posting>, ParseError> {
    let regular_sums = group_sums(&raw, PostingType::Regular, line_no)?;
    let balanced_virtual_sums = group_sums(&raw, PostingType::BalancedVirtual, line_no)?;

    raw.into_iter()
        .map(|posting| {
            let sums = match posting.ptype {
                PostingType::Regular => regular_sums.as_slice(),
                PostingType::BalancedVirtual => balanced_virtual_sums.as_slice(),
                PostingType::Virtual => &[],
            };
            finalize_posting(posting, sums)
        })
        .collect()
}

/// Accumulate the per-commodity balance of the `ptype` postings, preserving
/// first-seen order, the maximum contributing precision, and the first-seen
/// style. Errors if more than one posting in the group is elided (only one can
/// be inferred).
///
/// # Why the index map
/// The lookup used to be `sums.iter_mut().find(...)`, a linear scan of the
/// running list per posting — quadratic in the number of distinct commodities in
/// one transaction. That is reachable from a journal (a single transaction with
/// 8k commodities took 16x the time of one with 2k, on a file that grew 4x), and
/// a journal is attacker-influenced input. [`group_residual`] already solves the
/// same shape with a `BTreeMap`, so this uses one too.
///
/// The map holds an INDEX rather than the sum itself, because first-seen order
/// is observable: [`finalize_posting`] emits the inferred leg's amounts in
/// `sums` order, and `C10` sorts before `C2`. Keeping the `Vec` keeps the order;
/// the map only replaces the scan.
fn group_sums(
    raw: &[RawPosting],
    ptype: PostingType,
    line_no: u32,
) -> Result<Vec<CommoditySum>, ParseError> {
    group_sums_of(
        raw.iter().map(|posting| {
            (
                posting.ptype,
                posting.amount.as_ref().map(std::slice::from_ref),
            )
        }),
        ptype,
        line_no,
    )
}

/// [`group_sums`] over `(type, amounts)` pairs, `None` for an elided posting:
/// shared with [`semantics`], which re-infers an entry whose amounts it
/// converted.
fn group_sums_of<'a>(
    postings: impl Iterator<Item = (PostingType, Option<&'a [Amount]>)> + Clone,
    ptype: PostingType,
    line_no: u32,
) -> Result<Vec<CommoditySum>, ParseError> {
    let group = || postings.clone().filter(|(kind, _)| *kind == ptype);
    if group().filter(|(_, amounts)| amounts.is_none()).count() > 1 {
        return Err(ParseError::MultipleElidedPostings(line_no));
    }

    let mut sums: Vec<CommoditySum> = Vec::new();
    let mut index: BTreeMap<Commodity, usize> = BTreeMap::new();
    for amount in group().filter_map(|(_, amounts)| amounts).flatten() {
        let (commodity, quantity, precision, style) = cost_contribution(amount)?;
        match index.get(&commodity).copied() {
            Some(at) => {
                let entry = &mut sums[at];
                entry.total = entry.total.add(quantity)?;
                entry.precision = entry.precision.max(precision);
            }
            None => {
                // Cloned only on first sight, so this is one extra clone per
                // distinct commodity, not per posting.
                index.insert(commodity.clone(), sums.len());
                sums.push(CommoditySum {
                    commodity,
                    total: quantity,
                    precision,
                    style,
                });
            }
        }
    }
    Ok(sums)
}

/// A posting's contribution to the transaction balance: its cost value (and the
/// cost commodity's style, at the precision hledger shows the product with,
/// [`Amount::product_precision`]) if priced, otherwise the amount itself (and
/// its own style).
fn cost_contribution(amount: &Amount) -> Result<(Commodity, Dec, u32, AmountStyle), ParseError> {
    let (commodity, quantity, style) = cost_value(amount)?;
    let price = match (&amount.cost, amount.lot_cost()) {
        (Some(cost), _) => Some(&cost.amount),
        (None, Some(lot)) => Some(&lot.basis),
        (None, None) => None,
    };
    let precision = price.map_or(style.precision, |price| price.product_precision(quantity));
    Ok((commodity.clone(), quantity, precision, style.clone()))
}

/// The borrowed form of [`cost_contribution`]: the `(commodity, quantity,
/// style)` an amount contributes to its transaction's balance. Shared with
/// [`check_transaction_balances`], so the verification and the inference value
/// a priced amount identically.
///
/// The commodity and quantity come from [`Amount::at_cost`] — the engine's one
/// definition of "at cost" — so the balance sheet's at-cost totals and this
/// balancing pass can never disagree about what a priced posting is worth. Only
/// the display STYLE is chosen here, since valuation has no use for it. An `=`
/// rule's amountless posting is inferred through it too ([`crate::auto`]).
pub(crate) fn cost_value(amount: &Amount) -> Result<(&Commodity, Dec, &AmountStyle), DecError> {
    let (commodity, quantity) = amount.at_cost()?;
    let style = match (&amount.cost, amount.lot_cost()) {
        (Some(cost), _) => &cost.amount.style,
        (None, Some(lot)) => &lot.basis.style,
        (None, None) => &amount.style,
    };
    Ok((commodity, quantity, style))
}

/// [`cost_value`], except that a DISPOSAL carrying both a lot basis and a
/// transacted price (`-5 AAPL {$50} @ $70`) is valued at its basis — hledger
/// 2's view of a sale whose gain is written out explicitly.
///
/// `edit::imbalance` values amounts through this and [`cost_value`], so the
/// editor balances exactly as the parser does.
pub(crate) fn basis_value(amount: &Amount) -> Result<(&Commodity, Dec, &AmountStyle), DecError> {
    match amount.lot_cost() {
        Some(lot) if amount.cost.is_some() && amount.quantity.mantissa < 0 => Ok((
            &lot.basis.commodity,
            amount.lot_basis_value(lot)?,
            &lot.basis.style,
        )),
        _ => cost_value(amount),
    }
}

/// The amount an elided posting is inferred as: the negated residual, one
/// amount per commodity in first-seen order.
///
/// hledger 2 drops a commodity that nets to exactly zero from a MIXED
/// inferred amount (`[$0.00, -3 AAPL]` is `[-3 AAPL]`), but an amount that is
/// zero in every commodity keeps them all (`[$0.00]`, or `[$0.00, 0 AAPL]`),
/// so an all-zero leg is never left empty. Verified on 2.0, 2026-12-04;
/// hledger 1.52 kept every zero.
fn inferred_amounts(sums: &[CommoditySum]) -> Result<Vec<Amount>, ParseError> {
    let any_nonzero = sums.iter().any(|entry| !entry.total.is_zero());
    sums.iter()
        .filter(|entry| !any_nonzero || !entry.total.is_zero())
        .map(|entry| {
            Ok(Amount {
                commodity_as_written: None,
                commodity: entry.commodity.clone(),
                quantity: entry.total.neg()?,
                // The commodity's own style bits, with the precision carried
                // through from the contributing amounts.
                style: AmountStyle {
                    precision: entry.precision,
                    ..entry.style.clone()
                },
                cost: None,
                lot: None,
            })
        })
        .collect()
}

fn finalize_posting(raw: RawPosting, sums: &[CommoditySum]) -> Result<Posting, ParseError> {
    // Read before the match moves the amount: this is the one place that
    // knows whether the file wrote the value or the balancer supplied it.
    let elided = raw.amount.is_none();
    let amounts = match raw.amount {
        Some(amount) => vec![amount],
        None => inferred_amounts(sums)?,
    };

    Ok(Posting {
        status: raw.status,
        ptype: raw.ptype,
        account: AccountName(raw.account),
        account_as_written: raw.account_as_written,
        amounts,
        balance_assertion: raw.balance_assertion,
        date: raw.date,
        date2: raw.date2,
        comment: raw.comment,
        tags: raw.tags,
        generated: None,
        elided,
        lot: None,
        lot_marks: crate::model::LotMarks::default(),
    })
}

// ---------------------------------------------------------------------------
// Balance verification (PARSE-1)
// ---------------------------------------------------------------------------

/// A transaction whose postings do not sum to zero.
///
/// Carries structured facts rather than a pre-rendered string, like
/// [`crate::assertions::AssertionFailure`], so a caller can surface it as a
/// `Problem`-shaped diagnostic or as the hledger-style text of
/// [`Display`](std::fmt::Display).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnbalancedTransaction {
    /// 0-based index of the transaction in [`Journal::transactions`].
    pub transaction_index: usize,
    /// The transaction's primary date.
    pub transaction_date: String,
    /// The file the transaction was parsed from (the `include`d file, for one
    /// that came from an include) — matching which path hledger names.
    pub source_file: PathBuf,
    /// The transaction's first line, relative to [`Self::source_file`].
    pub position: SourcePos,
    /// Which balancing group failed: [`PostingType::Regular`] (hledger's "real
    /// postings") or [`PostingType::BalancedVirtual`].
    pub group: PostingType,
    /// The residual, i.e. every commodity whose sum is NOT zero, in lexical
    /// commodity order and styled for display. Never empty.
    pub residual: Vec<Amount>,
    /// Whether the group's postings span more than one commodity — which is
    /// only ever the wording of the message, never the verdict.
    pub multi_commodity: bool,
}

impl UnbalancedTransaction {
    /// The diagnostic body, worded as hledger 1.52 words it.
    #[must_use]
    pub fn message(&self) -> String {
        let group = match self.group {
            PostingType::BalancedVirtual => "balanced virtual",
            // A `(virtual)` posting is never balanced, so never reported here.
            PostingType::Regular | PostingType::Virtual => "real",
        };
        let residual: Vec<String> = self
            .residual
            .iter()
            .map(|amount| {
                crate::assertions::render_amount(amount.quantity, &amount.commodity, &amount.style)
            })
            .collect();
        let sum = format!(
            "The {group} postings' sum should be 0 but is: {}",
            residual.join(", ")
        );
        if self.multi_commodity {
            format!(
                "This multi-commodity transaction is unbalanced.\n{sum}\n\
                 Consider adjusting this entry's amounts, adding missing postings,\n\
                 or recording conversion price(s) with @, @@ or equity postings."
            )
        } else {
            format!("This transaction is unbalanced.\n{sum}")
        }
    }
}

impl std::fmt::Display for UnbalancedTransaction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}:{}:{}: {}",
            self.source_file.display(),
            self.position.line,
            self.position.column,
            self.message()
        )
    }
}

/// The two groups that must each balance on their own. An unbalanced virtual
/// (`(a)`) posting is excluded from balancing entirely.
const BALANCED_GROUPS: [PostingType; 2] = [PostingType::Regular, PostingType::BalancedVirtual];

/// Verify that every transaction balances, returning the ones that do not
/// (PARSE-1).
///
/// # A post-parse pass, and not an error
///
/// Nothing verified this before: [`group_sums`] computed the per-commodity
/// totals only to infer an elided posting, so a transaction with every amount
/// written out was accepted however far from zero it summed — and the phantom
/// value entered the balance sheet, net worth and every period report. The
/// editor's write path was strict about journals it *wrote* while the reader
/// producing every number was not.
///
/// This runs over the already-balanced [`Journal`] rather than inside
/// [`balance_postings`] for two reasons: the diagnostic needs each
/// transaction's index in `Journal::transactions`, and re-summing the FINAL
/// postings is exactly equivalent — an inferred posting is defined as the
/// negated residual, so a group that had an elided posting sums to zero by
/// construction either way.
///
/// The result is a list, not an `Err`. See
/// [`crate::assertions::check_balance_assertions`] for the reasoning, which
/// applies here identically: an unbalanced transaction is a diagnostic, the
/// journal stays readable, and promoting it to a [`ParseError`] would make a
/// previously-openable journal refuse to open and reject every unrelated edit
/// through the editor's reparse guard.
///
/// # hledger's rule, reproduced exactly
///
/// A group balances when the number of commodities with a NON-ZERO residual is
/// 0, or **2** when hledger reads them as a conversion and infers the cost that
/// balances it ([`crate::implied_costs`]), so `a 10 AAA` / `b $-50.00` loads
/// cleanly (verified against `hledger -f … check autobalanced`). Two sums of
/// the same sign, or two beside a priced amount that does not cancel, are
/// unbalanced, as are one, or three or more.
///
/// "Non-zero" is [`looks_zero`], hledger's own test — see there for why an
/// exact-zero test is wrong, and for the guarantee that the tolerance can never
/// hide a discrepancy at a precision the journal actually wrote.
///
/// # Errors
/// Returns [`ParseError::Decimal`] only if summing a group overflows `i128`.
///
/// # Generated postings are not part of this check
///
/// Postings an `=` rule generated ([`Posting::generated`]) are left out, which
/// is hledger's order: it checks a transaction balances BEFORE auto postings
/// are added. Whether a rule's own postings balance is a separate finding,
/// naming the rule — [`check_generated_balances`].
pub fn check_transaction_balances(
    journal: &Journal,
) -> Result<Vec<UnbalancedTransaction>, ParseError> {
    unbalanced_where(journal, &|posting| posting.generated.is_none())
}

/// The transactions whose `=`-rule-generated postings, taken on their own, do
/// not balance — what hledger 1.52 refuses a journal for under `--auto`
/// ("A regular posting left unbalanced is a hard load error"). A
/// transaction's own postings balance (or [`check_transaction_balances`]
/// says otherwise), so these are exactly the transactions the rules unbalanced.
///
/// # Errors
/// As [`check_transaction_balances`].
pub fn check_generated_balances(
    journal: &Journal,
) -> Result<Vec<UnbalancedTransaction>, ParseError> {
    unbalanced_where(journal, &|posting| posting.generated.is_some())
}

/// [`check_transaction_balances`] over only the postings `keep` accepts.
fn unbalanced_where(
    journal: &Journal,
    keep: &dyn Fn(&Posting) -> bool,
) -> Result<Vec<UnbalancedTransaction>, ParseError> {
    let styles = crate::assertions::display_styles(journal);
    let mut failures = Vec::new();
    for (transaction_index, transaction) in journal.transactions.iter().enumerate() {
        // An entry hledger 2's lot tracking processed was balanced the lot
        // way (a disposal at its basis, its gain set aside) by that pass,
        // which reports its own failures ([`crate::lots`]).
        if transaction
            .postings
            .iter()
            .any(|posting| posting.lot.is_some())
        {
            continue;
        }
        for group in BALANCED_GROUPS {
            let sums = group_residual(transaction, group, keep, cost_value)?;
            let residual: Vec<Amount> = sums
                .iter()
                .filter(|(_, entry)| !looks_zero(entry.total, entry.tolerance_precision()))
                .map(|(commodity, entry)| Amount {
                    commodity_as_written: None,
                    commodity: (*commodity).clone(),
                    quantity: entry.total,
                    // The journal-wide display style, as hledger renders its
                    // own message; the first contributing amount's style covers
                    // a commodity that only ever appears as a cost.
                    style: styles
                        .get(commodity)
                        .copied()
                        .unwrap_or(entry.style)
                        .clone(),
                    cost: None,
                    lot: None,
                })
                .collect();
            // 0 balances; 2 does when hledger infers a conversion cost for it
            // ([`crate::implied_costs`]); 1 or 3+ never does.
            if residual.is_empty() || (residual.len() == 2 && converts(transaction, group, keep)) {
                continue;
            }
            // hledger 2 also accepts a sale with an explicit basis whose gain
            // is written out: it balances at the BASIS, not at the price.
            // (Balanced at the price instead, hledger infers the gain leg.)
            // Replace with real disposal classification and inferred gains.
            if sells_at_basis(transaction, group, keep)
                && balances(unbalanced_count(&group_residual(
                    transaction,
                    group,
                    keep,
                    basis_value,
                )?))
            {
                continue;
            }
            failures.push(UnbalancedTransaction {
                transaction_index,
                transaction_date: transaction.date.clone(),
                source_file: transaction.source_file.clone(),
                position: transaction.source_span.0,
                group,
                residual,
                multi_commodity: sums.len() > 1,
            });
        }
    }
    Ok(failures)
}

/// Whether hledger infers a conversion cost for the `group` postings `keep`
/// accepts: two commodities left over balance only then. Not when the two
/// sums share a sign, or a priced amount is left over beside them (hledger
/// reports both unbalanced).
fn converts(
    transaction: &Transaction,
    group: PostingType,
    keep: &dyn Fn(&Posting) -> bool,
) -> bool {
    let kept = Transaction {
        postings: transaction
            .postings
            .iter()
            .filter(|posting| keep(posting))
            .cloned()
            .collect(),
        ..transaction.clone()
    };
    crate::implied_costs::infers_cost(&kept, group)
}

/// Whether a group with this many non-zero commodity residuals balances: 0
/// does, and 2 is hledger's inferred conversion; 1 or 3+ does not.
fn balances(nonzero: usize) -> bool {
    nonzero == 0 || nonzero == 2
}

/// How many commodities in `sums` have a residual that is not zero.
fn unbalanced_count(sums: &BTreeMap<&Commodity, Residual<'_>>) -> usize {
    sums.values()
        .filter(|entry| !looks_zero(entry.total, entry.tolerance_precision()))
        .count()
}

/// Whether the `group` postings include a sale written with both a lot basis
/// and a price (see [`basis_value`]).
fn sells_at_basis(
    transaction: &Transaction,
    group: PostingType,
    keep: &dyn Fn(&Posting) -> bool,
) -> bool {
    transaction
        .postings
        .iter()
        .filter(|posting| posting.ptype == group && keep(posting))
        .flat_map(|posting| &posting.amounts)
        .any(|amount| {
            amount.cost.is_some() && amount.lot_cost().is_some() && amount.quantity.mantissa < 0
        })
}

/// How a balance check values one amount: [`cost_value`] or [`basis_value`].
type Valuation = fn(&Amount) -> Result<(&Commodity, Dec, &AmountStyle), DecError>;

/// One commodity's residual within one balancing group.
struct Residual<'a> {
    /// The exact signed sum.
    total: Dec,
    /// Style of the first contributing amount, the fallback for rendering a
    /// commodity that has no journal-wide style of its own.
    style: &'a AmountStyle,
    /// The widest precision the journal actually WROTE for this commodity in
    /// this group — cost amounts excluded, because their places are derived,
    /// not typed. `None` when every contribution came through a cost.
    written_precision: Option<u32>,
    /// The widest precision among the contributing cost amounts, the fallback
    /// when [`Self::written_precision`] is `None`.
    cost_precision: u32,
}

impl Residual<'_> {
    /// The precision [`looks_zero`] measures against.
    fn tolerance_precision(&self) -> u32 {
        self.written_precision.unwrap_or(self.cost_precision)
    }
}

/// One balancing group's per-commodity residual, keyed lexically so both the
/// residual list and hledger's message order fall out of the iteration.
///
/// Commodities that net to zero are kept: they are what tells an ordinary
/// single-commodity transaction ("This transaction is unbalanced") apart from a
/// multi-commodity one, which hledger words differently.
fn group_residual<'a>(
    transaction: &'a Transaction,
    group: PostingType,
    keep: &dyn Fn(&Posting) -> bool,
    value: Valuation,
) -> Result<BTreeMap<&'a Commodity, Residual<'a>>, ParseError> {
    transaction
        .postings
        .iter()
        .filter(|posting| posting.ptype == group && keep(posting))
        .flat_map(|posting| {
            let cost_posting = posting.lot_marks.cost_posting;
            posting
                .amounts
                .iter()
                .map(move |amount| (cost_posting, amount))
        })
        .try_fold(BTreeMap::new(), |mut sums, (cost_posting, amount)| {
            // The value a priced amount contributes is its COST, exactly as the
            // inference path values it; unless equity conversion postings
            // stand for that cost ([`crate::model::LotMarks::cost_posting`]),
            // when it counts in its own commodity.
            let (commodity, quantity, style) = if cost_posting {
                (&amount.commodity, amount.quantity, &amount.style)
            } else {
                value(amount)?
            };
            let entry = match sums.entry(commodity) {
                // Seeded with the FIRST contribution rather than with a zero at
                // scale 0. `Dec::add` rescales BOTH operands to the wider scale,
                // and `10^255` overflows `i128` however small the mantissa it
                // multiplies — so `Dec::zero().add(5e-255)` failed, and the whole
                // balance check returned `Overflow` for a journal that parses
                // cleanly and balances exactly. Seeding is arithmetically
                // identical (`0 + q == q`) and cannot overflow.
                Entry::Vacant(slot) => slot.insert(Residual {
                    total: quantity,
                    style,
                    written_precision: None,
                    cost_precision: 0,
                }),
                Entry::Occupied(slot) => {
                    let entry = slot.into_mut();
                    entry.total = entry.total.add(quantity)?;
                    entry
                }
            };
            if cost_posting || (amount.cost.is_none() && amount.lot_cost().is_none()) {
                let written = entry.written_precision.unwrap_or(0).max(style.precision);
                entry.written_precision = Some(written);
            } else {
                entry.cost_precision = entry.cost_precision.max(style.precision);
            }
            Ok(sums)
        })
}

/// hledger's balanced-entry zero test, as its output shows it: a residual counts as zero
/// when it rounds away at `precision` decimal places (`|mantissa| <= 5·10^(e-d-1)`
/// once `e > d`), and must be exactly zero otherwise.
///
/// # Why not a plain exact-zero test
///
/// Because hledger is not exact here, and a stricter check produces FALSE
/// diagnostics on journals hledger loads cleanly.
/// `fixtures/corpus/precision.journal` is the proof:
///
/// ```text
/// 2010-01-01 x
///     A  55.3653 C @ 30.92189512 D
///     A  -1712 D
/// ```
///
/// `55.3653 × 30.92189512 = 1712.000000112664`, so the residual is
/// `0.000000112664 D` — yet `hledger -f … print` and
/// `hledger -f … check autobalanced` both accept it, because a unit price is a
/// rounded quotient and the extra places are an artefact of multiplying it out.
/// An exact test flags every real journal that records a price this way.
///
/// # The tolerance cannot hide a real discrepancy
///
/// `precision` is the widest precision the journal WROTE for that commodity in
/// that group — never a cost's derived precision, never a `commodity`
/// directive's declared one (verified: declaring `commodity 1.00000 D` does not
/// change hledger's verdict). Summing amounts written at `d` places yields a
/// residual at exactly `d` places ([`Dec::add`] takes the max), so `e > d` is
/// reachable ONLY through a cost multiplication. Every discrepancy at a
/// precision a human typed still falls through to the exact test: `$0.001`
/// three times over against `$0.00` is reported, as hledger reports it.
fn looks_zero(residual: Dec, precision: u32) -> bool {
    let Some(extra) = residual.places.checked_sub(precision + 1) else {
        return residual.mantissa == 0;
    };
    // Past ~38 extra places the threshold exceeds every representable i128
    // mantissa, so nothing can be over it.
    i128::checked_pow(10, extra)
        .and_then(|scale| scale.checked_mul(5))
        .is_none_or(|threshold| residual.mantissa.unsigned_abs() <= threshold.unsigned_abs())
}

// ---------------------------------------------------------------------------
// Lexical helpers
// ---------------------------------------------------------------------------

/// Split a line at its first `;`, returning `(before, Some(after))` or
/// `(line, None)`.
///
/// `pub(crate)` for the editor's surgical comment ops ([`crate::edit`]), which
/// must find a header's comment exactly where this parser does.
pub(crate) fn split_comment(line: &str) -> (&str, Option<&str>) {
    match line.find(';') {
        Some(pos) => (&line[..pos], Some(&line[pos + 1..])),
        None => (line, None),
    }
}

/// Build a stored comment string (trailing newline, or empty) plus its parsed
/// tags from the raw text following a `;`.
fn build_comment(raw: Option<&str>) -> (String, Vec<(String, String)>) {
    match raw {
        None => (String::new(), Vec::new()),
        Some(text) => {
            let content = text.fast_trim();
            if content.is_empty() {
                (String::new(), Vec::new())
            } else {
                let mut stored = String::with_capacity(content.len() + 1);
                stored.push_str(content);
                stored.push('\n');
                (stored, parse_tags(content))
            }
        }
    }
}

/// Whether one comma-separated `segment` of a comment is a `name:value` tag,
/// and if so, what it names.
///
/// `pub(crate)` rather than private, and factored out of [`parse_tags`] rather
/// than duplicated: [`crate::accounts`] must classify a candidate note
/// fragment by this *exact* rule before writing it — a second, approximate
/// copy of "what counts as a tag" is exactly the kind of silent divergence
/// `parse_account_directive`'s doc comment already records one instance of.
pub(crate) fn tag_in_segment(segment: &str) -> Option<(String, String)> {
    let name = tag_name_span(segment)?;
    let value = segment[name.end + 1..].fast_trim().to_string();
    Some((segment[name].to_string(), value))
}

/// Where the tag name of one comma-separated `segment` is; its `:` follows it
/// directly. The name is the text touching the first `:` that has any before
/// it: hledger reads no tag in `8841 : STORE`, and the tag `b` in `a : b:c`.
pub(crate) fn tag_name_span(segment: &str) -> Option<Range<usize>> {
    let mut from = 0;
    segment.match_indices(':').find_map(|(colon, _)| {
        let before = &segment[from..colon];
        let start = before
            .char_indices()
            .rfind(|(_, c)| c.is_whitespace())
            .map_or(0, |(at, c)| at + c.len_utf8());
        let name = from + start..colon;
        from = colon + 1;
        (!name.is_empty()).then_some(name)
    })
}

/// Extract `name:value` tags from a comment body. The tag name is the last
/// whitespace-delimited token before a `:`; its value runs to the next comma.
pub(crate) fn parse_tags(comment: &str) -> Vec<(String, String)> {
    comment.split(',').filter_map(tag_in_segment).collect()
}

/// Split a posting's `after-status` remainder into `(account, amount)` at the
/// first run of two-or-more spaces (or a tab). A single space is part of the
/// account name.
pub(crate) fn split_account_amount(text: &str) -> (&str, &str) {
    let mut prev_space: Option<usize> = None;
    for (idx, ch) in text.char_indices() {
        if ch == '\t' {
            return (&text[..idx], &text[idx..]);
        }
        if ch == ' ' {
            if let Some(start) = prev_space {
                return (&text[..start], &text[start..]);
            }
            prev_space = Some(idx);
        } else {
            prev_space = None;
        }
    }
    (text, "")
}

/// Whether a character can begin/continue a commodity symbol (excludes digits,
/// signs, separators, whitespace, and amount operators).
///
/// `{`/`}` are excluded because they open hledger's lot-cost notation
/// (`10 AAPL {$5.00}`); without that, the whole annotation used to be absorbed
/// into the commodity name (PARSE-5). `[`/`]` are deliberately **not** excluded
/// — hledger accepts `10 AA[PL` as the commodity `AA[PL`, and only treats
/// `[...]` as a lot date directly after a `{...}` price.
pub(crate) fn is_commodity_char(c: char) -> bool {
    !c.is_ascii_digit()
        && !c.is_whitespace()
        && !matches!(
            c,
            '-' | '+' | '.' | ',' | '@' | '=' | ';' | '(' | ')' | '{' | '}'
        )
}

/// The decimal mark hledger pairs with a commodity's digit groups when it
/// settles the commodity's style (`semantics::settle_style`), and the one a
/// writer ends a grouped whole number with when its style names none.
///
/// It is `.` by default, but a commodity whose group separator already IS `.`
/// displays with `,` — one character cannot serve as both.
pub(crate) fn default_display_mark(groups: Option<&DigitGroups>) -> char {
    if groups.map(|group| group.mark) == Some('.') {
        ','
    } else {
        '.'
    }
}

/// The byte length of a digit-group separator at the start of `rest`, if any.
///
/// hledger accepts a plain space and U+00A0 NO-BREAK SPACE between digit
/// groups, and hledger 2 adds `_` and `'` (`1_000.00`, `1'000.00 CHF`).
fn digit_group_space_len(rest: &str) -> Option<usize> {
    rest.chars()
        .next()
        .filter(|c| is_digit_group_char(*c))
        .map(char::len_utf8)
}

/// The digit-group separators that are not also decimal marks: space, U+00A0
/// and hledger 2's `_` and `'`.
fn is_digit_group_char(c: char) -> bool {
    matches!(c, ' ' | '\u{a0}' | '_' | '\'')
}

/// The byte length of the leading numeric literal in `token`: an optional sign,
/// digits and decimal/group marks, and a scientific exponent (`e`/`E`, optional
/// sign, one or more digits). A trailing `e`/`E` with no exponent digits is left
/// for the commodity (hledger parses `1.00005e` as `1.00005` in commodity `e`).
pub(crate) fn numeric_prefix_len(token: &str) -> usize {
    let bytes = token.as_bytes();
    let mut i = 0;
    if i < bytes.len() && matches!(bytes[i], b'-' | b'+') {
        i += 1;
    }
    loop {
        while i < bytes.len() && (bytes[i].is_ascii_digit() || matches!(bytes[i], b'.' | b',')) {
            i += 1;
        }
        // PARSE-4: a space or NBSP *between two digits* is a digit-group
        // separator (`1 000.00 EUR`), not the end of the number. Stopping here
        // used to hand `000.00 EUR` to the commodity and leave the quantity at
        // 1. hledger 2 adds `_` and `'`, also only between digits. Anything
        // else ends the numeric prefix.
        let Some(separator) = digit_group_space_len(&token[i..]) else {
            break;
        };
        // `_` and `'` must sit between digits; a space may also follow a sign
        // (`$-  1`), as it always could.
        let after_digit = i > 0 && bytes[i - 1].is_ascii_digit();
        let new_mark = matches!(bytes[i], b'_' | b'\'');
        if (new_mark && !after_digit)
            || !token[i + separator..].starts_with(|c: char| c.is_ascii_digit())
        {
            break;
        }
        i += separator;
    }
    if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
        let mut j = i + 1;
        if j < bytes.len() && matches!(bytes[j], b'-' | b'+') {
            j += 1;
        }
        let exponent_start = j;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            j += 1;
        }
        if j > exponent_start {
            i = j;
        }
    }
    i
}

/// Split a `commodity`/`D` directive specimen into `(commodity, number, side,
/// spaced)`. Unlike [`split_commodity_number`], the number may contain a space
/// digit-group separator (`1 000.00 EUR`), so the commodity is taken as the
/// maximal run of commodity characters at whichever end it occupies.
fn split_commodity_spec(spec: &str) -> Result<(String, String, CommoditySide, bool), ParseError> {
    let spec = spec.trim();
    let first = spec
        .chars()
        .next()
        .ok_or_else(|| ParseError::MalformedAmount(spec.to_string()))?;
    // A double-quoted symbol (`commodity 1. "PEPE24478"`, `commodity "AB 1" 1.00`),
    // as an amount may carry one: hledger requires the quotes around a symbol
    // with digits or spaces in it, and they are delimiters, not part of the
    // name. Without this the whole spec became the commodity's NAME, so the
    // directive's tags and style landed on a commodity nothing ever posts.
    if first == '"' {
        let (commodity, rest) = split_quoted_commodity(spec)
            .ok_or_else(|| ParseError::MalformedAmount(spec.to_string()))?;
        let number = rest.trim().to_string();
        if number.is_empty() {
            return Err(ParseError::MalformedAmount(spec.to_string()));
        }
        return Ok((
            commodity,
            number,
            CommoditySide::Left,
            rest.starts_with(char::is_whitespace),
        ));
    }
    if let Some(open) = spec.strip_suffix('"').and_then(|inner| inner.rfind('"')) {
        let (commodity, _) = split_quoted_commodity(&spec[open..])
            .filter(|(_, rest)| rest.is_empty())
            .ok_or_else(|| ParseError::MalformedAmount(spec.to_string()))?;
        let prefix = &spec[..open];
        let number = prefix.trim().to_string();
        if number.is_empty() {
            return Err(ParseError::MalformedAmount(spec.to_string()));
        }
        return Ok((
            commodity,
            number,
            CommoditySide::Right,
            prefix.ends_with(char::is_whitespace),
        ));
    }
    if is_commodity_char(first) {
        let end = spec
            .char_indices()
            .find(|(_, c)| !is_commodity_char(*c))
            .map_or(spec.len(), |(idx, _)| idx);
        let commodity = spec[..end].to_string();
        let rest = &spec[end..];
        let spaced = rest.starts_with(char::is_whitespace);
        let number = rest.trim().to_string();
        if number.is_empty() {
            return Err(ParseError::MalformedAmount(spec.to_string()));
        }
        Ok((commodity, number, CommoditySide::Left, spaced))
    } else if spec.bytes().any(|b| b.is_ascii_digit()) && numeric_prefix_len(spec) == spec.len() {
        // A bare number (`commodity 1,000.00`) declares the style of the EMPTY
        // commodity, the one bare-number amounts are in, as hledger does
        // (verified on 2.0 and 1.52: `commodity 1000.000` shows `1234.5` as
        // `1234.500`). This used to fail, and the caller then declared a
        // commodity NAMED `1,000.00` that nothing posts.
        Ok((String::new(), spec.to_string(), CommoditySide::Left, false))
    } else {
        let start = spec
            .char_indices()
            .rev()
            .take_while(|(_, c)| is_commodity_char(*c))
            .map(|(idx, _)| idx)
            .last()
            .ok_or_else(|| ParseError::MalformedAmount(spec.to_string()))?;
        let commodity = spec[start..].to_string();
        let prefix = &spec[..start];
        let spaced = prefix.ends_with(char::is_whitespace);
        let number = prefix.trim().to_string();
        if number.is_empty() {
            return Err(ParseError::MalformedAmount(spec.to_string()));
        }
        Ok((commodity, number, CommoditySide::Right, spaced))
    }
}

/// An amount token's `(commodity, number)`, as [`parse_amount`] splits it:
/// shared with [`crate::assert_rules`], whose `balance:`/`change:` terms name
/// an amount.
pub(crate) fn split_amount_token(token: &str) -> Result<(String, String), ParseError> {
    split_commodity_number(token).map(|(symbol, number, _, _)| (symbol, number))
}

/// Split an amount token into `(commodity, number, side, spaced)`.
fn split_commodity_number(
    token: &str,
) -> Result<(String, String, CommoditySide, bool), ParseError> {
    let token = token.fast_trim();
    let first = token
        .chars()
        .next()
        .ok_or_else(|| ParseError::MalformedAmount(token.to_string()))?;

    // A double-quoted commodity on the left (`"green apples" 3`). Quoting is how
    // hledger writes a symbol containing spaces or digits, and the quotes are
    // delimiters — they are not part of the name (PARSE-9).
    if first == '"' {
        let (commodity, rest) = split_quoted_commodity(token)
            .ok_or_else(|| ParseError::MalformedAmount(token.to_string()))?;
        let spaced = rest.starts_with(char::is_whitespace);
        let number = rest.fast_trim().to_string();
        if number.is_empty() {
            return Err(ParseError::MalformedAmount(token.to_string()));
        }
        return Ok((commodity, number, CommoditySide::Left, spaced));
    }

    if is_commodity_char(first) {
        let end = token
            .char_indices()
            .find(|(_, c)| !is_commodity_char(*c))
            .map_or(token.len(), |(idx, _)| idx);
        let commodity = token[..end].to_string();
        let rest = &token[end..];
        let spaced = rest.starts_with(char::is_whitespace);
        let number = rest.fast_trim().to_string();
        if number.is_empty() {
            return Err(ParseError::MalformedAmount(token.to_string()));
        }
        Ok((commodity, number, CommoditySide::Left, spaced))
    } else {
        // A leading sign may precede a left-side commodity (`-$1,658.91`, where
        // the sign belongs to the number) or a plain number (`-12 NVDA`).
        let sign_len = if matches!(first, '-' | '+') {
            first.len_utf8()
        } else {
            0
        };
        let after_sign = &token[sign_len..];
        if after_sign.chars().next().is_some_and(is_commodity_char) {
            // Sign, then commodity on the left: reattach the sign to the number.
            let end = after_sign
                .char_indices()
                .find(|(_, c)| !is_commodity_char(*c))
                .map_or(after_sign.len(), |(idx, _)| idx);
            let commodity = after_sign[..end].to_string();
            let rest = &after_sign[end..];
            let spaced = rest.starts_with(char::is_whitespace);
            let number = format!("{}{}", &token[..sign_len], rest.fast_trim());
            if rest.fast_trim().is_empty() {
                return Err(ParseError::MalformedAmount(token.to_string()));
            }
            return Ok((commodity, number, CommoditySide::Left, spaced));
        }

        let end = numeric_prefix_len(token);
        let number = token[..end].to_string();
        let rest = &token[end..];
        let trailing = rest.fast_trim();
        if number.is_empty() {
            return Err(ParseError::MalformedAmount(token.to_string()));
        }
        if trailing.is_empty() {
            // A bare number with no commodity symbol: hledger models this as the
            // empty commodity, displayed left-side with no spacing.
            return Ok((String::new(), number, CommoditySide::Left, false));
        }
        let spaced = rest.starts_with(char::is_whitespace);
        let commodity = if trailing.starts_with('"') {
            // A quoted right-side commodity (`3 "green apples"`) may contain
            // spaces, but nothing may follow the closing quote.
            match split_quoted_commodity(trailing) {
                Some((commodity, after)) if after.fast_trim().is_empty() => commodity,
                _ => return Err(ParseError::MalformedAmount(token.to_string())),
            }
        } else {
            // PARSE-4: everything left over used to become the commodity name,
            // so `0x10 XX` silently parsed as 0 of commodity `x10 XX` and
            // `100.0O USD` as 100.0 of `O USD`. hledger rejects both, and
            // requires quoting for any symbol containing a space.
            if trailing.chars().any(char::is_whitespace) {
                return Err(ParseError::MalformedAmount(token.to_string()));
            }
            // Nor can a symbol begin with an operator: `5+3` and `5*3` are
            // hledger 2 amount expressions (and `*` was never a symbol
            // character in hledger 1).
            if trailing.starts_with(|c: char| !is_commodity_char(c) || c == '*') {
                return Err(ParseError::MalformedAmount(token.to_string()));
            }
            trailing.to_string()
        };
        Ok((commodity, number, CommoditySide::Right, spaced))
    }
}

/// Split a leading double-quoted commodity symbol off `text`, returning the
/// unquoted name and the remainder. `None` when `text` does not start with a
/// quote or the quote is never closed.
fn split_quoted_commodity(text: &str) -> Option<(String, &str)> {
    let quoted = text.strip_prefix('"')?;
    let end = quoted.find('"')?;
    Some((quoted[..end].to_string(), &quoted[end + 1..]))
}

/// Analyze a bare numeric literal, returning `(decimal_mark, digit_groups,
/// precision)`. Used for `commodity` directives and undeclared-commodity
/// fallbacks.
///
/// When `forced_mark` is `Some`, that character is the decimal mark (from a
/// `decimal-mark` directive) and any other of `.`/`,` is the group separator.
/// Otherwise the mark is inferred: when both `.` and `,` appear, the rightmost
/// is the decimal mark.
fn analyze_number(
    literal: &str,
    forced_mark: Option<char>,
) -> (Option<char>, Option<Arc<DigitGroups>>, u32) {
    let body = literal.fast_trim().trim_start_matches(['-', '+']);
    let last_dot = body.rfind('.');
    let last_comma = body.rfind(',');
    let dot_count = body.matches('.').count();
    let comma_count = body.matches(',').count();

    let (decimal_mark, group_mark): (Option<char>, Option<char>) = match forced_mark {
        Some(mark) => {
            let other = if mark == '.' { ',' } else { '.' };
            let group = if body.contains(other) {
                Some(other)
            } else {
                None
            };
            (Some(mark), group)
        }
        None => match (last_dot, last_comma) {
            (Some(d), Some(c)) => {
                if d > c {
                    (Some('.'), Some(','))
                } else {
                    (Some(','), Some('.'))
                }
            }
            (Some(_), None) if dot_count == 1 => (Some('.'), None),
            (Some(_), None) => (None, Some('.')),
            (None, Some(_)) if comma_count == 1 => (Some(','), None),
            (None, Some(_)) => (None, Some(',')),
            (None, None) => (None, None),
        },
    };

    // A whitespace character (e.g. the space in `1 000.00`), `_` or `'` is
    // always a digit-group separator, never a decimal mark; adopt it when no
    // `.`/`,` group was found.
    let group_mark = group_mark.or_else(|| {
        body.chars()
            .find(|c| is_digit_group_char(*c) || c.is_whitespace())
    });

    let precision = match decimal_mark {
        Some(mark) => {
            let pos = body.rfind(mark).map_or(body.len(), |p| p + mark.len_utf8());
            to_u32(body[pos..].chars().filter(char::is_ascii_digit).count())
        }
        None => 0,
    };

    let digit_groups = group_mark.map(|mark| {
        let integer_part = match decimal_mark {
            Some(dm) => &body[..body.rfind(dm).unwrap_or(body.len())],
            None => body,
        };
        let mut sizes: Vec<u8> = integer_part
            .split(mark)
            .map(|segment| u8::try_from(segment.chars().count()).unwrap_or(u8::MAX))
            .collect();
        sizes.reverse();
        // Sizes run right-to-left. The leftmost group is a partial group and is
        // dropped unless it is at least as wide as the group beside it, matching
        // hledger: `1,000.00` -> [3] and `1.234.567` -> [3,3], but
        // `123,456.00` -> [3,3] and `1.2.3` -> [1,1,1].
        let leading_is_full = match sizes.as_slice() {
            [.., inner, leading] => leading >= inner,
            _ => false,
        };
        if !leading_is_full {
            sizes.pop();
        }
        // Unreachable sizes are dropped HERE rather than earlier, so the rule
        // above still sees the whole list and no real literal changes shape.
        // `sizes` runs right-to-left, so what survives is exactly what a
        // renderer reaches first. `shrink_to_fit` so the style that gets cloned
        // into every amount does not carry the original capacity with it.
        sizes.truncate(MAX_DIGIT_GROUPS);
        sizes.shrink_to_fit();
        Arc::new(DigitGroups { mark, sizes })
    });

    (decimal_mark, digit_groups, precision)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `normalize_date` spells every date exactly as
    /// `format!("{year:04}-{month:02}-{day:02}")` did: padded short years,
    /// five-digit and negative years, yearless dates, every separator.
    #[test]
    fn normalize_date_spells_dates_like_format() {
        let ok = |token: &str, default_year: Option<i32>| {
            normalize_date(token, default_year).expect("a valid date")
        };
        assert_eq!(ok("2026-12-09", None), "2026-12-09");
        assert_eq!(ok("2026/1/2", None), "2026-01-02");
        assert_eq!(ok("2026.10.31", None), "2026-10-31");
        assert_eq!(ok("0-1-1", None), "0000-01-01");
        assert_eq!(ok("7-1-1", None), "0007-01-01");
        assert_eq!(ok("999-12-31", None), "0999-12-31");
        assert_eq!(ok("9999-12-31", None), "9999-12-31");
        assert_eq!(ok("10000-1-1", None), "10000-01-01");
        assert_eq!(ok("+2026-1-1", None), "2026-01-01");
        assert_eq!(ok("2/29", Some(2024)), "2024-02-29");
        assert_eq!(ok("12-1", Some(5)), "0005-12-01");
        for (year, month, day) in [(-1, 1, 1), (-12345, 6, 7), (0, 12, 31), (123, 4, 5)] {
            assert_eq!(
                iso_date(year, month, day),
                format!("{year:04}-{month:02}-{day:02}")
            );
        }
        assert_eq!(iso_date(-5, 3, 4), "-005-03-04");
        for bad in [
            "2026-12",
            "2026-1-2-3",
            "2026",
            "2023-02-29",
            "2026-13-01",
            "x-1-1",
        ] {
            assert!(normalize_date(bad, None).is_err(), "{bad} must be refused");
        }
        assert!(normalize_date("1-2", None).is_err());
    }

    /// hledger's separators for an `include` glob: `/` always, `\` only on
    /// Windows, and never an escape.
    #[test]
    fn glob_segments_split_where_hledger_does() {
        assert_eq!(glob_segments_of("a/b/*.j", false), ["a", "b", "*.j"]);
        assert_eq!(glob_segments_of("a\\*.j", false), ["a\\*.j"]);
        assert_eq!(glob_segments_of("a\\*.j", true), ["a", "*.j"]);
        assert_eq!(
            glob_segments_of("time\\**/x\\*.timedot", true),
            ["time", "**", "x", "*.timedot"]
        );
        assert_eq!(glob_segments_of("//a//", true), ["a"]);
    }

    /// The `account` directive's name/comment boundary, pinned against the
    /// hledger 1.52 binary rather than the manual. Every expectation below was
    /// read off `hledger -f … accounts --declared` and a `bal type:A` query.
    ///
    /// This diverged silently once already: our parser split at the first `;`,
    /// so `account a:b ; type: A` declared the account `a:b` with a type while
    /// hledger declared one literally named `a:b ; type: A` with none. The
    /// journal parsed on both sides and the reports disagreed.
    mod account_directive_names {
        use super::*;

        fn parsed(line: &str) -> (String, Vec<(String, String)>) {
            let decl =
                parse_account_directive(line, 1, Path::new("t.journal")).expect("directive parses");
            (decl.name.0, decl.tags)
        }

        #[test]
        fn two_spaces_separate_the_name_from_its_comment() {
            let (name, tags) = parsed("account two:space  ; type: A");
            assert_eq!(name, "two:space");
            assert_eq!(tags, vec![("type".to_string(), "A".to_string())]);
        }

        /// ONE space does not. hledger takes the whole rest of the line as the
        /// account name, tag and all.
        #[test]
        fn one_space_leaves_the_comment_inside_the_name() {
            let (name, tags) = parsed("account one:space ; type: A");
            assert_eq!(name, "one:space ; type: A");
            assert!(tags.is_empty(), "no comment was parsed, so no tags");
        }

        #[test]
        fn no_space_at_all_leaves_the_comment_inside_the_name() {
            let (name, tags) = parsed("account no:space; type: A");
            assert_eq!(name, "no:space; type: A");
            assert!(tags.is_empty());
        }

        /// Single spaces are legal INSIDE an account name, which is the whole
        /// reason a single space cannot end one.
        #[test]
        fn a_name_may_contain_single_spaces() {
            let (name, tags) = parsed("account trailing:words is here  ; type: A");
            assert_eq!(name, "trailing:words is here");
            assert_eq!(tags, vec![("type".to_string(), "A".to_string())]);
        }

        /// A lone tab reads as a single space — part of the name, and printed
        /// back as a space — while a space-then-tab is two whitespace and does
        /// separate.
        #[test]
        fn a_lone_tab_is_part_of_the_name_but_a_pair_is_a_separator() {
            let (name, tags) = parsed("account tab:name\t; type: A");
            assert_eq!(name, "tab:name ; type: A");
            assert!(tags.is_empty());

            let (name, tags) = parsed("account tabsp:name \t; type: A");
            assert_eq!(name, "tabsp:name");
            assert_eq!(tags, vec![("type".to_string(), "A".to_string())]);
        }

        #[test]
        fn a_bare_name_needs_no_comment() {
            let (name, tags) = parsed("account plain:name");
            assert_eq!(name, "plain:name");
            assert!(tags.is_empty());
        }

        /// hledger: "expecting ';', end of input, or newline". Anything else
        /// after the separator is a hard error, not silently-kept text.
        #[test]
        fn text_after_the_separator_that_is_not_a_comment_is_refused() {
            assert!(
                parse_account_directive(
                    "account two:words  trailing junk",
                    1,
                    Path::new("t.journal")
                )
                .is_err()
            );
        }

        /// A name-less directive whose body is only a comment is NOT an error:
        /// with no two-whitespace run there is nothing to separate, so hledger
        /// declares an account literally named `; type: A`. Checked against the
        /// binary, which prints exactly that and exits 0 — following it here
        /// costs nothing and diverging would be one more silent disagreement.
        #[test]
        fn a_body_that_is_only_a_comment_becomes_the_name() {
            let (name, tags) = parsed("account   ; type: A");
            assert_eq!(name, "; type: A");
            assert!(tags.is_empty());
        }

        /// A bare `account` with no body IS an error, as it is in hledger.
        #[test]
        fn a_bare_directive_is_refused() {
            assert!(parse_account_directive("account", 1, Path::new("t.journal")).is_err());
            assert!(parse_account_directive("account   ", 1, Path::new("t.journal")).is_err());
        }
    }

    fn eur_styles() -> Styles {
        let (commodity, style, _tags) =
            parse_commodity_directive("commodity 1.000,00 EUR").unwrap();
        let mut styles = HashMap::new();
        styles.insert(commodity, style.unwrap());
        styles
    }

    /// Build an [`AmountCtx`] over `styles` with no `decimal-mark` default.
    fn ctx(styles: &Styles) -> AmountCtx<'_> {
        AmountCtx {
            styles,
            default_mark: None,
            default_commodity: None,
            inherited: Box::leak(Box::default()),
            default_year: None,
            notes: Box::leak(Box::default()),
        }
    }

    #[test]
    fn commodity_directive_dollar_style() {
        let (commodity, style, _tags) = parse_commodity_directive("commodity $1,000.00").unwrap();
        let style = style.unwrap();
        assert_eq!(commodity, Commodity("$".to_string()));
        assert_eq!(style.side, CommoditySide::Left);
        assert!(!style.spaced);
        assert_eq!(style.decimal_mark, Some('.'));
        assert_eq!(
            style.digit_groups,
            Some(Arc::new(DigitGroups {
                mark: ',',
                sizes: vec![3]
            }))
        );
        assert_eq!(style.precision, 2);
    }

    /// `commodity 1,000.00` has no symbol: it styles the empty commodity that
    /// bare-number amounts are in, as hledger reads it — not a commodity named
    /// `1,000.00`.
    #[test]
    fn a_bare_number_commodity_directive_styles_the_empty_commodity() {
        let (commodity, style, _tags) = parse_commodity_directive("commodity 1,000.00").unwrap();
        assert_eq!(commodity, Commodity(String::new()));
        let style = style.expect("a bare number is a full style spec");
        assert_eq!(style.side, CommoditySide::Left);
        assert!(!style.spaced);
        assert_eq!(style.precision, 2);
        assert_eq!(style.digit_groups.as_deref().map(|g| g.mark), Some(','));

        let journal = parse_journal(
            "commodity 1.000,000\n\n2026-01-01 a\n    x  1234,5\n    y\n",
            "t.journal",
        )
        .unwrap();
        assert_eq!(
            journal.commodity_styles,
            vec![(Commodity(String::new()), {
                let (_, style, _) = parse_commodity_directive("commodity 1.000,000").unwrap();
                style.unwrap()
            })]
        );
        // The declared `,` decimal mark governs the bare amounts, as in hledger
        // (`1.234,500`): `1234,5` is one thousand two hundred, not 12345.
        let amount = &journal.transactions[0].postings[0].amounts[0];
        assert_eq!(amount.commodity, Commodity(String::new()));
        assert_eq!(amount.quantity, Dec::new(12345, 1));
        // A symbol alone is still a symbol-only declaration.
        let (commodity, style, _) = parse_commodity_directive("commodity AAPL").unwrap();
        assert_eq!((commodity.0.as_str(), style), ("AAPL", None));
    }

    /// A quoted symbol is a symbol, on either side or alone, and keeps the
    /// directive's tags (`"PEPE24478"`'s `yahoo:` tag was lost).
    #[test]
    fn commodity_directive_quoted_symbol() {
        let (commodity, style, tags) =
            parse_commodity_directive(r#"commodity 1. "PEPE24478"  ; yahoo: PEPE24478-USD"#)
                .unwrap();
        assert_eq!(commodity, Commodity("PEPE24478".to_string()));
        let style = style.expect("a style");
        assert_eq!(style.side, CommoditySide::Right);
        assert!(style.spaced);
        assert_eq!(
            tags,
            vec![("yahoo".to_string(), "PEPE24478-USD".to_string())]
        );

        let (left, style, _) = parse_commodity_directive(r#"commodity "AB 1"1.00"#).unwrap();
        assert_eq!(left, Commodity("AB 1".to_string()));
        let style = style.expect("a style");
        assert_eq!(
            (style.side, style.spaced, style.precision),
            (CommoditySide::Left, false, 2)
        );

        let (alone, style, _) = parse_commodity_directive(r#"commodity "UNI7083""#).unwrap();
        assert_eq!(alone, Commodity("UNI7083".to_string()));
        assert!(style.is_none());
    }

    #[test]
    fn commodity_directive_eur_comma_style() {
        let (commodity, style, _tags) =
            parse_commodity_directive("commodity 1.000,00 EUR").unwrap();
        let style = style.unwrap();
        assert_eq!(commodity, Commodity("EUR".to_string()));
        assert_eq!(style.side, CommoditySide::Right);
        assert!(style.spaced);
        assert_eq!(style.decimal_mark, Some(','));
        assert_eq!(
            style.digit_groups,
            Some(Arc::new(DigitGroups {
                mark: '.',
                sizes: vec![3]
            }))
        );
        assert_eq!(style.precision, 2);
    }

    #[test]
    fn eur_amount_uses_declared_decimal_mark() {
        let styles = eur_styles();
        let amount = parse_amount("645,00 EUR", ctx(&styles)).unwrap();
        assert_eq!(amount.quantity, Dec::new(64500, 2));
        assert_eq!(amount.style.decimal_mark, Some(','));
        assert_eq!(amount.style.precision, 2);
    }

    /// Pins the `Arc<DigitGroups>` fix at `model.rs`: every amount of a
    /// commodity with a declared style shares ONE allocation rather than each
    /// cloning its own `Vec`. Value equality alone (`assert_eq!`) would not
    /// catch a regression back to a per-amount clone — this checks identity.
    #[test]
    fn amounts_of_a_declared_commodity_share_the_digit_groups_allocation() {
        let styles = eur_styles();
        let first = parse_amount("645,00 EUR", ctx(&styles)).unwrap();
        let second = parse_amount("1.234,50 EUR", ctx(&styles)).unwrap();
        let (Some(a), Some(b)) = (&first.style.digit_groups, &second.style.digit_groups) else {
            panic!("EUR is declared with digit groups");
        };
        assert!(Arc::ptr_eq(a, b));
    }

    #[test]
    fn tags_take_last_token_before_colon() {
        assert_eq!(
            parse_tags("problem record: uncategorized"),
            vec![("record".to_string(), "uncategorized".to_string())]
        );
        assert_eq!(
            parse_tags("name: Apple Inc."),
            vec![("name".to_string(), "Apple Inc.".to_string())]
        );
    }

    /// Checked against hledger 2.0.99 and 1.52.4: the name touches its colon.
    #[test]
    fn a_colon_after_a_space_makes_no_tag() {
        assert_eq!(parse_tags("8841 : HARBOR, ref :9, ::x"), []);
        assert_eq!(
            parse_tags("a : b:c"),
            vec![("b".to_string(), "c".to_string())]
        );
    }

    #[test]
    fn a_bracket_is_a_date_only_with_a_separator() {
        let dates = |comment| posting_dates(comment, &[], Some(2026));
        assert_eq!(dates("item [2], [=], []").expect("prose"), (None, None));
        assert_eq!(
            dates("[1/7]").expect("a date").0.as_deref(),
            Some("2026-01-07")
        );
        assert!(dates("[2/30]").is_err());
    }

    /// hledger reads `*(x) y` as the description `(x) y`.
    #[test]
    fn a_code_after_a_mark_needs_a_space() {
        let read = |text| {
            let (status, code, description) = split_status_code(text);
            (status, code, description.to_string())
        };
        assert_eq!(
            read("*(x) y"),
            (Status::Cleared, String::new(), "(x) y".to_string())
        );
        assert_eq!(
            read("! (x) y"),
            (Status::Pending, "x".to_string(), "y".to_string())
        );
        assert_eq!(
            read("* () (x) y"),
            (Status::Cleared, String::new(), "(x) y".to_string())
        );
    }

    #[test]
    fn account_and_amount_split_on_two_spaces() {
        let (account, amount) = split_account_amount("expenses:housing:rent      $1,800.00");
        assert_eq!(account, "expenses:housing:rent");
        assert_eq!(amount.trim(), "$1,800.00");

        let (account, amount) = split_account_amount("assets:bank:checking");
        assert_eq!(account, "assets:bank:checking");
        assert_eq!(amount, "");
    }

    #[test]
    fn header_parses_code_and_status() {
        let header =
            parse_header("2025-11-01 * (2101) Oakview Properties | rent (paid by check)").unwrap();
        assert_eq!(header.status, Status::Cleared);
        assert_eq!(header.code, "2101");
        assert_eq!(
            header.description,
            "Oakview Properties | rent (paid by check)"
        );
    }

    #[test]
    fn header_empty_description() {
        let header = parse_header("2026-06-28").unwrap();
        assert_eq!(header.status, Status::Unmarked);
        assert_eq!(header.code, "");
        assert_eq!(header.description, "");
    }

    #[test]
    fn header_pending_with_tag_comment() {
        let header =
            parse_header("2026-07-02 ! Delta Airlines | flight to Denver  ; trip: denver").unwrap();
        assert_eq!(header.status, Status::Pending);
        assert_eq!(header.description, "Delta Airlines | flight to Denver");
        assert_eq!(header.comment, "trip: denver\n");
        assert_eq!(
            header.tags,
            vec![("trip".to_string(), "denver".to_string())]
        );
    }

    /// hledger refuses a commodity format with no decimal mark, read under
    /// the `decimal-mark` in force; Ledgeline reads on and flags the line.
    #[test]
    fn a_commodity_format_without_a_decimal_mark_is_flagged() {
        let flagged = |text: &str| -> Vec<u32> {
            parse_journal(text, "marks.journal")
                .expect("parses")
                .findings
                .iter()
                .filter(|finding| finding.message == NO_DECIMAL_MARK)
                .map(|finding| finding.line)
                .collect()
        };
        assert_eq!(flagged("commodity $1000\nD 1000 EUR\n"), [1, 2]);
        assert_eq!(flagged("commodity $\n  format $1000\n"), [2]);
        assert_eq!(
            flagged("decimal-mark ,\ncommodity $1000.00\ncommodity 1.000,00 EUR\n"),
            [2]
        );
        let accepted = "commodity $1,000\ncommodity 1.000 EUR\ncommodity GBP\ncommodity \"\"\n\
                        commodity 1000. CHF\n";
        assert_eq!(flagged(accepted), Vec::<u32>::new());
        let declared = parse_journal(
            &format!("{accepted}D $1,000.00\ncommodity EUR\n"),
            "marks.journal",
        )
        .expect("parses")
        .declared_commodities;
        let names: Vec<&str> = declared.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(
            names,
            ["$", "EUR", "GBP", "", "CHF"],
            "each once, in order; D declares nothing of its own"
        );
    }

    #[test]
    fn decimal_mark_directive_sets_default_for_undeclared_commodity() {
        // With `decimal-mark ,`, an undeclared commodity's `1.234,50` parses as
        // 1234.50 (dot = group, comma = decimal), and the elided leg balances.
        let text = concat!(
            "decimal-mark ,\n",
            "\n",
            "2024-01-01 test\n",
            "    expenses:foo   1.234,50 CHF\n",
            "    assets:bank\n",
        );
        let journal = parse_journal(text, "test.journal").unwrap();
        assert_eq!(journal.transactions.len(), 1);
        let postings = &journal.transactions[0].postings;
        let amount = &postings[0].amounts[0];
        assert_eq!(amount.commodity, Commodity("CHF".to_string()));
        assert_eq!(amount.quantity, Dec::new(123450, 2));
        assert_eq!(amount.style.decimal_mark, Some(','));
        assert_eq!(
            amount.style.digit_groups,
            Some(Arc::new(DigitGroups {
                mark: '.',
                sizes: vec![3]
            }))
        );
        let counter = &postings[1].amounts[0];
        assert_eq!(counter.quantity, Dec::new(-123450, 2));
    }

    #[test]
    fn an_auto_rule_with_no_space_after_the_equals_sign_does_not_refuse_the_journal() {
        // hledger 1.52 reads `=revenue:other` exactly as `= revenue:other`.
        // Before 2026-10-28 it fell through to "unsupported directive" and
        // refused the whole file.
        let text = concat!(
            "=revenue:other\n",
            "    (liabilities:tax)  *0.05\n",
            "\n",
            "2026-01-01 real\n",
            "    revenue:other  $-100\n",
            "    assets:checking\n",
        );
        let journal = parse_journal(text, "t.journal").expect("the journal opens");
        assert_eq!(journal.transactions.len(), 1);
        assert_eq!(journal.transactions[0].postings.len(), 2);
    }

    #[test]
    fn periodic_rule_parsed_but_excluded_from_transactions() {
        // A `~` rule is parsed into `periodic_transactions` (balanced like a real
        // transaction, so the elided `assets:bank` leg is inferred), yet it is
        // kept out of `transactions`. An `=` auto-posting block stays skipped.
        let text = concat!(
            "~ monthly  household budget\n",
            "    expenses:rent    $1000\n",
            "    assets:bank\n",
            "\n",
            "= expenses:food\n",
            "    (budget:food)  *0.1\n",
            "\n",
            "2024-01-01 real\n",
            "    expenses:x   $2.00\n",
            "    assets:bank\n",
        );
        let journal = parse_journal(text, "t.journal").unwrap();

        // The regular transaction, and only it, lands in `transactions`.
        assert_eq!(journal.transactions.len(), 1);
        assert_eq!(journal.transactions[0].description, "real");
        assert_eq!(journal.transactions[0].index, Tindex(1));

        // The periodic rule is captured separately, with its balancing leg.
        assert_eq!(journal.periodic_transactions.len(), 1);
        let periodic = &journal.periodic_transactions[0];
        assert_eq!(periodic.period.interval(), Some(PeriodExpr::Monthly));
        assert_eq!(periodic.period.raw, "monthly");
        assert_eq!(periodic.description, "household budget");
        assert_eq!(periodic.postings.len(), 2);
        assert_eq!(
            periodic.postings[0].account,
            AccountName("expenses:rent".into())
        );
        assert_eq!(periodic.postings[0].amounts[0].quantity, Dec::new(1000, 0));
        assert_eq!(
            periodic.postings[1].account,
            AccountName("assets:bank".into())
        );
        assert_eq!(periodic.postings[1].amounts[0].quantity, Dec::new(-1000, 0));
    }

    /// A rule records WHERE it is, on the same end-exclusive convention a
    /// transaction's span uses. Without this the budget editor can report a goal
    /// but never rewrite one, so the numbers are pinned rather than assumed.
    #[test]
    fn periodic_rule_records_its_span_and_file() {
        let text = concat!(
            "; a header comment\n",
            "\n",
            "~ monthly  household budget\n",      // line 3
            "    (expenses:rent)  $1000\n",       // line 4
            "    ; a trailing posting comment\n", // line 5, consumed by the rule
            "\n",
            "~ yearly  annual\n",          // line 7
            "    (expenses:tax)   $500\n", // line 8
        );
        let journal = parse_journal(text, "t.journal").unwrap();
        let rules = &journal.periodic_transactions;
        assert_eq!(rules.len(), 2);

        // Start is the `~` line; end is the line AFTER the last one consumed —
        // the indented comment counts as consumed, exactly as it does for a
        // transaction.
        assert_eq!(rules[0].source_span.0, SourcePos { line: 3, column: 1 });
        assert_eq!(rules[0].source_span.1, SourcePos { line: 6, column: 1 });
        assert_eq!(rules[1].source_span.0, SourcePos { line: 7, column: 1 });
        assert_eq!(rules[1].source_span.1, SourcePos { line: 9, column: 1 });

        // The file is the resolved path the parse read, the same one
        // `Transaction::source_file` and `Journal::source_files` record.
        assert_eq!(rules[0].source_file, resolve_source_file("t.journal"));
        assert_eq!(rules[1].source_file, rules[0].source_file);
        assert!(journal.source_files.contains(&rules[0].source_file));
    }

    /// The one rule of this fixture family: whatever the header says, the
    /// journal opens. Returns the single rule's spec.
    fn period_spec(expr: &str) -> PeriodSpec {
        let src = format!("~ {expr}\n    (a)  $1\n");
        let journal = parse_journal(&src, "t.journal")
            .unwrap_or_else(|e| panic!("`~ {expr}` must not fail the journal: {e}"));
        journal.periodic_transactions[0].period.clone()
    }

    /// Every accepted period form,
    /// each verified against `hledger 1.52` before it was written down here.
    #[test]
    fn periodic_rule_accepts_every_form_hledger_accepts() {
        let every = |unit, multiplier| PeriodKind::Every { unit, multiplier };

        for (expr, kind, start, end) in [
            ("daily", every(PeriodExpr::Daily, 1), None, None),
            ("weekly", every(PeriodExpr::Weekly, 1), None, None),
            ("monthly", every(PeriodExpr::Monthly, 1), None, None),
            ("quarterly", every(PeriodExpr::Quarterly, 1), None, None),
            ("yearly", every(PeriodExpr::Yearly, 1), None, None),
            // `every UNIT` is a synonym for the bare word.
            ("every month", every(PeriodExpr::Monthly, 1), None, None),
            ("every day", every(PeriodExpr::Daily, 1), None, None),
            // Multipliers, and the two words that are one.
            ("every 2 weeks", every(PeriodExpr::Weekly, 2), None, None),
            ("biweekly", every(PeriodExpr::Weekly, 2), None, None),
            ("fortnightly", every(PeriodExpr::Weekly, 2), None, None),
            ("bimonthly", every(PeriodExpr::Monthly, 2), None, None),
            // Anchored forms.
            (
                "every 15th day of month",
                PeriodKind::Anchored {
                    unit: PeriodExpr::Monthly,
                    anchor: Anchor::DayOfMonth(15),
                },
                None,
                None,
            ),
            (
                "every 3rd tuesday of month",
                PeriodKind::Anchored {
                    unit: PeriodExpr::Monthly,
                    anchor: Anchor::NthWeekday { nth: 3, weekday: 2 },
                },
                None,
                None,
            ),
            (
                "every tuesday",
                PeriodKind::Anchored {
                    unit: PeriodExpr::Weekly,
                    anchor: Anchor::Weekday(2),
                },
                None,
                None,
            ),
            (
                "every 2nd day of week",
                PeriodKind::Anchored {
                    unit: PeriodExpr::Weekly,
                    anchor: Anchor::Weekday(2),
                },
                None,
                None,
            ),
            (
                "every 12/25",
                PeriodKind::Annual { month: 12, day: 25 },
                None,
                None,
            ),
            // Bounds. A partial date is the first of its unit, and `to` is the
            // EXCLUSIVE end hledger writes.
            (
                "quarterly from 2027",
                every(PeriodExpr::Quarterly, 1),
                Some("2027-01-01"),
                None,
            ),
            (
                "every 2 months from 2027-01",
                every(PeriodExpr::Monthly, 2),
                Some("2027-01-01"),
                None,
            ),
            (
                "monthly from 2026 to 2028",
                every(PeriodExpr::Monthly, 1),
                Some("2026-01-01"),
                Some("2028-01-01"),
            ),
            // Single occurrences.
            ("2027-03-01", PeriodKind::Once, Some("2027-03-01"), None),
            ("2027-03", PeriodKind::Once, Some("2027-03-01"), None),
            (
                "from 2027-03-01 to 2027-04-01",
                PeriodKind::Once,
                Some("2027-03-01"),
                Some("2027-04-01"),
            ),
        ] {
            let spec = period_spec(expr);
            assert_eq!(spec.kind, kind, "kind of `{expr}`");
            assert_eq!(spec.start.as_deref(), start, "start of `{expr}`");
            assert_eq!(spec.end.as_deref(), end, "end of `{expr}`");
            // `raw` is the bytes between `~` and the double space, verbatim.
            assert_eq!(spec.raw, expr, "raw of `{expr}`");
        }
    }

    /// Every later period form, each verified against `hledger 1.52 print
    /// --forecast` on 2026-10-27 before it was written down here. The first
    /// three are the lines that reported "not a recurrence this engine can
    /// enumerate".
    #[test]
    fn periodic_rule_accepts_the_forms_plan_30_added() {
        let annual = |month, day| PeriodKind::Annual { month, day };
        let monthly = |anchor| PeriodKind::Anchored {
            unit: PeriodExpr::Monthly,
            anchor,
        };
        let weekly = |anchor| PeriodKind::Anchored {
            unit: PeriodExpr::Weekly,
            anchor,
        };
        let every = |unit, multiplier| PeriodKind::Every { unit, multiplier };
        let month = every(PeriodExpr::Monthly, 1);
        let mon_wed_fri = Anchor::Weekdays(0b001_0101);

        for (expr, kind, start, end) in [
            (
                "every 1st Apr from 2027",
                annual(4, 1),
                Some("2027-01-01"),
                None,
            ),
            (
                "every 15th Nov from 2026 to 2026-12-31",
                annual(11, 15),
                Some("2026-01-01"),
                Some("2026-12-31"),
            ),
            (
                "every 1st July from 2027",
                annual(7, 1),
                Some("2027-01-01"),
                None,
            ),
            // Month name first, `of year`, full and short names, a
            // zero-padded ordinal, and a day past the month's end.
            ("every Nov 15th", annual(11, 15), None, None),
            ("every 15th Nov of year", annual(11, 15), None, None),
            ("every Nov 15th of year", annual(11, 15), None, None),
            ("every 11/15 of year", annual(11, 15), None, None),
            ("every 01st april", annual(4, 1), None, None),
            ("every 30th feb", annual(2, 30), None, None),
            ("every 2/29", annual(2, 29), None, None),
            // `of month` is optional.
            ("every 2nd day", monthly(Anchor::DayOfMonth(2)), None, None),
            (
                "every 15th day from 2027-03",
                monthly(Anchor::DayOfMonth(15)),
                Some("2027-03-01"),
                None,
            ),
            (
                "every 3rd mon",
                monthly(Anchor::NthWeekday { nth: 3, weekday: 1 }),
                None,
                None,
            ),
            (
                "every 2nd Monday",
                monthly(Anchor::NthWeekday { nth: 2, weekday: 1 }),
                None,
                None,
            ),
            // Several weekdays a week.
            (
                "every weekday",
                weekly(Anchor::Weekdays(0b001_1111)),
                None,
                None,
            ),
            (
                "every weekendday",
                weekly(Anchor::Weekdays(0b110_0000)),
                None,
                None,
            ),
            ("every mon,wed,fri", weekly(mon_wed_fri), None, None),
            ("every fri,mon,wed", weekly(mon_wed_fri), None, None),
            (
                "every mon,wed,fri to 2027-01-20",
                weekly(mon_wed_fri),
                None,
                Some("2027-01-20"),
            ),
            // `in`, `since`, `until`, `..`, `-`, and a lone date naming a span.
            (
                "monthly in 2027",
                month,
                Some("2027-01-01"),
                Some("2028-01-01"),
            ),
            (
                "monthly 2027",
                month,
                Some("2027-01-01"),
                Some("2028-01-01"),
            ),
            (
                "monthly 2027-03",
                month,
                Some("2027-03-01"),
                Some("2027-04-01"),
            ),
            (
                "monthly 20270301",
                month,
                Some("2027-03-01"),
                Some("2027-03-02"),
            ),
            ("monthly from 202703", month, Some("2027-03-01"), None),
            (
                "monthly in 2027q2",
                month,
                Some("2027-04-01"),
                Some("2027-07-01"),
            ),
            ("monthly from 2027q2", month, Some("2027-04-01"), None),
            (
                "monthly from 2027 to 2027q3",
                month,
                Some("2027-01-01"),
                Some("2027-07-01"),
            ),
            ("monthly since 2027-03", month, Some("2027-03-01"), None),
            ("monthly until 2027-04", month, None, Some("2027-04-01")),
            (
                "monthly since 2027-03 to 2027-06",
                month,
                Some("2027-03-01"),
                Some("2027-06-01"),
            ),
            (
                "monthly since 2027-03..2027-06",
                month,
                Some("2027-03-01"),
                Some("2027-06-01"),
            ),
            (
                "monthly 2027-03 to 2027-06",
                month,
                Some("2027-03-01"),
                Some("2027-06-01"),
            ),
            ("monthly .. 2027-06", month, None, Some("2027-06-01")),
            ("monthly - 2027-06", month, None, Some("2027-06-01")),
            (
                "monthly 2027-01..2027-04",
                month,
                Some("2027-01-01"),
                Some("2027-04-01"),
            ),
            (
                "monthly from 2027-01 .. 2027-04",
                month,
                Some("2027-01-01"),
                Some("2027-04-01"),
            ),
            (
                "monthly from 2027-01 - 2027-04",
                month,
                Some("2027-01-01"),
                Some("2027-04-01"),
            ),
            (
                "monthly from 2027-01-2027-04",
                month,
                Some("2027-01-01"),
                Some("2027-04-01"),
            ),
            (
                "monthly 2027-02-15..2027-05",
                month,
                Some("2027-02-15"),
                Some("2027-05-01"),
            ),
            (
                "every 2 weeks in 2027-03",
                every(PeriodExpr::Weekly, 2),
                Some("2027-03-01"),
                Some("2027-04-01"),
            ),
            (
                "every 1st apr in 2027",
                annual(4, 1),
                Some("2027-01-01"),
                Some("2028-01-01"),
            ),
            // A multiplier that looks like a year is still a multiplier.
            (
                "every 1000 days",
                every(PeriodExpr::Daily, 1000),
                None,
                None,
            ),
            // One-offs: a quarter, a range, `in`.
            ("2027q2", PeriodKind::Once, Some("2027-04-01"), None),
            ("2027Q3", PeriodKind::Once, Some("2027-07-01"), None),
            ("in 2027-03", PeriodKind::Once, Some("2027-03-01"), None),
            (
                "2027-03..2027-06",
                PeriodKind::Once,
                Some("2027-03-01"),
                Some("2027-06-01"),
            ),
            (
                "2027-03 to 2027-06",
                PeriodKind::Once,
                Some("2027-03-01"),
                Some("2027-06-01"),
            ),
        ] {
            let spec = period_spec(expr);
            assert_eq!(spec.kind, kind, "kind of `{expr}`");
            assert_eq!(spec.start.as_deref(), start, "start of `{expr}`");
            assert_eq!(spec.end.as_deref(), end, "end of `{expr}`");
            assert_eq!(spec.raw, expr, "raw of `{expr}`");
        }
    }

    /// The interval words are cut where the PARSER cut them, whatever the
    /// bounds clause looks like — which is what lets the projections table
    /// rewrite a bound without eating part of the interval.
    #[test]
    fn interval_words_stop_where_the_bounds_start() {
        for (expr, words) in [
            ("every 1st Apr from 2027", Some("every 1st Apr")),
            ("every 1st apr in 2027", Some("every 1st apr")),
            (
                "every 15th Nov of year to 2028",
                Some("every 15th Nov of year"),
            ),
            ("every 2 weeks 2027-01..2027-04", Some("every 2 weeks")),
            ("every 3rd mon since 2027-02", Some("every 3rd mon")),
            ("every mon,wed,fri until 2027-06", Some("every mon,wed,fri")),
            ("every 1000 days", Some("every 1000 days")),
            ("2027q2", None),
        ] {
            assert_eq!(
                period_spec(expr).interval_words().as_deref(),
                words,
                "words of `{expr}`"
            );
        }
    }

    /// Only a BARE fixed interval answers `interval()`. The single word it
    /// returns cannot express a multiplier, an anchor or a bound, so a caller
    /// that wrote it back would drop the rest of the rule.
    #[test]
    fn only_a_bare_fixed_interval_is_simple() {
        for expr in ["daily", "weekly", "monthly", "quarterly", "yearly"] {
            let spec = period_spec(expr);
            assert!(spec.interval().is_some(), "`{expr}` is a bare interval");
            assert!(spec.is_simple(), "`{expr}` is editable");
        }
        for expr in [
            "every 2 weeks",
            "biweekly",
            "every 15th day of month",
            "every tuesday",
            "every 12/25",
            "monthly from 2027",
            "monthly to 2027",
            "2027-03-01",
        ] {
            let spec = period_spec(expr);
            assert_eq!(spec.interval(), None, "`{expr}` is not a bare interval");
            assert!(!spec.is_simple(), "`{expr}` is not editable");
        }
    }

    /// The scenario editor's reading of a header: the interval regardless of
    /// bounds, and the words its bounds can be rewritten around. Each header is
    /// written with AND without a two-space description, because the
    /// description is cut before the period is parsed and must never leak into
    /// either answer.
    #[test]
    fn bounded_headers_keep_their_interval_and_their_words() {
        /// `(header, bounded_interval, interval_words, start, end)`.
        type Case<'a> = (
            &'a str,
            Option<PeriodExpr>,
            Option<&'a str>,
            Option<&'a str>,
            Option<&'a str>,
        );
        let cases: [Case; 10] = [
            (
                "monthly",
                Some(PeriodExpr::Monthly),
                Some("monthly"),
                None,
                None,
            ),
            (
                "monthly from 2026-11-01",
                Some(PeriodExpr::Monthly),
                Some("monthly"),
                Some("2026-11-01"),
                None,
            ),
            (
                "monthly to 2027-06-01",
                Some(PeriodExpr::Monthly),
                Some("monthly"),
                None,
                Some("2027-06-01"),
            ),
            (
                "yearly from 2026-11-01 to 2030-01-01",
                Some(PeriodExpr::Yearly),
                Some("yearly"),
                Some("2026-11-01"),
                Some("2030-01-01"),
            ),
            (
                "every month from 2026-11",
                Some(PeriodExpr::Monthly),
                Some("every month"),
                Some("2026-11-01"),
                None,
            ),
            // A multiplier is not one of the five words, but its bounds are
            // still the trailing clause.
            (
                "every 3 months from 2026-11-01",
                None,
                Some("every 3 months"),
                Some("2026-11-01"),
                None,
            ),
            (
                "every 15th day of month to 2027-01-01",
                None,
                Some("every 15th day of month"),
                None,
                Some("2027-01-01"),
            ),
            // Case is kept as written.
            ("Every 2 Weeks", None, Some("Every 2 Weeks"), None, None),
            // A one-off's bounds ARE its occurrence; nothing to rewrite around.
            (
                "from 2027-01-01 to 2027-02-01",
                None,
                None,
                Some("2027-01-01"),
                Some("2027-02-01"),
            ),
            // Bounds beside a weekday set are rewritten around its words.
            (
                "every weekday from 2026-11-01",
                None,
                Some("every weekday"),
                Some("2026-11-01"),
                None,
            ),
        ];
        for (expr, interval, words, start, end) in cases {
            for header in [
                expr.to_string(),
                format!("{expr}  unbudgeted — average over 2025-11-01 to 2026-10-22"),
            ] {
                let spec = period_spec(&header);
                assert_eq!(spec.raw, expr, "raw of `{header}`");
                assert_eq!(spec.bounded_interval(), interval, "interval of `{header}`");
                assert_eq!(
                    spec.interval_words().as_deref(),
                    words,
                    "words of `{header}`"
                );
                assert_eq!(spec.start.as_deref(), start, "start of `{header}`");
                assert_eq!(spec.end.as_deref(), end, "end of `{header}`");
            }
        }
    }

    /// Forms hledger ITSELF rejects, a single-space description (which hledger
    /// reads as part of the period expression, and errors on), and relative
    /// dates. All degrade to a locked rule with `raw` intact — **the journal still
    /// opens**, which is the whole point of this change.
    #[test]
    fn a_unit_is_plural_after_a_count_and_singular_without_one() {
        for (unit, expected) in [
            ("day", PeriodExpr::Daily),
            ("week", PeriodExpr::Weekly),
            ("month", PeriodExpr::Monthly),
            ("quarter", PeriodExpr::Quarterly),
            ("year", PeriodExpr::Yearly),
        ] {
            for (expr, multiplier) in [
                (format!("every {unit}"), 1),
                (format!("every 1 {unit}s"), 1),
                (format!("every 2 {unit}s"), 2),
            ] {
                assert_eq!(
                    period_spec(&expr).kind,
                    PeriodKind::Every {
                        unit: expected,
                        multiplier
                    },
                    "{expr}"
                );
            }
        }
    }

    #[test]
    fn hledger_rejects_degrade_rather_than_failing_the_journal() {
        for expr in [
            "every last day of month",
            "every 15th,last day of month",
            "every jan",
            // hledger: "a double space is required between period expression and
            // description/comment". A single space means the rest is part of the
            // expression, which is what makes this unreadable rather than a rule
            // named "budget".
            "monthly budget",
            // Rejected by hledger 1.52 too (verified 2026-10-27): a month-name
            // day needs its ordinal suffix, a quarter has no ordinal form, an
            // interval word takes no multiplier, `MM/DD` must be a real day,
            // two bare dates need a `to` between them, `until` only opens a
            // range with no start, and `in` takes one date, not a range.
            "every nov 15",
            "every 15 nov",
            "every 1 apr",
            "every 2nd quarter",
            "every 2 weekly",
            // Plural after a count, singular without one.
            "every 1 day",
            "every 2 day",
            "every 1 week",
            "every 2 week",
            "every 3 month",
            "every 2 quarter",
            "every 2 year",
            "every 2 week from 2026-01",
            "every days",
            "every weeks",
            "every months",
            "every quarters",
            "every years",
            "every weekly",
            "every 2 day of week",
            "every 15 day of month",
            "every 2 fri of month",
            "every 2/30",
            "every 4/31",
            "every 32nd day",
            "monthly 2027-01 2027-04",
            "monthly since 2027-03 until 2027-06",
            "monthly from 2027-01-15 until 2027-05",
            "monthly 2027-03 until 2027-06",
            "monthly in 2027-03..2027-06",
            "monthly in from 2027-03",
            // Relative dates: hledger reads them against today, and a rule
            // must not change meaning overnight.
            "monthly from jan to apr",
            "monthly in this year",
        ] {
            let spec = period_spec(expr);
            assert_eq!(
                spec.kind,
                PeriodKind::Unsupported,
                "`{expr}` is unsupported"
            );
            assert_eq!(spec.raw, expr, "`{expr}` keeps its raw text");
            assert_eq!(spec.interval(), None);
        }
    }

    /// A rule's header comment and its tags are kept, by the same code that
    /// keeps a posting's — so `growth: 3%/yr` means the same thing in both
    /// places. Before this, the header comment was read and thrown away.
    #[test]
    fn periodic_rule_keeps_its_comment_and_tags() {
        let journal = parse_journal(
            "~ monthly  rent  ; growth: 3%/yr, scenario: base\n    (a)  $1\n",
            "t.journal",
        )
        .unwrap();
        let rule = &journal.periodic_transactions[0];
        assert_eq!(rule.description, "rent");
        assert_eq!(rule.comment, "growth: 3%/yr, scenario: base\n");
        assert_eq!(
            rule.tags,
            vec![
                ("growth".to_string(), "3%/yr".to_string()),
                ("scenario".to_string(), "base".to_string()),
            ]
        );
    }

    /// A comment-only line before the first posting belongs to the RULE; one
    /// after a posting belongs to that posting. Verified against hledger 1.52:
    /// `print --forecast` emits the first above the forecast transaction's
    /// postings and the second below them.
    #[test]
    fn periodic_rule_comment_continuation_splits_at_the_first_posting() {
        let journal = parse_journal(
            "~ monthly  rent  ; own: x\n    ; more: y\n    (a)  $1\n    ; posting: z\n",
            "t.journal",
        )
        .unwrap();
        let rule = &journal.periodic_transactions[0];
        assert_eq!(rule.comment, "own: x\nmore: y\n");
        assert_eq!(
            rule.tags,
            vec![
                ("own".to_string(), "x".to_string()),
                ("more".to_string(), "y".to_string()),
            ]
        );
        assert_eq!(rule.postings[0].comment, "\nposting: z\n");
        assert_eq!(
            rule.postings[0].tags,
            vec![("posting".to_string(), "z".to_string())]
        );
    }

    #[test]
    fn comment_block_is_skipped() {
        let text = concat!(
            "comment\n",
            "this is ignored\n",
            "  2024-01-01 not a real txn\n",
            "end comment\n",
            "\n",
            "2024-01-02 real\n",
            "    expenses:x   $2.00\n",
            "    assets:bank\n",
        );
        let journal = parse_journal(text, "t.journal").unwrap();
        assert_eq!(journal.transactions.len(), 1);
        assert_eq!(journal.transactions[0].description, "real");
    }

    #[test]
    fn include_directive_merges_files_and_continues_tindex() {
        let dir = std::env::temp_dir().join("ledgeline_parse_include_test");
        std::fs::create_dir_all(&dir).unwrap();
        let sub = dir.join("sub.journal");
        let main = dir.join("main.journal");
        std::fs::write(
            &sub,
            "2024-02-01 sub txn\n    expenses:foo   $5.00\n    assets:bank\n",
        )
        .unwrap();
        let main_text = "2024-01-01 main txn\n    expenses:bar   $3.00\n    assets:bank\n\ninclude sub.journal\n";
        std::fs::write(&main, main_text).unwrap();

        let text = std::fs::read_to_string(&main).unwrap();
        let journal = parse_journal(&text, &main.to_string_lossy()).unwrap();
        assert_eq!(journal.transactions.len(), 2);
        assert_eq!(journal.transactions[0].description, "main txn");
        assert_eq!(journal.transactions[1].description, "sub txn");
        assert_eq!(journal.transactions[0].index, Tindex(1));
        assert_eq!(journal.transactions[1].index, Tindex(2));

        // Each transaction records the resolved file it was parsed from: the main
        // txn from the main file, the included txn from the sub file. The sub
        // txn's span is relative to sub.journal (line 1), NOT the main file.
        assert_eq!(
            journal.transactions[0].source_file,
            resolve_source_file(&main)
        );
        assert_eq!(
            journal.transactions[1].source_file,
            resolve_source_file(&sub)
        );
        assert_ne!(
            journal.transactions[0].source_file,
            journal.transactions[1].source_file
        );
        assert_eq!(journal.transactions[1].source_span.0.line, 1);
    }

    #[test]
    fn source_files_records_main_and_directive_only_includes() {
        // `source_files` must cover EVERY file the journal reads — including an
        // `include`d file that contributes only directives (no transactions), which
        // per-transaction `source_file` tracking would miss. The live-reload
        // watcher relies on this to monitor the full dependency set.
        let dir = std::env::temp_dir().join("ledgeline_parse_source_files_test");
        std::fs::create_dir_all(&dir).unwrap();
        let accounts = dir.join("accounts.journal");
        let txns = dir.join("txns.journal");
        let main = dir.join("main.journal");
        // A directive-only include: declares an account, holds no transactions.
        std::fs::write(&accounts, "account assets:bank\n").unwrap();
        std::fs::write(
            &txns,
            "2024-02-01 sub txn\n    expenses:foo   $5.00\n    assets:bank\n",
        )
        .unwrap();
        std::fs::write(&main, "include accounts.journal\ninclude txns.journal\n").unwrap();

        let text = std::fs::read_to_string(&main).unwrap();
        let journal = parse_journal(&text, &main.to_string_lossy()).unwrap();

        // Main file first, then each include in read order, all resolved.
        assert_eq!(
            journal.source_files,
            vec![
                resolve_source_file(&main),
                resolve_source_file(&accounts),
                resolve_source_file(&txns),
            ]
        );
        // The directive-only include is present even though no transaction points
        // at it (only `txns.journal` shows up in transaction `source_file`s).
        assert!(
            journal
                .source_files
                .contains(&resolve_source_file(&accounts)),
            "directive-only include must be tracked for watching"
        );
        assert!(
            !journal
                .transactions
                .iter()
                .any(|t| t.source_file == resolve_source_file(&accounts)),
            "the directive-only include has no transactions"
        );
    }

    #[test]
    fn source_files_dedups_a_repeated_include() {
        // The same file included twice is recorded once (a stable set for watching).
        let dir = std::env::temp_dir().join("ledgeline_parse_source_files_dedup_test");
        std::fs::create_dir_all(&dir).unwrap();
        let sub = dir.join("sub.journal");
        let main = dir.join("main.journal");
        std::fs::write(&sub, "account assets:bank\n").unwrap();
        std::fs::write(&main, "include sub.journal\ninclude sub.journal\n").unwrap();

        let text = std::fs::read_to_string(&main).unwrap();
        let journal = parse_journal(&text, &main.to_string_lossy()).unwrap();
        assert_eq!(
            journal.source_files,
            vec![resolve_source_file(&main), resolve_source_file(&sub)]
        );
    }

    #[test]
    fn overrides_reparse_included_file_from_memory() {
        // `parse_journal_with_overrides` reads any file present in the map from
        // memory (here an EDITED sub file) and everything else from disk.
        let dir = std::env::temp_dir().join("ledgeline_parse_overrides_test");
        std::fs::create_dir_all(&dir).unwrap();
        let sub = dir.join("sub.journal");
        let main = dir.join("main.journal");
        std::fs::write(
            &sub,
            "2024-02-01 sub txn\n    expenses:foo   $5.00\n    assets:bank\n",
        )
        .unwrap();
        std::fs::write(&main, "include sub.journal\n").unwrap();

        // Override the sub file with an edited account name; the main file is read
        // from disk (absent from the map).
        let mut overrides = HashMap::new();
        overrides.insert(
            resolve_source_file(&sub),
            "2024-02-01 sub txn\n    expenses:renamed   $5.00\n    assets:bank\n".to_string(),
        );
        let journal = parse_journal_with_overrides(&main.to_string_lossy(), &overrides).unwrap();
        assert_eq!(journal.transactions.len(), 1);
        assert_eq!(
            journal.transactions[0].postings[0].account,
            AccountName("expenses:renamed".into())
        );
        // The reparsed txn is still attributed to the sub file.
        assert_eq!(
            journal.transactions[0].source_file,
            resolve_source_file(&sub)
        );
    }

    #[test]
    fn unsupported_directive_still_errors_with_location() {
        // `apply account` is hledger 2 input now; an unknown `apply` form is not.
        let err = parse_journal("apply rate assets:foo\n", "t.journal").unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("t.journal:1"), "{msg}");
        assert!(msg.contains("unsupported directive: 'apply rate"), "{msg}");
    }

    #[test]
    fn alias_directives_parse_in_both_forms_and_keep_their_order() {
        // Every split rule here was checked against hledger 1.52, including the
        // two that look wrong: a plain alias splits at the FIRST `=`, and a
        // regex one does not split at an `=` inside its slashes.
        let text = concat!(
            "alias PW Roth IRA - 3077 = assets:morganstanley:pw-roth-ira\n",
            "alias /^CC (.+)$/ = liabilities:\\1\n",
            "alias a = b = c\n",
            "alias /a=b/ = c\n",
            "alias /a\\/b/ = c\n",
            "alias trailing = b ; not a comment\n",
            "\n",
            "2026-01-01 t\n",
            "    a   $1\n",
            "    b\n",
        );
        let journal = parse_journal(text, "t.journal").unwrap();
        let seen: Vec<(&str, &str, bool, u32)> = journal
            .aliases
            .iter()
            .map(|alias| {
                (
                    alias.pattern.as_str(),
                    alias.replacement.as_str(),
                    alias.regex,
                    alias.position.line,
                )
            })
            .collect();
        assert_eq!(
            seen,
            vec![
                (
                    "PW Roth IRA - 3077",
                    "assets:morganstanley:pw-roth-ira",
                    false,
                    1
                ),
                ("^CC (.+)$", "liabilities:\\1", true, 2),
                ("a", "b = c", false, 3),
                ("a=b", "c", true, 4),
                ("a\\/b", "c", true, 5),
                // NOT comment-stripped: hledger declares the account literally
                // named `b ; not a comment`.
                ("trailing", "b ; not a comment", false, 6),
            ]
        );
        assert!(journal.aliases.iter().all(|alias| !alias.ended));
        // Applied, as hledger 2 applies them: `a` reads as
        // `b = c`, the plain alias split at its FIRST `=`.
        assert_eq!(
            journal.transactions[0].postings[0].account,
            AccountName("b = c".into())
        );
    }

    #[test]
    fn end_aliases_closes_the_scope_and_a_later_alias_reopens_it() {
        let text = concat!(
            "alias one = a:one\n",
            "alias two = a:two\n",
            "end aliases ; done\n",
            "alias three = a:three\n",
        );
        let journal = parse_journal(text, "t.journal").unwrap();
        let ended: Vec<bool> = journal.aliases.iter().map(|alias| alias.ended).collect();
        assert_eq!(ended, vec![true, true, false]);
        let in_force: Vec<&str> = journal
            .aliases_in_force()
            .map(|alias| alias.pattern.as_str())
            .collect();
        assert_eq!(in_force, vec!["three"]);
    }

    #[test]
    fn malformed_alias_and_end_forms_are_refused() {
        // hledger errors on each of these, so accepting them would let a journal
        // hledger will not read open here and report numbers hledger never would.
        for (src, needle) in [
            ("alias foo\n", "malformed directive"),
            ("alias /abc = d\n", "malformed directive"),
            ("end alias\n", "unsupported directive: 'end alias'"),
            // hledger 2 needs the kind of block; a bare `end` or `end apply`
            // is refused there too.
            ("end apply\n", "unsupported directive: 'end apply'"),
            ("end\n", "unsupported directive: 'end'"),
        ] {
            let err = parse_journal(src, "t.journal").unwrap_err();
            let msg = err.to_string();
            assert!(msg.contains(needle), "{src:?}: {msg}");
            assert!(msg.contains("t.journal:1"), "{src:?}: {msg}");
        }
    }

    #[test]
    fn alias_scope_flows_into_an_include_and_never_back_out() {
        // All three directions verified against hledger 1.52: an alias reaches a
        // file included after it; an alias declared inside an include does not
        // escape it; and an `end aliases` inside the include kills the parent's
        // alias only for the rest of that file.
        let dir = std::env::temp_dir().join("ledgeline_parse_alias_scope_test");
        std::fs::create_dir_all(&dir).unwrap();
        let sub = dir.join("sub.journal");
        let main = dir.join("main.journal");
        std::fs::write(&sub, "alias inner = a:inner\nend aliases\n").unwrap();
        std::fs::write(
            &main,
            "alias outer = a:outer\ninclude sub.journal\nalias tail = a:tail\n",
        )
        .unwrap();

        let text = std::fs::read_to_string(&main).unwrap();
        let journal = parse_journal(&text, &main.to_string_lossy()).unwrap();
        let seen: Vec<(&str, bool)> = journal
            .aliases
            .iter()
            .map(|alias| (alias.pattern.as_str(), alias.ended))
            .collect();
        assert_eq!(
            seen,
            vec![
                // The include's `end aliases` took `outer` out of scope for the
                // rest of the INCLUDED file, and the parent resumed afterwards —
                // so `outer` is still in force where an import would append.
                ("outer", false),
                ("inner", true),
                ("tail", false),
            ]
        );
        assert_eq!(
            journal.aliases[1].source_file,
            resolve_source_file(&sub),
            "an alias records the file it was declared in"
        );
    }

    #[test]
    fn errors_report_file_line_and_content() {
        // A stray indented line is reported with the file, the line number,
        // and the offending line's text — so the source is unambiguous even
        // across `include`s. (An `account` directive's indented lines are
        // subdirectives, which hledger 2 reads; a `P` directive has none.)
        let err = parse_journal("P 2024-01-01 X $1\n    subdirective here\n", "acct.journal")
            .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("acct.journal:2"), "{msg}");
        assert!(msg.contains("subdirective here"), "{msg}");
    }

    /// hledger reads the `;` lines under a `commodity` directive as its
    /// comment: an `alias:` tag there applies (verified on hledger 2.0.99).
    #[test]
    fn commodity_alias_tags_on_the_lines_below_apply() {
        let journal = parse_journal(
            "commodity 1,000. TOK  ; tokens\n                      ; alias: 1e-3 kTOK\n\n\
             2026-01-01 x\n  (a)  2000 kTOK\n",
            "t.journal",
        )
        .expect("parses");
        assert_eq!(journal.commodity_aliases.len(), 1);
        assert_eq!(journal.commodity_aliases[0].symbol, "kTOK");
        let amount = &journal.transactions[0].postings[0].amounts[0];
        assert_eq!(amount.commodity, Commodity("TOK".to_string()));
        assert_eq!(amount.quantity, Dec::new(2_000_000, 0));
    }

    #[test]
    fn indented_comment_lines_are_skipped() {
        // hledger allows comment lines to be indented (e.g. a note trailing a
        // block of `P` price directives); they must not be treated as a stray
        // indent.
        let text = concat!(
            "P 2026-06-30 AAPL $270.25\n",
            "                    ; Prices fetched from yahoo on 2026-06-30T22:28:02-06:00\n",
            "\n",
            "2026-01-01 t\n",
            "    expenses:x   $1.00\n",
            "    assets:bank\n",
        );
        let journal = parse_journal(text, "prices.journal").unwrap();
        assert_eq!(journal.prices.len(), 1);
        assert_eq!(journal.transactions.len(), 1);
    }

    #[test]
    fn price_directive_optional_time_and_high_precision() {
        // `P DATE TIME COMMODITY PRICE`: the clock time is skipped (only the day
        // is kept), and a many-place price parses exactly into an i128 mantissa.
        let journal = parse_journal(
            "P 2026-06-30 00:00:00 AAPL $289.3599853515625\n",
            "prices.journal",
        )
        .unwrap();
        assert_eq!(journal.prices.len(), 1);
        let price = &journal.prices.to_directives()[0];
        assert_eq!(price.date, "2026-06-30");
        assert_eq!(price.commodity, Commodity("AAPL".to_string()));
        assert_eq!(price.price.commodity, Commodity("$".to_string()));
        // Capped to 10 places, half-to-even — matches hledger (…5625 rounds up).
        assert_eq!(price.price.quantity, Dec::new(2_893_599_853_516, 10));
    }

    #[test]
    fn default_year_and_date_normalization() {
        // `Y` sets the default year; dates normalize to ISO with `/`/`.`
        // separators and unpadded components handled (matches hledger).
        let text = concat!(
            "Y 2026\n",
            "\n",
            "01-15 yearless\n",
            "    a   $1\n",
            "    b\n",
            "\n",
            "2026/2/5 slash unpadded\n",
            "    a   $1\n",
            "    b\n",
            "\n",
            "2024.07.01 dot full\n",
            "    a   $1\n",
            "    b\n",
        );
        let journal = parse_journal(text, "j.journal").unwrap();
        let dates: Vec<&str> = journal
            .transactions
            .iter()
            .map(|t| t.date.as_str())
            .collect();
        assert_eq!(dates, vec!["2026-01-15", "2026-02-05", "2024-07-01"]);
    }

    #[test]
    fn a_periodic_rule_may_have_no_space_after_the_tilde() {
        let text = concat!(
            "~weekly\n",
            "    (expenses:food)   $10\n",
            "\n",
            "2026-01-05 x\n",
            "    a   $1\n",
            "    b\n",
        );
        let journal = parse_journal(text, "j.journal").unwrap();
        assert_eq!(journal.periodic_transactions.len(), 1);
        assert_eq!(journal.transactions.len(), 1);
    }

    #[test]
    fn a_price_directive_may_end_with_a_comment() {
        let text = concat!(
            "D 1000.00 H\n",
            "P 2015/08/15 EEEE  41.66   ; priced in the default commodity\n",
            "P 2015/08/16 EEEE  $42 ; in dollars\n",
        );
        let journal = parse_journal(text, "j.journal").unwrap();
        let targets: Vec<&str> = journal
            .prices
            .iter()
            .map(|p| p.target().0.as_str())
            .collect();
        assert_eq!(targets, vec!["H", "$"]);
    }

    #[test]
    fn a_yearless_secondary_date_takes_the_primary_year() {
        let text = concat!(
            "Y 2010\n",
            "\n",
            "2014/12/31=1/2 x\n",
            "    a   $1\n",
            "    b\n",
        );
        let journal = parse_journal(text, "j.journal").unwrap();
        assert_eq!(journal.transactions[0].date2.as_deref(), Some("2014-01-02"));
        let journal = parse_journal("2014/1/1=1/2 x\n    a   $1\n    b\n", "j.journal").unwrap();
        assert_eq!(journal.transactions[0].date2.as_deref(), Some("2014-01-02"));
    }

    #[test]
    fn yearless_date_without_y_errors_clearly() {
        let err = parse_journal("01-15 x\n    a   $1\n    b\n", "j.journal").unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("j.journal:1"), "{msg}");
        assert!(msg.contains("no year"), "{msg}");
    }

    #[test]
    fn sign_before_left_commodity() {
        // `-$1,658.91` (sign outside a left-side commodity) parses to a negative
        // `$` amount — both this and `$-1,658.91` are valid hledger.
        let styles = HashMap::new();
        let amount = parse_amount("-$1,658.91", ctx(&styles)).unwrap();
        assert_eq!(amount.commodity, Commodity("$".to_string()));
        assert_eq!(amount.quantity, Dec::new(-165_891, 2));
        assert_eq!(amount.style.side, CommoditySide::Left);
        assert!(!amount.style.spaced);

        // The reported real-world line: a `==` assertion whose amount is written
        // sign-before-commodity now parses.
        let journal = parse_journal(
            "2026-01-01 t\n    liabilities:citi   $0  ==  -$1,658.91\n    equity:x   $0\n",
            "t.journal",
        )
        .unwrap();
        let assertion = journal.transactions[0].postings[0]
            .balance_assertion
            .as_ref()
            .unwrap();
        assert!(assertion.total); // `==`
        assert_eq!(assertion.amount.quantity, Dec::new(-165_891, 2));
    }

    proptest::proptest! {
        /// The fast ISO formatter is `format!("{:04}-{:02}-{:02}")` exactly.
        #[test]
        fn iso_ymd_is_the_formatter(year in -20_i32..12_000, month in -2_i32..120, day in -2_i32..120) {
            proptest::prop_assert_eq!(
                iso_ymd((year, month, day)),
                format!("{year:04}-{month:02}-{day:02}")
            );
        }
    }
}
