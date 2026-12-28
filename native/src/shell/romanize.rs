// lyric readings, all offline, chinese as pinyin under each character and hangul, kana and cyrillic spelled out as a line underneath
// kanji need a 50 mb dictionary to be read, so a line that has any is left as it is

use mochy_core::lyrics::models::{Lyrics, Ruby};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Script {
    Latin,
    Japanese,
    Korean,
    Chinese,
    Cyrillic,
}

// detects the dominant non-latin script across the whole song so a kanji-only line in a japanese song isn't read as chinese
pub fn detect_script(lines: &[String]) -> Script {
    let (mut kana, mut hangul, mut han, mut cyrillic) = (0usize, 0usize, 0usize, 0usize);
    for line in lines {
        for c in line.chars() {
            let u = c as u32;
            if (0x3040..=0x30FF).contains(&u) {
                kana += 1;
            } else if (0xAC00..=0xD7A3).contains(&u) {
                hangul += 1;
            } else if (0x4E00..=0x9FFF).contains(&u) || (0x3400..=0x4DBF).contains(&u) {
                han += 1;
            } else if (0x0400..=0x04FF).contains(&u) {
                cyrillic += 1;
            }
        }
    }
    if kana >= 3 {
        Script::Japanese
    } else if hangul >= 3 {
        Script::Korean
    } else if han >= 3 {
        Script::Chinese
    } else if cyrillic >= 3 {
        Script::Cyrillic
    } else {
        Script::Latin
    }
}

fn is_han(c: char) -> bool {
    matches!(c as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF)
}

// fast offline romanisation for hangul, kana and cyrillic, none if the line is already latin or comes out unchanged
pub fn romanize_offline(text: &str, script: Script) -> Option<String> {
    let out = match script {
        Script::Korean => romanize_hangul(text),
        Script::Japanese if !text.chars().any(is_han) => romanize_kana(text),
        Script::Cyrillic => romanize_cyrillic(text),
        _ => return None,
    };
    let trimmed = out.trim();
    if trimmed.is_empty() || trimmed == text.trim() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

// every line's reading, a provider's own romanisation (ttml x-roman) is kept and the rest are worked out here
pub fn populate_romanisation(lyrics: &mut Lyrics) {
    let texts: Vec<String> = lyrics.lines.iter().map(|l| l.text.clone()).collect();
    let script = detect_script(&texts);
    for line in lyrics.lines.iter_mut() {
        if script == Script::Chinese {
            let ruby = pinyin_ruby(&line.text);
            if !ruby.is_empty() {
                line.sub_line = Some(reading_line(&line.text, &ruby));
                line.ruby = ruby;
            }
        } else if line.sub_line.as_deref().is_none_or(|s| s.trim().is_empty()) {
            line.sub_line = romanize_offline(&line.text, script);
        }
    }
}

fn pinyin_ruby(text: &str) -> Vec<Ruby> {
    use pinyin::ToPinyin;
    text.char_indices()
        .filter(|(_, c)| is_han(*c))
        .filter_map(|(at, c)| c.to_pinyin().map(|p| Ruby { start: at, end: at + c.len_utf8(), text: p.plain().to_string() }))
        .collect()
}

// the line read out, each word with a reading swapped for it and anything else (latin words) kept as it is
fn reading_line(text: &str, ruby: &[Ruby]) -> String {
    let mut out = String::new();
    let mut at = 0;
    for token in ruby {
        if token.start > at {
            out.push_str(&text[at..token.start.min(text.len())]);
        }
        if !out.is_empty() && !out.ends_with(char::is_whitespace) {
            out.push(' ');
        }
        out.push_str(&token.text);
        at = at.max(token.end);
    }
    if at < text.len() {
        out.push_str(&text[at..]);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

// revised romanization of korean via unicode hangul syllable decomposition
fn romanize_hangul(text: &str) -> String {
    const INITIAL: [&str; 19] = ["g", "kk", "n", "d", "tt", "r", "m", "b", "pp", "s", "ss", "", "j", "jj", "ch", "k", "t", "p", "h"];
    const MEDIAL: [&str; 21] = [
        "a", "ae", "ya", "yae", "eo", "e", "yeo", "ye", "o", "wa", "wae", "oe", "yo", "u", "wo", "we", "wi", "yu", "eu", "ui", "i",
    ];
    const FINAL: [&str; 28] = [
        "", "k", "k", "k", "n", "n", "n", "t", "l", "k", "m", "p", "l", "l", "p", "l", "m", "p", "p", "t", "t", "ng", "t", "t", "k", "t", "p", "t",
    ];

    let mut out = String::with_capacity(text.len() * 2);
    let mut prev_hangul = false;
    for ch in text.chars() {
        let u = ch as u32;
        if (0xAC00..=0xD7A3).contains(&u) {
            let idx = (u - 0xAC00) as usize;
            let ini = idx / (21 * 28);
            let med = (idx / 28) % 21;
            let fin = idx % 28;
            if prev_hangul && INITIAL[ini].is_empty() && !out.ends_with(['a', 'e', 'i', 'o', 'u']) {
                // vowel-initial syllable after consonant flows naturally
            }
            out.push_str(INITIAL[ini]);
            out.push_str(MEDIAL[med]);
            out.push_str(FINAL[fin]);
            prev_hangul = true;
        } else {
            out.push(ch);
            prev_hangul = false;
        }
    }
    out
}

// hepburn romanisation for hiragana and katakana (handles digraphs, small tsu gemination, and long vowel marks)
fn romanize_kana(text: &str) -> String {
    // normalize katakana to hiragana so one table handles both scripts
    let chars: Vec<char> = text
        .chars()
        .map(|c| {
            let u = c as u32;
            if (0x30A1..=0x30F6).contains(&u) {
                char::from_u32(u - 0x60).unwrap_or(c)
            } else {
                c
            }
        })
        .collect();

    let mut out = String::with_capacity(text.len() * 2);
    let mut i = 0;
    let mut geminate = false;
    while i < chars.len() {
        let c = chars[i];
        if c == 'っ' {
            geminate = true;
            i += 1;
            continue;
        }
        if c == 'ー' {
            if let Some(last) = out.chars().last() {
                if matches!(last, 'a' | 'i' | 'u' | 'e' | 'o') {
                    out.push(last);
                }
            }
            i += 1;
            continue;
        }
        let next = chars.get(i + 1).copied();
        let pair = next.and_then(|n| kana_digraph(c, n));
        let rom = if let Some(p) = pair {
            i += 2;
            Some(p)
        } else {
            i += 1;
            kana_single(c)
        };
        if let Some(s) = rom {
            if geminate {
                if let Some(first) = s.chars().next() {
                    if first.is_ascii_alphabetic() {
                        out.push(if s.starts_with("ch") { 't' } else { first });
                    }
                }
                geminate = false;
            }
            out.push_str(s);
        } else {
            geminate = false;
            out.push(c);
        }
    }
    out
}

fn kana_digraph(a: char, b: char) -> Option<&'static str> {
    Some(match (a, b) {
        ('き', 'ゃ') => "kya", ('き', 'ゅ') => "kyu", ('き', 'ょ') => "kyo",
        ('し', 'ゃ') => "sha", ('し', 'ゅ') => "shu", ('し', 'ょ') => "sho",
        ('ち', 'ゃ') => "cha", ('ち', 'ゅ') => "chu", ('ち', 'ょ') => "cho",
        ('に', 'ゃ') => "nya", ('に', 'ゅ') => "nyu", ('に', 'ょ') => "nyo",
        ('ひ', 'ゃ') => "hya", ('ひ', 'ゅ') => "hyu", ('ひ', 'ょ') => "hyo",
        ('み', 'ゃ') => "mya", ('み', 'ゅ') => "myu", ('み', 'ょ') => "myo",
        ('り', 'ゃ') => "rya", ('り', 'ゅ') => "ryu", ('り', 'ょ') => "ryo",
        ('ぎ', 'ゃ') => "gya", ('ぎ', 'ゅ') => "gyu", ('ぎ', 'ょ') => "gyo",
        ('じ', 'ゃ') => "ja",  ('じ', 'ゅ') => "ju",  ('じ', 'ょ') => "jo",
        ('び', 'ゃ') => "bya", ('び', 'ゅ') => "byu", ('び', 'ょ') => "byo",
        ('ぴ', 'ゃ') => "pya", ('ぴ', 'ゅ') => "pyu", ('ぴ', 'ょ') => "pyo",
        ('ふ', 'ぁ') => "fa",  ('ふ', 'ぃ') => "fi",  ('ふ', 'ぇ') => "fe", ('ふ', 'ぉ') => "fo",
        ('て', 'ぃ') => "ti",  ('で', 'ぃ') => "di",  ('ゔ', 'ぁ') => "va", ('ゔ', 'ぃ') => "vi",
        _ => return None,
    })
}

fn kana_single(c: char) -> Option<&'static str> {
    Some(match c {
        'あ' | 'ぁ' => "a",  'い' | 'ぃ' => "i",  'う' | 'ぅ' => "u",  'え' | 'ぇ' => "e",  'お' | 'ぉ' => "o",
        'か' => "ka", 'き' => "ki", 'く' => "ku", 'け' => "ke", 'こ' => "ko",
        'さ' => "sa", 'し' => "shi",'す' => "su", 'せ' => "se", 'そ' => "so",
        'た' => "ta", 'ち' => "chi",'つ' => "tsu",'て' => "te", 'と' => "to",
        'な' => "na", 'に' => "ni", 'ぬ' => "nu", 'ね' => "ne", 'の' => "no",
        'は' => "ha", 'ひ' => "hi", 'ふ' => "fu", 'へ' => "he", 'ほ' => "ho",
        'ま' => "ma", 'み' => "mi", 'む' => "mu", 'め' => "me", 'も' => "mo",
        'や' | 'ゃ' => "ya", 'ゆ' | 'ゅ' => "yu", 'よ' | 'ょ' => "yo",
        'ら' => "ra", 'り' => "ri", 'る' => "ru", 'れ' => "re", 'ろ' => "ro",
        'わ' | 'ゎ' => "wa", 'ゐ' => "wi", 'ゑ' => "we", 'を' => "wo", 'ん' => "n",
        'が' => "ga", 'ぎ' => "gi", 'ぐ' => "gu", 'げ' => "ge", 'ご' => "go",
        'ざ' => "za", 'じ' => "ji", 'ず' => "zu", 'ぜ' => "ze", 'ぞ' => "zo",
        'だ' => "da", 'ぢ' => "ji", 'づ' => "zu", 'で' => "de", 'ど' => "do",
        'ば' => "ba", 'び' => "bi", 'ぶ' => "bu", 'べ' => "be", 'ぼ' => "bo",
        'ぱ' => "pa", 'ぴ' => "pi", 'ぷ' => "pu", 'ぺ' => "pe", 'ぽ' => "po",
        'ゔ' => "vu",
        _ => return None,
    })
}

fn romanize_cyrillic(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    for c in text.chars() {
        let lower = c.to_lowercase().next().unwrap_or(c);
        let upper = c.is_uppercase();
        let mapped = match lower {
            'а' => Some("a"),  'б' => Some("b"),  'в' => Some("v"),  'г' => Some("g"),  'д' => Some("d"),
            'е' => Some("e"),  'ё' => Some("yo"), 'ж' => Some("zh"), 'з' => Some("z"),  'и' => Some("i"),
            'й' => Some("y"),  'к' => Some("k"),  'л' => Some("l"),  'м' => Some("m"),  'н' => Some("n"),
            'о' => Some("o"),  'п' => Some("p"),  'р' => Some("r"),  'с' => Some("s"),  'т' => Some("t"),
            'у' => Some("u"),  'ф' => Some("f"),  'х' => Some("kh"), 'ц' => Some("ts"), 'ч' => Some("ch"),
            'ш' => Some("sh"), 'щ' => Some("shch"), 'ъ' => Some(""), 'ы' => Some("y"),  'ь' => Some(""),
            'э' => Some("e"),  'ю' => Some("yu"), 'я' => Some("ya"), 'і' => Some("i"),  'ї' => Some("yi"),
            'є' => Some("ye"), 'ґ' => Some("g"),
            _ => None,
        };
        match mapped {
            Some(s) if upper && !s.is_empty() => {
                let mut chs = s.chars();
                if let Some(first) = chs.next() {
                    out.push(first.to_ascii_uppercase());
                    out.push_str(chs.as_str());
                }
            }
            Some(s) => out.push_str(s),
            None => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn romanizes_hangul_and_kana_cleanly() {
        assert_eq!(romanize_offline("사랑해", Script::Korean).as_deref(), Some("saranghae"));
        assert_eq!(romanize_offline("ダーリン もう", Script::Japanese).as_deref(), Some("daarin mou"));
        assert_eq!(romanize_offline("Привет", Script::Cyrillic).as_deref(), Some("Privet"));
    }

    #[test]
    fn chinese_gets_pinyin_per_character() {
        let ruby = pinyin_ruby("我爱你");
        assert_eq!(ruby.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["wo", "ai", "ni"]);
        assert_eq!(reading_line("我爱你", &ruby), "wo ai ni");
    }

    #[test]
    fn a_line_with_kanji_is_not_half_read() {
        assert_eq!(romanize_offline("君はほんとに", Script::Japanese), None);
    }

    #[test]
    fn detects_japanese_even_with_kanji() {
        let lines = vec!["ダーリンもう離さないで".to_string(), "味気ない世界も悪くない".to_string()];
        assert_eq!(detect_script(&lines), Script::Japanese);
    }
}
