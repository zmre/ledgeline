// A made-up Quicken file with many categories, for the mapping screen's tests:
// enough of each to scroll, and one of everything it asks about.

/** The two-level categories: 24 groups of 6, and each group itself. */
const GROUPS = [
    "Auto",
    "Bills",
    "Books",
    "Charity",
    "Clothing",
    "Computer",
    "Dining",
    "Education",
    "Entertainment",
    "Garden",
    "Gifts Given",
    "Groceries",
    "Health",
    "Hobbies",
    "Household",
    "Insurance",
    "Kids",
    "Music",
    "Pets",
    "Repairs",
    "Sports",
    "Subscriptions",
    "Taxes",
    "Travel",
];
const PARTS = ["Regular", "Supplies", "Fees", "Seasonal", "Online", "Other"];
const PAYEES = ["Maple Street Market", "Northwind Hardware", "Lantern Books", "Copper Kettle Cafe", "Juniper Clinic", "Bluebird Garage", "Orchard Pets"];

/** Every spending category in {@link quickenBook}. */
export const CATEGORIES: readonly string[] = GROUPS.flatMap((group) => [group, ...PARTS.map((part) => `${group}:${part}`)]).slice(0, 150);

/** QIF's `M/D/YY`. */
function quickenDate(day: number): string {
    const date = new Date(Date.UTC(2015, 0, 1) + day * 86_400_000);
    return `${date.getUTCMonth() + 1}/${date.getUTCDate()}/${String(date.getUTCFullYear()).slice(2)}`;
}

export interface QuickenBookOptions {
    /** About how many records, over eleven years. */
    records?: number;
    /** Leave out everything there is to ask about. */
    plain?: boolean;
    /** Put a record that can't be read in it. */
    broken?: boolean;
}

/** The file's text. */
export function quickenBook({records = 1500, plain = false, broken = !plain}: QuickenBookOptions = {}): string {
    const lines: string[] = ["!Type:Cat"];
    const categories = plain ? CATEGORIES.slice(0, 24) : CATEGORIES;
    for (const category of categories) lines.push(`N${category}`, `D${category.replace(":", ", ").toLowerCase()} costs`, "E", "^");
    lines.push("NSalary", "DPay", "I", "^");
    if (!plain) lines.push("NAdjust", "DSet right by hand", "E", "^");

    const days = 365 * 11;
    const record = (at: number, amount: string, payee: string, category: string, more: readonly string[] = []): void => {
        lines.push(`D${quickenDate(Math.floor((at * days) / records))}`, `T${amount}`, ...(plain ? [] : ["CR"]), ...more, `P${payee}`, `L${category}`, "^");
    };
    const register = (name: string, type: string, body: () => void): void => {
        lines.push("!Account", `N${name}`, `T${type}`, "^", `!Type:${type}`);
        body();
    };

    register("Checking", "Bank", () => {
        record(0, "2500.00", "Opening Balance", "[Checking]");
        for (let at = 1; at < records; at += 2) {
            const category = categories[at % categories.length];
            const notes = at % 3 === 0 ? [`Mpaid for the ${category.toLowerCase()} list ${at}`] : [];
            const check = at % 7 === 0 ? [`N${1000 + at}`] : [];
            if (at % 26 === 1) record(at, "3200.00", "Fernhill Robotics", "Salary");
            else if (at % 26 === 3) record(at, "-400.00", "Card payment", "[Visa]");
            else record(at, `-${(12 + (at % 90)).toFixed(2)}`, PAYEES[at % PAYEES.length], category, [...check, ...notes]);
        }
        if (plain) return;
        record(records * 0.3, "-250.00", "Move to the old account", "[Rainy Day]");
        record(records * 0.5, "180.00", "Back from the old account", "[Rainy Day]");
        for (let n = 1; n <= 4; n += 1) record(records * 0.2 * n, `-${n * 11}.40`, "Tin Whistle Shop", "");
        record(records * 0.7, "-3.17", "Balance Adjustment", "Adjust");
        record(records * 0.9, "4.02", "Balance Adjustment", "Adjust");
        if (broken) {
            lines.push(`D${quickenDate(days - 40)}`, "Tninety", "CR", "PCopper Kettle Cafe", "Mlunch with the choir", "LDining", "^");
            lines.push("Dsomeday", "T-31.50", "PLantern Books", "LBooks", "^");
        }
    });
    register("Visa", "CCard", () => {
        for (let at = 2; at < records; at += 2) {
            const category = categories[(at * 7) % categories.length];
            if (at % 26 === 4) record(at, "400.00", "Card payment", "[Checking]");
            else record(at, `-${(5 + (at % 40)).toFixed(2)}`, PAYEES[at % PAYEES.length], category);
        }
    });
    register("Savings", "Bank", () => {
        record(0, "10000.00", "Opening Balance", "[Savings]");
    });
    return `${lines.join("\n")}\n`;
}
