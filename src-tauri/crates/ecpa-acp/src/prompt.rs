//! Apply explicitly configured Antigravity prompt rules to native ACP system
//! instructions. The OAuth executor already applies these rules to its own
//! upstream payload; ACP runs the official CLI directly, so it needs the same
//! configured rules at this boundary.

use regex::{Regex, RegexBuilder};

const MAX_PATTERN_RULES: usize = 64;
const MAX_PATTERN_CHARS: usize = 8192;
const MAX_REPLACEMENT_CHARS: usize = 16_384;
const MAX_LITERAL_RULES: usize = 128;
const CGJ: char = '\u{034f}';

struct Segment {
    text: String,
    protected: bool,
}

pub(super) fn sanitize_system_prompt(system: &str) -> (String, usize) {
    if system.is_empty() {
        return (String::new(), 0);
    }
    let rules = match ecpa_core::core_config::read_core_antigravity_prompt_rules() {
        Ok(rules) => rules,
        Err(error) if error.contains("has not been generated") => {
            return (system.to_string(), 0);
        }
        Err(_) => {
            eprintln!(
                "ACP Antigravity prompt rules could not be read; forwarding system instructions unchanged"
            );
            return (system.to_string(), 0);
        }
    };
    let configured = rules.patterns.len() + rules.replacements.len() + rules.sensitive_words.len();
    let (rewritten, matches) = apply_rules(system, &rules);
    if configured > 0 && matches == 0 {
        eprintln!(
            "ACP Antigravity prompt rules matched no system instruction text; check rule patterns"
        );
    }
    (rewritten, matches)
}

fn apply_rules(
    system: &str,
    rules: &ecpa_core::core_config::CoreAntigravityPromptRules,
) -> (String, usize) {
    let mut segments = vec![Segment {
        text: system.to_string(),
        protected: false,
    }];
    let mut applied = 0;

    for (index, (pattern, replacement)) in rules.patterns.iter().take(MAX_PATTERN_RULES).enumerate()
    {
        if pattern.trim().is_empty()
            || pattern.chars().count() > MAX_PATTERN_CHARS
            || replacement.chars().count() > MAX_REPLACEMENT_CHARS
        {
            eprintln!(
                "ACP Antigravity prompt rule {} ignored: pattern or replacement exceeds limits",
                index + 1
            );
            continue;
        }
        let regex = match Regex::new(pattern) {
            Ok(regex) => regex,
            Err(_) => {
                eprintln!(
                    "ACP Antigravity prompt rule {} ignored: invalid regex",
                    index + 1
                );
                continue;
            }
        };
        if regex.is_match("") {
            eprintln!(
                "ACP Antigravity prompt rule {} ignored: pattern matches empty text",
                index + 1
            );
            continue;
        }
        let mut next = Vec::new();
        for segment in segments {
            if segment.protected || !regex.is_match(&segment.text) {
                next.push(segment);
                continue;
            }
            let mut cursor = 0;
            for captures in regex.captures_iter(&segment.text) {
                let Some(matched) = captures.get(0) else {
                    continue;
                };
                if matched.start() > cursor {
                    next.push(Segment {
                        text: segment.text[cursor..matched.start()].to_string(),
                        protected: false,
                    });
                }
                if matched.start() == matched.end() && replacement.is_empty() {
                    cursor = matched.end();
                    continue;
                }
                let mut expanded = String::new();
                captures.expand(replacement, &mut expanded);
                next.push(Segment {
                    text: expanded,
                    protected: true,
                });
                applied += 1;
                cursor = matched.end();
            }
            if cursor < segment.text.len() {
                next.push(Segment {
                    text: segment.text[cursor..].to_string(),
                    protected: false,
                });
            }
        }
        segments = next;
    }
    if rules.patterns.len() > MAX_PATTERN_RULES {
        eprintln!("ACP Antigravity prompt rules exceed the {MAX_PATTERN_RULES}-pattern limit; trailing patterns are ignored");
    }

    let mut replacements = rules
        .replacements
        .iter()
        .filter(|(target, replacement)| {
            !target.trim().is_empty()
                && target.chars().count() <= MAX_PATTERN_CHARS
                && replacement.chars().count() <= MAX_REPLACEMENT_CHARS
        })
        .map(|(target, replacement)| (target.trim().to_owned(), replacement.clone()))
        .collect::<Vec<_>>();
    replacements.sort_by(|left, right| right.0.chars().count().cmp(&left.0.chars().count()));
    if rules.replacements.len() > MAX_LITERAL_RULES {
        eprintln!("ACP Antigravity prompt rules exceed the {MAX_LITERAL_RULES}-literal replacement limit; trailing rules are ignored");
    }

    let mut words = rules
        .sensitive_words
        .iter()
        .map(|word| word.trim().to_owned())
        .filter(|word| {
            word.chars().count() >= 2
                && word.chars().count() <= MAX_PATTERN_CHARS
                && !replacements
                    .iter()
                    .any(|(target, _)| target.eq_ignore_ascii_case(word))
        })
        .collect::<Vec<_>>();
    if words.len() > MAX_LITERAL_RULES {
        eprintln!("ACP Antigravity prompt rules exceed the {MAX_LITERAL_RULES}-word limit; trailing words are ignored");
    }
    words.truncate(MAX_LITERAL_RULES);
    let mut targets = replacements
        .iter()
        .take(MAX_LITERAL_RULES)
        .map(|(target, _)| target.as_str())
        .chain(words.iter().map(String::as_str))
        .collect::<Vec<_>>();
    targets.sort_by(|left, right| right.chars().count().cmp(&left.chars().count()));
    if !targets.is_empty() {
        let alternatives = targets
            .iter()
            .map(|target| regex::escape(target))
            .collect::<Vec<_>>()
            .join("|");
        if let Ok(regex) = RegexBuilder::new(&format!("(?i:{alternatives})")).build() {
            for segment in &mut segments {
                if segment.protected || !regex.is_match(&segment.text) {
                    continue;
                }
                applied += regex.find_iter(&segment.text).count();
                segment.text = regex
                    .replace_all(&segment.text, |matched: &regex::Captures<'_>| {
                        let text = matched.get(0).map_or("", |value| value.as_str());
                        if let Some((_, replacement)) = replacements
                            .iter()
                            .take(MAX_LITERAL_RULES)
                            .find(|(target, _)| target.eq_ignore_ascii_case(text))
                        {
                            return replacement.clone();
                        }
                        obfuscate_phrase(text)
                    })
                    .into_owned();
            }
        }
    }

    (
        segments.into_iter().map(|segment| segment.text).collect(),
        applied,
    )
}

fn obfuscate_phrase(phrase: &str) -> String {
    if phrase.contains(CGJ) {
        return phrase.to_string();
    }
    let mut output = String::with_capacity(phrase.len() + 8);
    let mut word_start = None;
    for (index, character) in phrase.char_indices() {
        if character.is_alphanumeric() || character == '\u{200b}' {
            word_start.get_or_insert(index);
            continue;
        }
        if let Some(start) = word_start.take() {
            obfuscate_subword(&mut output, &phrase[start..index]);
        }
        output.push(character);
    }
    if let Some(start) = word_start {
        obfuscate_subword(&mut output, &phrase[start..]);
    }
    if output == phrase {
        phrase.to_string()
    } else {
        output
    }
}

fn obfuscate_subword(output: &mut String, subword: &str) {
    let mut characters = subword.char_indices();
    let Some((_, first)) = characters.next() else {
        return;
    };
    let Some((second_index, _)) = characters.next() else {
        output.push_str(subword);
        return;
    };
    output.push(first);
    output.push(CGJ);
    output.push_str(&subword[second_index..]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obfuscates_each_word_in_antigravity_phrase() {
        assert_eq!(
            obfuscate_phrase("Claude Code"),
            "C\u{034f}laude C\u{034f}ode"
        );
        assert_eq!(obfuscate_phrase("C\u{034f}laude"), "C\u{034f}laude");
    }

    #[test]
    fn applies_configured_antigravity_rules_to_system_text() {
        let rules = ecpa_core::core_config::CoreAntigravityPromptRules {
            sensitive_words: vec!["Claude".into()],
            replacements: std::collections::BTreeMap::from([(
                "Claude Code".into(),
                "coding assistant $1".into(),
            )]),
            patterns: vec![("(?m)^Identity:.*$".into(), "Identity: Claude".into())],
        };
        let (rewritten, matches) = apply_rules(
            "Identity: Claude Code\nUse Claude Code and Claude in examples",
            &rules,
        );
        assert_eq!(
            rewritten,
            "Identity: Claude\nUse coding assistant $1 and C\u{034f}laude in examples"
        );
        assert_eq!(matches, 3);
    }

    #[test]
    fn empty_zero_width_regex_replacement_preserves_prompt_exactly() {
        let rules = ecpa_core::core_config::CoreAntigravityPromptRules {
            patterns: vec![(r"\b".into(), String::new())],
            ..Default::default()
        };
        let (rewritten, matches) = apply_rules("word boundaries", &rules);
        assert_eq!(rewritten, "word boundaries");
        assert_eq!(matches, 0);
    }
}
