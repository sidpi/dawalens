//! Deterministic, zero-LLM badge classifier and plain-purpose fallbacks.
//!
//! Salt keywords win over the dataset's free-text uses, which win over its
//! coarse therapeutic class. Everything is a fixed lookup so a rebuild always
//! produces identical categories.

/// Badge rules in priority order. Keywords are matched against the spaces-free
/// canonical salt key (`metformin500mg`) and against normalized use text.
const SALT_RULES: &[(&str, &[&str])] = &[
    (
        "Sugar (Diabetes)",
        &[
            "metformin", "glimepiride", "gliclazide", "glipizide", "glibenclamide", "sitagliptin",
            "vildagliptin", "teneligliptin", "linagliptin", "saxagliptin", "alogliptin",
            "dapagliflozin", "empagliflozin", "canagliflozin", "pioglitazone", "insulin",
            "acarbose", "repaglinide", "dulaglutide", "liraglutide", "semaglutide",
        ],
    ),
    (
        "Blood Pressure (BP)",
        &[
            "telmisartan", "amlodipine", "losartan", "olmesartan", "valsartan", "candesartan",
            "irbesartan", "atenolol", "metoprolol", "bisoprolol", "nebivolol", "carvedilol",
            "ramipril", "enalapril", "lisinopril", "perindopril", "cilnidipine", "nifedipine",
            "hydrochlorothiazide", "chlorthalidone", "indapamide", "clonidine", "prazosin",
            "furosemide", "torsemide", "spironolactone",
        ],
    ),
    (
        "Heart / Blood Thinner",
        &[
            "aspirin", "clopidogrel", "ticagrelor", "prasugrel", "isosorbide", "nitroglycerin",
            "digoxin", "warfarin", "rivaroxaban", "apixaban", "dabigatran", "heparin",
            "amiodarone", "ivabradine", "trimetazidine",
        ],
    ),
    (
        "Cholesterol",
        &[
            "atorvastatin", "rosuvastatin", "simvastatin", "pravastatin", "lovastatin",
            "fenofibrate", "ezetimibe", "gemfibrozil",
        ],
    ),
    (
        "Fever / Pain",
        &[
            "paracetamol", "acetaminophen", "nimesulide", "ibuprofen", "aceclofenac",
            "diclofenac", "mefenamic", "naproxen", "tramadol", "etodolac", "ketorolac",
            "etoricoxib", "celecoxib", "drotaverine", "serratiopeptidase", "nandrolone",
        ],
    ),
    (
        "Acidity / Gas",
        &[
            "pantoprazole", "omeprazole", "rabeprazole", "esomeprazole", "lansoprazole",
            "domperidone", "famotidine", "ranitidine", "sucralfate", "antacid", "dicyclomine",
            "ondansetron", "mebeverine", "simethicone", "magaldrate", "mosapride", "itopride",
        ],
    ),
    (
        "Thyroid",
        &[
            "levothyroxine", "thyroxine", "carbimazole", "methimazole", "liothyronine",
            "propylthiouracil",
        ],
    ),
    (
        "Allergy / Cold",
        &[
            "cetirizine", "levocetirizine", "fexofenadine", "montelukast", "chlorpheniramine",
            "phenylephrine", "diphenhydramine", "loratadine", "desloratadine", "hydroxyzine",
            "bromhexine", "ambroxol", "dextromethorphan",
        ],
    ),
    (
        "Antibiotic (Infection)",
        &[
            "amoxicillin", "amoxycillin", "azithromycin", "cefixime", "cefpodoxime",
            "ceftriaxone", "cefuroxime", "cephalexin", "ciprofloxacin", "ofloxacin",
            "levofloxacin", "norfloxacin", "moxifloxacin", "clavulanic", "doxycycline",
            "linezolid", "metronidazole", "ornidazole", "tinidazole", "clindamycin",
            "clarithromycin", "erythromycin", "azithral", "sulfamethoxazole", "nitrofurantoin",
            "rifampicin", "isoniazid", "fluconazole", "itraconazole", "acyclovir",
        ],
    ),
    (
        "Vitamin / Supplement",
        &[
            "calcium", "cholecalciferol", "methylcobalamin", "cyanocobalamin", "folic",
            "vitamin", "ascorbic", "ferrous", "zinc", "multivitamin", "bcomplex", "biotin",
            "nicotinamide", "riboflavin", "thiamine", "pyridoxine", "iron",
        ],
    ),
];

/// Free-text use phrases, checked when no salt keyword matched.
const USE_RULES: &[(&str, &[&str])] = &[
    ("Sugar (Diabetes)", &["diabetes", "blood sugar", "diabetic"]),
    (
        "Blood Pressure (BP)",
        &["high blood pressure", "hypertension", "blood pressure"],
    ),
    (
        "Heart / Blood Thinner",
        &["blood thinner", "heart", "blood clot", "chest pain", "angina"],
    ),
    (
        "Cholesterol",
        &["cholesterol", "high lipids", "triglyceride"],
    ),
    (
        "Fever / Pain",
        &["pain", "fever", "inflammation", "headache", "body ache"],
    ),
    (
        "Acidity / Gas",
        &[
            "acid reflux",
            "heartburn",
            "acidity",
            "gastric",
            "gas",
            "indigestion",
            "vomiting",
        ],
    ),
    ("Thyroid", &["thyroid", "hypothyroid", "hyperthyroid"]),
    (
        "Allergy / Cold",
        &["allerg", "sneezing", "runny nose", "cold", "cough", "asthma"],
    ),
    (
        "Antibiotic (Infection)",
        &["bacterial", "infection", "fungal", "viral", "antibiotic"],
    ),
    (
        "Vitamin / Supplement",
        &["vitamin", "supplement", "deficiency", "nutrition", "calcium"],
    ),
];

/// Coarse therapeutic classes used when no salt or use keyword matched.
const CLASS_RULES: &[(&str, &str)] = &[
    ("anti infectives", "Antibiotic (Infection)"),
    ("gastro intestinal", "Acidity / Gas"),
    ("pain analgesics", "Fever / Pain"),
    ("respiratory", "Allergy / Cold"),
    ("cardiac", "Heart / Blood Thinner"),
    ("anti diabetic", "Sugar (Diabetes)"),
    ("vitamins minerals nutrients", "Vitamin / Supplement"),
    ("blood related", "Heart / Blood Thinner"),
];

pub fn plain_category(salt_key: &str, uses: &str, therapeutic_class: &str) -> &'static str {
    let salt = salt_key.to_lowercase();
    for (category, needles) in SALT_RULES {
        if needles.iter().any(|needle| salt.contains(needle)) {
            return category;
        }
    }
    let uses = uses.to_lowercase();
    if !uses.is_empty() {
        for (category, needles) in USE_RULES {
            if needles.iter().any(|needle| uses.contains(needle)) {
                return category;
            }
        }
    }
    let class = therapeutic_class.trim().to_lowercase();
    for (needle, category) in CLASS_RULES {
        if class == *needle {
            return category;
        }
    }
    "General Medicine"
}

/// One plain sentence for the badge, used when the dataset has no uses text.
pub fn default_use(category: &str) -> &'static str {
    match category {
        "Sugar (Diabetes)" => "Helps control blood sugar in type 2 diabetes.",
        "Blood Pressure (BP)" => "Lowers high blood pressure.",
        "Heart / Blood Thinner" => "Protects the heart or prevents blood clots.",
        "Cholesterol" => "Lowers cholesterol and fats in the blood.",
        "Fever / Pain" => "Relieves fever and pain.",
        "Acidity / Gas" => "Reduces acid, heartburn or gas.",
        "Thyroid" => "Corrects thyroid hormone levels.",
        "Allergy / Cold" => "Relieves allergy, cold or sneezing symptoms.",
        "Antibiotic (Infection)" => "Treats bacterial infections.",
        "Vitamin / Supplement" => "Supplements vitamins or minerals.",
        _ => "Ask a pharmacist what this medicine is for.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn salt_keywords_beat_free_text() {
        // "Pain" in the uses text must not override a diabetes salt.
        assert_eq!(
            plain_category("metformin500mg", "Treatment of Pain", "PAIN ANALGESICS"),
            "Sugar (Diabetes)"
        );
        assert_eq!(
            plain_category("telmisartan40mg+hydrochlorothiazide12.5mg", "", "CARDIAC"),
            "Blood Pressure (BP)"
        );
    }

    #[test]
    fn the_verification_gate_strips_get_their_badges() {
        assert_eq!(
            plain_category("nimesulide100mg+paracetamol325mg", "", "PAIN ANALGESICS"),
            "Fever / Pain"
        );
        assert_eq!(plain_category("paracetamol650mg", "", "PAIN ANALGESICS"), "Fever / Pain");
        assert_eq!(plain_category("pantoprazole40mg", "", "GASTRO INTESTINAL"), "Acidity / Gas");
        assert_eq!(
            plain_category("domperidone30mg+pantoprazole40mg", "", "GASTRO INTESTINAL"),
            "Acidity / Gas"
        );
        assert_eq!(plain_category("metformin500mg", "", "ANTI DIABETIC"), "Sugar (Diabetes)");
    }

    #[test]
    fn uses_then_class_then_general() {
        assert_eq!(
            plain_category("", "Treatment of Bacterial infections", "ANTI INFECTIVES"),
            "Antibiotic (Infection)"
        );
        assert_eq!(plain_category("", "", "NEURO CNS"), "General Medicine");
        assert_eq!(plain_category("", "", ""), "General Medicine");
    }

    #[test]
    fn every_badge_has_a_fallback_sentence() {
        for (category, _) in SALT_RULES {
            assert!(!default_use(category).is_empty());
        }
        assert!(default_use("General Medicine").contains("pharmacist"));
    }
}
