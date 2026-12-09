//! The nutrition sample: meals as grams of protein, carbohydrate and fat,
//! with `P` prices that turn each into calories, so `-X kcal` gives energy
//! (as calories-ledger does). Eight weeks back from today.

use std::fmt::Write as _;

use super::common::{Day, Rng, header, postings};

const SALT: u64 = 0x464F_4F44; // "FOOD"

const DAYS: i64 = 8 * 7;

/// A food: what it's called, and its protein, carbohydrate and fat (g).
type Food = (&'static str, i64, i64, i64);

const BREAKFASTS: [Food; 4] = [
    ("Oatmeal with berries", 12, 54, 6),
    ("Eggs on toast", 20, 30, 14),
    ("Greek yogurt and granola", 24, 40, 9),
    ("Banana smoothie", 18, 48, 5),
];

const LUNCHES: [Food; 5] = [
    ("Lentil soup and bread", 22, 68, 9),
    ("Chicken salad wrap", 34, 42, 16),
    ("Rice bowl with tofu", 24, 78, 14),
    ("Tuna sandwich", 30, 40, 12),
    ("Leftover pasta", 20, 70, 15),
];

const DINNERS: [Food; 5] = [
    ("Salmon, potatoes and greens", 40, 45, 22),
    ("Bean chili", 28, 60, 12),
    ("Stir-fry with noodles", 30, 72, 18),
    ("Roast chicken and vegetables", 46, 30, 20),
    ("Mushroom risotto", 16, 80, 18),
];

const SNACKS: [Food; 4] = [
    ("Apple and peanut butter", 7, 28, 16),
    ("Protein bar", 20, 22, 8),
    ("Trail mix", 6, 20, 14),
    ("Cheese and crackers", 10, 18, 12),
];

pub(crate) fn food_journal(today: &str) -> String {
    let end = Day::of(today);
    let start = end.minus(DAYS - 1);
    let mut out = header(
        "Nutrition: meals in grams, priced in calories (`-X kcal`).",
        today,
    );
    let _ = write!(
        out,
        "\ncommodity 1. g_protein\ncommodity 1. g_carbs\ncommodity 1. g_fat\ncommodity 1. kcal\n\n\
         account food              ; tags: meal\n\
         account food:protein      ; track: sum, unit: g_protein, better: up\n\
         account food:carbs        ; track: sum, unit: g_carbs\n\
         account food:fat          ; track: sum, unit: g_fat\n\n\
         ; Conversions, not money: a gram of protein or carbohydrate is 4 kcal,\n\
         ; a gram of fat 9 kcal. `bal food -X kcal` adds them up as energy.\n\
         P {start} g_protein 4 kcal\n\
         P {start} g_carbs 4 kcal\n\
         P {start} g_fat 9 kcal\n",
        start = start.iso()
    );
    for day in start.through(end) {
        let mut rng = Rng::day(SALT, day.0);
        let meals: [(&str, &[Food], u64); 4] = [
            ("breakfast", &BREAKFASTS, 92),
            ("lunch", &LUNCHES, 95),
            ("dinner", &DINNERS, 98),
            ("snack", &SNACKS, 70),
        ];
        for (meal, foods, percent) in meals {
            // Today's dinner hasn't happened yet.
            if !rng.chance(percent) || (day == end && meal == "dinner") {
                continue;
            }
            let (name, protein, carbs, fat) = *rng.pick(foods);
            // A bigger or smaller helping now and then.
            let scale = *rng.pick(&[12, 15, 15, 15, 18]);
            let _ = write!(out, "\n{} {name}  ; meal:{meal}\n", day.iso());
            postings(
                &mut out,
                &[
                    (
                        "(food:protein)".into(),
                        format!("{} g_protein", protein * scale / 10),
                    ),
                    (
                        "(food:carbs)".into(),
                        format!("{} g_carbs", carbs * scale / 10),
                    ),
                    ("(food:fat)".into(), format!("{} g_fat", fat * scale / 10)),
                ],
            );
        }
    }
    out
}
