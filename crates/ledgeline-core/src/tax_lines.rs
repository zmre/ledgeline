//! Where a category goes on a US tax return, as tags on its account:
//!
//! ```journal
//! account expenses:Gifts:Charity  ; tax: Schedule A, tax-line: Cash charity contributions
//! ```
//!
//! Quicken lets each category name a tax form and a line on it, and a QIF file
//! has them as `R`, either in words or as the reference number that tax
//! programs exchange (TXF). [`LINES`] knows the numbers a household or a small
//! business meets. One it doesn't know is kept as the number it is, never
//! guessed at.

/// The form or schedule.
pub const TAX: &str = "tax";

/// The line on it.
pub const TAX_LINE: &str = "tax-line";

/// The value of [`TAX`] for a category that is marked as tax-related and says
/// no more.
pub const TAX_RELATED: &str = "yes";

/// Reference number, form, line. Without commas, which would end a tag.
const LINES: &[(u16, &str, &str)] = &[
    (257, "Form 1040", "Other income"),
    (258, "Form 1040", "Sick or disability pay"),
    (260, "Form 1099-G", "State and local refunds"),
    (261, "Form 1040", "Alimony received"),
    (262, "Form 1040", "IRA contribution"),
    (263, "Form 1040", "Keogh deduction"),
    (264, "Form 1040", "Alimony paid"),
    (265, "Form 1040", "Early withdrawal penalty"),
    (266, "Form 1040", "Social Security income"),
    (271, "Schedule A", "Subscriptions"),
    (272, "Schedule A", "Gambling losses"),
    (273, "Schedule A", "Medicine and drugs"),
    (274, "Schedule A", "Medical travel and lodging"),
    (275, "Schedule A", "State income taxes"),
    (276, "Schedule A", "Real estate taxes"),
    (277, "Schedule A", "Other taxes"),
    (278, "Schedule A", "Credit card interest"),
    (280, "Schedule A", "Cash charity contributions"),
    (281, "Schedule A", "Tax preparation fees"),
    (282, "Schedule A", "Investment management fees"),
    (283, "Schedule A", "Home mortgage interest"),
    (284, "Schedule A", "Mortgage points"),
    (286, "Schedule B", "Dividend income"),
    (287, "Schedule B", "Interest income"),
    (293, "Schedule C", "Gross receipts or sales"),
    (294, "Schedule C", "Meals and entertainment"),
    (295, "Schedule C", "Cost of goods sold"),
    (296, "Schedule C", "Returns and allowances"),
    (297, "Schedule C", "Wages paid"),
    (298, "Schedule C", "Legal and professional fees"),
    (299, "Schedule C", "Rent of vehicles and equipment"),
    (300, "Schedule C", "Rent of other business property"),
    (301, "Schedule C", "Supplies"),
    (302, "Schedule C", "Other business expenses"),
    (303, "Schedule C", "Other business income"),
    (304, "Schedule C", "Advertising"),
    (305, "Schedule C", "Bad debts"),
    (306, "Schedule C", "Car and truck expenses"),
    (307, "Schedule C", "Commissions and fees"),
    (308, "Schedule C", "Employee benefit programs"),
    (309, "Schedule C", "Depletion"),
    (310, "Schedule C", "Insurance other than health"),
    (311, "Schedule C", "Mortgage interest"),
    (312, "Schedule C", "Other interest"),
    (313, "Schedule C", "Office expenses"),
    (314, "Schedule C", "Pension and profit sharing plans"),
    (315, "Schedule C", "Repairs and maintenance"),
    (316, "Schedule C", "Taxes and licenses"),
    (317, "Schedule C", "Travel"),
    (318, "Schedule C", "Utilities"),
    (326, "Schedule E", "Rents received"),
    (327, "Schedule E", "Royalties received"),
    (328, "Schedule E", "Advertising"),
    (329, "Schedule E", "Auto and travel"),
    (330, "Schedule E", "Cleaning and maintenance"),
    (331, "Schedule E", "Commissions"),
    (332, "Schedule E", "Insurance"),
    (333, "Schedule E", "Legal and professional fees"),
    (334, "Schedule E", "Mortgage interest"),
    (335, "Schedule E", "Other interest"),
    (336, "Schedule E", "Repairs"),
    (337, "Schedule E", "Supplies"),
    (338, "Schedule E", "Taxes"),
    (339, "Schedule E", "Utilities"),
    (340, "Schedule E", "Wages paid"),
    (341, "Schedule E", "Other expenses"),
    (401, "Form 2441", "Child care at day care"),
    (402, "Form 2441", "Child care in the household"),
    (460, "W-2", "Salary or wages"),
    (461, "W-2", "Federal tax withheld"),
    (462, "W-2", "Social Security tax withheld"),
    (463, "W-2", "Local tax withheld"),
    (464, "W-2", "State tax withheld"),
    (475, "Form 1099-R", "Pension distribution gross"),
    (476, "Form 1099-R", "Pension distribution taxable"),
    (477, "Form 1099-R", "IRA distribution gross"),
    (478, "Form 1099-R", "IRA distribution taxable"),
    (479, "Form 1099-G", "Unemployment compensation"),
    (480, "W-2", "Medicare tax withheld"),
    (484, "Schedule A", "Doctors and dentists and hospitals"),
    (485, "Schedule A", "Non-cash charity contributions"),
    (486, "Schedule A", "Miscellaneous deductions"),
    (488, "Schedule D", "Capital gain distributions"),
    (521, "Form 1040", "Federal estimated tax"),
    (535, "Schedule A", "Personal property taxes"),
    (544, "Schedule A", "Local income taxes"),
    (545, "Schedule A", "Home mortgage interest without a 1098"),
    (561, "Form 1099-NEC", "Nonemployee compensation"),
];

/// The tags for a category whose file marks it `related` to tax, or gives it a
/// `schedule`. None when it does neither.
#[must_use]
pub fn tags(related: bool, schedule: Option<&str>) -> Vec<(String, String)> {
    let tag = |name: &str, value: &str| {
        let value = crate::journal_text::tag_value(value);
        (!value.is_empty()).then(|| (name.to_string(), value))
    };
    let schedule = schedule.map_or("", str::trim);
    if schedule.is_empty() {
        return tag(TAX, TAX_RELATED)
            .filter(|_| related)
            .into_iter()
            .collect();
    }
    let known = schedule.parse::<u16>().ok();
    let known = known.and_then(|code| LINES.iter().find(|(number, ..)| *number == code));
    let (form, line) = match (known, schedule.split_once(':')) {
        (Some((_, form, line)), _) => (*form, *line),
        (None, Some((form, line))) => (form, line),
        (None, None) => (schedule, ""),
    };
    tag(TAX, form)
        .into_iter()
        .chain(tag(TAX_LINE, line))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_a_name_and_a_bare_mark_each_have_tags() {
        let written = |related, schedule| {
            let tags = tags(related, schedule);
            let tags: Vec<String> = tags.iter().map(|(n, v)| format!("{n}: {v}")).collect();
            tags.join(", ")
        };
        assert_eq!(
            written(true, Some("280")),
            "tax: Schedule A, tax-line: Cash charity contributions"
        );
        assert_eq!(
            written(false, Some("Schedule A:Gifts, cash")),
            "tax: Schedule A, tax-line: Gifts cash"
        );
        assert_eq!(written(false, Some("Schedule C")), "tax: Schedule C");
        assert_eq!(written(true, None), "tax: yes");
        assert_eq!(written(false, None), "");
        assert_eq!(written(true, Some(" ")), "tax: yes");
        // Unknown: as it is.
        assert_eq!(written(true, Some("4592")), "tax: 4592");
        assert_eq!(written(true, Some("99999999")), "tax: 99999999");
    }

    #[test]
    fn the_table_is_in_order_and_fits_in_tags() {
        assert!(LINES.windows(2).all(|pair| pair[0].0 < pair[1].0));
        for (number, form, line) in LINES {
            for text in [form, line] {
                assert_eq!(crate::journal_text::tag_value(text), **text, "{number}");
            }
        }
    }
}
