use std::{
    cell::RefCell,
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
    sync::Arc,
};

use gpui_kit::{HighlightStyle, Hsla, SharedString};

use super::{Palette, RenderCache};

pub(super) type Highlights = Arc<[(Range<usize>, HighlightStyle)]>;
type CachedHighlights = (SharedString, SharedString, [Hsla; 5], Highlights);
const MAX_HIGHLIGHT_CACHE_BYTES: usize = 8 * 1024 * 1024;

pub(super) fn highlight_code(language: &str, code: &str, palette: &Palette) -> Highlights {
    thread_local! {
        static CACHE: RefCell<RenderCache<u64, CachedHighlights>> =
            RefCell::new(RenderCache::new(192, MAX_HIGHLIGHT_CACHE_BYTES));
    }
    let colors = [
        palette.syntax_comment,
        palette.syntax_string,
        palette.syntax_constant,
        palette.syntax_keyword,
        palette.syntax_function,
    ];
    let mut hasher = DefaultHasher::new();
    (language, code).hash(&mut hasher);
    let key = hasher.finish();
    CACHE.with_borrow_mut(|cache| {
        if let Some((lang, source, cached_colors, highlights)) = cache.get_mut(&key) {
            if lang.as_ref() == language && source.as_ref() == code && *cached_colors == colors {
                return highlights.clone();
            }
        }
        let highlights: Highlights = scan_code(language, code, palette).into();
        let bytes = language.len() + code.len() + std::mem::size_of_val(highlights.as_ref());
        if bytes <= MAX_HIGHLIGHT_CACHE_BYTES {
            cache.insert(
                key,
                (language.into(), code.into(), colors, highlights.clone()),
                bytes,
            );
        }
        highlights
    })
}

fn scan_code(language: &str, code: &str, palette: &Palette) -> Vec<(Range<usize>, HighlightStyle)> {
    let language = language.trim().to_ascii_lowercase();
    let (line_comment, block_comments, keywords, constants) = match language.as_str() {
        "rust" | "rs" => (
            "//",
            true,
            "as async await break const continue crate dyn else enum extern fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait type unsafe use where while yield",
            "true false None",
        ),
        "bash" | "sh" | "zsh" | "shell" => (
            "#",
            false,
            "case do done elif else esac fi for function if in select then time until while",
            "true false",
        ),
        "json" => ("", false, "", "true false null"),
        "toml" => ("#", false, "", "true false inf nan"),
        "python" | "py" => (
            "#",
            false,
            "and as assert async await break case class continue def del elif else except finally for from global if import in is lambda match nonlocal not or pass raise return try while with yield",
            "True False None",
        ),
        "javascript" | "js" | "jsx" | "typescript" | "ts" | "tsx" => (
            "//",
            true,
            "abstract as async await break case catch class const continue debugger declare default delete do else enum export extends finally for from function if implements import in infer instanceof interface keyof let new of private protected public readonly return static super switch this throw try type typeof var void while with yield",
            "true false null undefined NaN Infinity",
        ),
        "swift" => (
            "//",
            true,
            "actor as async await break case catch class continue default defer deinit do else enum extension fallthrough for func guard if import in init inout is let mutating nonisolated open operator private protocol public repeat return self Self some static struct subscript super switch throw throws try typealias var where while",
            "true false nil",
        ),
        "sql" => (
            "--",
            true,
            "add all alter and as asc between by case check create cross default delete desc distinct drop else end exists from full group having in index inner insert into is join left like limit not offset on or order outer over partition primary references returning right select set table then union unique update using values view when where with",
            "true false null",
        ),
        "mermaid" => (
            "%%",
            false,
            "flowchart graph sequenceDiagram stateDiagram stateDiagram-v2 classDiagram erDiagram subgraph direction end participant actor as Note alt else opt loop par and classDef class style linkStyle click state",
            "LR RL TB TD BT",
        ),
        _ => return Vec::new(),
    };
    let shell = matches!(language.as_str(), "bash" | "sh" | "zsh" | "shell");
    let rust = matches!(language.as_str(), "rust" | "rs");
    let sql = language == "sql";
    let triple_quotes = matches!(language.as_str(), "py" | "python" | "toml" | "swift");
    let backticks = shell
        || sql
        || matches!(
            language.as_str(),
            "javascript" | "js" | "jsx" | "typescript" | "ts" | "tsx"
        );
    let hyphenated_words = shell || language == "mermaid";
    let is_word = |ch: char| ch.is_alphanumeric() || ch == '_' || (hyphenated_words && ch == '-');
    let is_keyword = |words: &str, word: &str| {
        words.split_ascii_whitespace().any(|keyword| {
            if sql {
                keyword.eq_ignore_ascii_case(word)
            } else {
                keyword == word
            }
        })
    };
    let mut highlights = Vec::new();
    let mut start = 0;
    let mut shell_command = shell;
    while start < code.len() {
        let remaining = &code[start..];
        let first = remaining.chars().next().unwrap();
        let initial_len = first.len_utf8();
        let after_first = &remaining[initial_len..];
        let mut next_shell_command = false;
        let (len, color) = if first.is_whitespace() {
            next_shell_command = shell && (shell_command || first == '\n');
            (initial_len, None)
        } else if !line_comment.is_empty()
            && remaining.starts_with(line_comment)
            && (!shell
                || start == 0
                || code[..start].ends_with(|ch: char| ch.is_whitespace() || ";|&()".contains(ch)))
        {
            (
                remaining.find('\n').unwrap_or(remaining.len()),
                Some(palette.syntax_comment),
            )
        } else if block_comments && remaining.starts_with("/*") {
            (
                remaining[2..]
                    .find("*/")
                    .map_or(remaining.len(), |offset| offset + 4),
                Some(palette.syntax_comment),
            )
        } else if let Some(len) = rust.then(|| rust_raw_string_len(remaining)).flatten() {
            (len, Some(palette.syntax_string))
        } else if first == '"'
            || (first == '\''
                && !matches!(language.as_str(), "json" | "swift")
                && (!rust
                    || after_first.starts_with('\\')
                    || after_first.chars().nth(1) == Some('\'')))
            || (first == '`' && backticks)
        {
            let triple =
                triple_quotes && (remaining.starts_with("\"\"\"") || remaining.starts_with("'''"));
            let quote = &remaining[..if triple { 3 } else { initial_len }];
            let escapes = !sql && !(first == '\'' && (shell || language == "toml"));
            (
                string_len(remaining, quote, escapes, sql),
                Some(palette.syntax_string),
            )
        } else if first.is_ascii_digit()
            || (first == '.' && after_first.starts_with(|ch: char| ch.is_ascii_digit()))
        {
            (number_len(remaining), Some(palette.syntax_constant))
        } else if first.is_alphabetic() || first == '_' {
            let len = remaining.find(|ch| !is_word(ch)).unwrap_or(remaining.len());
            let word = &remaining[..len];
            let rest = remaining[len..].trim_start_matches([' ', '\t']);
            let color = if is_keyword(constants, word) {
                Some(palette.syntax_constant)
            } else if is_keyword(keywords, word) {
                next_shell_command = shell
                    && matches!(
                        word,
                        "do" | "elif" | "else" | "if" | "then" | "until" | "while"
                    );
                Some(palette.syntax_keyword)
            } else if rest.starts_with('(')
                || (rust
                    && rest
                        .strip_prefix('!')
                        .is_some_and(|tail| tail.starts_with(['(', '[', '{'])))
                || (shell_command && !rest.starts_with('='))
            {
                Some(palette.syntax_function)
            } else {
                None
            };
            (len, color)
        } else {
            next_shell_command = shell && matches!(first, ';' | '|' | '&' | '(' | '!');
            (initial_len, None)
        };
        if let Some(color) = color {
            highlights.push((
                start..start + len,
                HighlightStyle {
                    color: Some(color),
                    ..Default::default()
                },
            ));
        }
        // Each branch advances by ASCII delimiters or offsets within a UTF-8 string.
        start += len;
        shell_command = next_shell_command;
    }
    highlights
}

fn rust_raw_string_len(text: &str) -> Option<usize> {
    let tail = text.strip_prefix("br").or_else(|| text.strip_prefix('r'))?;
    let hashes = tail.bytes().take_while(|&byte| byte == b'#').count();
    let body = tail[hashes..].strip_prefix('"')?;
    let end = body.match_indices('"').find_map(|(offset, _)| {
        body[offset + 1..]
            .starts_with(&tail[..hashes])
            .then_some(offset + 1 + hashes)
    });
    Some(end.map_or(text.len(), |end| text.len() - body.len() + end))
}

fn string_len(text: &str, quote: &str, escapes: bool, doubled_quote: bool) -> usize {
    let mut offset = quote.len();
    let mut chars = text[offset..].chars();
    while let Some(ch) = chars.next() {
        if text[offset..].starts_with(quote) {
            if !doubled_quote || !chars.as_str().starts_with(quote) {
                return offset + quote.len();
            }
            chars.next();
            offset += quote.len();
        } else if escapes && ch == '\\' {
            chars.next();
            offset = text.len() - chars.as_str().len();
            continue;
        }
        offset += ch.len_utf8();
    }
    text.len()
}

fn number_len(text: &str) -> usize {
    let bytes = text.as_bytes();
    let digits = |start: usize, radix| {
        bytes[start..]
            .iter()
            .take_while(|&&byte| byte == b'_' || char::from(byte).is_digit(radix))
            .count()
    };
    if let [b'0', base, ..] = bytes {
        let radix = match base {
            b'x' | b'X' => 16,
            b'o' | b'O' => 8,
            b'b' | b'B' => 2,
            _ => 0,
        };
        if radix != 0 {
            return 2 + digits(2, radix);
        }
    }
    let mut end = digits(0, 10);
    if matches!(bytes.get(end..end + 2), Some([b'.', b'0'..=b'9'])) {
        end += 1 + digits(end + 1, 10);
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let mut exponent = end + 1;
        if matches!(bytes.get(exponent), Some(b'+' | b'-')) {
            exponent += 1;
        }
        let len = digits(exponent, 10);
        if len != 0 {
            end = exponent + len;
        }
    }
    end
}

#[cfg(test)]
mod tests {
    use gpui_kit::{
        component::{Theme, ThemeMode},
        TestAppContext,
    };

    use super::*;

    #[gpui_kit::test]
    fn code_highlights_cover_semantic_tokens_and_keep_utf8_boundaries(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);
            let palette = Palette::current(cx);
            let cases = [
                (
                    "rs",
                    "fn 打印() { /* 中文 🦀 */ let n = 0x2a; 打印(\"你好\\\"世界\", 😀, 42, true); }",
                    vec![
                        ("fn", palette.syntax_keyword),
                        ("打印", palette.syntax_function),
                        ("/* 中文 🦀 */", palette.syntax_comment),
                        ("let", palette.syntax_keyword),
                        ("0x2a", palette.syntax_constant),
                        ("打印", palette.syntax_function),
                        ("\"你好\\\"世界\"", palette.syntax_string),
                        ("42", palette.syntax_constant),
                        ("true", palette.syntax_constant),
                    ],
                ),
                (
                    "zsh",
                    "if true; then printf '欢迎'; fi # 中文",
                    vec![
                        ("if", palette.syntax_keyword),
                        ("true", palette.syntax_constant),
                        ("then", palette.syntax_keyword),
                        ("printf", palette.syntax_function),
                        ("'欢迎'", palette.syntax_string),
                        ("fi", palette.syntax_keyword),
                        ("# 中文", palette.syntax_comment),
                    ],
                ),
                (
                    "json",
                    "[\"键\", true, null, -1.25e-2]",
                    vec![
                        ("\"键\"", palette.syntax_string),
                        ("true", palette.syntax_constant),
                        ("null", palette.syntax_constant),
                        ("1.25e-2", palette.syntax_constant),
                    ],
                ),
                (
                    "toml",
                    "enabled = false\nname = '''多行\n# 字符串''' # 注释",
                    vec![
                        ("false", palette.syntax_constant),
                        ("'''多行\n# 字符串'''", palette.syntax_string),
                        ("# 注释", palette.syntax_comment),
                    ],
                ),
                (
                    "py",
                    "def 命名(): return str(True) # 中文",
                    vec![
                        ("def", palette.syntax_keyword),
                        ("命名", palette.syntax_function),
                        ("return", palette.syntax_keyword),
                        ("str", palette.syntax_function),
                        ("True", palette.syntax_constant),
                        ("# 中文", palette.syntax_comment),
                    ],
                ),
                (
                    "tsx",
                    "const x = show(`你好`, .5); // 中文",
                    vec![
                        ("const", palette.syntax_keyword),
                        ("show", palette.syntax_function),
                        ("`你好`", palette.syntax_string),
                        (".5", palette.syntax_constant),
                        ("// 中文", palette.syntax_comment),
                    ],
                ),
                (
                    "swift",
                    "let x = print(\"你好\", nil) // 中文",
                    vec![
                        ("let", palette.syntax_keyword),
                        ("print", palette.syntax_function),
                        ("\"你好\"", palette.syntax_string),
                        ("nil", palette.syntax_constant),
                        ("// 中文", palette.syntax_comment),
                    ],
                ),
                (
                    "MeRmAiD",
                    "flowchart LR\nA[\"输入\"] --> B %% 注释",
                    vec![
                        ("flowchart", palette.syntax_keyword),
                        ("LR", palette.syntax_constant),
                        ("\"输入\"", palette.syntax_string),
                        ("%% 注释", palette.syntax_comment),
                    ],
                ),
                (
                    "SQL",
                    "SELECT count(1), '中''文', NULL -- 注释",
                    vec![
                        ("SELECT", palette.syntax_keyword),
                        ("count", palette.syntax_function),
                        ("1", palette.syntax_constant),
                        ("'中''文'", palette.syntax_string),
                        ("NULL", palette.syntax_constant),
                        ("-- 注释", palette.syntax_comment),
                    ],
                ),
            ];
            for (language, code, expected) in cases {
                let mut previous_end = 0;
                let first = highlight_code(language, code, &palette);
                let copy = String::from(code);
                assert!(Arc::ptr_eq(&first, &highlight_code(language, &copy, &palette)));
                let actual = first.iter()
                    .map(|(range, style)| {
                        assert!(range.start < range.end && range.start >= previous_end);
                        assert!(range.end <= code.len());
                        assert!(code.is_char_boundary(range.start));
                        assert!(code.is_char_boundary(range.end));
                        previous_end = range.end;
                        (&code[range.clone()], style.color.unwrap())
                    })
                    .collect::<Vec<_>>();
                assert_eq!(actual, expected, "{language}");
            }
            assert!(highlight_code("纯文本", "fn 中文", &palette).is_empty());
        });
    }
}
