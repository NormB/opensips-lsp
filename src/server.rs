//! The tower-lsp-server language server.

use dashmap::DashMap;
use tower_lsp_server::jsonrpc::Result;
use tower_lsp_server::ls_types::{
    CallHierarchyIncomingCall, CallHierarchyIncomingCallsParams, CallHierarchyItem,
    CallHierarchyOutgoingCall, CallHierarchyOutgoingCallsParams, CallHierarchyPrepareParams,
    CallHierarchyServerCapability, CodeAction, CodeActionKind, CodeActionOrCommand,
    CodeActionParams, CodeActionProviderCapability, CodeActionResponse, CodeLens, CodeLensOptions,
    CodeLensParams, Command, CompletionItem, CompletionItemKind, CompletionOptions,
    CompletionParams, CompletionResponse, CompletionTextEdit, Diagnostic, DiagnosticOptions,
    DiagnosticServerCapabilities, DiagnosticSeverity, DidChangeConfigurationParams,
    DidChangeTextDocumentParams, DidChangeWatchedFilesParams,
    DidChangeWatchedFilesRegistrationOptions, DidChangeWorkspaceFoldersParams,
    DidCloseTextDocumentParams, DidOpenTextDocumentParams, DidSaveTextDocumentParams,
    DocumentDiagnosticParams, DocumentDiagnosticReport, DocumentDiagnosticReportResult,
    DocumentFormattingParams, DocumentHighlight, DocumentHighlightKind, DocumentHighlightParams,
    DocumentLink, DocumentLinkOptions, DocumentLinkParams, DocumentRangeFormattingParams,
    DocumentSymbol, DocumentSymbolParams, DocumentSymbolResponse, Documentation,
    FileOperationFilter, FileOperationPattern, FileOperationPatternKind,
    FileOperationRegistrationOptions, FileSystemWatcher, FoldingRange, FoldingRangeKind,
    FoldingRangeParams, FoldingRangeProviderCapability, FullDocumentDiagnosticReport, GlobPattern,
    GotoDefinitionParams, GotoDefinitionResponse, Hover, HoverContents, HoverParams,
    HoverProviderCapability, InitializeParams, InitializeResult, InitializedParams, InlayHint,
    InlayHintKind, InlayHintLabel, InlayHintParams, InsertTextFormat, Location, MarkupContent,
    MarkupKind, MessageType, NumberOrString, OneOf, ParameterInformation, ParameterLabel, Position,
    PrepareRenameResponse, ProgressParams, ProgressParamsValue, Range, ReferenceParams,
    Registration, RelatedFullDocumentDiagnosticReport, RelatedUnchangedDocumentDiagnosticReport,
    RelativePattern, RenameFilesParams, RenameOptions, RenameParams, SelectionRange,
    SelectionRangeParams, SelectionRangeProviderCapability, SemanticToken, SemanticTokenType,
    SemanticTokens, SemanticTokensFullOptions, SemanticTokensLegend, SemanticTokensOptions,
    SemanticTokensParams, SemanticTokensRangeParams, SemanticTokensRangeResult,
    SemanticTokensResult, SemanticTokensServerCapabilities, ServerCapabilities, ServerInfo,
    SignatureHelp, SignatureHelpOptions, SignatureHelpParams, SignatureInformation,
    SymbolInformation, SymbolKind, TextDocumentPositionParams, TextDocumentSyncCapability,
    TextDocumentSyncKind, TextDocumentSyncOptions, TextDocumentSyncSaveOptions, TextEdit,
    UnchangedDocumentDiagnosticReport, Uri, WorkDoneProgress, WorkDoneProgressBegin,
    WorkDoneProgressCreateParams, WorkDoneProgressEnd, WorkspaceDiagnosticParams,
    WorkspaceDiagnosticReport, WorkspaceDiagnosticReportResult, WorkspaceDocumentDiagnosticReport,
    WorkspaceEdit, WorkspaceFileOperationsServerCapabilities, WorkspaceFoldersServerCapabilities,
    WorkspaceFullDocumentDiagnosticReport, WorkspaceServerCapabilities, WorkspaceSymbolParams,
    WorkspaceSymbolResponse, notification, request,
};
use tower_lsp_server::{Client, LanguageServer};

use crate::analyze::{Block, Class, Located};
use crate::catalog::{CatalogOrigin, CoreDocs, ModuleDoc};
use crate::diag::Severity;
use crate::format::{LineEdit, Options};
use crate::logic::{CompKind, IncludeGraph, RouteNs};
use crate::memo::AnalysisCache;
use crate::outline::{FoldKind, Span, Sym};
use crate::{analyze, catalog, diag, logic};
use serde::{Deserialize, Serialize};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::Duration;
use tokio::io::AsyncRead;
use tower_lsp_server::ls_types::notification::Notification;

/// Reads a setting or cache that a handler may be writing.
///
/// # Panics
///
/// Panics when the lock is poisoned: a handler panicked while it wrote the
/// value, so the value may be half-written and is never read.
fn read_lock<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    lock.read()
        .expect("poisoned: a handler panicked while holding it")
}

/// Writes a setting or cache that other handlers read.
///
/// # Panics
///
/// Panics when the lock is poisoned, as [`read_lock`] does.
fn write_lock<T>(lock: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    lock.write()
        .expect("poisoned: a handler panicked while holding it")
}

/// Where a checker result that names no line of the document stands. It
/// is about the whole file, so no edit moves or removes it.
const WHOLE_FILE: Range = Range {
    start: Position {
        line: 0,
        character: 0,
    },
    end: Position {
        line: 0,
        character: 1,
    },
};

/// Parameters of the `opensips/analysisRoot` request.
#[derive(Debug, Clone, Deserialize)]
pub struct AnalysisRootParams {
    /// The document to locate: `file:` URIs only.
    pub uri: Uri,
}

/// What the server is judging `modparam` names against, pushed to the
/// client so the editor can show it.
///
/// A warning names the catalogue, but only once something is wrong.
/// Until then nothing tells the reader which release their file is
/// being parsed against, and the answer changes with a setting they
/// may not have set themselves.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogueStatus {
    /// The catalogue named as it reads in a sentence, e.g.
    /// `OpenSIPS 4.0.2 (built in)` or `the configured source tree`.
    pub describe: String,
    /// The release, when it is a built-in one. Absent for a
    /// configured tree, which is exact for the user's own build and
    /// carries no version this server can name.
    pub version: Option<String>,
}

/// `opensipsLsp/catalogue`: sent once the catalogue is settled, and
/// again whenever it changes.
#[derive(Debug)]
pub enum CatalogueNotification {}

impl Notification for CatalogueNotification {
    type Params = CatalogueStatus;
    const METHOD: &'static str = "opensipsLsp/catalogue";
}

/// LSP backend: a handle on the server's [`State`].
///
/// The handle is what the transport owns; the state is shared, so a
/// check started by a notification can run on its own task and the
/// notification can return at once.  The transport runs at most four
/// messages at a time, and a notification that waited for a
/// subprocess held one of those slots for the whole run: a few files
/// opened together left every request queued behind their checks.
#[derive(Debug)]
pub struct Backend(Arc<State>);

impl Deref for Backend {
    type Target = State;
    fn deref(&self) -> &State {
        &self.0
    }
}

impl Backend {
    /// Build a backend for one client connection.
    pub fn new(client: Client) -> Self {
        Self(Arc::new(State::new(client)))
    }

    /// `opensips/analysisRoot`; see [`State::analysis_root`].
    ///
    /// # Errors
    ///
    /// Never: the method returns a `Result` because a tower-lsp custom
    /// method must.
    pub async fn analysis_root(&self, p: AnalysisRootParams) -> Result<Option<String>> {
        self.0.analysis_root(p).await
    }

    /// Re-check `uri` on a task of its own; see
    /// [`State::check_publishing`].
    fn spawn_check(&self, uri: Uri, quiet_when_clean: bool) {
        let state = self.0.clone();
        tokio::spawn(async move { state.check_publishing(&uri, quiet_when_clean).await });
    }
}

/// Document store, doc catalog, and the `-C` runner.
#[derive(Debug)]
pub struct State {
    client: Client,
    /// Open documents: (version, full text).
    docs: DashMap<Uri, (i32, String)>,
    catalog: Arc<RwLock<Vec<ModuleDoc>>>,
    /// Which catalogue the modparam check judges against, so a
    /// diagnostic can name it. What a module exports moves between
    /// releases, and a parameter absent from a built-in catalogue
    /// may simply be one that version does not have.
    catalog_origin: Arc<RwLock<CatalogOrigin>>,
    /// The built-in release to check against, when the user named
    /// one. A configured source tree still wins over it: that is
    /// exact for their build, and this is a choice among ours.
    wanted_version: RwLock<Option<String>>,
    /// Whether built-in documentation repeats the release it came
    /// from, under every hover and completion item. Off by default:
    /// the status bar says it continuously and every warning that
    /// turns on the release names it.
    version_in_hints: RwLock<bool>,
    /// Hovers and completion answer at all. A reader walking someone
    /// else's configuration turns the popups off with one key and
    /// back on with the same one; it is pushed live, because a
    /// setting that needs a restart is a pause and not a toggle.
    assistance: RwLock<bool>,
    core: RwLock<CoreDocs>,
    src: RwLock<Option<String>>,
    opensips_bin: RwLock<Option<String>>,
    /// Serializes `opensips -C` runs: one at a time, no process storm.
    check_gate: tokio::sync::Mutex<()>,
    snippet_completions: RwLock<bool>,
    /// The client can insert snippets; without that, `$1` would land in
    /// the document as text.
    snippet_support: RwLock<bool>,
    max_diagnostics: RwLock<usize>,
    cache_dir_opt: RwLock<Option<String>>,
    check_timeout: RwLock<Duration>,
    /// Last published `-C` results per document; merged with analyzer
    /// diagnostics on every publish.
    check_diags: Arc<DashMap<Uri, Vec<Diagnostic>>>,
    /// Fast analyzer diagnostics between saves (init option).
    analyzer_enabled: RwLock<bool>,
    /// didChange generation per document: only the latest debounced
    /// analyzer task publishes.
    change_gen: Arc<DashMap<Uri, u64>>,
    /// The text of each edited document that the other open documents
    /// were last checked against.
    announced: DashMap<Uri, String>,
    /// The root each open document was last checked under, `None` when
    /// it was a program of its own.
    checked_under: DashMap<Uri, Option<PathBuf>>,
    /// Reference-count code lenses on route definitions (init option).
    code_lens_refs: RwLock<bool>,
    /// Per-document check generation: a newer check supersedes (and
    /// kills) an older one still queued or running for the same URI.
    check_super: Arc<DashMap<Uri, u64>>,
    /// Draw parameter names at documented call sites.
    inlay_parameter_names: Arc<RwLock<bool>>,
    /// The client accepts dynamic `didChangeWatchedFiles` registration.
    watched_files_dynamic: RwLock<bool>,
    /// The client pulls diagnostics; pushing as well would double-report.
    diagnostics_pulled: Arc<RwLock<bool>>,
    /// The client can be told to re-pull after an async check lands.
    diagnostics_refresh: Arc<RwLock<bool>>,
    /// Workspace roots, for workspace-wide diagnostics.
    workspace_roots: RwLock<Vec<PathBuf>>,
    /// Per-(document, version) scanner memoization for hot handlers.
    memo: AnalysisCache,
    /// The workspace's include graph, inverted, so an open FRAGMENT
    /// can be answered in the context of the root that includes it.
    /// Built on demand and dropped whenever an include directive
    /// anywhere could have moved.
    include_graph: RwLock<Option<Arc<IncludeGraph>>>,
    /// Whether the bounded scan behind that graph has already been
    /// reported as incomplete.  Said once: the graph is rebuilt often
    /// and the same line every time would bury the log it is in.
    graph_truncation_logged: AtomicBool,
    /// Whether a config the graph could not read has been reported.
    unreadable_logged: AtomicBool,
}

impl State {
    /// Build the state for one client connection.
    fn new(client: Client) -> Self {
        Self {
            client,
            docs: DashMap::new(),
            catalog: Arc::new(RwLock::new(Vec::new())),
            catalog_origin: Arc::new(RwLock::new(CatalogOrigin::BuiltIn(
                catalog::builtin_modules().version.clone(),
            ))),
            wanted_version: RwLock::new(None),
            version_in_hints: RwLock::new(false),
            assistance: RwLock::new(true),
            core: RwLock::new(CoreDocs::default()),
            src: RwLock::new(None),
            opensips_bin: RwLock::new(None),
            check_gate: tokio::sync::Mutex::new(()),
            snippet_completions: RwLock::new(true),
            snippet_support: RwLock::new(false),
            inlay_parameter_names: Arc::new(RwLock::new(true)),
            watched_files_dynamic: RwLock::new(false),
            diagnostics_pulled: Arc::new(RwLock::new(false)),
            diagnostics_refresh: Arc::new(RwLock::new(false)),
            workspace_roots: RwLock::new(Vec::new()),
            max_diagnostics: RwLock::new(100),
            cache_dir_opt: RwLock::new(None),
            check_timeout: RwLock::new(logic::resolve_timeout(
                None,
                std::env::var("OPENSIPS_LSP_CHECK_TIMEOUT_MS").ok(),
            )),
            check_diags: Arc::new(DashMap::new()),
            analyzer_enabled: RwLock::new(true),
            change_gen: Arc::new(DashMap::new()),
            announced: DashMap::new(),
            checked_under: DashMap::new(),
            code_lens_refs: RwLock::new(true),
            check_super: Arc::new(DashMap::new()),
            memo: AnalysisCache::default(),
            include_graph: RwLock::new(None),
            graph_truncation_logged: AtomicBool::new(false),
            unreadable_logged: AtomicBool::new(false),
        }
    }

    /// Snapshot of open file-scheme buffers, for include resolution
    /// that prefers editor contents over disk.
    fn open_docs_snapshot(&self) -> HashMap<PathBuf, String> {
        self.docs
            .iter()
            .filter_map(|e| {
                let url = e.key();
                if url.scheme().as_str() != "file" {
                    return None;
                }
                url.to_file_path()
                    .map(|p| (p.into_owned(), e.value().1.clone()))
            })
            .collect()
    }

    /// A file loader over an open-buffer snapshot with a disk
    /// fallback, size-capped so a hostile include stays cheap.
    fn make_loader(open: HashMap<PathBuf, String>) -> impl Fn(&Path) -> Option<String> {
        move |p: &Path| {
            if let Some(t) = open.get(p) {
                return Some(t.clone());
            }
            logic::read_config(p)
        }
    }

    /// The include closure a document is answered in, given the root
    /// it belongs to.
    ///
    /// A root is its own closure.  An included FRAGMENT is answered in
    /// its ROOT's closure: the routes, modules and defines the parent
    /// brings are part of the one program the fragment is a piece of,
    /// and without them every one of them reads as undefined.  The
    /// current document is placed first — the completion engine reads
    /// the closure in that order — and its own entry is the caller's
    /// buffer, which is newer than anything on disk.
    fn closure_rooted_at(
        root: Option<&Path>,
        path: &Path,
        text: &str,
        loader: &dyn Fn(&Path) -> Option<String>,
    ) -> Vec<(PathBuf, String)> {
        Self::closure_rooted_at_bounded(root, path, text, loader).0
    }

    /// [`Self::closure_rooted_at`], and whether the file bound left a
    /// file out of it.
    fn closure_rooted_at_bounded(
        root: Option<&Path>,
        path: &Path,
        text: &str,
        loader: &dyn Fn(&Path) -> Option<String>,
    ) -> (Vec<(PathBuf, String)>, bool) {
        let (mut files, mut truncated) =
            match root.and_then(|r| loader(r).map(|t| (r.to_path_buf(), t))) {
                Some((r, rt)) => logic::include_closure_bounded(&r, &rt, loader),
                // no root, or a root that has gone: the document's own
                // closure is the best context there is
                None => logic::include_closure_bounded(path, text, loader),
            };
        match files.iter().position(|(p, _)| p == path) {
            Some(i) => {
                files[i].1 = text.to_string();
                let own = files.remove(i);
                files.insert(0, own);
                (files, truncated)
            }
            // The document is not IN the closure built from its root:
            // the closure stops at the depth OpenSIPS reads (19 levels
            // below the root) and at `logic::MAX_CONFIG_FILES` files,
            // while the include graph that found this root climbs any
            // number of levels.  Adding the document alone here would
            // drop ITS includes — routes that were in scope before the
            // root was ever consulted.  Analysing in the root's
            // context must only ADD to what the file could already
            // see, so its own closure leads and the root's follows.
            None => {
                let (mut merged, own_truncated) =
                    logic::include_closure_bounded(path, text, loader);
                truncated |= own_truncated;
                for (p, t) in files {
                    if !merged.iter().any(|(q, _)| *q == p) {
                        merged.push((p, t));
                    }
                }
                (merged, truncated)
            }
        }
    }

    /// Analyzer diagnostics for `text`, mapped to LSP (UTF-16) ranges.
    fn analyzer_lsp_diags(
        files: &[(PathBuf, String)],
        truncated: bool,
        path: &Path,
        text: &str,
        cat: &[ModuleDoc],
        origin: &CatalogOrigin,
    ) -> Vec<Diagnostic> {
        let mut all = logic::analyzer_diagnostics_in_closure(files, path, text);
        if truncated {
            all.insert(0, logic::closure_bound_diagnostic());
        }
        all.extend(logic::catalog_diagnostics(cat, origin, text));
        let lines = Self::lines_of(text);
        all.into_iter()
            .map(|d| {
                let lt = Self::line_in(&lines, d.line);
                Diagnostic {
                    range: Range {
                        start: Position::new(
                            d.line,
                            analyze::byte_to_utf16(lt, d.col_start as usize),
                        ),
                        end: Position::new(d.line, analyze::byte_to_utf16(lt, d.col_end as usize)),
                    },
                    severity: Some(DiagnosticSeverity::WARNING),
                    source: Some("opensips-lsp".into()),
                    message: d.message,
                    ..Default::default()
                }
            })
            .collect()
    }

    /// Merge stored `-C` results with fresh analyzer diagnostics and
    /// publish `version` of `uri`, capped.  `skip_if_empty` keeps a
    /// clean document from getting an empty publish.
    async fn merge_and_publish(
        &self,
        uri: &Uri,
        version: i32,
        text: &str,
        skip_if_empty: bool,
        root: Option<&Path>,
    ) {
        self.checked_under
            .insert(uri.clone(), root.map(Path::to_path_buf));
        // a client that pulls gets everything through
        // `textDocument/diagnostic`; pushing as well shows each
        // problem twice
        if *read_lock(&self.diagnostics_pulled) {
            return;
        }
        let merged = self.merged_diags(uri, text, self.open_docs_snapshot(), root);
        if merged.is_empty() && skip_if_empty {
            return;
        }
        self.client
            .publish_diagnostics(uri.clone(), merged, Some(version))
            .await;
    }

    /// Publish an open document again from what is already known.
    async fn republish(&self, uri: &Uri) {
        let Some((version, text)) = self.docs.get(uri).map(|d| d.clone()) else {
            return;
        };
        let root = self.analysis_root_of(uri);
        self.merge_and_publish(uri, version, &text, false, root.as_deref())
            .await;
    }

    /// The open documents whose diagnostics depend on one of the
    /// `changed` files, those files themselves left out.
    ///
    /// A file that is gone is in no closure any more, so a directive that
    /// names it counts as much as the file itself.
    fn open_dependents(&self, changed: &[PathBuf]) -> Vec<Uri> {
        let open: Vec<(Uri, String)> = self
            .docs
            .iter()
            .map(|e| (e.key().clone(), e.value().1.clone()))
            .collect();
        open.into_iter()
            .filter(|(uri, text)| {
                let own = uri.to_file_path();
                let hit = |p: &Path| own.as_deref() != Some(p) && changed.iter().any(|c| c == p);
                self.closure_for(uri, text)
                    .iter()
                    .any(|(p, t)| hit(p) || logic::resolved_includes(p, t).iter().any(|i| hit(i)))
            })
            .map(|(uri, _)| uri)
            .collect()
    }

    /// Bring the other open documents up to date with an edit of `uri`
    /// that changed what it gives them ([`logic::contributions`]).
    async fn announce_edit(&self, uri: &Uri, text: &str) {
        let Some(path) = uri.to_file_path() else {
            return;
        };
        let Some(before) = self
            .announced
            .get_mut(uri)
            .map(|mut t| std::mem::replace(&mut *t, text.to_string()))
        else {
            return;
        };
        if logic::contributions(&path, &before) == logic::contributions(&path, text) {
            return;
        }
        let dependents = self.open_dependents(&[path.into_owned()]);
        if dependents.is_empty() {
            return;
        }
        if *read_lock(&self.diagnostics_pulled) {
            self.refresh_diagnostics().await;
            return;
        }
        for u in dependents {
            self.republish(&u).await;
        }
    }

    /// Move the stored checker results of `uri` along with an edit. The
    /// checker reads the file, so they stand for the text at the last
    /// save; one whose own line was edited is dropped.
    fn move_check_diags(&self, uri: &Uri, old: &str, new: &str) {
        let Some(mut diags) = self.check_diags.get_mut(uri) else {
            return;
        };
        if diags.is_empty() {
            return;
        }
        let moved = logic::lines_after_edit(old, new);
        diags.retain_mut(|d| {
            if d.range == WHOLE_FILE {
                return true;
            }
            let Some(line) = moved(d.range.start.line) else {
                return false;
            };
            d.range.start.line = line;
            d.range.end.line = line;
            true
        });
    }

    /// The diagnostics for one document: the last checker result plus
    /// a fresh analyzer pass, capped.  Shared by the push path and the
    /// pull one so both can never disagree about what is wrong.
    fn merged_diags(
        &self,
        uri: &Uri,
        text: &str,
        open: HashMap<PathBuf, String>,
        root: Option<&Path>,
    ) -> Vec<Diagnostic> {
        let cap = *read_lock(&self.max_diagnostics);
        let mut merged = self
            .check_diags
            .get(uri)
            .map(|v| v.clone())
            .unwrap_or_default();
        if *read_lock(&self.analyzer_enabled)
            && let Some(path) = uri.to_file_path()
        {
            let loader = Self::make_loader(open);
            let cat = read_lock(&self.catalog).clone();
            let (files, truncated) = Self::closure_rooted_at_bounded(root, &path, text, &loader);
            let origin = read_lock(&self.catalog_origin).clone();
            merged.extend(Self::analyzer_lsp_diags(
                &files, truncated, &path, text, &cat, &origin,
            ));
        }
        merged.truncate(cap.max(1));
        merged
    }

    /// Apply the RUNTIME-tunable options (shared by initialize and
    /// workspace/didChangeConfiguration).  Binary/tree/cache paths are
    /// deliberately excluded: those need a restart.
    fn apply_runtime_opts(&self, opts: &serde_json::Value) {
        if let Some(b) = opts
            .get("inlayHintParameterNames")
            .and_then(|v| v.as_bool())
        {
            *write_lock(&self.inlay_parameter_names) = b;
        }
        if let Some(b) = opts.get("snippetCompletions").and_then(|v| v.as_bool()) {
            *write_lock(&self.snippet_completions) = b;
        }
        if let Some(b) = opts.get("analyzerDiagnostics").and_then(|v| v.as_bool()) {
            *write_lock(&self.analyzer_enabled) = b;
        }
        if let Some(b) = opts.get("codeLensReferences").and_then(|v| v.as_bool()) {
            *write_lock(&self.code_lens_refs) = b;
        }
        // absent means unchanged: a didChangeConfiguration payload that
        // omits it must not silently turn assistance back on
        if let Some(b) = opts.get("assistance").and_then(|v| v.as_bool()) {
            *write_lock(&self.assistance) = b;
        } else if let Ok(v) = std::env::var("OPENSIPS_LSP_ASSISTANCE") {
            *write_lock(&self.assistance) = !(v == "0" || v.eq_ignore_ascii_case("false"));
        }
        if let Some(n) = opts.get("maxDiagnostics").and_then(|v| v.as_u64()) {
            *write_lock(&self.max_diagnostics) = (n as usize).max(1);
        }
        if let Some(ms) = opts.get("checkTimeoutMs").and_then(|v| v.as_u64()) {
            *write_lock(&self.check_timeout) = logic::resolve_timeout(
                Some(ms),
                std::env::var("OPENSIPS_LSP_CHECK_TIMEOUT_MS").ok(),
            );
        }
    }

    fn doc_line(text: &str, line: u32) -> String {
        text.lines().nth(line as usize).unwrap_or("").to_string()
    }

    /// The text split into lines once.  Handlers that produce one item
    /// per route, call or diagnostic index this instead of calling
    /// [`Self::doc_line`] per item, which walks the text from the top
    /// each time and made those handlers quadratic.
    fn lines_of(text: &str) -> Vec<&str> {
        text.lines().collect()
    }

    /// Line `n` of a [`Self::lines_of`] table; empty past the end.
    fn line_in<'a>(lines: &[&'a str], n: u32) -> &'a str {
        lines.get(n as usize).copied().unwrap_or("")
    }

    /// The UTF-16 range of a byte-column [`crate::outline::Span`].
    fn span_range(lines: &[&str], s: Span) -> Range {
        let at = |line: u32, col: u32| {
            Position::new(
                line,
                analyze::byte_to_utf16(Self::line_in(lines, line), col as usize),
            )
        };
        Range::new(at(s.start_line, s.start_col), at(s.end_line, s.end_col))
    }

    /// An outline entry as an LSP document symbol, children included.
    fn document_symbol(lines: &[&str], s: Sym) -> DocumentSymbol {
        use crate::outline::SymKind;
        #[allow(deprecated)]
        DocumentSymbol {
            name: s.name,
            detail: s.detail,
            kind: match s.kind {
                SymKind::Module => SymbolKind::MODULE,
                SymKind::Property => SymbolKind::PROPERTY,
                SymKind::Variable => SymbolKind::VARIABLE,
                SymKind::Route => SymbolKind::FUNCTION,
                SymKind::Block => SymbolKind::OBJECT,
            },
            tags: None,
            deprecated: None,
            range: Self::span_range(lines, s.span),
            selection_range: Self::span_range(lines, s.sel),
            children: (!s.children.is_empty()).then(|| {
                s.children
                    .into_iter()
                    .map(|c| Self::document_symbol(lines, c))
                    .collect()
            }),
        }
    }

    /// Whole-line rewrites as LSP edits.  Each edit replaces exactly
    /// one line's content and never its newline, so an edit list can
    /// be applied in any order and the document's line structure is
    /// untouched.
    fn line_edits(text: &str, edits: Vec<LineEdit>) -> Vec<TextEdit> {
        let lines = Self::lines_of(text);
        edits
            .into_iter()
            .map(|e| {
                let old = Self::line_in(&lines, e.line);
                TextEdit {
                    range: Range {
                        start: Position::new(e.line, 0),
                        end: Position::new(e.line, analyze::byte_to_utf16(old, old.len())),
                    },
                    new_text: e.text,
                }
            })
            .collect()
    }

    /// The open buffer for `uri`, or empty when the document is not
    /// open — a call-hierarchy follow-up can name a file the client
    /// never opened.
    fn text_for(&self, uri: &Uri) -> String {
        if let Some(d) = self.docs.get(uri) {
            return d.1.clone();
        }
        // Not open — and for a call-hierarchy follow-up that is the
        // NORMAL case: the item names the file a route is DEFINED in,
        // which is the root while the user is editing an include.
        // Reading it as empty makes its closure empty and the call
        // graph with it, so "nobody calls this" comes back for a route
        // the buffer on screen calls two lines up.  Same cap as the
        // include loader: a hostile file must stay cheap.
        let Some(path) = uri.to_file_path() else {
            return String::new();
        };
        match std::fs::metadata(&path) {
            Ok(m) if m.is_file() && m.len() <= 1_048_576 => {
                std::fs::read_to_string(&path).unwrap_or_default()
            }
            _ => String::new(),
        }
    }

    /// A call-hierarchy item for one route block.
    ///
    /// `range` is the block's whole extent so an editor can frame it;
    /// `selection_range` is the name itself, which is what gets
    /// highlighted on navigation.  `data` carries the route name so
    /// the follow-up calls need not re-derive it from a position.
    fn hierarchy_item(uri: &Uri, b: &Block, lines: &[&str]) -> CallHierarchyItem {
        let name_line = Self::line_in(lines, b.name_line);
        let name_start = analyze::byte_to_utf16(name_line, b.name_col as usize);
        let kw_line = Self::line_in(lines, b.line);
        let end_line = Self::line_in(lines, b.end_line);
        CallHierarchyItem {
            name: if b.name.is_empty() {
                b.kind.clone()
            } else {
                format!("{}[{}]", b.kind, b.name)
            },
            kind: SymbolKind::FUNCTION,
            tags: None,
            detail: None,
            uri: uri.clone(),
            range: Range {
                start: Position::new(b.line, analyze::byte_to_utf16(kw_line, b.col as usize)),
                end: Position::new(
                    b.end_line,
                    analyze::byte_to_utf16(end_line, b.end_col as usize),
                ),
            },
            selection_range: Range {
                start: Position::new(b.name_line, name_start),
                end: Position::new(
                    b.name_line,
                    name_start + analyze::byte_to_utf16(&b.name, b.name.len()),
                ),
            },
            data: Some(serde_json::json!({ "route": b.name })),
        }
    }

    /// The UTF-16 range of one `route(NAME)` call site's name.
    fn call_range(lines: &[&str], call: &Located) -> Range {
        let line = Self::line_in(lines, call.line);
        let start = analyze::byte_to_utf16(line, call.col as usize);
        Range {
            start: Position::new(call.line, start),
            end: Position::new(
                call.line,
                start + analyze::byte_to_utf16(&call.name, call.name.len()),
            ),
        }
    }

    /// The route name a call-hierarchy item stands for.
    fn item_route(item: &CallHierarchyItem) -> Option<String> {
        item.data
            .as_ref()
            .and_then(|d| d.get("route"))
            .and_then(|v| v.as_str())
            .map(str::to_string)
    }

    /// The main-table definition of `name` within an include closure,
    /// as (uri, text, block).
    fn main_definition(files: &[(PathBuf, String)], name: &str) -> Option<(Uri, String, Block)> {
        for (path, text) in files {
            let Some(uri) = Uri::from_file_path(path) else {
                continue;
            };
            if let Some(b) = analyze::route_blocks(text)
                .into_iter()
                .find(|b| b.kind == "route" && b.name == name)
            {
                return Some((uri, text.clone(), b));
            }
        }
        None
    }

    /// A stable identity for one document's diagnostics, so an
    /// unchanged report can say "unchanged" instead of resending.
    fn result_id(diags: &[Diagnostic]) -> String {
        use std::hash::{Hash, Hasher};
        let mut h = DefaultHasher::new();
        for d in diags {
            d.range.start.line.hash(&mut h);
            d.range.start.character.hash(&mut h);
            d.range.end.line.hash(&mut h);
            d.range.end.character.hash(&mut h);
            d.message.hash(&mut h);
        }
        format!("{:x}", h.finish())
    }

    /// Every `*.cfg` under the workspace roots, bounded.
    ///
    /// The bound is announced rather than silent: a truncated sweep
    /// that looks complete is worse than one that says it stopped.
    fn workspace_configs(&self, limit: usize) -> (Vec<PathBuf>, bool) {
        logic::scan_configs(&read_lock(&self.workspace_roots), limit)
    }

    /// Ask the client to watch the files whose contents this server
    /// derives answers from.
    ///
    /// Two kinds matter and neither arrives as a document edit: a
    /// config included by an open file, changed by another tool or a
    /// git checkout, and the documentation tree itself, changed by
    /// rebuilding or switching branches.  Without this the server
    /// keeps answering from a stale read until the buffer happens to
    /// be touched.
    ///
    /// Registration is dynamic because the tree lives wherever the
    /// user put it — usually outside the workspace — so the tree
    /// watcher is a relative pattern rooted at the tree itself.
    async fn register_watchers(&self) {
        // registering against a client that never declared support is
        // a request that may never be answered
        if !*read_lock(&self.watched_files_dynamic) {
            return;
        }
        let mut watchers = vec![FileSystemWatcher {
            glob_pattern: GlobPattern::String(logic::config_watch_glob()),
            kind: None,
        }];
        if let Some(src) = read_lock(&self.src).clone()
            && let Some(base) = Uri::from_file_path(&src)
        {
            for pat in [
                "modules/*/README.md",
                "modules/*/doc/*.xml",
                "docs/manual/*.md",
            ] {
                watchers.push(FileSystemWatcher {
                    glob_pattern: GlobPattern::Relative(RelativePattern {
                        base_uri: OneOf::Right(base.clone()),
                        pattern: pat.into(),
                    }),
                    kind: None,
                });
            }
        }
        let reg = Registration {
            id: "opensips-lsp/watched-files".into(),
            method: "workspace/didChangeWatchedFiles".into(),
            register_options: serde_json::to_value(DidChangeWatchedFilesRegistrationOptions {
                watchers,
            })
            .ok(),
        };
        // time-bounded like the progress round-trip: a client that
        // declares support but never answers must not stall startup,
        // and a decline is not an error worth surfacing
        let _ = tokio::time::timeout(
            Duration::from_millis(500),
            self.client.register_capability(vec![reg]),
        )
        .await;
    }

    /// Harvest the documentation catalogue from the configured source
    /// tree, replacing what is loaded, and report whether the cache
    /// answered.
    ///
    /// Startup and the file watcher share this: a doc tree that
    /// changes on disk has to be re-read, and the cache fingerprint is
    /// content-aware, so a changed file misses it by construction
    /// rather than by any special casing here.
    async fn harvest(&self, with_progress: bool) -> bool {
        let src = read_lock(&self.src).clone();
        let mut cached = false;
        if let Some(src) = src {
            // editors showing workDoneProgress see the harvest as a
            // background job; the create round-trip is time-bounded so
            // clients that never answer cannot stall startup
            let token = NumberOrString::String("opensips-lsp/harvest".into());
            let progress = with_progress
                && tokio::time::timeout(
                    Duration::from_millis(500),
                    self.client.send_request::<request::WorkDoneProgressCreate>(
                        WorkDoneProgressCreateParams {
                            token: token.clone(),
                        },
                    ),
                )
                .await
                .map(|r| r.is_ok())
                .unwrap_or(false);
            if progress {
                self.client
                    .send_notification::<notification::Progress>(ProgressParams {
                        token: token.clone(),
                        value: ProgressParamsValue::WorkDone(WorkDoneProgress::Begin(
                            WorkDoneProgressBegin {
                                title: "Harvesting OpenSIPS documentation".into(),
                                cancellable: Some(false),
                                message: Some(src.clone()),
                                percentage: None,
                            },
                        )),
                    })
                    .await;
            }
            // the harvest runs off the executor thread and outside the
            // handshake; results are cached per tree fingerprint
            let cache_opt = read_lock(&self.cache_dir_opt).clone();
            let src_tree = src.clone();
            let (harvested, core, hit) = tokio::task::spawn_blocking(move || {
                let p = Path::new(&src_tree);
                let cache_dir = cache_opt
                    .map(PathBuf::from)
                    .or_else(|| {
                        std::env::var("OPENSIPS_LSP_CACHE_DIR")
                            .map(PathBuf::from)
                            .ok()
                    })
                    .or_else(|| {
                        std::env::var("XDG_CACHE_HOME")
                            .map(PathBuf::from)
                            .ok()
                            .or_else(|| {
                                std::env::var("HOME")
                                    .map(|h| PathBuf::from(h).join(".cache"))
                                    .ok()
                            })
                            .map(|c| c.join("opensips-lsp"))
                    });
                if let Some(dir) = &cache_dir
                    && let Some((m, c)) = catalog::load_cached(p, dir)
                {
                    return (m, c, true);
                }
                let out = (catalog::harvest_tree(p), catalog::harvest_core(p));
                if let Some(dir) = &cache_dir {
                    let _ = catalog::save_cache(p, dir, &out.0, &out.1);
                }
                (out.0, out.1, false)
            })
            .await
            .unwrap_or_default();
            let empty = harvested.is_empty();
            // a tree the user configured is exact for their build, so
            // its diagnostics name the tree rather than a version
            if !empty {
                *write_lock(&self.catalog_origin) = CatalogOrigin::ConfiguredTree;
            }
            *write_lock(&self.catalog) = harvested;
            *write_lock(&self.core) = core;
            cached = hit;
            if progress {
                self.client
                    .send_notification::<notification::Progress>(ProgressParams {
                        token,
                        value: ProgressParamsValue::WorkDone(WorkDoneProgress::End(
                            WorkDoneProgressEnd { message: None },
                        )),
                    })
                    .await;
            }
            // a tree the user explicitly configured that documents
            // nothing is a misconfiguration, not a quiet default
            if empty {
                self.client
                    .show_message(
                        MessageType::WARNING,
                        format!(
                            "opensips-lsp: '{src}' yields no module documentation — \
                             check that opensipsSrc points at an OpenSIPS source tree"
                        ),
                    )
                    .await;
            }
        }
        cached
    }

    /// The workspace's include graph, from a bounded scan, cached
    /// until something that could move an include directive happens.
    ///
    /// Rebuilding this on every keystroke would read the whole
    /// workspace per character; never rebuilding it would pin a
    /// fragment to a parent it no longer has.  The invalidation points
    /// are [`Self::invalidate_include_graph`]'s callers.
    fn include_graph(&self) -> Arc<IncludeGraph> {
        if let Some(g) = read_lock(&self.include_graph).clone() {
            return g;
        }
        let (configs, truncated) = self.workspace_configs(logic::MAX_CONFIG_FILES);
        // A silent bound is the worst of the three options: the
        // fragment stops being recognised and nothing anywhere says
        // why.  `include_graph` is not async, so the line goes out on
        // its own task.
        if truncated && !self.graph_truncation_logged.swap(true, Ordering::Relaxed) {
            let client = self.client.clone();
            tokio::spawn(async move {
                client
                    .log_message(
                        MessageType::WARNING,
                        format!(
                            "opensips-lsp: the include graph was built from the first {} \
                             configs under the workspace; a file included by a config \
                             outside that set will not be recognised as part of it",
                            logic::MAX_CONFIG_FILES
                        ),
                    )
                    .await;
            });
        }
        let open = self.open_docs_snapshot();
        let mut unreadable: Vec<PathBuf> = Vec::new();
        let scanned: Vec<(PathBuf, String)> = configs
            .into_iter()
            .filter_map(|p| {
                // the same reading the closure will do, so the graph
                // cannot hand out a root the closure then refuses
                let text = match open.get(&p) {
                    Some(t) => t.clone(),
                    None => match logic::read_config(&p) {
                        Some(t) => t,
                        None => {
                            unreadable.push(p);
                            return None;
                        }
                    },
                };
                Some((p, text))
            })
            .collect();
        // Same principle as the scan bound: a config the graph could
        // not read is a config whose fragments quietly stop being
        // recognised, so it is named rather than dropped in silence.
        if !unreadable.is_empty() && !self.unreadable_logged.swap(true, Ordering::Relaxed) {
            let client = self.client.clone();
            let names: Vec<String> = unreadable
                .iter()
                .take(5)
                .map(|p| p.display().to_string())
                .collect();
            let n = unreadable.len();
            tokio::spawn(async move {
                client
                    .log_message(
                        MessageType::WARNING,
                        format!(
                            "opensips-lsp: {n} config(s) could not be read for the include \
                             graph — too large (over 1 MiB) or not readable; files \
                             they include will not be recognised as part of them: {}",
                            names.join(", ")
                        ),
                    )
                    .await;
            });
        }
        let g = Arc::new(IncludeGraph::build(&scanned));
        *write_lock(&self.include_graph) = Some(g.clone());
        g
    }

    /// Drop the cached include graph; the next question rebuilds it.
    fn invalidate_include_graph(&self) {
        *write_lock(&self.include_graph) = None;
    }

    /// The config `uri` must be analysed as part of, or `None` when it
    /// is a program in its own right (or the workspace never saw it).
    fn analysis_root_of(&self, uri: &Uri) -> Option<PathBuf> {
        let path = uri.to_file_path()?;
        self.include_graph().analysis_root(&path)
    }

    /// `opensips/analysisRoot`: the config the given document is
    /// analysed as part of, or `null` when it is a program in its own
    /// right — or a file this workspace has never included.
    ///
    /// This is how an editor tells a piece of an OpenSIPS
    /// configuration from any other `.cfg` on disk.  The extension
    /// cannot claim `*.cfg` statically without hijacking every
    /// unrelated config file in the workspace, and an included
    /// fragment is rarely named so a filename pattern could catch it
    /// — but the configuration that includes it says exactly what it
    /// is.
    ///
    /// # Errors
    ///
    /// Never: the method returns a `Result` because a tower-lsp custom
    /// method must.
    pub async fn analysis_root(&self, p: AnalysisRootParams) -> Result<Option<String>> {
        Ok(self
            .analysis_root_of(&p.uri)
            .and_then(Uri::from_file_path)
            .map(|u| u.as_str().to_string()))
    }

    /// The include closure an open document is answered in: its own
    /// when it is a root, its ROOT's when it is an included fragment
    /// (open buffers first, disk fallback).  Non-file documents get a
    /// single-entry closure.
    fn closure_for(&self, uri: &Uri, text: &str) -> Vec<(PathBuf, String)> {
        let Some(path) = uri.to_file_path() else {
            return vec![(PathBuf::new(), text.to_string())];
        };
        let loader = Self::make_loader(self.open_docs_snapshot());
        Self::closure_rooted_at(self.analysis_root_of(uri).as_deref(), &path, text, &loader)
    }

    /// The route name under an LSP (UTF-16) position with its
    /// namespace, if any.
    fn route_name_at(text: &str, pos: Position) -> Option<(String, RouteNs)> {
        let line = text.lines().nth(pos.line as usize)?;
        let byte_col = analyze::utf16_to_byte(line, pos.character) as u32;
        logic::route_symbol_ns_at(text, pos.line, byte_col)
    }

    /// UTF-16 range of one route-name occurrence.
    fn occurrence_range(lines: &[&str], l: &Located) -> Range {
        let lt = Self::line_in(lines, l.line);
        let s = analyze::byte_to_utf16(lt, l.col as usize);
        let e = analyze::byte_to_utf16(lt, l.col as usize + l.name.len());
        Range {
            start: Position::new(l.line, s),
            end: Position::new(l.line, e),
        }
    }

    /// The byte offset of an LSP (UTF-16) position; a line past the
    /// end clamps to the end of the text.
    fn offset_at(text: &str, pos: Position) -> usize {
        let mut start = 0;
        for (n, line) in text.split_inclusive('\n').enumerate() {
            if n == pos.line as usize {
                // a column past the end stays on this line
                let body = line.strip_suffix('\n').unwrap_or(line);
                return start + analyze::utf16_to_byte(body, pos.character);
            }
            start += line.len();
        }
        text.len()
    }

    fn line_prefix(text: &str, pos: Position) -> String {
        text.lines()
            .nth(pos.line as usize)
            .map(|l| {
                let e = analyze::utf16_to_byte(l, pos.character);
                l[..e].to_string()
            })
            .unwrap_or_default()
    }

    /// Run the checker for `uri` and publish the result.
    ///
    /// `quiet_when_clean` suppresses the empty publish a clean
    /// document would otherwise get in analyzer-only mode — the
    /// no-checks contract for a freshly opened file.  A re-check driven
    /// by something the user did NOT type, such as a watched include
    /// changing under them, must not be quiet: if the warning on
    /// screen is no longer true, the editor has to be told.
    async fn check_publishing(&self, uri: &Uri, quiet_when_clean: bool) {
        self.check_inner(uri, quiet_when_clean).await;
        // the checker is asynchronous, so a pulling client has already
        // been answered from the previous result; tell it to ask again
        self.refresh_diagnostics().await;
    }

    /// Ask a pulling client to re-request diagnostics.
    ///
    /// Push clients get the new result published; pull clients have to
    /// be invited, or an answer computed before the checker finished
    /// would be the last word.
    async fn refresh_diagnostics(&self) {
        let should = *read_lock(&self.diagnostics_pulled) && *read_lock(&self.diagnostics_refresh);
        if should {
            let _ = self
                .client
                .send_request::<request::WorkspaceDiagnosticRefresh>(())
                .await;
        }
    }

    async fn check_inner(&self, uri: &Uri, quiet_when_clean: bool) {
        if uri.scheme().as_str() != "file" {
            return;
        }
        let Some(path) = uri.to_file_path() else {
            return;
        };
        let path_str = path.display().to_string();
        // The checker is handed a PROGRAM.  When the document on
        // screen is an included fragment that program is its root, not
        // the fragment: checked on its own a fragment reports every
        // construct it continues as a syntax error.
        let root = self.analysis_root_of(uri);
        let check_path: PathBuf = match &root {
            Some(r) => r.clone(),
            None => path.to_path_buf(),
        };
        let check_path_str = check_path.display().to_string();
        // snapshot the buffer BEFORE the subprocess runs: ranges are
        // mapped through exactly this text, and the publish carries
        // exactly this version
        let (snap_version, snap_text) = self
            .docs
            .get(uri)
            .map(|d| d.clone())
            .unwrap_or((0, String::new()));
        let cap = *read_lock(&self.max_diagnostics);
        let Some(bin) = read_lock(&self.opensips_bin).clone() else {
            // -C disabled: analyzer-only pass
            self.check_diags.insert(uri.clone(), Vec::new());
            self.merge_and_publish(
                uri,
                snap_version,
                &snap_text,
                quiet_when_clean,
                root.as_deref(),
            )
            .await;
            return;
        };
        // latest-wins: this check supersedes any older one for the URI
        let my_gen = {
            let mut e = self.check_super.entry(uri.clone()).or_insert(0);
            *e += 1;
            *e
        };
        let superseded = |m: &DashMap<Uri, u64>, u: &Uri| m.get(u).map(|g| *g) != Some(my_gen);
        // one -C at a time; a burst of didOpen events must not fork a
        // process per file
        let _gate = self.check_gate.lock().await;
        // a newer check arrived while this one queued: evaporate
        if superseded(&self.check_super, uri) {
            return;
        }
        // test-only hook: slow the check down to make races observable
        if let Some(ms) = std::env::var("OPENSIPS_LSP_TEST_CHECK_DELAY_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
        {
            tokio::time::sleep(Duration::from_millis(ms)).await;
        }
        // stream stdout+stderr with a byte cap: the timeout bounds
        // seconds, this bounds memory — a flooding checker is killed
        let out_cap = std::env::var("OPENSIPS_LSP_OUTPUT_CAP_BYTES")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(1_048_576);
        let fut = async {
            let mut child = tokio::process::Command::new(&bin)
                .arg("-C")
                .arg("-f")
                .arg(&check_path_str)
                // relative includes/module paths resolve against the
                // checker's cwd — run from the cfg's dir like the CLI
                .current_dir(
                    check_path
                        .parent()
                        .filter(|p| !p.as_os_str().is_empty())
                        .unwrap_or_else(|| Path::new(".")),
                )
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .spawn()?;
            use tokio::io::AsyncReadExt;
            async fn read_capped(
                mut s: impl AsyncRead + Unpin,
                cap: usize,
            ) -> std::io::Result<(Vec<u8>, bool)> {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 8192];
                loop {
                    let n = s.read(&mut chunk).await?;
                    if n == 0 {
                        return Ok((buf, false));
                    }
                    if buf.len() + n > cap {
                        return Ok((buf, true));
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
            }
            let stdout = child.stdout.take().expect("piped");
            let stderr = child.stderr.take().expect("piped");
            let (o, e) = tokio::join!(read_capped(stdout, out_cap), read_capped(stderr, out_cap));
            let (o_buf, o_capped) = o?;
            let (e_buf, e_capped) = e?;
            if o_capped || e_capped {
                let _ = child.kill().await;
                return Ok::<_, std::io::Error>((None, Vec::new(), Vec::new()));
            }
            let status = child.wait().await?;
            Ok((Some(status), o_buf, e_buf))
        };
        let check_timeout = *read_lock(&self.check_timeout);
        // watch for a newer check while the subprocess runs: dropping
        // `fut` kills the child (kill_on_drop)
        let super_watch = async {
            loop {
                tokio::time::sleep(Duration::from_millis(50)).await;
                if superseded(&self.check_super, uri) {
                    break;
                }
            }
        };
        let timed = tokio::select! {
            r = tokio::time::timeout(check_timeout, fut) => r,
            _ = super_watch => return,
        };
        let out = match timed {
            Ok(r) => r,
            Err(_) => {
                self.client
                    .log_message(
                        MessageType::WARNING,
                        format!(
                            "opensips-lsp: '{bin} -C' timed out after {:?} on {check_path_str}",
                            check_timeout
                        ),
                    )
                    .await;
                // an incomplete check must not leave stale results pinned
                self.check_diags.insert(uri.clone(), Vec::new());
                self.merge_and_publish(uri, snap_version, &snap_text, false, root.as_deref())
                    .await;
                return;
            }
        };
        let Ok((status, o_buf, e_buf)) = out else {
            self.client
                .log_message(
                    MessageType::WARNING,
                    format!("opensips-lsp: cannot run '{bin} -C' (configure opensipsPath)"),
                )
                .await;
            self.check_diags.insert(uri.clone(), Vec::new());
            self.merge_and_publish(uri, snap_version, &snap_text, false, root.as_deref())
                .await;
            return;
        };
        let Some(status) = status else {
            // capped: the run's output is untrustworthy — clear and log
            self.client
                .log_message(
                    MessageType::WARNING,
                    format!(
                        "opensips-lsp: '{bin} -C' exceeded the output cap ({out_cap} bytes) on {check_path_str}; run discarded"
                    ),
                )
                .await;
            self.check_diags.insert(uri.clone(), Vec::new());
            self.merge_and_publish(uri, snap_version, &snap_text, false, root.as_deref())
                .await;
            return;
        };
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&o_buf),
            String::from_utf8_lossy(&e_buf)
        );
        let rc = status.code().unwrap_or(-1);
        // the buffer moved while the check ran: results belong to a
        // text that no longer exists — suppress; the next save re-checks
        let current = self.docs.get(uri).map(|d| d.0);
        if current.is_some() && current != Some(snap_version) {
            self.client
                .log_message(
                    MessageType::INFO,
                    format!("opensips-lsp: discarding stale check of {path_str} (buffer changed)"),
                )
                .await;
            return;
        }
        // opensips reports byte columns; the client expects UTF-16 units
        let doc_text = snap_text.clone();
        let parsed = diag::parse_check_output(&text, rc);
        let mut diags: Vec<Diagnostic> = parsed
            .iter()
            .filter_map(|d| {
                let (line, c0, c1, message) = if root.is_some() {
                    // a FRAGMENT shows the errors that name IT, at its
                    // own lines; the root's and its siblings' belong to
                    // their own buffers.  Nothing is lost by dropping
                    // them here — the fallback below refuses to let a
                    // failed check render as clean.
                    let f = logic::fragment_check_diag(&check_path, &path, d)?;
                    (f.line, f.col_start, f.col_end, f.message)
                } else if logic::diag_matches_file(&d.file, &path) {
                    (d.line, d.col_start, d.col_end, d.message.clone())
                } else {
                    // errors inside include_file targets are
                    // re-attributed to the root (at the include
                    // directive) instead of being dropped: a broken
                    // config must never render as clean
                    let f = logic::attribute_foreign_diag(
                        &path, &doc_text, &d.file, d.line, &d.message,
                    );
                    (f.line, f.col_start, f.col_end, f.message)
                };
                Some(Diagnostic {
                    range: {
                        let lt = Self::doc_line(&doc_text, line);
                        Range {
                            start: Position::new(line, analyze::byte_to_utf16(&lt, c0 as usize)),
                            end: Position::new(line, analyze::byte_to_utf16(&lt, c1 as usize)),
                        }
                    },
                    severity: Some(match d.severity {
                        Severity::Error => DiagnosticSeverity::ERROR,
                        Severity::Warning => DiagnosticSeverity::WARNING,
                    }),
                    source: Some("opensips -C".into()),
                    message,
                    ..Default::default()
                })
            })
            .collect();
        // the program this fragment belongs to does not compile, and
        // nothing that failed is in this file: say so here rather than
        // show a clean buffer, and name where the problem actually is
        if diags.is_empty() && rc != 0 && root.is_some() {
            diags.push(Diagnostic {
                range: WHOLE_FILE,
                severity: Some(DiagnosticSeverity::ERROR),
                source: Some("opensips -C".into()),
                message: logic::check_failure_note(parsed.first(), rc),
                ..Default::default()
            });
        }
        if diags.len() > cap {
            self.client
                .log_message(
                    MessageType::INFO,
                    format!(
                        "opensips-lsp: {} diagnostics on {path_str}, publishing the first {cap} (maxDiagnostics)",
                        diags.len()
                    ),
                )
                .await;
            diags.truncate(cap);
        }
        self.check_diags.insert(uri.clone(), diags);
        self.merge_and_publish(uri, snap_version, &snap_text, false, root.as_deref())
            .await;
    }
}

impl LanguageServer for Backend {
    async fn initialize(&self, p: InitializeParams) -> Result<InitializeResult> {
        // Resolution order: initializationOptions, then environment.
        *write_lock(&self.watched_files_dynamic) = p
            .capabilities
            .workspace
            .as_ref()
            .and_then(|w| w.did_change_watched_files.as_ref())
            .and_then(|d| d.dynamic_registration)
            .unwrap_or(false);
        // a client that pulls must not also be pushed to: it would
        // show every diagnostic twice
        *write_lock(&self.diagnostics_pulled) = p
            .capabilities
            .text_document
            .as_ref()
            .and_then(|t| t.diagnostic.as_ref())
            .is_some();
        *write_lock(&self.snippet_support) = p
            .capabilities
            .text_document
            .as_ref()
            .and_then(|t| t.completion.as_ref())
            .and_then(|c| c.completion_item.as_ref())
            .and_then(|i| i.snippet_support)
            .unwrap_or(false);
        *write_lock(&self.diagnostics_refresh) = p
            .capabilities
            .workspace
            .as_ref()
            .and_then(|w| w.diagnostics.as_ref())
            .and_then(|d| d.refresh_support)
            .unwrap_or(false);
        *write_lock(&self.workspace_roots) = p
            .workspace_folders
            .iter()
            .flatten()
            .filter_map(|f| f.uri.to_file_path().map(|p| p.into_owned()))
            .collect();
        let opts = p.initialization_options.unwrap_or_default();
        let bin = logic::resolve_bin(
            opts.get("opensipsPath").and_then(|v| v.as_str()),
            std::env::var("OPENSIPS_LSP_BIN").ok(),
        );
        *write_lock(&self.opensips_bin) = bin;

        self.apply_runtime_opts(&opts);
        if let Some(d) = opts.get("cacheDir").and_then(|v| v.as_str())
            && !d.is_empty()
        {
            *write_lock(&self.cache_dir_opt) = Some(d.to_string());
        }

        let src = opts
            .get("opensipsSrc")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .or_else(|| std::env::var("OPENSIPS_LSP_SRC").ok())
            .filter(|s| !s.is_empty());
        // the harvest happens in `initialized` so a large tree never
        // delays the initialize handshake
        *write_lock(&self.src) = src;

        *write_lock(&self.version_in_hints) = opts
            .get("versionInHints")
            .and_then(|v| v.as_bool())
            .unwrap_or_else(|| {
                std::env::var("OPENSIPS_LSP_VERSION_IN_HINTS")
                    .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                    .unwrap_or(false)
            });

        *write_lock(&self.wanted_version) = opts
            .get("opensipsVersion")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .or_else(|| std::env::var("OPENSIPS_LSP_VERSION").ok())
            .filter(|s| !s.is_empty());

        Ok(InitializeResult {
            offset_encoding: None,
            server_info: Some(ServerInfo {
                name: "opensips-lsp".into(),
                version: Some(env!("CARGO_PKG_VERSION").into()),
            }),
            capabilities: ServerCapabilities {
                // A server that does not SAY it handles workspace
                // folder changes is never told about them, and every
                // fragment in a folder added after startup stays
                // unrecognised until the window is reloaded.
                workspace: Some(WorkspaceServerCapabilities {
                    workspace_folders: Some(WorkspaceFoldersServerCapabilities {
                        supported: Some(true),
                        change_notifications: Some(OneOf::Left(true)),
                    }),
                    // renaming a fragment rewrites the includes that
                    // name it; the include graph decides which files
                    // those are, so every file rename is asked about
                    file_operations: Some(WorkspaceFileOperationsServerCapabilities {
                        will_rename: Some(FileOperationRegistrationOptions {
                            filters: vec![FileOperationFilter {
                                scheme: Some("file".to_string()),
                                pattern: FileOperationPattern {
                                    glob: "**/*".to_string(),
                                    matches: Some(FileOperationPatternKind::File),
                                    options: None,
                                },
                            }],
                        }),
                        ..Default::default()
                    }),
                }),
                text_document_sync: Some(TextDocumentSyncCapability::Options(
                    TextDocumentSyncOptions {
                        open_close: Some(true),
                        change: Some(TextDocumentSyncKind::FULL),
                        save: Some(TextDocumentSyncSaveOptions::Supported(true)),
                        ..Default::default()
                    },
                )),
                completion_provider: Some(CompletionOptions {
                    trigger_characters: Some(vec!["\"".into(), "$".into(), "/".into()]),
                    ..Default::default()
                }),
                signature_help_provider: Some(SignatureHelpOptions {
                    trigger_characters: Some(vec!["(".into(), ",".into()]),
                    retrigger_characters: None,
                    work_done_progress_options: Default::default(),
                }),
                hover_provider: Some(HoverProviderCapability::Simple(true)),
                inlay_hint_provider: Some(OneOf::Left(true)),
                definition_provider: Some(OneOf::Left(true)),
                diagnostic_provider: Some(DiagnosticServerCapabilities::Options(
                    DiagnosticOptions {
                        identifier: Some("opensips-lsp".into()),
                        // a document's diagnostics depend on the files
                        // it includes, so an edit elsewhere can change
                        // them
                        inter_file_dependencies: true,
                        workspace_diagnostics: true,
                        work_done_progress_options: Default::default(),
                    },
                )),
                document_formatting_provider: Some(OneOf::Left(true)),
                document_range_formatting_provider: Some(OneOf::Left(true)),
                document_symbol_provider: Some(OneOf::Left(true)),
                folding_range_provider: Some(FoldingRangeProviderCapability::Simple(true)),
                selection_range_provider: Some(SelectionRangeProviderCapability::Simple(true)),
                references_provider: Some(OneOf::Left(true)),
                document_highlight_provider: Some(OneOf::Left(true)),
                rename_provider: Some(OneOf::Right(RenameOptions {
                    prepare_provider: Some(true),
                    work_done_progress_options: Default::default(),
                })),
                document_link_provider: Some(DocumentLinkOptions {
                    resolve_provider: Some(false),
                    work_done_progress_options: Default::default(),
                }),
                workspace_symbol_provider: Some(OneOf::Left(true)),
                call_hierarchy_provider: Some(CallHierarchyServerCapability::Simple(true)),
                code_action_provider: Some(CodeActionProviderCapability::Simple(true)),
                semantic_tokens_provider: Some(
                    SemanticTokensServerCapabilities::SemanticTokensOptions(
                        SemanticTokensOptions {
                            legend: SemanticTokensLegend {
                                token_types: vec![
                                    SemanticTokenType::FUNCTION,
                                    SemanticTokenType::VARIABLE,
                                ],
                                token_modifiers: vec![],
                            },
                            full: Some(SemanticTokensFullOptions::Bool(true)),
                            range: Some(true),
                            work_done_progress_options: Default::default(),
                        },
                    ),
                ),
                code_lens_provider: Some(CodeLensOptions {
                    resolve_provider: Some(false),
                }),
                ..Default::default()
            },
        })
    }

    async fn initialized(&self, _: InitializedParams) {
        let cached = self.harvest(true).await;
        self.register_watchers().await;
        // Core parameters, functions and pseudo-variables are the
        // LANGUAGE, not a module.  Without a configured tree the
        // harvest yields none of them, which left `log_level` and
        // every other global uncompletable until the user had a
        // source checkout.  The vendored catalogue fills that in; a
        // real tree always wins, because only that is exact for the
        // user's build.
        let builtin = {
            let core = read_lock(&self.core);
            core.functions.is_empty() && core.params.is_empty() && core.pvars.is_empty()
        };
        if builtin {
            // the vendored entries carry no text: each shows its note
            // and a link to its section of the manual
            let mut core = catalog::builtin_core_shown();
            if *read_lock(&self.version_in_hints) {
                // the core catalogue is one vendored artefact: it names
                // its OWN release, not the module release in use
                let note = catalog::version_note("core", &catalog::builtin_core().version);
                catalog::note_core(&mut core, &note);
            }
            *write_lock(&self.core) = core;
        }
        // The same argument one level up: `is_method` is a sipmsgops
        // function, so a core-only fallback still left every module
        // call undocumented and `loadmodule "` offering nothing.  What
        // a module exports moves between releases, so a harvested tree
        // REPLACES this rather than merging — blending two versions
        // would be wrong in a way neither is alone.
        let builtin_mods = read_lock(&self.catalog).is_empty();
        if builtin_mods {
            let wanted = read_lock(&self.wanted_version).clone();
            // An unsupported release must not silently become the
            // newest: the user would then read warnings about a
            // release they did not ask for, with nothing saying so.
            let chosen = match wanted {
                Some(v) => match catalog::builtin_modules_at(&v) {
                    Some(b) => b,
                    None => {
                        self.client
                            .log_message(
                                MessageType::WARNING,
                                format!(
                                    "opensips-lsp: no built-in catalogue for OpenSIPS {v} — \
                                     supported: {}; using {}",
                                    catalog::builtin_versioned().versions().join(", "),
                                    catalog::builtin_versioned().newest()
                                ),
                            )
                            .await;
                        catalog::builtin_modules().clone()
                    }
                },
                None => catalog::builtin_modules().clone(),
            };
            let mut modules = chosen.modules;
            catalog::link_modules(&mut modules, &chosen.version);
            if *read_lock(&self.version_in_hints) {
                let note = catalog::version_note("module", &chosen.version);
                catalog::note_modules(&mut modules, &note);
            }
            *write_lock(&self.catalog) = modules;
            *write_lock(&self.catalog_origin) = CatalogOrigin::BuiltIn(chosen.version);
        }
        let n = read_lock(&self.catalog).len();
        let c = read_lock(&self.core).functions.len();
        let mut tag = if cached {
            ", cached".to_string()
        } else {
            String::new()
        };
        if builtin || builtin_mods {
            let what = match (builtin, builtin_mods) {
                (true, true) => "core and module docs",
                (true, false) => "core docs",
                _ => "module docs",
            };
            let version = if builtin {
                &catalog::builtin_core().version
            } else {
                &catalog::builtin_modules().version
            };
            tag.push_str(&format!(", {what} built in from {version}"));
        }
        // Tell the client what it is judging against, so the editor can
        // show it without waiting for something to go wrong.
        let origin = read_lock(&self.catalog_origin).clone();
        self.client
            .send_notification::<CatalogueNotification>(CatalogueStatus {
                describe: origin.describe(),
                version: match &origin {
                    CatalogOrigin::BuiltIn(v) => Some(v.clone()),
                    CatalogOrigin::ConfiguredTree => None,
                },
            })
            .await;
        self.client
            .log_message(
                MessageType::INFO,
                format!("opensips-lsp ready ({n} documented modules, {c} core functions{tag})"),
            )
            .await;
    }

    async fn shutdown(&self) -> Result<()> {
        Ok(())
    }

    async fn did_change_configuration(&self, p: DidChangeConfigurationParams) {
        // accept both the flat init-option shape and the VS Code
        // nested one ({"opensipsLsp": {...}})
        let s = &p.settings;
        let opts = s.get("opensipsLsp").unwrap_or(s);
        self.apply_runtime_opts(opts);
        // re-publish every open document under the new configuration
        let open: Vec<Uri> = self.docs.iter().map(|e| e.key().clone()).collect();
        for uri in open {
            self.republish(&uri).await;
        }
        // a client that pulls was sent nothing above. On a task of its
        // own, because it waits for the client's answer.
        let state = self.0.clone();
        tokio::spawn(async move { state.refresh_diagnostics().await });
    }

    async fn did_open(&self, p: DidOpenTextDocumentParams) {
        let uri = p.text_document.uri;
        self.docs
            .insert(uri.clone(), (p.text_document.version, p.text_document.text));
        // an opened buffer outranks the disk copy the scan read
        self.invalidate_include_graph();
        self.spawn_check(uri, true);
    }

    async fn did_change(&self, p: DidChangeTextDocumentParams) {
        let Some(change) = p.content_changes.into_iter().last() else {
            return;
        };
        let uri = p.text_document.uri;
        let version = p.text_document.version;
        let previous = self
            .docs
            .insert(uri.clone(), (version, change.text.clone()));
        if let Some((_, old)) = &previous {
            self.move_check_diags(&uri, old, &change.text);
        }
        // An edit that adds or removes an include directive changes
        // which file is a fragment of which; nothing else does, so the
        // graph survives ordinary typing.
        let targets = |text: &str| -> HashSet<PathBuf> {
            uri.to_file_path()
                .map(|p| logic::resolved_includes(&p, text).into_iter().collect())
                .unwrap_or_default()
        };
        let before = previous
            .as_ref()
            .map(|(_, old)| targets(old))
            .unwrap_or_default();
        let after = targets(&change.text);
        if before != after {
            self.invalidate_include_graph();
            // A file that just gained or lost an include is a file
            // whose analysis root just changed, and typing the
            // `include_file` line is the FIX for the warnings it was
            // showing.  Leaving them up until that buffer is next
            // touched makes the fix look like it did not work.
            let moved: Vec<PathBuf> = before.symmetric_difference(&after).cloned().collect();
            let stale: Vec<Uri> = self
                .docs
                .iter()
                .filter(|e| e.key() != &uri)
                .filter(|e| {
                    e.key()
                        .to_file_path()
                        .is_some_and(|p| moved.iter().any(|t| *t == *p))
                })
                .map(|e| e.key().clone())
                .collect();
            for u in stale {
                self.spawn_check(u, false);
            }
        }
        // debounced analyzer pass: fast feedback between saves
        if !*read_lock(&self.analyzer_enabled) || uri.scheme().as_str() != "file" {
            return;
        }
        if let Some((_, old)) = previous {
            self.announced.entry(uri.clone()).or_insert(old);
        }
        let generation = {
            let mut e = self.change_gen.entry(uri.clone()).or_insert(0);
            *e += 1;
            *e
        };
        let state = self.0.clone();
        let debounce = std::env::var("OPENSIPS_LSP_ANALYZER_DEBOUNCE_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(300);
        let text = change.text;
        let root = self.analysis_root_of(&uri);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(debounce)).await;
            // superseded by a newer edit: let the newest task publish
            if state.change_gen.get(&uri).map(|g| *g) != Some(generation) {
                return;
            }
            state
                .merge_and_publish(&uri, version, &text, false, root.as_deref())
                .await;
            state.announce_edit(&uri, &text).await;
        });
    }

    async fn diagnostic(
        &self,
        p: DocumentDiagnosticParams,
    ) -> Result<DocumentDiagnosticReportResult> {
        let uri = p.text_document.uri;
        let text = self.text_for(&uri);
        let diags = self.merged_diags(
            &uri,
            &text,
            self.open_docs_snapshot(),
            self.analysis_root_of(&uri).as_deref(),
        );
        let id = State::result_id(&diags);
        if p.previous_result_id.as_deref() == Some(id.as_str()) {
            return Ok(DocumentDiagnosticReportResult::Report(
                DocumentDiagnosticReport::Unchanged(RelatedUnchangedDocumentDiagnosticReport {
                    related_documents: None,
                    unchanged_document_diagnostic_report: UnchangedDocumentDiagnosticReport {
                        result_id: id,
                    },
                }),
            ));
        }
        Ok(DocumentDiagnosticReportResult::Report(
            DocumentDiagnosticReport::Full(RelatedFullDocumentDiagnosticReport {
                related_documents: None,
                full_document_diagnostic_report: FullDocumentDiagnosticReport {
                    result_id: Some(id),
                    items: diags,
                },
            }),
        ))
    }

    async fn workspace_diagnostic(
        &self,
        _: WorkspaceDiagnosticParams,
    ) -> Result<WorkspaceDiagnosticReportResult> {
        // Only ROOT configs are reported.  A config that another one
        // includes is a fragment, not a program: checking it on its own
        // would flag every route its parent defines as undefined and
        // every construct it continues as a syntax error.  Roots are
        // the files nothing else includes, and their closures already
        // cover the fragments.
        //
        // A root counts when it is named as an OpenSIPS configuration or
        // open in the editor: any other `.cfg` in the workspace may be
        // another program's.
        //
        // Which file is a root is the include graph's answer, read the
        // same way the graph and the closures read: two readers would
        // be two answers about which file is a program.
        let (configs, truncated) = self.workspace_configs(logic::MAX_CONFIG_FILES);
        let graph = self.include_graph();
        if truncated {
            self.client
                .log_message(
                    MessageType::INFO,
                    format!(
                        "opensips-lsp: workspace diagnostics stopped at {} configs; \
                         the sweep is incomplete",
                        logic::MAX_CONFIG_FILES
                    ),
                )
                .await;
        }

        let open = self.open_docs_snapshot();
        let mut items = Vec::new();
        for path in &configs {
            if graph.is_included(path) || !(logic::is_named_config(path) || open.contains_key(path))
            {
                continue;
            }
            let Some(uri) = Uri::from_file_path(path) else {
                continue;
            };
            // the open buffer wins over what is on disk
            let Some(text) = open.get(path).cloned().or_else(|| logic::read_config(path)) else {
                continue;
            };
            let diags = self.merged_diags(
                &uri,
                &text,
                open.clone(), // the sweep reports ROOTS only, so each is its own
                // analysis context by construction
                None,
            );
            items.push(WorkspaceDocumentDiagnosticReport::Full(
                WorkspaceFullDocumentDiagnosticReport {
                    uri,
                    version: None,
                    full_document_diagnostic_report: FullDocumentDiagnosticReport {
                        result_id: Some(State::result_id(&diags)),
                        items: diags,
                    },
                },
            ));
        }
        Ok(WorkspaceDiagnosticReportResult::Report(
            WorkspaceDiagnosticReport { items },
        ))
    }

    async fn did_change_workspace_folders(&self, p: DidChangeWorkspaceFoldersParams) {
        {
            let mut roots = write_lock(&self.workspace_roots);
            for removed in &p.event.removed {
                if let Some(path) = removed.uri.to_file_path() {
                    roots.retain(|r| *r != *path);
                }
            }
            for added in &p.event.added {
                if let Some(path) = added.uri.to_file_path() {
                    let path = path.into_owned();
                    if !roots.contains(&path) {
                        roots.push(path);
                    }
                }
            }
        }
        // the graph is built from those folders and nothing else
        self.invalidate_include_graph();
        self.register_watchers().await;
    }

    async fn did_change_watched_files(&self, p: DidChangeWatchedFilesParams) {
        let src = read_lock(&self.src).clone();
        let mut doc_tree_changed = false;
        let mut changed: Vec<PathBuf> = Vec::new();
        for ev in &p.changes {
            let Some(path) = ev.uri.to_file_path() else {
                continue;
            };
            if src.as_ref().is_some_and(|s| path.starts_with(Path::new(s))) {
                doc_tree_changed = true;
            } else {
                changed.push(path.into_owned());
            }
        }

        if doc_tree_changed {
            // the fingerprint is content-aware, so this re-reads rather
            // than serving the stale cache entry
            self.harvest(false).await;
        }

        if changed.is_empty() {
            return;
        }
        // a config appearing, vanishing or gaining an include directive
        // changes which file is a fragment of which
        self.invalidate_include_graph();
        // an open document whose include closure contains a changed
        // file is answering from a stale read: re-check it. So is one
        // that is part of another root now, or of none: a deleted root
        // is in no closure and names nothing.
        let mut stale = self.open_dependents(&changed);
        let open: Vec<Uri> = self.docs.iter().map(|e| e.key().clone()).collect();
        for uri in open {
            let root = self.analysis_root_of(&uri);
            let moved = self.checked_under.get(&uri).is_some_and(|r| *r != root);
            if moved && !stale.contains(&uri) {
                stale.push(uri);
            }
        }
        for uri in stale {
            // not something the user typed: if the warning on
            // screen is no longer true, say so explicitly
            self.spawn_check(uri, false);
        }
    }

    async fn did_save(&self, p: DidSaveTextDocumentParams) {
        self.spawn_check(p.text_document.uri, true);
    }

    async fn did_close(&self, p: DidCloseTextDocumentParams) {
        self.docs.remove(&p.text_document.uri);
        self.check_diags.remove(&p.text_document.uri);
        self.change_gen.remove(&p.text_document.uri);
        self.announced.remove(&p.text_document.uri);
        self.checked_under.remove(&p.text_document.uri);
        self.memo.evict(p.text_document.uri.as_str());
        // the buffer that outranked the disk copy is gone
        self.invalidate_include_graph();
    }

    async fn completion(&self, p: CompletionParams) -> Result<Option<CompletionResponse>> {
        if !*read_lock(&self.assistance) {
            return Ok(None);
        }
        let uri = p.text_document_position.text_document.uri;
        let Some(text) = self.docs.get(&uri).map(|d| d.1.clone()) else {
            return Ok(None);
        };
        let pos = p.text_document_position.position;
        // nothing typed in a comment is code, so nothing is offered
        let inside = analyze::open_at(&text, State::offset_at(&text, pos));
        if inside == Class::Comment {
            return Ok(Some(CompletionResponse::Array(Vec::new())));
        }
        let prefix = State::line_prefix(&text, pos);
        // inside `include_file "..."`: the entries of the directory the
        // path names so far, replacing only what follows its last `/`
        if let Some(typed) = logic::include_path_context(&prefix) {
            let Some(path) = uri.to_file_path() else {
                return Ok(Some(CompletionResponse::Array(Vec::new())));
            };
            let segment = typed.rsplit('/').next().unwrap_or("");
            let range = Range {
                start: Position::new(
                    pos.line,
                    pos.character
                        .saturating_sub(segment.encode_utf16().count() as u32),
                ),
                end: pos,
            };
            let list = |dir: &Path| -> Vec<(String, bool)> {
                std::fs::read_dir(dir)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| {
                        (
                            e.file_name().to_string_lossy().into_owned(),
                            e.path().is_dir(),
                        )
                    })
                    .collect()
            };
            let items = logic::include_path_completions(&path, typed, &list)
                .into_iter()
                .map(|c| CompletionItem {
                    text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                        range,
                        new_text: c.label.clone(),
                    })),
                    kind: Some(if c.kind == CompKind::Folder {
                        CompletionItemKind::FOLDER
                    } else {
                        CompletionItemKind::FILE
                    }),
                    detail: Some(c.detail),
                    label: c.label,
                    ..Default::default()
                })
                .collect();
            return Ok(Some(CompletionResponse::Array(items)));
        }
        // typed `$` + tail: completions REPLACE the typed token (labels
        // carry the `$`, so plain insertion would double it)
        let pvar_edit_range = logic::pvar_tail(&prefix).map(|n| {
            // the tail is ASCII, so bytes == UTF-16 units
            Range {
                start: Position::new(pos.line, pos.character.saturating_sub(n as u32)),
                end: pos,
            }
        });
        let files = self.closure_for(&uri, &text);
        let cat = read_lock(&self.catalog);
        let core = read_lock(&self.core);
        let snippets = *read_lock(&self.snippet_completions) && *read_lock(&self.snippet_support);
        let in_string = inside == Class::Str;
        let items: Vec<CompletionItem> =
            logic::completions_with_core_files(&cat, &core, &files, &prefix, in_string)
                .into_iter()
                .map(|c| {
                    // functions insert tabstop snippets unless disabled
                    let (insert_text, insert_text_format) =
                        if snippets && c.kind == CompKind::Function {
                            if c.detail.contains("()") {
                                (
                                    Some(format!("{}()$0", c.label)),
                                    Some(InsertTextFormat::SNIPPET),
                                )
                            } else {
                                (
                                    Some(format!("{}($1)$0", c.label)),
                                    Some(InsertTextFormat::SNIPPET),
                                )
                            }
                        } else {
                            (None, None)
                        };
                    CompletionItem {
                        text_edit: pvar_edit_range.map(|range| {
                            CompletionTextEdit::Edit(TextEdit {
                                range,
                                new_text: c.label.clone(),
                            })
                        }),
                        insert_text,
                        insert_text_format,
                        label: c.label,
                        detail: Some(c.detail),
                        documentation: (!c.doc.is_empty()).then_some({
                            Documentation::MarkupContent(MarkupContent {
                                kind: MarkupKind::Markdown,
                                value: c.doc,
                            })
                        }),
                        kind: Some(match c.kind {
                            CompKind::Module => CompletionItemKind::MODULE,
                            CompKind::Param => CompletionItemKind::PROPERTY,
                            CompKind::Function => CompletionItemKind::FUNCTION,
                            CompKind::Route => CompletionItemKind::REFERENCE,
                            CompKind::Keyword => CompletionItemKind::KEYWORD,
                            CompKind::File => CompletionItemKind::FILE,
                            CompKind::Folder => CompletionItemKind::FOLDER,
                        }),
                        ..Default::default()
                    }
                })
                .collect();
        Ok(Some(CompletionResponse::Array(items)))
    }

    async fn hover(&self, p: HoverParams) -> Result<Option<Hover>> {
        if !*read_lock(&self.assistance) {
            return Ok(None);
        }
        let uri = p.text_document_position_params.text_document.uri;
        let pos = p.text_document_position_params.position;
        let Some(text) = self.docs.get(&uri).map(|d| d.1.clone()) else {
            return Ok(None);
        };
        let Some(line) = text.lines().nth(pos.line as usize) else {
            return Ok(None);
        };
        let byte_col = analyze::utf16_to_byte(line, pos.character);
        let Some(word) = analyze::word_at(line, byte_col) else {
            return Ok(None);
        };
        let loaded = logic::loaded_modules_multi(&self.closure_for(&uri, &text));
        let cat = read_lock(&self.catalog);
        let core = read_lock(&self.core);
        Ok(logic::hover_markdown_at(
            &cat,
            &core,
            &loaded,
            &text,
            &word,
            pos.line,
            byte_col as u32,
        )
        .map(|md| Hover {
            contents: HoverContents::Markup(MarkupContent {
                kind: MarkupKind::Markdown,
                value: md,
            }),
            range: None,
        }))
    }

    async fn goto_definition(
        &self,
        p: GotoDefinitionParams,
    ) -> Result<Option<GotoDefinitionResponse>> {
        let uri = p.text_document_position_params.text_document.uri;
        let pos = p.text_document_position_params.position;
        let Some(text) = self.docs.get(&uri).map(|d| d.1.clone()) else {
            return Ok(None);
        };
        let line_text = State::doc_line(&text, pos.line);
        let byte_col = analyze::utf16_to_byte(&line_text, pos.character) as u32;
        if let Some(d) = logic::definition_of(&text, pos.line, byte_col) {
            let def_line = State::doc_line(&text, d.line);
            let c = analyze::byte_to_utf16(&def_line, d.col as usize);
            return Ok(Some(GotoDefinitionResponse::Scalar(Location {
                uri,
                range: Range {
                    start: Position::new(d.line, c),
                    end: Position::new(d.line, c),
                },
            })));
        }
        // not defined in this file: search the include closure
        let Some((name, ns)) = logic::route_symbol_ns_at(&text, pos.line, byte_col) else {
            return Ok(None);
        };
        let files = self.closure_for(&uri, &text);
        for (path, ftext) in files.iter().skip(1) {
            if let Some(d) = logic::definition_in(ftext, &name, &ns)
                && let Some(target) = Uri::from_file_path(path)
            {
                let def_line = State::doc_line(ftext, d.line);
                let c = analyze::byte_to_utf16(&def_line, d.col as usize);
                return Ok(Some(GotoDefinitionResponse::Scalar(Location {
                    uri: target,
                    range: Range {
                        start: Position::new(d.line, c),
                        end: Position::new(d.line, c),
                    },
                })));
            }
        }
        Ok(None)
    }

    async fn document_symbol(
        &self,
        p: DocumentSymbolParams,
    ) -> Result<Option<DocumentSymbolResponse>> {
        let Some(text) = self.docs.get(&p.text_document.uri).map(|d| d.1.clone()) else {
            return Ok(None);
        };
        let lines = State::lines_of(&text);
        let syms = crate::outline::outline(&text)
            .into_iter()
            .map(|sym| State::document_symbol(&lines, sym))
            .collect();
        Ok(Some(DocumentSymbolResponse::Nested(syms)))
    }

    async fn signature_help(&self, p: SignatureHelpParams) -> Result<Option<SignatureHelp>> {
        let uri = p.text_document_position_params.text_document.uri;
        let pos = p.text_document_position_params.position;
        let Some(text) = self.docs.get(&uri).map(|d| d.1.clone()) else {
            return Ok(None);
        };
        let prefix = State::line_prefix(&text, pos);
        let loaded = logic::loaded_modules_multi(&self.closure_for(&uri, &text));
        let cat = read_lock(&self.catalog);
        let core = read_lock(&self.core);
        Ok(
            logic::signature_at(&cat, &core, &loaded, &prefix).map(|(sig, doc, active)| {
                // parameter labels: TOP-LEVEL comma-separated pieces
                // (nested parens like `$json(a)` stay intact)
                let params: Vec<ParameterInformation> = logic::split_params(&sig)
                    .into_iter()
                    .map(|s| ParameterInformation {
                        label: ParameterLabel::Simple(s),
                        documentation: None,
                    })
                    .collect();
                SignatureHelp {
                    signatures: vec![SignatureInformation {
                        label: sig,
                        documentation: (!doc.is_empty()).then_some(Documentation::MarkupContent(
                            MarkupContent {
                                kind: MarkupKind::Markdown,
                                value: doc,
                            },
                        )),
                        parameters: (!params.is_empty()).then_some(params),
                        active_parameter: Some(active),
                    }],
                    active_signature: Some(0),
                    active_parameter: Some(active),
                }
            }),
        )
    }

    async fn references(&self, p: ReferenceParams) -> Result<Option<Vec<Location>>> {
        let uri = p.text_document_position.text_document.uri;
        let pos = p.text_document_position.position;
        let Some(text) = self.docs.get(&uri).map(|d| d.1.clone()) else {
            return Ok(None);
        };
        let Some((name, ns)) = State::route_name_at(&text, pos) else {
            return Ok(None);
        };
        let include_decl = p.context.include_declaration;
        // occurrences across the whole include closure, not just the
        // current buffer
        let files = self.closure_for(&uri, &text);
        let mut locs = Vec::new();
        for (path, ftext) in &files {
            let Some(furi) = Uri::from_file_path(path) else {
                continue;
            };
            let lines = State::lines_of(ftext);
            for (l, is_def) in logic::ns_occurrences(ftext, &name, &ns) {
                if include_decl || !is_def {
                    locs.push(Location {
                        uri: furi.clone(),
                        range: State::occurrence_range(&lines, &l),
                    });
                }
            }
        }
        Ok(Some(locs))
    }

    async fn document_highlight(
        &self,
        p: DocumentHighlightParams,
    ) -> Result<Option<Vec<DocumentHighlight>>> {
        let uri = p.text_document_position_params.text_document.uri;
        let pos = p.text_document_position_params.position;
        let Some(text) = self.docs.get(&uri).map(|d| d.1.clone()) else {
            return Ok(None);
        };
        let Some((name, ns)) = State::route_name_at(&text, pos) else {
            return Ok(None);
        };
        let lines = State::lines_of(&text);
        let hls = logic::ns_occurrences(&text, &name, &ns)
            .into_iter()
            .map(|(l, is_def)| DocumentHighlight {
                range: State::occurrence_range(&lines, &l),
                kind: Some(if is_def {
                    DocumentHighlightKind::WRITE
                } else {
                    DocumentHighlightKind::READ
                }),
            })
            .collect();
        Ok(Some(hls))
    }

    async fn rename(&self, p: RenameParams) -> Result<Option<WorkspaceEdit>> {
        let uri = p.text_document_position.text_document.uri;
        let pos = p.text_document_position.position;
        let new_name = p.new_name;
        if !logic::valid_route_name(&new_name) {
            return Err(tower_lsp_server::jsonrpc::Error::invalid_params(format!(
                "'{new_name}' is not a legal route name ([A-Za-z0-9_.:-]+)"
            )));
        }
        let Some(text) = self.docs.get(&uri).map(|d| d.1.clone()) else {
            return Ok(None);
        };
        let Some((name, ns)) = State::route_name_at(&text, pos) else {
            return Ok(None);
        };
        // rewrite every occurrence of the symbol's namespace in the
        // whole include closure
        let files = self.closure_for(&uri, &text);
        // onto a name already defined there, the rename would leave
        // two definitions, which the real parser rejects
        if new_name != name
            && let Some((path, _)) = logic::rename_conflict(&files, &new_name, &ns)
        {
            return Err(tower_lsp_server::jsonrpc::Error::invalid_params(format!(
                "'{new_name}' is already defined in {}",
                path.display()
            )));
        }
        let mut changes: HashMap<Uri, Vec<TextEdit>> = HashMap::new();
        for (path, ftext) in &files {
            let Some(furi) = Uri::from_file_path(path) else {
                continue;
            };
            let lines = State::lines_of(ftext);
            let edits: Vec<TextEdit> = logic::ns_occurrences(ftext, &name, &ns)
                .into_iter()
                .map(|(l, _)| TextEdit {
                    range: State::occurrence_range(&lines, &l),
                    new_text: new_name.clone(),
                })
                .collect();
            if !edits.is_empty() {
                changes.insert(furi, edits);
            }
        }
        Ok(Some(WorkspaceEdit {
            changes: Some(changes),
            ..Default::default()
        }))
    }

    async fn will_rename_files(&self, p: RenameFilesParams) -> Result<Option<WorkspaceEdit>> {
        // every configuration the include graph is built from, read the
        // way the closures read them (open buffers first), plus open
        // documents outside the workspace
        let open = self.open_docs_snapshot();
        let loader = State::make_loader(open.clone());
        let (paths, _) = self.workspace_configs(logic::MAX_CONFIG_FILES);
        let mut configs: Vec<(PathBuf, String)> = paths
            .into_iter()
            .filter_map(|p| loader(&p).map(|t| (p, t)))
            .collect();
        for (p, t) in open {
            if !configs.iter().any(|(q, _)| *q == p) {
                configs.push((p, t));
            }
        }
        let mut changes: HashMap<Uri, Vec<TextEdit>> = HashMap::new();
        for f in &p.files {
            let (Ok(old), Ok(new)) = (f.old_uri.parse::<Uri>(), f.new_uri.parse::<Uri>()) else {
                continue;
            };
            let (Some(old), Some(new)) = (old.to_file_path(), new.to_file_path()) else {
                continue;
            };
            for e in logic::include_rename_edits(&configs, &old, &new) {
                let Some(text) = configs.iter().find(|(q, _)| *q == e.file).map(|(_, t)| t) else {
                    continue;
                };
                let Some(uri) = Uri::from_file_path(&e.file) else {
                    continue;
                };
                let lines = State::lines_of(text);
                let lt = State::line_in(&lines, e.line);
                changes.entry(uri).or_default().push(TextEdit {
                    range: Range {
                        start: Position::new(
                            e.line,
                            analyze::byte_to_utf16(lt, e.col_start as usize),
                        ),
                        end: Position::new(e.line, analyze::byte_to_utf16(lt, e.col_end as usize)),
                    },
                    new_text: e.new_text,
                });
            }
        }
        if changes.is_empty() {
            return Ok(None);
        }
        Ok(Some(WorkspaceEdit {
            changes: Some(changes),
            ..Default::default()
        }))
    }

    async fn symbol(&self, p: WorkspaceSymbolParams) -> Result<Option<WorkspaceSymbolResponse>> {
        let query = p.query.to_lowercase();
        let mut seen: HashSet<PathBuf> = HashSet::new();
        let mut out = Vec::new();
        // every open document plus its include closure, deduplicated
        let open: Vec<(Uri, String)> = self
            .docs
            .iter()
            .map(|e| (e.key().clone(), e.value().1.clone()))
            .collect();
        for (uri, text) in open {
            for (path, ftext) in self.closure_for(&uri, &text) {
                if !seen.insert(path.clone()) {
                    continue;
                }
                let Some(furi) = Uri::from_file_path(&path) else {
                    continue;
                };
                let lines = State::lines_of(&ftext);
                for b in analyze::route_blocks(&ftext) {
                    if b.name.is_empty() || !b.name.to_lowercase().contains(&query) {
                        continue;
                    }
                    let lt = State::line_in(&lines, b.line);
                    let c = analyze::byte_to_utf16(lt, b.col as usize);
                    // LSP 3.17 deprecates `SymbolInformation` here in
                    // favour of `WorkspaceSymbol`, and for this server
                    // that is a distinction without a difference:
                    // measured, the two encode BYTE-IDENTICALLY,
                    // because the useful half of `WorkspaceSymbol` is
                    // a location carrying only a URI, with the range
                    // fetched later by `workspaceSymbol/resolve`.  The
                    // ranges here are already in hand from the scan
                    // that found the symbols, so the lazy form would
                    // add a round-trip to deliver something already
                    // computed.  Revisit only if these become
                    // expensive to produce.
                    #[allow(deprecated)]
                    out.push(SymbolInformation {
                        name: format!("{}[{}]", b.kind, b.name),
                        kind: SymbolKind::FUNCTION,
                        tags: None,
                        deprecated: None,
                        location: Location {
                            uri: furi.clone(),
                            range: Range {
                                start: Position::new(b.line, c),
                                end: Position::new(b.line, c),
                            },
                        },
                        container_name: None,
                    });
                    if out.len() >= 256 {
                        return Ok(Some(WorkspaceSymbolResponse::Flat(out)));
                    }
                }
            }
        }
        Ok(Some(WorkspaceSymbolResponse::Flat(out)))
    }

    async fn prepare_rename(
        &self,
        p: TextDocumentPositionParams,
    ) -> Result<Option<PrepareRenameResponse>> {
        let Some(text) = self.docs.get(&p.text_document.uri).map(|d| d.1.clone()) else {
            return Ok(None);
        };
        let pos = p.position;
        let Some((name, ns)) = State::route_name_at(&text, pos) else {
            return Ok(None);
        };
        // the exact occurrence span under the cursor becomes the edit
        // range the editor pre-selects
        let lines = State::lines_of(&text);
        let hit = logic::ns_occurrences(&text, &name, &ns)
            .into_iter()
            .map(|(l, _)| State::occurrence_range(&lines, &l))
            .find(|r| {
                r.start.line == pos.line
                    && r.start.character <= pos.character
                    && pos.character <= r.end.character
            });
        Ok(
            hit.map(|range| PrepareRenameResponse::RangeWithPlaceholder {
                range,
                placeholder: name,
            }),
        )
    }

    async fn document_link(&self, p: DocumentLinkParams) -> Result<Option<Vec<DocumentLink>>> {
        let uri = p.text_document.uri;
        let Some(text) = self.docs.get(&uri).map(|d| d.1.clone()) else {
            return Ok(None);
        };
        let Some(path) = uri.to_file_path() else {
            return Ok(None);
        };
        let base = path.parent().unwrap_or(Path::new(".")).to_path_buf();
        let mut out = Vec::new();
        for inc in analyze::includes(&text) {
            let lt = State::doc_line(&text, inc.line);
            // locate the quoted path text after the directive keyword
            let Some(rel) = lt
                .get(inc.col as usize..)
                .and_then(|s| s.find(inc.name.as_str()))
                .map(|i| inc.col as usize + i)
            else {
                continue;
            };
            let Some(target) = Uri::from_file_path(base.join(&inc.name)) else {
                continue;
            };
            out.push(DocumentLink {
                range: Range {
                    start: Position::new(inc.line, analyze::byte_to_utf16(&lt, rel)),
                    end: Position::new(inc.line, analyze::byte_to_utf16(&lt, rel + inc.name.len())),
                },
                target: Some(target),
                tooltip: None,
                data: None,
            });
        }
        Ok(Some(out))
    }

    async fn semantic_tokens_range(
        &self,
        p: SemanticTokensRangeParams,
    ) -> Result<Option<SemanticTokensRangeResult>> {
        let Some(text) = self.docs.get(&p.text_document.uri).map(|d| d.1.clone()) else {
            return Ok(None);
        };
        let r = p.range;
        let data = logic::encode_semantic_tokens_range(
            &text,
            r.start.line,
            r.start.character,
            r.end.line,
            r.end.character,
        )
        .chunks(5)
        .map(|c| SemanticToken {
            delta_line: c[0],
            delta_start: c[1],
            length: c[2],
            token_type: c[3],
            token_modifiers_bitset: c[4],
        })
        .collect();
        Ok(Some(SemanticTokensRangeResult::Tokens(SemanticTokens {
            result_id: None,
            data,
        })))
    }

    async fn semantic_tokens_full(
        &self,
        p: SemanticTokensParams,
    ) -> Result<Option<SemanticTokensResult>> {
        let Some(text) = self.docs.get(&p.text_document.uri).map(|d| d.1.clone()) else {
            return Ok(None);
        };
        let data = logic::encode_semantic_tokens(&text)
            .chunks(5)
            .map(|c| SemanticToken {
                delta_line: c[0],
                delta_start: c[1],
                length: c[2],
                token_type: c[3],
                token_modifiers_bitset: c[4],
            })
            .collect();
        Ok(Some(SemanticTokensResult::Tokens(SemanticTokens {
            result_id: None,
            data,
        })))
    }

    async fn code_action(&self, p: CodeActionParams) -> Result<Option<CodeActionResponse>> {
        let uri = p.text_document.uri;
        let Some(text) = self.docs.get(&uri).map(|d| d.1.clone()) else {
            return Ok(None);
        };
        let cat = read_lock(&self.catalog);
        let mut out: Vec<CodeActionOrCommand> = Vec::new();

        // Extract is offered for a real selection of whole lines, not
        // for a bare cursor or a word inside a line: it lifts LINES,
        // so offering it for a sub-line selection would move more than
        // the user highlighted.  A selection ending at column 0 of the
        // next line does not include that line, per the usual editor
        // convention.
        let sel_end = if p.range.end.character == 0 && p.range.end.line > p.range.start.line {
            p.range.end.line - 1
        } else {
            p.range.end.line
        };
        let start_line_text = State::doc_line(&text, p.range.start.line);
        let covers_whole_lines = p.range.start.character == 0
            && (p.range.end.line > p.range.start.line
                || p.range.end.character
                    >= analyze::byte_to_utf16(&start_line_text, start_line_text.len()));
        if covers_whole_lines
            && let Some(plan) = logic::extract_route(&text, p.range.start.line, sel_end)
        {
            let last = State::doc_line(&text, plan.end_line);
            let mut edits = vec![
                // the selection becomes the call
                TextEdit {
                    range: Range {
                        start: Position::new(plan.start_line, 0),
                        end: Position::new(
                            plan.end_line,
                            analyze::byte_to_utf16(&last, last.len()),
                        ),
                    },
                    new_text: plan.call_line,
                },
                // and the new block lands after the enclosing one
                TextEdit {
                    range: Range {
                        start: Position::new(plan.insert_line, 0),
                        end: Position::new(plan.insert_line, 0),
                    },
                    new_text: plan.block,
                },
            ];
            edits.sort_by_key(|e| e.range.start.line);
            let mut changes = HashMap::new();
            changes.insert(uri.clone(), edits);
            out.push(CodeActionOrCommand::CodeAction(CodeAction {
                title: format!("Extract into route[{}]", plan.name),
                kind: Some(CodeActionKind::REFACTOR_EXTRACT),
                edit: Some(WorkspaceEdit {
                    changes: Some(changes),
                    ..Default::default()
                }),
                ..Default::default()
            }));
        }

        // a second `loadmodule` for the same module is a parse error,
        // not untidiness: the real checker rejects the config
        let dups = logic::duplicate_loadmodules(&text);
        if !dups.is_empty() {
            let lines = State::lines_of(&text);
            let edits: Vec<TextEdit> = dups
                .iter()
                .map(|span| TextEdit {
                    range: State::span_range(&lines, *span),
                    new_text: String::new(),
                })
                .collect();
            let mut changes = HashMap::new();
            changes.insert(uri.clone(), edits);
            out.push(CodeActionOrCommand::CodeAction(CodeAction {
                title: format!(
                    "Remove {} duplicate loadmodule line{}",
                    dups.len(),
                    if dups.len() == 1 { "" } else { "s" }
                ),
                kind: Some(CodeActionKind::SOURCE_ORGANIZE_IMPORTS),
                edit: Some(WorkspaceEdit {
                    changes: Some(changes),
                    ..Default::default()
                }),
                ..Default::default()
            }));
        }

        for d in &p.context.diagnostics {
            for f in logic::quick_fixes(&cat, &text, &d.message) {
                let pos = Position::new(f.line, f.col);
                let mut changes = HashMap::new();
                changes.insert(
                    uri.clone(),
                    vec![TextEdit {
                        range: Range {
                            start: pos,
                            end: pos,
                        },
                        new_text: f.insert,
                    }],
                );
                out.push(CodeActionOrCommand::CodeAction(CodeAction {
                    title: f.title,
                    kind: Some(CodeActionKind::QUICKFIX),
                    diagnostics: Some(vec![d.clone()]),
                    edit: Some(WorkspaceEdit {
                        changes: Some(changes),
                        ..Default::default()
                    }),
                    ..Default::default()
                }));
            }
        }
        Ok(Some(out))
    }

    async fn code_lens(&self, p: CodeLensParams) -> Result<Option<Vec<CodeLens>>> {
        if !*read_lock(&self.code_lens_refs) {
            return Ok(None);
        }
        let uri = p.text_document.uri;
        let Some((version, text)) = self.docs.get(&uri).map(|d| d.clone()) else {
            return Ok(None);
        };
        let files = self.closure_for(&uri, &text);
        let analysis = self.memo.get_or_compute(uri.as_str(), version, &text);
        // every file is scanned once, not once per route
        let counts = logic::route_ref_counts(&files);
        let lines = State::lines_of(&text);
        let lenses = analysis
            .blocks
            .iter()
            // only request routes are route()-callable; other kinds'
            // arming isn't tracked, so a count would mislead
            .filter(|b| b.kind == "route" && !b.name.is_empty())
            .map(|b| {
                let n = counts.get(&b.name).copied().unwrap_or(0);
                let lt = State::line_in(&lines, b.name_line);
                let c = analyze::byte_to_utf16(lt, b.name_col as usize);
                CodeLens {
                    range: Range {
                        start: Position::new(b.name_line, c),
                        end: Position::new(b.name_line, c),
                    },
                    command: Some(Command {
                        title: if n == 1 {
                            "1 reference".into()
                        } else {
                            format!("{n} references")
                        },
                        command: String::new(),
                        arguments: None,
                    }),
                    data: None,
                }
            })
            .collect();
        Ok(Some(lenses))
    }

    async fn inlay_hint(&self, p: InlayHintParams) -> Result<Option<Vec<InlayHint>>> {
        if !*read_lock(&self.inlay_parameter_names) {
            return Ok(Some(Vec::new()));
        }
        let uri = p.text_document.uri;
        let Some(text) = self.docs.get(&uri).map(|d| d.1.clone()) else {
            return Ok(None);
        };
        let loaded = logic::loaded_modules_multi(&self.closure_for(&uri, &text));
        let cat = read_lock(&self.catalog);
        let core = read_lock(&self.core);
        // the client asks for a viewport, so only pay for what is on
        // screen
        let lines = State::lines_of(&text);
        let hints = logic::parameter_hints(&cat, &core, &loaded, &text)
            .into_iter()
            .filter(|h| h.line >= p.range.start.line && h.line <= p.range.end.line)
            .map(|h| {
                let lt = State::line_in(&lines, h.line);
                InlayHint {
                    position: Position::new(h.line, analyze::byte_to_utf16(lt, h.col as usize)),
                    label: InlayHintLabel::String(h.label),
                    kind: Some(InlayHintKind::PARAMETER),
                    text_edits: None,
                    tooltip: None,
                    padding_left: None,
                    padding_right: Some(true),
                    data: None,
                }
            })
            .collect();
        Ok(Some(hints))
    }

    async fn prepare_call_hierarchy(
        &self,
        p: CallHierarchyPrepareParams,
    ) -> Result<Option<Vec<CallHierarchyItem>>> {
        let uri = p.text_document_position_params.text_document.uri;
        let Some(text) = self.docs.get(&uri).map(|d| d.1.clone()) else {
            return Ok(None);
        };
        let pos = p.text_document_position_params.position;
        // only the main table takes part: `route(NAME)` is the only
        // call form the server can see, so a failure_route or
        // event_route has no callers it could honestly report
        let Some((name, RouteNs::Main)) = State::route_name_at(&text, pos) else {
            return Ok(None);
        };
        let files = self.closure_for(&uri, &text);
        let Some((def_uri, def_text, block)) = State::main_definition(&files, &name) else {
            // a call to a route that is defined nowhere: the analyzer
            // already flags it, and there is no item to anchor to
            return Ok(None);
        };
        Ok(Some(vec![State::hierarchy_item(
            &def_uri,
            &block,
            &State::lines_of(&def_text),
        )]))
    }

    async fn incoming_calls(
        &self,
        p: CallHierarchyIncomingCallsParams,
    ) -> Result<Option<Vec<CallHierarchyIncomingCall>>> {
        let Some(name) = State::item_route(&p.item) else {
            return Ok(None);
        };
        let files = self.closure_for(&p.item.uri, &self.text_for(&p.item.uri));
        let mut out: Vec<CallHierarchyIncomingCall> = Vec::new();
        for (path, text) in &files {
            let Some(uri) = Uri::from_file_path(path) else {
                continue;
            };
            let lines = State::lines_of(text);
            for (caller, call) in logic::call_edges(text) {
                if call.name != name {
                    continue;
                }
                // a call outside every block cannot be attributed to a
                // caller; the real parser rejects that config anyway
                let Some(caller) = caller else { continue };
                let range = State::call_range(&lines, &call);
                let item = State::hierarchy_item(&uri, &caller, &lines);
                match out.iter_mut().find(|c| {
                    c.from.uri == item.uri && c.from.selection_range == item.selection_range
                }) {
                    Some(existing) => existing.from_ranges.push(range),
                    None => out.push(CallHierarchyIncomingCall {
                        from: item,
                        from_ranges: vec![range],
                    }),
                }
            }
        }
        Ok(Some(out))
    }

    async fn outgoing_calls(
        &self,
        p: CallHierarchyOutgoingCallsParams,
    ) -> Result<Option<Vec<CallHierarchyOutgoingCall>>> {
        let Some(name) = State::item_route(&p.item) else {
            return Ok(None);
        };
        let files = self.closure_for(&p.item.uri, &self.text_for(&p.item.uri));
        let Some((_, def_text, block)) = State::main_definition(&files, &name) else {
            return Ok(None);
        };
        let mut out: Vec<CallHierarchyOutgoingCall> = Vec::new();
        let def_lines = State::lines_of(&def_text);
        for call in analyze::route_refs(&def_text)
            .into_iter()
            .filter(|c| c.line >= block.line && c.line <= block.end_line)
        {
            let range = State::call_range(&def_lines, &call);
            let to = match State::main_definition(&files, &call.name) {
                Some((uri, text, b)) => State::hierarchy_item(&uri, &b, &State::lines_of(&text)),
                // a target defined nowhere is still an edge the reader
                // should see; say so rather than dropping it silently
                None => CallHierarchyItem {
                    name: format!("route[{}]", call.name),
                    kind: SymbolKind::FUNCTION,
                    tags: None,
                    detail: Some("undefined".into()),
                    uri: p.item.uri.clone(),
                    range,
                    selection_range: range,
                    data: Some(serde_json::json!({ "route": call.name })),
                },
            };
            match out
                .iter_mut()
                .find(|c| c.to.uri == to.uri && c.to.selection_range == to.selection_range)
            {
                Some(existing) => existing.from_ranges.push(range),
                None => out.push(CallHierarchyOutgoingCall {
                    to,
                    from_ranges: vec![range],
                }),
            }
        }
        Ok(Some(out))
    }

    async fn formatting(&self, p: DocumentFormattingParams) -> Result<Option<Vec<TextEdit>>> {
        let Some(text) = self.docs.get(&p.text_document.uri).map(|d| d.1.clone()) else {
            return Ok(None);
        };
        let opts = Options {
            insert_spaces: p.options.insert_spaces,
            tab_size: p.options.tab_size,
        };
        Ok(Some(State::line_edits(
            &text,
            crate::format::format_lines(&text, &opts),
        )))
    }

    async fn range_formatting(
        &self,
        p: DocumentRangeFormattingParams,
    ) -> Result<Option<Vec<TextEdit>>> {
        let Some(text) = self.docs.get(&p.text_document.uri).map(|d| d.1.clone()) else {
            return Ok(None);
        };
        let opts = Options {
            insert_spaces: p.options.insert_spaces,
            tab_size: p.options.tab_size,
        };
        // the depth still comes from the whole document, so a range
        // lands where a full pass would have put it
        Ok(Some(State::line_edits(
            &text,
            crate::format::format_range(&text, &opts, p.range.start.line, p.range.end.line),
        )))
    }

    async fn folding_range(&self, p: FoldingRangeParams) -> Result<Option<Vec<FoldingRange>>> {
        let Some(text) = self.docs.get(&p.text_document.uri).map(|d| d.1.clone()) else {
            return Ok(None);
        };
        let ranges: Vec<FoldingRange> = crate::outline::folds(&text)
            .into_iter()
            .map(|f| FoldingRange {
                start_line: f.start_line,
                start_character: None,
                end_line: f.end_line,
                end_character: None,
                kind: Some(match f.kind {
                    FoldKind::Region => FoldingRangeKind::Region,
                    FoldKind::Comment => FoldingRangeKind::Comment,
                }),
                collapsed_text: None,
            })
            .collect();
        Ok(Some(ranges))
    }

    async fn selection_range(
        &self,
        p: SelectionRangeParams,
    ) -> Result<Option<Vec<SelectionRange>>> {
        let Some(text) = self.docs.get(&p.text_document.uri).map(|d| d.1.clone()) else {
            return Ok(None);
        };
        let lines = State::lines_of(&text);
        let out = p
            .positions
            .into_iter()
            .map(|pos| {
                let chain = crate::outline::selection_chain(&text, State::offset_at(&text, pos));
                // the protocol links them outermost-in: each range
                // points at the one that contains it
                let mut parent: Option<Box<SelectionRange>> = None;
                for span in chain.into_iter().rev() {
                    parent = Some(Box::new(SelectionRange {
                        range: State::span_range(&lines, span),
                        parent,
                    }));
                }
                parent.map(|b| *b).unwrap_or(SelectionRange {
                    range: Range::new(pos, pos),
                    parent: None,
                })
            })
            .collect();
        Ok(Some(out))
    }
}
