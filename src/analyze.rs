//! Lightweight lexical analysis of opensips.cfg documents.
//!
//! Not a grammar: a comment/string-aware scanner good enough for
//! completion, symbols and go-to-definition.  Full-fidelity semantic
//! validation is delegated to `opensips -C` (see `diag`).

use regex::Regex;
use std::borrow::Cow;
use std::ops::Range;
use std::sync::OnceLock;

/// A named item found in a cfg document, with its position.
#[derive(Debug, Clone, PartialEq)]
pub struct Located {
    /// Item name (module base name, route name, ...).
    pub name: String,
    /// 0-based line of the item's name.
    pub line: u32,
    /// 0-based start column of the name.
    pub col: u32,
}

/// What a byte of a configuration is part of.
#[derive(Clone, Copy, PartialEq)]
pub enum Class {
    /// Statements, names and everything else the parser acts on.
    Code,
    /// A string of either quote, the quotes included.
    Str,
    /// A `#` or a block comment.
    Comment,
    /// The inside of `$(...)` or `$name(...)`: cfg.lex reads it in
    /// state SCRIPTVARS as part of one SCRIPTVAR token while a
    /// parenthesis is open, so a brace, `#` or quote in there is
    /// variable text, never code, a comment or a string.
    ScriptVar,
}

/// Per-byte classification: code, string interior, comment, or
/// script-variable interior.
pub(crate) fn classify(text: &str) -> Vec<Class> {
    scan(text).0
}

/// What a cursor before byte offset `at` stands in: what the text before
/// it opens and has not closed. A `#` comment runs to its newline, so the
/// end of that line is still in it; a nested block comment ends only at
/// the `*/` that brings its depth back to zero.
pub fn open_at(text: &str, at: usize) -> Class {
    match text.get(..at.min(text.len())) {
        Some(before) => scan(before).1,
        None => Class::Code,
    }
}

/// `text` with each comment byte replaced by a space, so an offset in
/// the copy is the same offset in `text`; `text` itself when it holds no
/// comment. `cfg.lex:738-748` drops a comment wherever a token may stand,
/// so a pattern spanning tokens is matched on this.
fn without_comments<'a>(text: &'a str, classes: &[Class]) -> Cow<'a, str> {
    if !classes.contains(&Class::Comment) {
        return Cow::Borrowed(text);
    }
    let mut b = text.as_bytes().to_vec();
    for (byte, class) in b.iter_mut().zip(classes) {
        if *class == Class::Comment {
            *byte = b' ';
        }
    }
    Cow::Owned(String::from_utf8(b).expect("a comment starts and ends at ASCII characters"))
}

/// [`classify`] plus what the scanner is still inside when the text
/// runs out: `Code` when everything it opened was closed.
fn scan(text: &str) -> (Vec<Class>, Class) {
    let b = text.as_bytes();
    let mut out = vec![Class::Code; b.len()];
    let mut open = Class::Code;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'#' => {
                while i < b.len() && b[i] != b'\n' {
                    out[i] = Class::Comment;
                    i += 1;
                }
                if i == b.len() {
                    open = Class::Comment;
                }
            }
            // block comments NEST: cfg.lex counts `comment_nest` up on
            // every `/*` inside one and leaves only back at zero
            b'/' if i + 1 < b.len() && b[i + 1] == b'*' => {
                let mut depth = 0usize;
                while i < b.len() {
                    if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                        depth += 1;
                    } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                        depth -= 1;
                    } else {
                        out[i] = Class::Comment;
                        i += 1;
                        continue;
                    }
                    out[i] = Class::Comment;
                    out[i + 1] = Class::Comment;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                }
                if depth > 0 {
                    open = Class::Comment;
                }
            }
            b'$' => match script_var_open(b, i) {
                // `$`, the name and `(` count as code, the interior as
                // a script variable and the closing `)` as code again,
                // as a quoted string's quotes do.  cfg.lex counts
                // parentheses (`np`) and takes every other byte while
                // one is open, a newline included; this ends the
                // variable at the newline, so a `$(` being typed does
                // not swallow the rest of the document.
                Some(after) => {
                    i = after;
                    let mut depth = 1usize;
                    while i < b.len() && b[i] != b'\n' {
                        match b[i] {
                            b'(' => depth += 1,
                            b')' => depth -= 1,
                            _ => {}
                        }
                        if depth == 0 {
                            break;
                        }
                        out[i] = Class::ScriptVar;
                        i += 1;
                    }
                    if i < b.len() && b[i] == b')' {
                        i += 1; // the closing parenthesis
                    } else if i == b.len() {
                        open = Class::ScriptVar;
                    }
                }
                // not a script variable: `$` alone is code
                None => i += 1,
            },
            // OpenSIPS strings come double- OR single-quoted; cfg.lex
            // gives only the double-quoted STRING1 backslash escapes,
            // the single-quoted STRING2 ends at the next `'`
            q @ (b'"' | b'\'') => {
                // opening quote counts as code; interior as string
                i += 1;
                while i < b.len() && b[i] != q {
                    out[i] = Class::Str;
                    if q == b'"' && b[i] == b'\\' && i + 1 < b.len() {
                        out[i + 1] = Class::Str;
                        i += 1;
                    }
                    i += 1;
                }
                if i < b.len() {
                    i += 1; // closing quote
                } else {
                    open = Class::Str;
                }
            }
            _ => i += 1,
        }
    }
    (out, open)
}

/// Just past the `(` when the `$` at `i` opens a script variable whose
/// parentheses cfg.lex reads in state SCRIPTVARS: `$(` or `$name(`,
/// `name` being an `ID` (`{LETTER}{ALPHANUM}*`).
fn script_var_open(b: &[u8], i: usize) -> Option<usize> {
    let mut j = i + 1;
    if b.get(j).is_some_and(|c| c.is_ascii_alphabetic()) {
        while b
            .get(j)
            .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
        {
            j += 1;
        }
    }
    (b.get(j) == Some(&b'(')).then_some(j + 1)
}

/// Line starts of a text, built once so each byte offset → (line,
/// col) lookup is a binary search instead of a rescan from the top.
/// Rescanning made every scanner quadratic in the size of the file.
pub(crate) struct Lines {
    starts: Vec<usize>,
    len: usize,
}

impl Lines {
    pub(crate) fn new(text: &str) -> Self {
        let mut starts = vec![0];
        starts.extend(
            text.bytes()
                .enumerate()
                .filter(|&(_, c)| c == b'\n')
                .map(|(i, _)| i + 1),
        );
        Lines {
            starts,
            len: text.len(),
        }
    }

    /// (0-based line, 0-based byte col) → byte offset; past the end
    /// clamps to the end.
    pub(crate) fn offset(&self, line: u32, col: u32) -> usize {
        self.starts
            .get(line as usize)
            .map_or(self.len, |s| (s + col as usize).min(self.len))
    }

    /// Byte offset → (0-based line, 0-based byte col); offsets past
    /// the end clamp to the end.
    pub(crate) fn line_col(&self, offset: usize) -> (u32, u32) {
        let offset = offset.min(self.len);
        // the last start that is <= offset
        let line = self.starts.partition_point(|&s| s <= offset) - 1;
        (line as u32, (offset - self.starts[line]) as u32)
    }
}

/// Word byte, for callers outside this module.
pub fn is_word_byte(c: u8) -> bool {
    is_word(c)
}

fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

macro_rules! static_regex {
    ($name:ident, $pat:expr) => {
        fn $name() -> &'static Regex {
            static RE: OnceLock<Regex> = OnceLock::new();
            RE.get_or_init(|| Regex::new($pat).expect("a literal pattern compiles"))
        }
    };
}

// either quote: cfg.lex makes a STRING of both
static_regex!(re_loadmodule, r#"loadmodule\s*(?:"([^"\n]+)"|'([^'\n]+)')"#);
static_regex!(
    re_route_def,
    r#"(?s)(failure_route|onreply_route|branch_route|timer_route|event_route|error_route|local_route|startup_route|route)\s*(?:\[\s*["']?([A-Za-z0-9_.:-]+)["']?\s*(?:,\s*\d+\s*)?\])?\s*\{"#
);
static_regex!(
    re_route_ref,
    r#"route\s*\(\s*["']?([A-Za-z0-9_.:-]+)["']?\s*[,)]"#
);
static_regex!(
    re_modparam_ctx,
    r#"modparam\s*\(\s*(?:"([^"\n]+)"|'([^'\n]+)')\s*,\s*(?:"[^"\n]*|'[^'\n]*)?$"#
);

/// A function call found in code position, with where each of its
/// top-level arguments begins.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    /// The called name as written.
    pub name: String,
    /// 0-based line of the name.
    pub line: u32,
    /// 0-based start column of the name.
    pub col: u32,
    /// 0-based (line, col) of the first real character of each
    /// top-level argument, or `None` for one left blank: `f(a, , b)`
    /// passes nothing for its second parameter (`cfg.y:2268-2291`).
    /// Empty for a call with no arguments.
    pub args: Vec<Option<(u32, u32)>>,
}

/// Every `name(...)` call in code position, with its argument
/// positions.
///
/// This is a scan, not a parse: it exists so inlay hints know where an
/// argument starts.  Commas inside strings or nested parentheses do
/// not split arguments, and a call written inside a string or a
/// comment is not a call.  Keywords like `if` and `route` come back
/// too — the catalogue lookup that consumes this simply will not know
/// them.
pub fn calls(text: &str) -> Vec<Call> {
    let class = classify(text);
    let lines = Lines::new(text);
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if !is_word(b[i]) || class[i] != Class::Code {
            i += 1;
            continue;
        }
        // a name is only a name when nothing wordy precedes it
        if i > 0 && is_word(b[i - 1]) {
            while i < b.len() && is_word(b[i]) {
                i += 1;
            }
            continue;
        }
        let name_start = i;
        while i < b.len() && is_word(b[i]) {
            i += 1;
        }
        let name_end = i;
        let mut j = i;
        while j < b.len() && (b[j] == b' ' || b[j] == b'\t') {
            j += 1;
        }
        if j >= b.len() || b[j] != b'(' || class[j] != Class::Code {
            continue;
        }
        let args = arg_starts(text, j)
            .map(|v| {
                v.into_iter()
                    .map(|a| a.map(|a| lines.line_col(a)))
                    .collect()
            })
            .unwrap_or_default();
        let (line, col) = lines.line_col(name_start);
        out.push(Call {
            name: text[name_start..name_end].to_string(),
            line,
            col,
            args,
        });
        i = name_end;
    }
    out
}

/// Byte offsets of the first real character of each top-level
/// argument of the call whose `(` is at `open`, `None` for a blank one;
/// `None` altogether when the list never closes.  Nesting and quotes
/// are tracked, so a comma inside either is not a separator.
fn arg_starts(text: &str, open: usize) -> Option<Vec<Option<usize>>> {
    let b = text.as_bytes();
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    let mut seg_start = open + 1;
    let start_in = |from: usize, to: usize| {
        text[from..to]
            .find(|c: char| !c.is_whitespace())
            .map(|off| from + off)
    };
    let mut args = Vec::new();
    let mut k = open;
    while k < b.len() {
        let c = b[k];
        match quote {
            Some(q) => {
                if c == b'\\' {
                    k += 2;
                    continue;
                }
                if c == q {
                    quote = None;
                }
            }
            None => match c {
                b'"' | b'\'' => quote = Some(c),
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        let last = start_in(seg_start, k);
                        // `f()` has no argument, not a blank one
                        if last.is_some() || !args.is_empty() {
                            args.push(last);
                        }
                        return Some(args);
                    }
                }
                b',' if depth == 1 => {
                    args.push(start_in(seg_start, k));
                    seg_start = k + 1;
                }
                _ => {}
            },
        }
        k += 1;
    }
    None
}

/// Every `loadmodule "x.so"` in code position, as bare module names.
pub fn loaded_modules(text: &str) -> Vec<Located> {
    loadmodule_statements(text)
        .into_iter()
        .map(|s| s.module)
        .collect()
}

/// One `loadmodule` statement and its byte extent.
pub(crate) struct LoadStatement {
    /// The module's bare name, at the `loadmodule` keyword.
    pub module: Located,
    /// Byte offset of the `loadmodule` keyword.
    pub start: usize,
    /// Byte extent of the path inside the quotes.
    pub path: Range<usize>,
    /// Byte offset just past the closing quote.
    pub end: usize,
}

/// Every `loadmodule "x.so"` statement in code position.
pub(crate) fn loadmodule_statements(text: &str) -> Vec<LoadStatement> {
    let classes = classify(text);
    let lines = Lines::new(text);
    let mut out = Vec::new();
    for c in re_loadmodule().captures_iter(text) {
        let whole = c.get(0).expect("group 0 is the whole match");
        if classes.get(whole.start()) != Some(&Class::Code) {
            continue; // inside a comment or a string
        }
        let path = c
            .get(1)
            .or_else(|| c.get(2))
            .expect("the path matched one of the two quoted forms");
        let base = path
            .as_str()
            .rsplit('/')
            .next()
            .unwrap_or("")
            .trim_end_matches(".so");
        if base.is_empty() || base.contains('\0') {
            continue;
        }
        let (line, col) = lines.line_col(whole.start());
        out.push(LoadStatement {
            module: Located {
                name: base.to_string(),
                line,
                col,
            },
            start: whole.start(),
            path: path.range(),
            end: whole.end(),
        });
    }
    out
}

/// Every route-family block definition (`route`, `failure_route[x]`, ...);
/// the main `route { }` has an empty name.
pub fn route_defs(text: &str) -> Vec<Located> {
    route_blocks(text)
        .into_iter()
        .map(|b| Located {
            name: b.name,
            line: b.line,
            col: b.col,
        })
        .collect()
}

/// A route-family block definition with its full brace extent.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    /// Route name; empty for the main `route { }`.
    pub name: String,
    /// Block keyword (`route`, `failure_route`, ...).
    pub kind: String,
    /// 0-based line of the keyword.
    pub line: u32,
    /// 0-based start column of the keyword.
    pub col: u32,
    /// 0-based line of the closing brace (last line if unterminated).
    pub end_line: u32,
    /// 0-based column just past the closing brace.
    pub end_col: u32,
    /// 0-based line of the route NAME (keyword line if unnamed).
    pub name_line: u32,
    /// 0-based start column of the route NAME (keyword col if unnamed).
    pub name_col: u32,
}

/// [`route_defs`] with block extents: braces are matched through the
/// comment/string classifier, so a `}` in a string or comment does not
/// close a block; an unterminated block extends to end of text. A
/// comment between the tokens of the header does not hide the block.
///
/// # Panics
///
/// Never: the regular expression it uses is a literal that compiles, and
/// each capture group it reads is set by every match.
pub fn route_blocks(text: &str) -> Vec<Block> {
    let classes = classify(text);
    let lines = Lines::new(text);
    let b = text.as_bytes();
    let code = without_comments(text, &classes);
    let mut out = Vec::new();
    for c in re_route_def().captures_iter(&code) {
        let whole = c.get(0).expect("group 0 is the whole match");
        let start = whole.start();
        if classes.get(start) != Some(&Class::Code) {
            continue;
        }
        // reject matches that are a tail of a longer identifier
        if start > 0 && is_word(b[start - 1]) {
            continue;
        }
        // the match ends just past the opening brace
        let mut depth = 1usize;
        let mut i = whole.end();
        let mut close = None;
        while i < b.len() {
            if classes[i] == Class::Code {
                match b[i] {
                    b'{' => depth += 1,
                    b'}' => {
                        depth -= 1;
                        if depth == 0 {
                            close = Some(i);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            i += 1;
        }
        let (line, col) = lines.line_col(start);
        let (end_line, end_col) = match close {
            Some(p) => {
                let (l, c2) = lines.line_col(p);
                (l, c2 + 1)
            }
            None => lines.line_col(text.len()),
        };
        let (name_line, name_col) = c
            .get(2)
            .map(|m| lines.line_col(m.start()))
            .unwrap_or((line, col));
        out.push(Block {
            name: c.get(2).map(|m| m.as_str().to_string()).unwrap_or_default(),
            kind: c
                .get(1)
                .expect("group 1 is not optional")
                .as_str()
                .to_string(),
            line,
            col,
            end_line,
            end_col,
            name_line,
            name_col,
        });
    }
    out
}

/// Every request-route reference, in text order: `route(name)` call
/// sites (excluding `*_route(...)` look-alikes) and the resume route
/// named by the second argument of `async(...)` and `launch(...)`.
///
/// cfg.y resolves that second argument in the request route table
/// (`ASYNC_TOKEN` / `LAUNCH_TOKEN`, `ref_script_route_by_name(...,
/// sroutes->request, ...)`), as a `route_name`: an ID, a NUMBER or a
/// STRING.
pub fn route_refs(text: &str) -> Vec<Located> {
    let mut out = route_call_refs(text);
    out.extend(resume_route_refs(text));
    out.sort_by_key(|r| (r.line, r.col));
    out
}

static_regex!(re_resume_call, r"(async|launch)\s*\(");

/// The route names in `async(f(...), NAME ...)` / `launch(f(...), NAME ...)`.
fn resume_route_refs(text: &str) -> Vec<Located> {
    let classes = classify(text);
    let lines = Lines::new(text);
    let b = text.as_bytes();
    let mut out = Vec::new();
    for m in re_resume_call().find_iter(text) {
        let start = m.start();
        if classes.get(start) != Some(&Class::Code) || (start > 0 && is_word(b[start - 1])) {
            continue;
        }
        let Some(args) = arg_starts(text, m.end() - 1) else {
            continue;
        };
        let Some(&Some(at)) = args.get(1) else {
            continue;
        };
        // a quoted name is read inside its quotes; a bare one is an
        // ID or a NUMBER
        let (from, len) = match b[at] {
            q @ (b'"' | b'\'') => {
                let body = &text[at + 1..];
                let Some(end) = body.find(q as char) else {
                    continue;
                };
                (at + 1, end)
            }
            _ => (at, b[at..].iter().take_while(|&&c| is_word(c)).count()),
        };
        let name = &text[from..from + len];
        if name.is_empty()
            || !name
                .bytes()
                .all(|c| is_word(c) || matches!(c, b'.' | b':' | b'-'))
        {
            continue;
        }
        let (line, col) = lines.line_col(from);
        out.push(Located {
            name: name.to_string(),
            line,
            col,
        });
    }
    out
}

/// The kind of block a `t_on_*` function arms: tm resolves each name in
/// a table of its own (`modules/tm/tm.c`: `fixup_froute`,
/// `fixup_rroute`, `fixup_broute`).
pub(crate) fn armed_kind(function: &str) -> Option<&'static str> {
    match function {
        "t_on_failure" => Some("failure_route"),
        "t_on_reply" => Some("onreply_route"),
        "t_on_branch" => Some("branch_route"),
        _ => None,
    }
}

static_regex!(
    re_armed_route,
    r#"(t_on_failure|t_on_reply|t_on_branch)\s*\(\s*(?:"([A-Za-z0-9_.:-]+)"|'([A-Za-z0-9_.:-]+)')\s*\)"#
);

/// Every route name passed to `t_on_failure`, `t_on_reply` or
/// `t_on_branch`, with the block kind it names.
///
/// `opensips -C` accepts the name double- or single-quoted and rejects
/// it bare; a string carrying a pseudo-variable is not a fixed name and
/// is not matched.
///
/// # Panics
///
/// Never: the regular expression it uses is a literal that compiles, and
/// each capture group it reads is set by every match.
pub fn armed_route_refs(text: &str) -> Vec<(Located, &'static str)> {
    let classes = classify(text);
    let lines = Lines::new(text);
    let b = text.as_bytes();
    let mut out = Vec::new();
    for c in re_armed_route().captures_iter(text) {
        let whole = c.get(0).expect("group 0 is the whole match");
        let start = whole.start();
        if classes.get(start) != Some(&Class::Code) || (start > 0 && is_word(b[start - 1])) {
            continue;
        }
        let Some(kind) = armed_kind(&c[1]) else {
            continue;
        };
        let name = c
            .get(2)
            .or_else(|| c.get(3))
            .expect("the name matched one of the two quoted forms");
        let (line, col) = lines.line_col(name.start());
        out.push((
            Located {
                name: name.as_str().to_string(),
                line,
                col,
            },
            kind,
        ));
    }
    out
}

/// `route(name)` call sites only.
fn route_call_refs(text: &str) -> Vec<Located> {
    let classes = classify(text);
    let lines = Lines::new(text);
    let re = re_route_ref();
    let mut out = Vec::new();
    for c in re.captures_iter(text) {
        let whole = c.get(0).expect("group 0 is the whole match");
        let start = whole.start();
        if classes.get(start) != Some(&Class::Code) {
            continue;
        }
        // exclude failure_route(...), onreply_route(...) etc.
        if start > 0 && is_word(text.as_bytes()[start - 1]) {
            continue;
        }
        let name = c.get(1).expect("group 1 is not optional");
        let (line, col) = lines.line_col(name.start());
        out.push(Located {
            name: name.as_str().to_string(),
            line,
            col,
        });
    }
    out
}

static_regex!(
    re_include,
    r#"(?:include_file|import_file)\s*(?:"([^"\n]+)"|'([^'\n]+)')"#
);

/// Every `include_file "x"` / `import_file "x"` in code position;
/// `name` is the quoted path verbatim.
///
/// # Panics
///
/// Never: the regular expression it uses is a literal that compiles, and
/// each capture group it reads is set by every match.
pub fn includes(text: &str) -> Vec<Located> {
    let lines = Lines::new(text);
    let mut out = Vec::new();
    for c in re_include().captures_iter(text) {
        let whole = c.get(0).expect("group 0 is the whole match");
        let start = whole.start();
        // The flattener is line-oriented and runs BEFORE anything is
        // lexed: `cfg_pp.c:mk_included_file_path` skips leading
        // whitespace and matches the directive there, knowing nothing
        // about comments or strings. So it fires inside a `/* */`
        // block, and does NOT fire when anything else opens the line
        // — including a tail like `reinclude_file`.
        //
        // Reading this as code position is the LEXER's rule, and it
        // disagrees with the parser in both directions: a block
        // commented out with `/* */` still loads its includes, and a
        // directive after a statement on the same line does not.
        let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
        if !text[line_start..start].trim().is_empty() {
            continue;
        }
        let path = c
            .get(1)
            .or_else(|| c.get(2))
            .map(|m| m.as_str())
            .unwrap_or("");
        if path.is_empty() || path.contains('\0') {
            continue;
        }
        let (line, col) = lines.line_col(start);
        out.push(Located {
            name: path.to_string(),
            line,
            col,
        });
    }
    out
}

/// One `modparam("module", "param", ...)` call site.
#[derive(Debug, Clone, PartialEq)]
pub struct ModparamCall {
    /// First argument: the module name.
    pub module: String,
    /// Second argument: the parameter name.
    pub param: String,
    /// 0-based line of the PARAM name.
    pub line: u32,
    /// 0-based start column of the PARAM name (inside its quotes).
    pub col: u32,
}

static_regex!(
    re_modparam_call,
    r#"modparam\s*\(\s*["']([^"'\n]+)["']\s*,\s*["']([^"'\n]+)["']"#
);

/// Every `modparam("m", "p", ...)` in code position, with the
/// position of the parameter name.
pub fn modparam_calls(text: &str) -> Vec<ModparamCall> {
    modparam_statements(text)
        .into_iter()
        .map(|s| s.call)
        .collect()
}

/// One `modparam(...)` statement and its byte extent.
pub(crate) struct ModparamStatement {
    /// The module and parameter it names.
    pub call: ModparamCall,
    /// Byte offset of the `modparam` keyword.
    pub start: usize,
    /// Byte extent of the parameter name inside its quotes.
    pub param: Range<usize>,
    /// Byte offset just past the closing parenthesis, or past the
    /// parameter name when the call is never closed.
    pub end: usize,
}

/// Every `modparam("m", "p", ...)` statement in code position.
pub(crate) fn modparam_statements(text: &str) -> Vec<ModparamStatement> {
    let classes = classify(text);
    let lines = Lines::new(text);
    let b = text.as_bytes();
    let mut out = Vec::new();
    for c in re_modparam_call().captures_iter(text) {
        let whole = c.get(0).expect("group 0 is the whole match");
        let start = whole.start();
        if classes.get(start) != Some(&Class::Code) {
            continue;
        }
        if start > 0 && is_word(b[start - 1]) {
            continue;
        }
        let (module, param) = (&c[1], &c[2]);
        if module.contains('\0') || param.contains('\0') {
            continue;
        }
        let pm = c.get(2).expect("group 2 is not optional");
        let (line, col) = lines.line_col(pm.start());
        // the value argument can hold parentheses of its own
        let mut depth = 1usize;
        let mut end = whole.end();
        let mut i = whole.end();
        while i < b.len() {
            if classes[i] == Class::Code {
                match b[i] {
                    b'(' => depth += 1,
                    b')' => {
                        depth -= 1;
                        if depth == 0 {
                            end = i + 1;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            i += 1;
        }
        out.push(ModparamStatement {
            call: ModparamCall {
                module: module.to_string(),
                param: param.to_string(),
                line,
                col,
            },
            start,
            param: pm.range(),
            end,
        });
    }
    out
}

static_regex!(
    re_pvar_tok,
    r"\$[A-Za-z][A-Za-z0-9_.]*(?:\([A-Za-z0-9_.:>=-]*\))?"
);

/// Every pseudo-variable occurrence as (line, col, byte length).
/// Pvars inside strings COUNT — OpenSIPS interpolates them there;
/// comments (line or block) never contribute.
pub fn pvars(text: &str) -> Vec<(u32, u32, u32)> {
    let classes = classify(text);
    let lines = Lines::new(text);
    let mut out = Vec::new();
    for m in re_pvar_tok().find_iter(text) {
        match classes.get(m.start()) {
            Some(&Class::Code) | Some(&Class::Str) | Some(&Class::ScriptVar) => {}
            _ => continue,
        }
        let (line, col) = lines.line_col(m.start());
        out.push((line, col, (m.end() - m.start()) as u32));
    }
    out
}

/// If the cursor (end of `line_prefix`) sits inside the *second*
/// string argument of a `modparam(...)`, return the module name from
/// the first argument.
pub fn modparam_context(line_prefix: &str) -> Option<String> {
    let re = re_modparam_ctx();
    re.captures(line_prefix)
        .and_then(|c| c.get(1).or_else(|| c.get(2)))
        .map(|m| m.as_str().to_string())
}

/// The `[A-Za-z0-9_]+` identifier covering byte column `col`, if any.
pub fn word_at(line: &str, col: usize) -> Option<String> {
    let b = line.as_bytes();
    if col >= b.len() || !is_word(b[col]) {
        return None;
    }
    let mut s = col;
    while s > 0 && is_word(b[s - 1]) {
        s -= 1;
    }
    let mut e = col;
    while e < b.len() && is_word(b[e]) {
        e += 1;
    }
    std::str::from_utf8(&b[s..e]).ok().map(|w| w.to_string())
}

/// Convert an LSP UTF-16 code-unit column to a byte offset in `line`,
/// clamping past-end positions to the line length and positions
/// inside a surrogate pair to the character's start.
pub fn utf16_to_byte(line: &str, utf16_col: u32) -> usize {
    let mut units = 0u32;
    for (byte_idx, ch) in line.char_indices() {
        if units >= utf16_col {
            return byte_idx;
        }
        let w = ch.len_utf16() as u32;
        if units + w > utf16_col {
            // inside a surrogate pair: clamp to the char start
            return byte_idx;
        }
        units += w;
    }
    line.len()
}

/// Convert a byte offset in `line` to an LSP UTF-16 code-unit column,
/// clamping past-end offsets to the line's length in units.
pub fn byte_to_utf16(line: &str, byte_col: usize) -> u32 {
    let mut units = 0u32;
    for (byte_idx, ch) in line.char_indices() {
        if byte_idx >= byte_col {
            return units;
        }
        units += ch.len_utf16() as u32;
    }
    units
}
