//! Bundled "Not Sure" coaching copy in English and the 7 UI languages.
//!
//! Everything here is a static string: a local pre-API rejection must never wait
//! for a network round trip, so the coaching text ships inside the APK.

use crate::image_quality::ImageQualityMetrics;
use crate::models::{NotSureInfo, NotSureReason, RecommendedAction};

const LANGUAGE_CODES: [&str; 7] = ["en", "hi", "ta", "te", "mr", "bn", "kn"];

/// Index of the reason in the guidance table (variant payloads ignored).
fn reason_index(reason: &NotSureReason) -> usize {
    match reason {
        NotSureReason::TooDark => 0,
        NotSureReason::HeavyGlare => 1,
        NotSureReason::BlurryOrTooFar => 2,
        NotSureReason::TornStripAmbiguous { .. } => 3,
        NotSureReason::ConflictingPhotos { .. } => 4,
        NotSureReason::LowConfidence { .. } => 5,
        NotSureReason::NotInDatabase { .. } => 6,
    }
}

/// `[reason][language] = (headline, coaching tip)`.
const GUIDANCE: [[(&str, &str); 7]; 7] = [
    // TooDark
    [
        (
            "Too dark to read the strip yet",
            "Move to a window or switch on a light, then take the photo again with the torch on.",
        ),
        (
            "अभी तस्वीर बहुत अंधेरी है",
            "रोशनी वाली जगह पर जाएँ या बत्ती जलाएँ, फिर टॉर्च चालू करके दोबारा फोटो लें।",
        ),
        (
            "இப்போது படம் மிகவும் இருட்டாக உள்ளது",
            "வெளிச்சமான இடத்திற்குச் செல்லுங்கள் அல்லது விளக்கை ஏற்றுங்கள்; டார்ச் ஆன் செய்து மீண்டும் படம் எடுங்கள்.",
        ),
        (
            "ఇప్పుడు ఫోటో చాలా చీకటిగా ఉంది",
            "వెలుతురు ఉన్న చోటికి వెళ్లండి లేదా లైట్ వేయండి, తర్వాత టార్చ్ ఆన్ చేసి మళ్లీ ఫోటో తీయండి.",
        ),
        (
            "आत्ता फोटो खूप अंधुक आहे",
            "उजेडाच्या जागी जा किंवा दिवा लावा, नंतर टॉर्च चालू करून पुन्हा फोटो घ्या.",
        ),
        (
            "এখন ছবিটা খুব অন্ধকার",
            "আলো আছে এমন জায়গায় যান বা বাতি জ্বালান, তারপর টর্চ চালু করে আবার ছবি তুলুন।",
        ),
        (
            "ಸದ್ಯ ಫೋಟೋ ತುಂಬಾ ಕತ್ತಲಾಗಿದೆ",
            "ಬೆಳಕಿರುವ ಜಾಗಕ್ಕೆ ಹೋಗಿ ಅಥವಾ ದೀಪ ಹಾಕಿ, ನಂತರ ಟಾರ್ಚ್ ಆನ್ ಮಾಡಿ ಮತ್ತೆ ಫೋಟೋ ತೆಗೆಯಿರಿ.",
        ),
    ],
    // HeavyGlare
    [
        (
            "Too much shine on the strip",
            "Tilt the strip slightly and turn the flash off. Shiny foil hides the letters.",
        ),
        (
            "स्ट्रिप पर बहुत चमक है",
            "स्ट्रिप को थोड़ा तिरछा करें और फ्लैश बंद करें। चमकदार फॉयल अक्षर छिपा देती है।",
        ),
        (
            "ஸ்டிரிப்பில் அதிக பளபளப்பு உள்ளது",
            "ஸ்டிரிப்பைச் சற்று சாய்த்து, ஃபிளாஷை அணைத்து மீண்டும் படம் எடுங்கள். பளபளப்பான ஃபாயில் எழுத்துகளை மறைக்கும்.",
        ),
        (
            "స్ట్రిప్‌పై ఎక్కువ మెరుపు ఉంది",
            "స్ట్రిప్‌ను కొంచెం వంచి, ఫ్లాష్ ఆఫ్ చేసి మళ్లీ ఫోటో తీయండి. మెరిసే ఫాయిల్ అక్షరాలను దాచుతుంది.",
        ),
        (
            "स्ट्रिपवर खूप चमक आहे",
            "स्ट्रिप थोडी तिरपी धरा आणि फ्लॅश बंद करा. चमकदार फॉइल अक्षरे लपवते.",
        ),
        (
            "স্ট্রিপে খুব চকচকে ভাব",
            "স্ট্রিপটা একটু কাত করুন আর ফ্ল্যাশ বন্ধ করুন। চকচকে ফয়েল অক্ষর ঢেকে দেয়।",
        ),
        (
            "ಸ್ಟ್ರಿಪ್‌ನಲ್ಲಿ ತುಂಬಾ ಹೊಳಪು ಇದೆ",
            "ಸ್ಟ್ರಿಪ್ ಅನ್ನು ಸ್ವಲ್ಪ ಓರೆಯಾಗಿ ಹಿಡಿದು ಫ್ಲಾಶ್ ಆಫ್ ಮಾಡಿ. ಹೊಳೆಯುವ ಫಾಯಿಲ್ ಅಕ್ಷರಗಳನ್ನು ಮರೆಮಾಡುತ್ತದೆ.",
        ),
    ],
    // BlurryOrTooFar
    [
        (
            "The letters are not sharp yet",
            "Hold the phone still about 20 cm above the strip and let the camera focus before tapping.",
        ),
        (
            "अक्षर अभी साफ़ नहीं हैं",
            "फोन को स्थिर रखें, स्ट्रिप से लगभग 20 सेमी ऊपर, और फोकस होने का इंतज़ार करें।",
        ),
        (
            "எழுத்துகள் இன்னும் தெளிவாக இல்லை",
            "போனை அசைக்காமல், ஸ்டிரிப்பிலிருந்து சுமார் 20 செ.மீ. மேலே பிடித்து, ஃபோகஸ் ஆகும் வரை காத்திருங்கள்.",
        ),
        (
            "అక్షరాలు ఇంకా స్పష్టంగా లేవు",
            "ఫోన్‌ను కదలకుండా, స్ట్రిప్‌కు సుమారు 20 సెం.మీ. పైన పట్టుకుని, ఫోకస్ అయ్యే వరకు ఆగండి.",
        ),
        (
            "अक्षरे अजून स्पष्ट नाहीत",
            "फोन स्थिर धरा, स्ट्रिपपासून सुमारे 20 सेमी वर, आणि फोकस होण्याची वाट पाहा.",
        ),
        (
            "অক্ষরগুলো এখনো স্পষ্ট নয়",
            "ফোন স্থির রাখুন, স্ট্রিপ থেকে প্রায় ২০ সেমি উপরে, আর ফোকাস হওয়ার জন্য অপেক্ষা করুন।",
        ),
        (
            "ಅಕ್ಷರಗಳು ಇನ್ನೂ ಸ್ಪಷ್ಟವಾಗಿಲ್ಲ",
            "ಫೋನ್ ಅನ್ನು ಸ್ಥಿರವಾಗಿ ಹಿಡಿಯಿರಿ, ಸ್ಟ್ರಿಪ್‌ನಿಂದ ಸುಮಾರು 20 ಸೆಂ.ಮೀ. ಮೇಲೆ, ಫೋಕಸ್ ಆಗುವವರೆಗೆ ಕಾಯಿರಿ.",
        ),
    ],
    // TornStripAmbiguous
    [
        (
            "This strip is torn",
            "Flip the strip over and photograph the printed salt side, so we can be sure which medicine it is.",
        ),
        (
            "यह स्ट्रिप फटी हुई है",
            "स्ट्रिप को पलटकर छपी हुई दवा (साल्ट) वाला हिस्सा फोटो लें, ताकि पक्का पता चले।",
        ),
        (
            "இந்த ஸ்டிரிப் கிழிந்துள்ளது",
            "ஸ்டிரிப்பைப் புரட்டி, அச்சிடப்பட்ட மருந்து (சால்ட்) பகுதியைப் படம் எடுங்கள்; எந்த மருந்து என்பது உறுதியாகும்.",
        ),
        (
            "ఈ స్ట్రిప్ చిరిగిపోయింది",
            "స్ట్రిప్‌ను తిప్పి, ముద్రించిన మందు (సాల్ట్) భాగాన్ని ఫోటో తీయండి; ఏ మంది అని నిర్ధారణ అవుతుంది.",
        ),
        (
            "ही स्ट्रिप फाटली आहे",
            "स्ट्रिप उलटून छापलेला औषध (सॉल्ट) भाग फोटो काढा, म्हणजे नक्की कळेल.",
        ),
        (
            "এই স্ট্রিপটা ছেঁড়া",
            "স্ট্রিপ উল্টে ছাপা ওষুধ (সল্ট) অংশের ছবি তুলুন, তাহলে নিশ্চিত হওয়া যাবে।",
        ),
        (
            "ಈ ಸ್ಟ್ರಿಪ್ ಹರಿದಿದೆ",
            "ಸ್ಟ್ರಿಪ್ ಅನ್ನು ತಿರುಗಿಸಿ ಮುದ್ರಿತ ಔಷಧ (ಸಾಲ್ಟ್) ಭಾಗದ ಫೋಟೋ ತೆಗೆಯಿರಿ, ಆಗ ಖಚಿತವಾಗುತ್ತದೆ.",
        ),
    ],
    // ConflictingPhotos
    [
        (
            "The two photos do not match",
            "The photos seem to show different medicines. Start a new scan of one strip, front and back.",
        ),
        (
            "दोनों फोटो मेल नहीं खातीं",
            "फोटो में अलग-अलग दवा दिख रही है। एक ही स्ट्रिप की नई स्कैन शुरू करें — आगे और पीछे।",
        ),
        (
            "இரண்டு படங்களும் பொருந்தவில்லை",
            "படங்கள் வேறு மருந்தைக் காட்டுகின்றன. ஒரே ஸ்டிரிப்பைப் புதிதாக ஸ்கேன் செய்யுங்கள்.",
        ),
        (
            "రెండు ఫోటోలు మేళవించలేదు",
            "ఫోటోలు వేరే మందిని చూపుతున్నాయి. ఒకే స్ట్రిప్‌ను కొత్తగా స్కాన్ చేయండి.",
        ),
        (
            "दोन्ही फोटो जुळत नाहीत",
            "फोटो वेगळे औषध दाखवतात. एकाच स्ट्रिपचे नवीन स्कॅन सुरू करा.",
        ),
        (
            "দুই ছবি মিলছে না",
            "ছবিতে আলাদা ওষুধ দেখা যাচ্ছে। একই স্ট্রিপ নতুন করে স্ক্যান করুন।",
        ),
        (
            "ಎರಡೂ ಫೋಟೋಗಳು ಹೊಂದಿಕೆಯಾಗುತ್ತಿಲ್ಲ",
            "ಫೋಟೋಗಳು ಬೇರೆ ಔಷಧ ತೋರಿಸುತ್ತಿವೆ. ಒಂದೇ ಸ್ಟ್ರಿಪ್ ಅನ್ನು ಹೊಸದಾಗಿ ಸ್ಕ್ಯಾನ್ ಮಾಡಿ.",
        ),
    ],
    // LowConfidence
    [
        (
            "Not sure yet",
            "Only part of the name was read. Take one more photo with the full name inside the box.",
        ),
        (
            "अभी पूरा भरोसा नहीं है",
            "नाम का कुछ हिस्सा ही पढ़ा गया। पूरा नाम बॉक्स में रखकर एक और फोटो लें।",
        ),
        (
            "இன்னும் உறுதியாகத் தெரியவில்லை",
            "பெயரின் ஒரு பகுதி மட்டுமே படித்தது. முழுப் பெயரையும் பெட்டிக்குள் வைத்து இன்னொரு படம் எடுங்கள்.",
        ),
        (
            "ఇంకా నిర్ధారణ కాలేదు",
            "పేరులో కొంత భాగమే చదవగలిగాం. పూర్తి పేరును బాక్స్‌లో పెట్టి మరో ఫోటో తీయండి.",
        ),
        (
            "अजून खात्री नाही",
            "नावाचा फक्त काही भाग वाचला. पूर्ण नाव चौकटीत ठेवून अजून एक फोटो घ्या.",
        ),
        (
            "এখনো নিশ্চিত নই",
            "নামের কিছু অংশই পড়া গেছে। পুরো নাম বাক্সে রেখে আরেকটা ছবি তুলুন।",
        ),
        (
            "ಇನ್ನೂ ಖಚಿತವಿಲ್ಲ",
            "ಹೆಸರಿನ ಕೆಲವು ಭಾಗ ಮಾತ್ರ ಓದಲಾಗಿದೆ. ಪೂರ್ಣ ಹೆಸರನ್ನು ಚೌಕದಲ್ಲಿ ಇಟ್ಟು ಇನ್ನೊಂದು ಫೋಟೋ ತೆಗೆಯಿರಿ.",
        ),
    ],
    // NotInDatabase
    [
        (
            "This medicine is not in our list",
            "Check the spelling on the strip, or submit it so we can add it for everyone.",
        ),
        (
            "यह दवा हमारी सूची में नहीं है",
            "स्ट्रिप पर लिखी स्पेलिंग जाँचें, या इसे भेजें ताकि हम इसे जोड़ सकें।",
        ),
        (
            "இந்த மருந்து எங்கள் பட்டியலில் இல்லை",
            "ஸ்டிரிப்பில் உள்ள எழுத்துப்பிழையைப் பாருங்கள், அல்லது அதை அனுப்புங்கள்; நாங்கள் சேர்ப்போம்.",
        ),
        (
            "ఈ మంది మా జాబితాలో లేదు",
            "స్ట్రిప్‌పై స్పెల్లింగ్ చూడండి, లేదా దీన్ని పంపండి; మేము జోడిస్తాము.",
        ),
        (
            "हे औषध आमच्या यादीत नाही",
            "स्ट्रिपवरील स्पेलिंग तपासा, किंवा हे पाठवा जेणेकरून आम्ही जोडू.",
        ),
        (
            "এই ওষুধ আমাদের তালিকায় নেই",
            "স্ট্রিপে লেখা বানান দেখুন, বা এটা পাঠান যাতে আমরা যোগ করতে পারি।",
        ),
        (
            "ಈ ಔಷಧ ನಮ್ಮ ಪಟ್ಟಿಯಲ್ಲಿಲ್ಲ",
            "ಸ್ಟ್ರಿಪ್‌ನಲ್ಲಿ ಬರೆದ ಕಾಗುಣಿತ ನೋಡಿ, ಅಥವಾ ಇದನ್ನು ಕಳುಹಿಸಿ; ನಾವು ಸೇರಿಸುತ್ತೇವೆ.",
        ),
    ],
];

/// `(headline, coaching tip)` for the language, falling back to English.
pub fn offline_guidance(reason: &NotSureReason, lang: &str) -> (String, String) {
    let index = reason_index(reason);
    let column = LANGUAGE_CODES
        .iter()
        .position(|code| *code == lang)
        .unwrap_or(0);
    let (headline, tip) = GUIDANCE[index][column];
    (headline.to_string(), tip.to_string())
}

pub fn recommended_action(reason: &NotSureReason) -> RecommendedAction {
    match reason {
        NotSureReason::TooDark => RecommendedAction::EnableTorchAndRetake,
        NotSureReason::HeavyGlare => RecommendedAction::DisableFlashAndTilt,
        NotSureReason::BlurryOrTooFar | NotSureReason::LowConfidence { .. } => {
            RecommendedAction::HoldSteadyRetake
        }
        NotSureReason::TornStripAmbiguous { .. } | NotSureReason::NotInDatabase { .. } => {
            RecommendedAction::AddBackPhoto
        }
        NotSureReason::ConflictingPhotos { .. } => RecommendedAction::FreshScan,
    }
}

pub fn can_append_photo(reason: &NotSureReason) -> bool {
    matches!(
        reason,
        NotSureReason::TornStripAmbiguous { .. } | NotSureReason::NotInDatabase { .. }
    )
}

/// Builds the payload for `ResolutionStatus::NotSure`. The coaching text is
/// bundled offline for every supported language, so no provider call is needed.
pub fn build_not_sure(
    reason: NotSureReason,
    lang: &str,
    metrics: Option<ImageQualityMetrics>,
) -> NotSureInfo {
    let (headline_en, coaching_tip_en) = offline_guidance(&reason, "en");
    let (headline_localized, coaching_tip_localized) = if lang == "en" {
        (None, None)
    } else {
        let (headline, tip) = offline_guidance(&reason, lang);
        (Some(headline), Some(tip))
    };
    NotSureInfo {
        recommended_action: recommended_action(&reason),
        can_append_photo: can_append_photo(&reason),
        reason,
        headline_en,
        coaching_tip_en,
        headline_localized,
        coaching_tip_localized,
        metrics,
    }
}

/// Fills the localized fields of an existing payload (used by the pipeline).
pub fn localize(info: &mut NotSureInfo, lang: &str) {
    if lang == "en" {
        return;
    }
    let (headline, tip) = offline_guidance(&info.reason, lang);
    info.headline_localized = Some(headline);
    info.coaching_tip_localized = Some(tip);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_reason_has_copy_in_every_language() {
        let reasons = [
            NotSureReason::TooDark,
            NotSureReason::HeavyGlare,
            NotSureReason::BlurryOrTooFar,
            NotSureReason::TornStripAmbiguous {
                possible_variants: vec!["A".into(), "B".into()],
            },
            NotSureReason::ConflictingPhotos {
                summary: "x".into(),
            },
            NotSureReason::LowConfidence {
                partial_text_seen: None,
            },
            NotSureReason::NotInDatabase {
                extracted_brand: None,
                extracted_salts: Vec::new(),
            },
        ];
        for reason in reasons {
            for lang in LANGUAGE_CODES {
                let (headline, tip) = offline_guidance(&reason, lang);
                assert!(!headline.trim().is_empty(), "{:?} {lang}", reason);
                assert!(!tip.trim().is_empty(), "{:?} {lang}", reason);
            }
        }
    }

    #[test]
    fn hindi_is_not_the_english_string() {
        let (english, _) = offline_guidance(&NotSureReason::TooDark, "en");
        let (hindi, _) = offline_guidance(&NotSureReason::TooDark, "hi");
        assert_ne!(english, hindi);
        assert!(hindi.chars().any(|ch| ('\u{0900}'..='\u{097f}').contains(&ch)));
    }

    #[test]
    fn torch_actions_match_the_photo_problem() {
        assert_eq!(
            recommended_action(&NotSureReason::TooDark),
            RecommendedAction::EnableTorchAndRetake
        );
        assert_eq!(
            recommended_action(&NotSureReason::HeavyGlare),
            RecommendedAction::DisableFlashAndTilt
        );
        assert!(!can_append_photo(&NotSureReason::HeavyGlare));
        assert!(can_append_photo(&NotSureReason::TornStripAmbiguous {
            possible_variants: Vec::new()
        }));
    }
}
