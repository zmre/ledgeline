//! What an account's name says its type is, in languages other than English.
//!
//! hledger, and so Ledgeline's [account rule](super::account_types), guesses a
//! type from an English top-level name only (`assets`, `expenses`, …). A
//! journal kept in Spanish (`ingresos`, `gastos`) has no type at all until its
//! accounts are declared, and reports leave those accounts out.
//!
//! This module never changes a type. It only names the type a name points to,
//! so the accounts editor and Problems can offer to declare it. A declared
//! `type:` reads the same in Ledgeline, Reporter and hledger, which a wider
//! guess would not.
//!
//! The words are the account names in GnuCash's translated starter charts
//! (`data/accounts/<locale>/acctchrt_*.gnucash-xea`), read with the GnuCash
//! type each chart gives them:
//!
//! - **Top-level words** name the five main types. They are the charts'
//!   top-level accounts, each with its singular or plural, as hledger takes
//!   `asset` and `assets`.
//! - **Cash words** are the charts' bank and cash accounts (current, savings,
//!   wallet, petty cash) and the word for "bank" inside their names. They
//!   count below an asset root only, as hledger's own cash words do: GnuCash
//!   files interest earned on a `Girokonto` under income too.
//! - **Equity words below a liability root.** German charts put
//!   `Eigenkapital` under `Passiva` (SKR04), so a top-level equity word below
//!   a liability root names equity, as it does at the top.
//!
//! A name matches after case, accents and `-`/`_`/space folding, and German
//! `ae`/`oe`/`ue` spell `ä`/`ö`/`ü`. English words are left out: the account
//! rule already reads them.

use std::collections::HashMap;
use std::sync::OnceLock;

use super::account_types::AccountType;
use super::accounts::{RootCategory, categorize};

/// What a name points to: the type, and the account whose name says so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameHint {
    /// The account the word names: the root (`ingresos`), or the subaccount
    /// whose last segment is a cash or equity word (`activo:caja`).
    pub account: String,
    pub account_type: AccountType,
    /// That segment, as the journal writes it.
    pub word: String,
    /// The languages that use the word, English names, in table order
    /// (`["Spanish", "Portuguese"]` for `activos`).
    pub languages: Vec<&'static str>,
}

/// Where a word counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// A top-level name, giving a main type. An equity word also counts
    /// below a liability root.
    Top,
    /// Below an asset root: a bank or cash account.
    Cash,
}

use AccountType::{Asset as A, Equity as E, Expense as X, Liability as L, Revenue as R};
use Place::{Cash, Top};

const CASH: AccountType = AccountType::Cash;

/// `(language, word, type, place)`, by language then type.
const WORDS: &[(&str, &str, AccountType, Place)] = &[
    // es_ES, es_MX, es_AR
    ("Spanish", "activo", A, Top),
    ("Spanish", "activos", A, Top),
    ("Spanish", "pasivo", L, Top),
    ("Spanish", "pasivos", L, Top),
    ("Spanish", "patrimonio neto", E, Top),
    ("Spanish", "ingreso", R, Top),
    ("Spanish", "ingresos", R, Top),
    ("Spanish", "gasto", X, Top),
    ("Spanish", "gastos", X, Top),
    ("Spanish", "egreso", X, Top),
    ("Spanish", "egresos", X, Top),
    ("Spanish", "banco", CASH, Cash),
    ("Spanish", "bancos", CASH, Cash),
    ("Spanish", "caja", CASH, Cash),
    ("Spanish", "efectivo", CASH, Cash),
    ("Spanish", "metálico", CASH, Cash),
    ("Spanish", "cuenta corriente", CASH, Cash),
    ("Spanish", "cuenta de ahorros", CASH, Cash),
    ("Spanish", "caja de ahorro", CASH, Cash),
    ("Spanish", "caja de ahorros", CASH, Cash),
    ("Spanish", "cuenta de cheques", CASH, Cash),
    // de_DE, de_AT, de_CH
    ("German", "aktiva", A, Top),
    ("German", "aktiven", A, Top),
    ("German", "passiva", L, Top),
    ("German", "passiven", L, Top),
    ("German", "fremdkapital", L, Top),
    ("German", "eigenkapital", E, Top),
    ("German", "anfangsbestand", E, Top),
    ("German", "ertrag", R, Top),
    ("German", "erträge", R, Top),
    ("German", "aufwand", X, Top),
    ("German", "aufwendungen", X, Top),
    ("German", "bank", CASH, Cash),
    ("German", "bankkonto", CASH, Cash),
    ("German", "girokonto", CASH, Cash),
    ("German", "sparkonto", CASH, Cash),
    ("German", "bargeld", CASH, Cash),
    ("German", "kasse", CASH, Cash),
    // fr_FR, fr_BE, fr_CA, fr_CH
    ("French", "actif", A, Top),
    ("French", "actifs", A, Top),
    ("French", "passif", L, Top),
    ("French", "passifs", L, Top),
    ("French", "capitaux propres", E, Top),
    ("French", "revenu", R, Top),
    ("French", "revenus", R, Top),
    ("French", "dépense", X, Top),
    ("French", "dépenses", X, Top),
    ("French", "compte courant", CASH, Cash),
    ("French", "compte d'épargne", CASH, Cash),
    ("French", "épargne", CASH, Cash),
    ("French", "compte chèque", CASH, Cash),
    ("French", "compte chèques", CASH, Cash),
    ("French", "chèques", CASH, Cash),
    ("French", "compte postal", CASH, Cash),
    ("French", "liquidités", CASH, Cash),
    ("French", "caisse", CASH, Cash),
    ("French", "encaisse", CASH, Cash),
    ("French", "argent du porte-monnaie", CASH, Cash),
    // it
    ("Italian", "attività", A, Top),
    ("Italian", "passività", L, Top),
    ("Italian", "capitale", E, Top),
    ("Italian", "capitali", E, Top),
    ("Italian", "entrata", R, Top),
    ("Italian", "entrate", R, Top),
    ("Italian", "uscita", X, Top),
    ("Italian", "uscite", X, Top),
    ("Italian", "conto corrente", CASH, Cash),
    ("Italian", "conto risparmio", CASH, Cash),
    ("Italian", "liquidità", CASH, Cash),
    // pt_BR, pt_PT
    ("Portuguese", "ativo", A, Top),
    ("Portuguese", "ativos", A, Top),
    ("Portuguese", "activo", A, Top),
    ("Portuguese", "activos", A, Top),
    ("Portuguese", "passivo", L, Top),
    ("Portuguese", "passivos", L, Top),
    ("Portuguese", "capital próprio", E, Top),
    ("Portuguese", "receita", R, Top),
    ("Portuguese", "receitas", R, Top),
    ("Portuguese", "despesa", X, Top),
    ("Portuguese", "despesas", X, Top),
    ("Portuguese", "banco", CASH, Cash),
    ("Portuguese", "conta corrente", CASH, Cash),
    ("Portuguese", "conta poupança", CASH, Cash),
    ("Portuguese", "conta à ordem", CASH, Cash),
    ("Portuguese", "conta a prazo", CASH, Cash),
    ("Portuguese", "dinheiro", CASH, Cash),
    ("Portuguese", "dinheiro na carteira", CASH, Cash),
    // nl
    ("Dutch", "activa", A, Top),
    ("Dutch", "passiva", L, Top),
    ("Dutch", "eigen vermogen", E, Top),
    ("Dutch", "inkomsten", R, Top),
    ("Dutch", "inkomen", R, Top),
    ("Dutch", "uitgaven", X, Top),
    ("Dutch", "onkosten", X, Top),
    ("Dutch", "bank", CASH, Cash),
    ("Dutch", "bankrekening", CASH, Cash),
    ("Dutch", "bankrekeningen", CASH, Cash),
    ("Dutch", "betaalrekening", CASH, Cash),
    ("Dutch", "spaarrekening", CASH, Cash),
    ("Dutch", "lopende rekening", CASH, Cash),
    ("Dutch", "rekening-courant bank", CASH, Cash),
    ("Dutch", "kas", CASH, Cash),
    ("Dutch", "kassen", CASH, Cash),
    ("Dutch", "kleine kas", CASH, Cash),
    // ja
    ("Japanese", "資産", A, Top),
    ("Japanese", "負債", L, Top),
    ("Japanese", "純資産", E, Top),
    ("Japanese", "収益", R, Top),
    ("Japanese", "費用", X, Top),
    ("Japanese", "現金", CASH, Cash),
    ("Japanese", "小口現金", CASH, Cash),
    ("Japanese", "普通預金", CASH, Cash),
    ("Japanese", "当座預金", CASH, Cash),
    ("Japanese", "定期預金", CASH, Cash),
    // zh_CN, zh_HK, zh_TW
    ("Chinese", "资产", A, Top),
    ("Chinese", "資產", A, Top),
    ("Chinese", "資産", A, Top),
    ("Chinese", "负债", L, Top),
    ("Chinese", "負債", L, Top),
    ("Chinese", "所有者权益", E, Top),
    ("Chinese", "股東權益", E, Top),
    ("Chinese", "淨值", E, Top),
    ("Chinese", "收入", R, Top),
    ("Chinese", "支出", X, Top),
    ("Chinese", "費用", X, Top),
    ("Chinese", "银行", CASH, Cash),
    ("Chinese", "銀行", CASH, Cash),
    ("Chinese", "现金", CASH, Cash),
    ("Chinese", "現金", CASH, Cash),
    ("Chinese", "小额现金", CASH, Cash),
    ("Chinese", "零用金", CASH, Cash),
    ("Chinese", "活期存款", CASH, Cash),
    ("Chinese", "储蓄存款", CASH, Cash),
    ("Chinese", "定期存款", CASH, Cash),
    ("Chinese", "支票帳戶", CASH, Cash),
    ("Chinese", "儲蓄帳戶", CASH, Cash),
];

/// One folded word's meaning, every language that uses it merged.
#[derive(Debug)]
struct Meaning {
    account_type: AccountType,
    place: Place,
    languages: Vec<&'static str>,
}

/// [`WORDS`] by folded spelling (plus each German word's `ae`/`oe`/`ue`
/// spelling), built once.
fn table() -> &'static HashMap<String, Meaning> {
    static TABLE: OnceLock<HashMap<String, Meaning>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table: HashMap<String, Meaning> = HashMap::new();
        for &(language, word, account_type, place) in WORDS {
            let spellings = [Some(fold(word)), transliterated(word).map(|w| fold(&w))];
            for key in spellings.into_iter().flatten() {
                let meaning = table.entry(key).or_insert_with(|| Meaning {
                    account_type,
                    place,
                    languages: Vec::new(),
                });
                if !meaning.languages.contains(&language) {
                    meaning.languages.push(language);
                }
            }
        }
        table
    })
}

/// `word` with `ä ö ü` written `ae oe ue`, when it has any.
fn transliterated(word: &str) -> Option<String> {
    word.contains(['ä', 'ö', 'ü']).then(|| {
        word.replace('ä', "ae")
            .replace('ö', "oe")
            .replace('ü', "ue")
    })
}

/// Lowercase, accents dropped, `ß` as `ss`, a curly apostrophe as `'`, and
/// every run of spaces, `-` and `_` as one space.
fn fold(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    let mut gap = false;
    for c in segment.trim().chars().flat_map(char::to_lowercase) {
        if matches!(c, ' ' | '-' | '_') {
            gap = true;
            continue;
        }
        if gap {
            out.push(' ');
            gap = false;
        }
        match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => out.push('a'),
            'ç' => out.push('c'),
            'è' | 'é' | 'ê' | 'ë' => out.push('e'),
            'ì' | 'í' | 'î' | 'ï' => out.push('i'),
            'ñ' => out.push('n'),
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' => out.push('o'),
            'ù' | 'ú' | 'û' | 'ü' => out.push('u'),
            'ß' => out.push_str("ss"),
            '’' | '‘' => out.push('\''),
            other => out.push(other),
        }
    }
    out
}

fn lookup(segment: &str) -> Option<&'static Meaning> {
    table().get(&fold(segment))
}

/// The type `account`'s name points to in a language other than English, or
/// `None`.
///
/// The deepest cash word below an asset root (`activo:caja` → Cash), or
/// equity word below a liability root (`passiva:eigenkapital` → Equity), names
/// its own subaccount; else a top-level word names the root (`ingresos:…` →
/// Revenue). The root may be English (`assets:girokonto` → Cash). This reads
/// the name only: what the journal declares is the caller's to weigh.
#[must_use]
pub fn name_hint(account: &str) -> Option<NameHint> {
    let segments: Vec<&str> = account.split(':').collect();
    let root = *segments.first()?;
    let top = lookup(root).filter(|m| m.place == Top);
    let root_main = top.map(|m| m.account_type).or(match categorize(root) {
        RootCategory::Asset => Some(A),
        RootCategory::Liability => Some(L),
        _ => None,
    });
    let below = (1..segments.len()).rev().find_map(|at| {
        let meaning = lookup(segments[at])?;
        // A cash word below an asset root; an equity word below a liability root.
        let fits = matches!(
            (root_main?, meaning.place, meaning.account_type),
            (A, Cash, _) | (L, Top, E)
        );
        fits.then_some((at, meaning))
    });
    let (at, meaning) = below.or_else(|| top.map(|m| (0, m)))?;
    let end = segments[..=at].iter().map(|s| s.len()).sum::<usize>() + at;
    Some(NameHint {
        account: account[..end].to_string(),
        account_type: meaning.account_type,
        word: segments[at].to_string(),
        languages: meaning.languages.clone(),
    })
}

/// `languages` as prose: `Spanish`, `Spanish or Portuguese`, `a, b or c`.
#[must_use]
pub fn languages_text(languages: &[&str]) -> String {
    match languages {
        [] => String::new(),
        [one] => (*one).to_string(),
        [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hint(account: &str) -> Option<(String, AccountType, Vec<&'static str>)> {
        name_hint(account).map(|h| (h.account, h.account_type, h.languages))
    }

    #[test]
    fn a_top_level_word_names_the_root() {
        assert_eq!(
            hint("Ingresos:Consultoría"),
            Some(("Ingresos".into(), R, vec!["Spanish"]))
        );
        assert_eq!(
            hint("Aufwendungen"),
            Some(("Aufwendungen".into(), X, vec!["German"]))
        );
        assert_eq!(
            hint("Dépenses:Loyer"),
            Some(("Dépenses".into(), X, vec!["French"]))
        );
        assert_eq!(
            hint("Uscite:Spesa"),
            Some(("Uscite".into(), X, vec!["Italian"]))
        );
        assert_eq!(
            hint("Receitas"),
            Some(("Receitas".into(), R, vec!["Portuguese"]))
        );
        assert_eq!(
            hint("Uitgaven:Huur"),
            Some(("Uitgaven".into(), X, vec!["Dutch"]))
        );
        assert_eq!(
            hint("負債:カード"),
            Some(("負債".into(), L, vec!["Japanese", "Chinese"]))
        );
        assert_eq!(
            hint("资产:银行"),
            Some(("资产:银行".into(), CASH, vec!["Chinese"]))
        );
        assert_eq!(hint("淨值"), Some(("淨值".into(), E, vec!["Chinese"])));
    }

    #[test]
    fn a_word_two_languages_share_names_both() {
        assert_eq!(
            hint("Activos:Casa"),
            Some(("Activos".into(), A, vec!["Spanish", "Portuguese"]))
        );
        assert_eq!(
            hint("Passiva"),
            Some(("Passiva".into(), L, vec!["German", "Dutch"]))
        );
    }

    #[test]
    fn case_accents_and_separators_fold() {
        for spelling in ["DEPENSES", "dépenses", "Depenses"] {
            assert_eq!(hint(spelling).map(|h| h.1), Some(X), "{spelling}");
        }
        for spelling in ["Erträge", "Ertraege", "Ertrage", "ERTRÄGE"] {
            assert_eq!(hint(spelling).map(|h| h.1), Some(R), "{spelling}");
        }
        for spelling in [
            "Patrimonio Neto",
            "patrimonio-neto",
            "patrimonio_neto",
            "Patrimonio  Neto",
        ] {
            assert_eq!(hint(spelling).map(|h| h.1), Some(E), "{spelling}");
        }
        assert_eq!(hint("Attivita").map(|h| h.1), Some(A));
        assert_eq!(
            hint("Actif:Compte d’épargne").map(|h| h.1),
            Some(CASH),
            "a curly apostrophe"
        );
    }

    #[test]
    fn a_cash_word_counts_below_an_asset_root_only() {
        assert_eq!(
            hint("Activo:Caja"),
            Some(("Activo:Caja".into(), CASH, vec!["Spanish"]))
        );
        assert_eq!(
            hint("Aktiva:Girokonto:Sparkasse").map(|h| h.0),
            Some("Aktiva:Girokonto".into()),
            "the subaccount the word names"
        );
        assert_eq!(
            hint("assets:Girokonto").map(|h| (h.0, h.1)),
            Some(("assets:Girokonto".into(), CASH)),
            "an English asset root"
        );
        assert_eq!(
            hint("Erträge:Zinsen:Girokonto").map(|h| (h.0, h.1)),
            Some(("Erträge".into(), R)),
            "interest from a current account is income"
        );
        assert_eq!(hint("Kasse"), None, "a cash word is not a top-level word");
        assert_eq!(hint("misc:banco"), None);
    }

    #[test]
    fn the_deepest_cash_word_names_its_account() {
        assert_eq!(
            hint("Activo:Banco:Cuenta corriente").map(|h| h.0),
            Some("Activo:Banco:Cuenta corriente".into())
        );
    }

    #[test]
    fn an_equity_word_counts_below_a_liability_root() {
        assert_eq!(
            hint("Passiva:Eigenkapital:Stammkapital").map(|h| (h.0, h.1)),
            Some(("Passiva:Eigenkapital".into(), E))
        );
        assert_eq!(
            hint("liabilities:Eigenkapital").map(|h| (h.0, h.1)),
            Some(("liabilities:Eigenkapital".into(), E))
        );
        assert_eq!(
            hint("Passiva:Verbindlichkeiten").map(|h| (h.0, h.1)),
            Some(("Passiva".into(), L))
        );
        assert_eq!(
            hint("Aktiva:Eigenkapital").map(|h| (h.0, h.1)),
            Some(("Aktiva".into(), A)),
            "only below a liability root"
        );
    }

    #[test]
    fn english_and_unknown_names_have_no_hint() {
        for name in [
            "assets",
            "assets:checking",
            "expenses:food",
            "income",
            "misc",
            "",
            "food:gastos",
        ] {
            assert_eq!(name_hint(name), None, "{name}");
        }
    }

    #[test]
    fn no_word_means_two_things() {
        let mut seen: HashMap<String, (AccountType, Place, &str)> = HashMap::new();
        for &(language, word, account_type, place) in WORDS {
            for key in [Some(fold(word)), transliterated(word).map(|w| fold(&w))]
                .into_iter()
                .flatten()
            {
                if let Some(&(ty, at, other)) = seen.get(&key) {
                    assert_eq!(
                        (ty, at),
                        (account_type, place),
                        "{word} ({language}) and {other} fold to {key}"
                    );
                }
                seen.insert(key, (account_type, place, language));
            }
        }
    }

    #[test]
    fn no_word_is_one_the_account_rule_already_reads() {
        for &(_, word, _, place) in WORDS {
            if place == Top {
                assert_eq!(categorize(word), RootCategory::Other, "{word}");
            }
        }
    }

    #[test]
    fn languages_read_as_prose() {
        assert_eq!(languages_text(&["Spanish"]), "Spanish");
        assert_eq!(
            languages_text(&["Spanish", "Portuguese"]),
            "Spanish or Portuguese"
        );
        assert_eq!(languages_text(&["a", "b", "c"]), "a, b or c");
    }
}
