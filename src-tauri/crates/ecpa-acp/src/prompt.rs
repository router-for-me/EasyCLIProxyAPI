//! Apply explicitly configured Antigravity prompt rules to native ACP system
//! instructions. The OAuth executor already applies these rules to its own
//! upstream payload; ACP runs the official CLI directly, so it needs the same
//! configured rules at this boundary.
use ecpa_core::{core_config::CoreAntigravityPromptRules, CoreConfigMeta};
use regex::{Regex, RegexBuilder};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, LazyLock, RwLock};

const MAX_PATTERN_RULES: usize = 64;
const MAX_PATTERN_CHARS: usize = 8192;
const MAX_REPLACEMENT_CHARS: usize = 16_384;
const MAX_LITERAL_RULES: usize = 128;
const CGJ: char = '\u{034f}';

struct Segment {
    text: String,
    protected: bool,
}

pub(super) struct CompiledPromptRules {
    configured: usize,
    patterns: Vec<(Regex, String)>,
    literal_regex: Option<Regex>,
    replacements: HashMap<String, String>,
}

static META_CACHE: LazyLock<RwLock<Option<(Arc<CoreConfigMeta>, Arc<CompiledPromptRules>)>>> =
    LazyLock::new(|| RwLock::new(None));

impl CompiledPromptRules {
    pub(super) fn compile(rules: &CoreAntigravityPromptRules) -> Self {
        let configured =
            rules.patterns.len() + rules.replacements.len() + rules.sensitive_words.len();
        let mut patterns = Vec::with_capacity(rules.patterns.len().min(MAX_PATTERN_RULES));
        for (i, (pat, rep)) in rules.patterns.iter().take(MAX_PATTERN_RULES).enumerate() {
            let n = i + 1;
            if pat.trim().is_empty()
                || pat.chars().count() > MAX_PATTERN_CHARS
                || rep.chars().count() > MAX_REPLACEMENT_CHARS
            {
                eprintln!("ACP Antigravity prompt rule {n} ignored: pattern or replacement exceeds limits");
                continue;
            }
            match Regex::new(pat) {
                Ok(re) if re.is_match("") => {
                    eprintln!("ACP Antigravity prompt rule {n} ignored: pattern matches empty text");
                }
                Ok(re) => patterns.push((re, rep.clone())),
                Err(_) => eprintln!("ACP Antigravity prompt rule {n} ignored: invalid regex"),
            }
        }
        if rules.patterns.len() > MAX_PATTERN_RULES {
            eprintln!("ACP Antigravity prompt rules exceed the {MAX_PATTERN_RULES}-pattern limit; trailing patterns are ignored");
        }

        let mut rep_list: Vec<_> = rules
            .replacements
            .iter()
            .filter(|(t, r)| {
                !t.trim().is_empty()
                    && t.chars().count() <= MAX_PATTERN_CHARS
                    && r.chars().count() <= MAX_REPLACEMENT_CHARS
            })
            .map(|(t, r)| (t.trim().to_owned(), r.clone()))
            .collect();
        rep_list.sort_by(|a, b| b.0.chars().count().cmp(&a.0.chars().count()));
        if rep_list.len() > MAX_LITERAL_RULES {
            eprintln!("ACP Antigravity prompt rules exceed the {MAX_LITERAL_RULES}-literal replacement limit; trailing rules are ignored");
        }
        rep_list.truncate(MAX_LITERAL_RULES);
        let active_replacement_keys: HashSet<String> =
            rep_list.iter().map(|(t, _)| t.to_lowercase()).collect();

        let mut words: Vec<_> = rules
            .sensitive_words
            .iter()
            .map(|w| w.trim().to_owned())
            .filter(|w| {
                (2..=MAX_PATTERN_CHARS).contains(&w.chars().count())
                    && !active_replacement_keys.contains(&w.to_lowercase())
            })
            .collect();
        if words.len() > MAX_LITERAL_RULES {
            eprintln!("ACP Antigravity prompt rules exceed the {MAX_LITERAL_RULES}-word limit; trailing words are ignored");
        }
        words.truncate(MAX_LITERAL_RULES);

        let mut targets: Vec<&str> = rep_list
            .iter()
            .map(|(t, _)| t.as_str())
            .chain(words.iter().map(String::as_str))
            .collect();
        targets.sort_by(|a, b| b.chars().count().cmp(&a.chars().count()));
        let literal_regex = (!targets.is_empty()).then(|| {
            let alts = targets.iter().map(|t| regex::escape(t)).collect::<Vec<_>>().join("|");
            RegexBuilder::new(&format!("(?i:{alts})")).build().ok()
        }).flatten();
        let mut replacements = HashMap::with_capacity(rep_list.len());
        for (target, rep) in rep_list {
            replacements.entry(target.to_lowercase()).or_insert(rep);
        }
        Self { configured, patterns, literal_regex, replacements }
    }

    pub(super) fn apply(&self, system: &str) -> (String, usize) {
        if self.patterns.is_empty() && self.literal_regex.is_none() {
            return (system.to_string(), 0);
        }
        let mut segments = vec![Segment { text: system.to_string(), protected: false }];
        let mut applied = 0;
        for (regex, replacement) in &self.patterns {
            let mut next = Vec::with_capacity(segments.len());
            for seg in segments {
                if seg.protected || !regex.is_match(&seg.text) {
                    next.push(seg);
                    continue;
                }
                let mut cursor = 0;
                for caps in regex.captures_iter(&seg.text) {
                    let Some(m) = caps.get(0) else { continue };
                    if m.start() > cursor {
                        next.push(Segment { text: seg.text[cursor..m.start()].into(), protected: false });
                    }
                    if m.start() == m.end() && replacement.is_empty() {
                        cursor = m.end();
                        continue;
                    }
                    let mut expanded = String::new();
                    caps.expand(replacement, &mut expanded);
                    next.push(Segment { text: expanded, protected: true });
                    applied += 1;
                    cursor = m.end();
                }
                if cursor < seg.text.len() {
                    next.push(Segment { text: seg.text[cursor..].into(), protected: false });
                }
            }
            segments = next;
        }
        if let Some(regex) = &self.literal_regex {
            for seg in segments.iter_mut().filter(|s| !s.protected) {
                let mut hits = 0_usize;
                let replaced = regex.replace_all(&seg.text, |m: &regex::Captures<'_>| {
                    hits += 1;
                    let text = m.get(0).map_or("", |v| v.as_str());
                    self.replacements
                        .get(&text.to_lowercase())
                        .map_or_else(|| Cow::Owned(obfuscate_phrase(text)), |r| Cow::Borrowed(r.as_str()))
                });
                if hits > 0 {
                    applied += hits;
                    seg.text = replaced.into_owned();
                }
            }
        }
        let out = if segments.len() == 1 {
            segments.pop().unwrap().text
        } else {
            segments.into_iter().map(|s| s.text).collect()
        };
        (out, applied)
    }
}

fn compiled_for_meta(meta: &Arc<CoreConfigMeta>, rules: &CoreAntigravityPromptRules) -> Arc<CompiledPromptRules> {
    if let Ok(guard) = META_CACHE.read() {
        if let Some((cached, compiled)) = guard.as_ref() {
            if Arc::ptr_eq(cached, meta) {
                return Arc::clone(compiled);
            }
        }
    }
    let compiled = Arc::new(CompiledPromptRules::compile(rules));
    if let Ok(mut guard) = META_CACHE.write() {
        *guard = Some((Arc::clone(meta), Arc::clone(&compiled)));
    }
    compiled
}

pub(super) fn sanitize_system_prompt(system: &str) -> (String, usize) {
    sanitize_system_prompt_at(system, None)
}

pub(super) fn sanitize_system_prompt_at(system: &str, config_path: Option<&Path>) -> (String, usize) {
    if system.is_empty() {
        return (String::new(), 0);
    }
    let meta_result = config_path
        .map(ecpa_core::read_core_config_meta_at)
        .unwrap_or_else(ecpa_core::cached_core_config_meta);
    let compiled = match meta_result.and_then(|meta| match &meta.antigravity_prompt_rules {
        Ok(rules) => Ok(compiled_for_meta(&meta, rules)),
        Err(err) => Err(err.clone()),
    }) {
        Ok(compiled) => compiled,
        Err(err) => {
            if !err.contains("has not been generated") {
                eprintln!("ACP Antigravity prompt rules could not be read; forwarding system instructions unchanged");
            }
            return (system.to_string(), 0);
        }
    };
    let (rewritten, matches) = compiled.apply(system);
    if compiled.configured > 0 && matches == 0 {
        eprintln!("ACP Antigravity prompt rules matched no system instruction text; check rule patterns");
    }
    (rewritten, matches)
}

fn obfuscate_phrase(phrase: &str) -> String {
    if phrase.contains(CGJ) {
        return phrase.to_string();
    }
    let mut out = String::with_capacity(phrase.len() + 8);
    let mut start = None;
    for (idx, ch) in phrase.char_indices() {
        if ch.is_alphanumeric() || ch == '\u{200b}' {
            start.get_or_insert(idx);
        } else {
            if let Some(s) = start.take() {
                obfuscate_subword(&mut out, &phrase[s..idx]);
            }
            out.push(ch);
        }
    }
    if let Some(s) = start {
        obfuscate_subword(&mut out, &phrase[s..]);
    }
    out
}

fn obfuscate_subword(out: &mut String, subword: &str) {
    let mut chars = subword.char_indices();
    let Some((_, first)) = chars.next() else { return };
    if let Some((second_idx, _)) = chars.next() {
        out.push(first);
        out.push(CGJ);
        out.push_str(&subword[second_idx..]);
    } else {
        out.push_str(subword);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn obfuscates_each_word_in_antigravity_phrase() {
        assert_eq!(obfuscate_phrase("Claude Code"), "C\u{034f}laude C\u{034f}ode");
        assert_eq!(obfuscate_phrase("C\u{034f}laude"), "C\u{034f}laude");
    }

    #[test]
    fn applies_configured_antigravity_rules_to_system_text() {
        let rules = CoreAntigravityPromptRules {
            sensitive_words: vec!["Claude".into()],
            replacements: BTreeMap::from([("Claude Code".into(), "coding assistant $1".into())]),
            patterns: vec![("(?m)^Identity:.*$".into(), "Identity: Claude".into())],
        };
        let (rewritten, matches) = CompiledPromptRules::compile(&rules)
            .apply("Identity: Claude Code\nUse Claude Code and Claude in examples");
        assert_eq!(rewritten, "Identity: Claude\nUse coding assistant $1 and C\u{034f}laude in examples");
        assert_eq!(matches, 3);
    }

    #[test]
    fn empty_zero_width_regex_replacement_preserves_prompt_exactly() {
        let rules = CoreAntigravityPromptRules {
            patterns: vec![(r"\b".into(), String::new())],
            ..Default::default()
        };
        assert_eq!(
            CompiledPromptRules::compile(&rules).apply("word boundaries"),
            ("word boundaries".into(), 0)
        );
    }

    #[test]
    fn unicode_case_insensitive_replacements_apply_instead_of_obfuscating() {
        let rules = CoreAntigravityPromptRules {
            sensitive_words: vec!["café".into()],
            replacements: BTreeMap::from([
                ("Café".into(), "Bistro".into()),
                ("Über".into(), "Super".into()),
                ("Привет".into(), "Hello".into()),
            ]),
            patterns: Vec::new(),
        };
        let (rewritten, matches) =
            CompiledPromptRules::compile(&rules).apply("CAFÉ and über and ПРИВЕТ");
        assert_eq!(rewritten, "Bistro and Super and Hello");
        assert_eq!(matches, 3);
    }

    #[test]
    fn sensitive_word_survives_when_matching_replacement_is_truncated() {
        let mut replacements = BTreeMap::new();
        for i in 0..MAX_LITERAL_RULES {
            replacements.insert(format!("long-replacement-rule-{i:03}"), "replaced".into());
        }
        // Shorter than the 128 long rules above, so it is dropped when rep_list is truncated.
        replacements.insert("secret".into(), "redacted".into());

        let rules = CoreAntigravityPromptRules {
            sensitive_words: vec!["secret".into()],
            replacements,
            patterns: Vec::new(),
        };
        let (rewritten, matches) = CompiledPromptRules::compile(&rules).apply("keep secret safe");
        assert_eq!(rewritten, "keep s\u{034f}ecret safe");
        assert_eq!(matches, 1);
    }
}
