//! GPUI views over the core models. Thin on purpose: every decision lives in `tessera-core`.
use gpui::{
    div, prelude::*, px, relative, rgb, uniform_list, Context, ExternalPaths, FocusHandle, Focusable,
    KeyDownEvent, ScrollStrategy, UniformListScrollHandle, Window,
};
use std::{collections::BTreeMap, path::PathBuf};
use tessera_core::{
    actions::{keystroke_string, Keymap},
    layout::PaneId,
    nav::ViewMode,
    palette::Palette,
    pane::ICON_COLS,
    workspace::{Via, Workspace, WsOutcome},
};
mod help;
mod icons;

use tessera_fs::{SortKey, SortOrder};
use tessera_ops::{Engine, JobHandle, JobKind, JobSpec, JobState};

/// The few things the view asks the operating system to do with a file. Behind a trait so tests
/// can record the requests instead of opening windows on the machine running them.
pub trait SystemOps {
    /// Open a file with its default application.
    fn open(&self, path: &std::path::Path);
    /// Show an item in Finder.
    fn reveal(&self, path: &std::path::Path);
    /// Start a Quick Look preview and return the process that owns its window, so a second
    /// request can close it.
    fn quick_look(&self, path: &std::path::Path) -> std::io::Result<std::process::Child>;
    /// Open a terminal window with this folder as its working directory. The default does
    /// nothing, so test doubles need not care.
    fn open_terminal(&self, _dir: &std::path::Path) -> Result<(), String> {
        Ok(())
    }
    /// Open a file or folder with a named application (`open -a`). The default does nothing.
    fn open_with(&self, _app: &str, _path: &std::path::Path) -> Result<(), String> {
        Ok(())
    }
}

/// The real thing: `open`, `open -R` and `qlmanage -p`.
pub struct MacSystem;

impl SystemOps for MacSystem {
    fn open(&self, path: &std::path::Path) {
        let _ = std::process::Command::new("open").arg(path).spawn();
    }
    fn reveal(&self, path: &std::path::Path) {
        let _ = std::process::Command::new("open").arg("-R").arg(path).spawn();
    }
    fn open_terminal(&self, dir: &std::path::Path) -> Result<(), String> {
        // A new kitty window in the folder. `open -n -a` starts it even when kitty is running.
        let st = std::process::Command::new("open")
            .args(["-n", "-a", "kitty", "--args", "--directory"])
            .arg(dir)
            .status()
            .map_err(|e| e.to_string())?;
        if st.success() { Ok(()) } else { Err("kitty is not installed (open -a kitty failed)".into()) }
    }
    fn open_with(&self, app: &str, path: &std::path::Path) -> Result<(), String> {
        // `--` keeps a file name that starts with a dash from being read as an option.
        let st = std::process::Command::new("open")
            .arg("-a")
            .arg(app)
            .arg("--")
            .arg(path)
            .stderr(std::process::Stdio::null())
            .status()
            .map_err(|e| e.to_string())?;
        if st.success() { Ok(()) } else { Err(format!("Could not open with \"{app}\" (is it installed?)")) }
    }
    fn quick_look(&self, path: &std::path::Path) -> std::io::Result<std::process::Child> {
        std::process::Command::new("qlmanage")
            .arg("-p")
            .arg(path)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
    }
}

thread_local! {
    /// The theme the view is drawing with. GPUI draws on one thread and the view's drawing
    /// closures cannot carry the theme around, so `render` sets this before building anything.
    static CURRENT: std::cell::Cell<tessera_core::theme::Theme> = const { std::cell::Cell::new(tessera_core::theme::Theme::dark()) };
}

/// The colors to draw with right now.
fn th() -> tessera_core::theme::Theme {
    CURRENT.with(|c| c.get())
}

/// What a drag from a row carries: real files, each paired with whether it is a folder.
#[derive(Clone)]
struct DragFiles(Vec<(PathBuf, bool)>);

/// What to do when a background archive job finishes.
enum AfterArchive {
    /// Refresh this folder and say what was made.
    Refresh(PathBuf),
    /// Take the focused pane into this folder.
    Enter(PathBuf),
}

/// A compress, extract or open-as-folder running on a background thread.
struct ArchiveJob {
    label: String,
    done: String,
    rx: std::sync::mpsc::Receiver<Result<(), String>>,
    after: AfterArchive,
}

/// A search in flight. Raising `cancel` makes its thread stop at the next entry.
struct Searching {
    query: String,
    scope: PathBuf,
    rx: std::sync::mpsc::Receiver<tessera_fs::search::SearchResult>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// What a drag from a tab chip carries: which tab of which pane.
#[derive(Clone, Copy)]
struct DragTab {
    pane: PaneId,
    index: usize,
}

/// The small label that follows the pointer during a drag inside the window; the system draws
/// the file icons itself once the drag leaves.
struct DragGhost(String);

impl Render for DragGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().px_2().py_1().bg(rgb(th().selection)).text_color(rgb(th().text)).child(self.0.clone())
    }
}

/// Makes a row a drag source: inside the window it carries `DragFiles`, and when it leaves the
/// window GPUI hands the same paths to the system as a native file drag Finder accepts.
fn make_draggable(row: gpui::Stateful<gpui::Div>, payload: Vec<(PathBuf, bool)>) -> gpui::Stateful<gpui::Div> {
    if payload.is_empty() {
        return row;
    }
    let label = match payload.as_slice() {
        [(p, _)] => p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        many => format!("{} items", many.len()),
    };
    row.on_drag(DragFiles(payload), move |_, _, _, cx| {
        let label = label.clone();
        cx.new(|_| DragGhost(label))
    })
    .external_drag_payload(|d: &DragFiles, _, cx| {
        // Remember what was offered, so tests (and a future status line) can see the last native drag.
        cx.set_global(NativeDragLog(d.0.clone()));
        Some(gpui::ExternalDragPayload::Files(gpui::FileDragPaths::new(d.0.clone())))
    })
}

/// The files most recently handed to the system as a native drag.
struct NativeDragLog(Vec<(PathBuf, bool)>);
impl gpui::Global for NativeDragLog {}

/// The files (and whether each is a folder) of the last drag that left the window as a native
/// file drag, or nothing if none has.
pub fn last_native_drag(cx: &gpui::App) -> Vec<(PathBuf, bool)> {
    if cx.has_global::<NativeDragLog>() { cx.global::<NativeDragLog>().0.clone() } else { vec![] }
}

/// Small colored dots for an item's Finder tags (local items only; a remote path is not a file here).
fn tag_dots(remote: bool, path: &std::path::Path) -> Vec<gpui::Div> {
    use tessera_tools::tags::{read_tags, Color};
    if remote {
        return vec![];
    }
    read_tags(path)
        .unwrap_or_default()
        .into_iter()
        .map(|t| {
            let color = match t.color {
                Color::Gray => 0x9399b2,
                Color::Green => 0xa6e3a1,
                Color::Purple => 0xcba6f7,
                Color::Blue => 0x89b4fa,
                Color::Yellow => 0xf9e2af,
                Color::Red => 0xf38ba8,
                Color::Orange => 0xfab387,
                Color::None => 0x6c7086,
            };
            div().w(px(9.)).h(px(9.)).rounded_full().bg(rgb(color))
        })
        .collect()
}

/// One undoable step, newest last on the stack.
enum Undo {
    Trash(Vec<tessera_ops::Trashed>),
    Rename(Vec<(PathBuf, PathBuf)>),
    /// Items moved by a job: (original path, where each landed).
    Move(Vec<(PathBuf, PathBuf)>),
}

enum PromptKind {
    Rename(PathBuf),
    GoTo,
    BatchRename(Vec<PathBuf>),
    SelectPattern,
    /// What to search for under this folder.
    Search(PathBuf),
    /// A Finder tag name to add to, or remove from, these items.
    Tag { targets: Vec<PathBuf>, add: bool },
    /// Permanent deletion the user must approve with Enter.
    ConfirmDelete(Vec<PathBuf>),
    /// A custom action the user must approve with Enter, shown with what it will run.
    ConfirmCustom { title: String, inv: tessera_core::custom::Invocation },
    /// A sync plan the user must approve with Enter.
    ConfirmSync { summary: String, actions: Vec<tessera_tools::compare::SyncAction>, left: PathBuf, right: PathBuf },
    /// Pick a saved connection by name to open in the focused pane.
    Connect,
    /// Details of a new saved connection (never a secret).
    AddRemote,
    /// The secret for a connection being added; typed hidden, stored only in the Keychain.
    AddRemoteSecret(tessera_secrets::Connection),
    /// The password to protect a new zip with; typed hidden, never stored or logged.
    ArchivePassword { sources: Vec<PathBuf>, out: PathBuf },
    /// The password of a protected zip being extracted or browsed; typed hidden, never stored.
    OpenPassword { archive: PathBuf, purpose: OpenPurpose },
    /// An application name to open this item with.
    OpenWith(PathBuf),
    /// The sidebar category to put this folder in (a new name makes a new category).
    Category(PathBuf),
    /// The name of a new empty file to create in this folder; any extension.
    NewFile(PathBuf),
    /// A new saved view, typed as `Name: rules`.
    NewView,
}

/// What to do about one name that already exists at the destination.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Choice {
    Skip,
    Overwrite,
    KeepBoth,
}

/// A copy or move waiting on the user because some names already exist at the destination.
struct Collision {
    mv: bool,
    sources: Vec<PathBuf>,
    dest: PathBuf,
    /// (incoming file, the existing file it would land on).
    conflicts: Vec<(PathBuf, PathBuf)>,
    /// One choice per conflict decided so far.
    choices: Vec<Choice>,
    /// Use the next answer for every remaining conflict.
    apply_all: bool,
}

/// Size, modified and created dates, and a short preview (text lines) of one side of a conflict.
struct SideInfo {
    folder: String,
    kind: String,
    size: String,
    modified: String,
    created: String,
    text: Vec<String>,
    is_image: bool,
}

fn side_info(p: &std::path::Path) -> SideInfo {
    let md = std::fs::symlink_metadata(p).ok();
    let is_dir = md.as_ref().is_some_and(|m| m.is_dir());
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let is_image = ["png", "jpg", "jpeg", "gif", "webp", "bmp", "tiff", "heic"].contains(&ext.as_str());
    let text = if is_dir || is_image {
        vec![]
    } else {
        use std::io::Read;
        let mut buf = vec![0u8; 800];
        let n = std::fs::File::open(p).and_then(|mut f| f.read(&mut buf)).unwrap_or(0);
        buf.truncate(n);
        match std::str::from_utf8(&buf).or_else(|e| std::str::from_utf8(&buf[..e.valid_up_to()])) {
            Ok(s) if !s.contains('\0') => s.lines().take(6).map(|l| l.chars().take(60).collect()).collect(),
            _ => vec![],
        }
    };
    SideInfo {
        folder: p.parent().map(|d| d.display().to_string()).unwrap_or_default(),
        kind: if is_dir { "Folder".into() } else if ext.is_empty() { "Unknown".into() } else { format!("{} File", ext.to_uppercase()) },
        size: if is_dir { "—".into() } else { md.as_ref().map(|m| human_size(m.len())).unwrap_or_default() },
        modified: tessera_fs::edit::format_modified(md.as_ref().and_then(|m| m.modified().ok())),
        created: tessera_fs::edit::format_modified(md.as_ref().and_then(|m| m.created().ok())),
        text,
        is_image,
    }
}

/// Total bytes under a path, not following symlinks. Unreadable parts count as zero.
fn tree_size(p: &std::path::Path) -> u64 {
    let Ok(md) = std::fs::symlink_metadata(p) else { return 0 };
    if md.is_file() {
        return md.len();
    }
    if !md.is_dir() {
        return 0;
    }
    std::fs::read_dir(p).map(|rd| rd.flatten().map(|e| tree_size(&e.path())).sum()).unwrap_or(0)
}

/// One entry of a right-click menu: its label and what it does.
#[derive(Clone)]
enum MenuCmd {
    Action(&'static str),
    RemoveFavorite(PathBuf),
    AddFavorite(PathBuf),
    Terminal(PathBuf),
    ToggleColumn(tessera_core::columns::Column),
    ApplyView(String),
    RemoveView(String),
}

const MENU_W: f32 = 250.;
const MENU_ROW: f32 = 26.;

/// A column border being dragged: which column, where the pointer started and the width then.
#[derive(Clone, Copy)]
struct ColDrag {
    col: tessera_core::columns::Column,
    start_x: f32,
    start_w: f32,
}

/// An open right-click menu, at a window position.
struct CtxMenu {
    pos: gpui::Point<gpui::Pixels>,
    items: Vec<(String, MenuCmd)>,
}

/// The help screen: which page, the filter typed on the shortcut map, and the scroll position.
struct HelpState {
    guide: bool,
    filter: String,
}

/// What a protected archive is being opened for.
enum OpenPurpose {
    Extract(PathBuf),
    Browse,
}

/// Keychain service name for saved-connection secrets.
const KEYCHAIN_SERVICE: &str = "io.github.akkord64.tessera";

fn batch_plan(paths: &[PathBuf], text: &str) -> Result<Vec<tessera_tools::rename::Plan>, String> {
    use tessera_tools::rename::{plan, Scope, Source};
    let rules = tessera_tools::spec::parse_rules(text)?;
    let sources: Vec<_> = paths
        .iter()
        .map(|p| Source { path: p.clone(), modified: p.metadata().and_then(|m| m.modified()).ok() })
        .collect();
    Ok(plan(&sources, &rules, Scope::StemOnly))
}

struct Prompt {
    kind: PromptKind,
    text: String,
}

struct Transfer {
    label: String,
    dest: PathBuf,
    /// Other folders to refresh when it ends, e.g. where moved files came from.
    also: Vec<PathBuf>,
    /// A move job: when it ends, its results become an undo step.
    is_move: bool,
    handle: JobHandle,
    finished: bool,
}

pub struct WorkspaceView {
    ws: Workspace,
    state_file: Option<PathBuf>,
    system: Box<dyn SystemOps>,
    keymap: Keymap,
    focus: FocusHandle,
    scrolls: BTreeMap<PaneId, UniformListScrollHandle>,
    /// Some while the user is typing a filter in the focused pane.
    filter_text: Option<String>,
    engine: Engine,
    transfers: Vec<Transfer>,
    /// Batches moved to the Trash this session, newest last, for undo.
    trashed: Vec<Undo>,
    /// A hash computation running on a background thread.
    hashing: Option<(String, std::sync::mpsc::Receiver<std::io::Result<Vec<(tessera_tools::hashes::Algo, String)>>>)>,
    /// Lines of a result panel (hashes), shown until Escape.
    info: Option<Vec<String>>,
    /// A sync running on a background thread: its failure-count channel and folders to refresh.
    syncing: Option<(std::sync::mpsc::Receiver<usize>, Vec<PathBuf>)>,
    /// The open Quick Look preview process, if any.
    quicklook: Option<std::process::Child>,
    /// A compress, extract or open-as-folder running on a background thread.
    archiving: Option<ArchiveJob>,
    /// A search running on a background thread: what, where, its result channel and cancel flag.
    searching: Option<Searching>,
    /// The hits of a finished search, shown as a list to walk through.
    results: Option<tessera_core::results::ResultList>,
    /// Whether the shelf panel is showing.
    shelf_on: bool,
    /// Whether the preview side panel is showing, and the last item it loaded.
    preview_on: bool,
    preview: Option<tessera_core::preview::Preview>,
    /// Which keymap scheme is active, and the Vim layer's pending-key state.
    scheme: tessera_core::scheme::Scheme,
    modal: tessera_core::scheme::Modal,
    /// Which theme the user picked, the custom ones available, and the colors in use.
    theme_choice: tessera_core::theme::Choice,
    themes: Vec<tessera_core::theme::Named>,
    theme: tessera_core::theme::Theme,
    /// The user's custom actions, as loaded, and their palette entries.
    customs: Vec<tessera_core::custom::CustomAction>,
    custom_entries: Vec<&'static tessera_core::actions::Action>,
    /// A custom action running on a worker thread.
    custom_run: Option<CustomRun>,
    /// The embedded terminal, when showing, whether keys go to it, the folder it was last taken
    /// to, and the shell to start (None means the user's own).
    term: Option<tessera_term::Terminal>,
    term_focus: bool,
    term_cwd: Option<PathBuf>,
    term_shell: Option<(String, Vec<String>)>,
    /// Setting: opening an archive shows its listing instead of unpacking it to a cache.
    archive_list_only: bool,
    /// Persistent settings (hidden files) and the user's bookmarked folders.
    config: tessera_core::config::Config,
    /// False when config.json was unreadable at launch: it is then never overwritten.
    config_ok: bool,
    /// The Nerd Font family icons are drawn with, when one is installed.
    icon_font: Option<String>,
    ctx_menu: Option<CtxMenu>,
    help: Option<HelpState>,
    /// Folder sizes worked out on request (Cmd-Shift-S), shown in the Size column.
    folder_sizes: BTreeMap<PathBuf, u64>,
    /// A size calculation on a background thread: the items and the channel for their sizes.
    sizing: Option<std::sync::mpsc::Receiver<Vec<(PathBuf, u64)>>>,
    /// Whether the jobs panel is showing.
    jobs_open: bool,
    /// A copy or move paused on "this name already exists".
    collision: Option<Collision>,
    /// The pixel width of each pane at the last frame, to choose which columns fit.
    pane_px: BTreeMap<PaneId, f32>,
    /// A column border being dragged.
    col_drag: Option<ColDrag>,
    /// The window size at the last frame.
    win: gpui::Size<gpui::Pixels>,
    notice: Option<String>,
    palette: Option<Palette>,
    prompt: Option<Prompt>,
}

/// The terminal's fixed size in cells; resizing with the window is not built.
const TERM_SIZE: tessera_term::Size = tessera_term::Size { cols: 110, rows: 12 };
const TERM_ROW_PX: f32 = 17.;

/// A custom action in flight: its title, the folder to refresh after, and its result.
struct CustomRun {
    title: String,
    folder: PathBuf,
    rx: std::sync::mpsc::Receiver<std::io::Result<tessera_core::custom::RunResult>>,
}

impl WorkspaceView {
    /// `restore` loads the saved workspace from `state_file` when there is one.
    pub fn new(path: PathBuf, state_file: Option<PathBuf>, restore: bool, cx: &mut Context<Self>) -> Self {
        let mut ws = state_file
            .as_deref()
            .filter(|_| restore)
            .and_then(|f| Workspace::load_from(f, &path))
            .unwrap_or_else(|| Workspace::new(path));
        // The visit history lives next to the workspace file and is restored even on a fresh start.
        if let Some(f) = state_file.as_deref().and_then(|f| f.parent()).map(|d| d.join("jump.json")) {
            ws.set_history(tessera_core::jump::Frecency::load(&f));
        }
        // The shelf is remembered across launches too. A damaged file starts it empty.
        if let Some(f) = state_file.as_deref().and_then(|f| f.parent()).map(|d| d.join("shelf.json")) {
            ws.set_shelf(tessera_core::shelf::Shelf::load(&f).unwrap_or_default());
        }
        // Custom actions the user defined, with their key bindings. A broken file is reported
        // on the status line instead of being ignored.
        let state_dir = state_file.as_deref().and_then(|f| f.parent()).map(PathBuf::from);
        let mut notice = None;
        // The one config file. A damaged one is reported, the defaults are used for this run, and
        // the file is left alone (config_ok false stops saves from overwriting the user's edits).
        let (config, config_ok) = match state_dir.as_ref().map(|d| tessera_core::config::Config::load(d)) {
            Some(Ok(c)) => (c, true),
            Some(Err(e)) => {
                notice = Some(format!("Config not loaded (defaults used, file left as is): {e}"));
                (Default::default(), false)
            }
            None => (Default::default(), true),
        };
        let scheme = tessera_core::scheme::Scheme::parse(&config.keymap);
        let mut keymap = scheme.keymap();
        let (customs, custom_entries) = match state_file
            .as_deref()
            .and_then(|f| f.parent())
            .map(|d| d.join("custom-actions.json"))
            .map(|f| tessera_core::custom::load(&f))
            .unwrap_or_else(|| Ok(vec![]))
        {
            Ok(list) => {
                let mut entries = vec![];
                for a in &list {
                    // The registry wants 'static strings; custom actions live for the whole run.
                    let id: &'static str = Box::leak(a.action_id().into_boxed_str());
                    let title: &'static str = Box::leak(format!("Custom: {}", a.title).into_boxed_str());
                    entries.push(&*Box::leak(Box::new(tessera_core::actions::Action { id, title, keys: &[] })));
                    for k in &a.keys {
                        if let Err(e) = keymap.bind_extra(id, k) {
                            notice = Some(format!("Custom action '{}': {k} is already used ({e:?})", a.id));
                        }
                    }
                }
                (list, entries)
            }
            Err(e) => {
                notice = Some(format!("Custom actions not loaded: {e}"));
                (vec![], vec![])
            }
        };
        // Custom themes and the saved choice. A broken themes file is reported, never ignored.
        let themes = match state_dir.as_ref().map(|d| tessera_core::theme::load_custom(&d.join("themes.json"))) {
            Some(Ok(t)) => t,
            Some(Err(e)) => {
                notice = Some(format!("Themes not loaded: {e}"));
                vec![]
            }
            None => vec![],
        };
        let theme_choice = tessera_core::theme::Choice::parse(&config.theme);
        let theme = theme_choice.resolve(&themes, true);
        let archive_list_only = config.archive_browsing == "listing";
        ws.set_show_hidden_all(config.show_hidden);
        let icon_font = icons::find_font(&cx.text_system().all_font_names());
        let view = Self {
            config,
            config_ok,
            icon_font,
            ctx_menu: None,
            help: None,
            folder_sizes: BTreeMap::new(),
            sizing: None,
            jobs_open: false,
            collision: None,
            pane_px: BTreeMap::new(),
            col_drag: None,
            win: gpui::size(px(900.), px(700.)),
            scheme,
            modal: tessera_core::scheme::Modal::default(),
            theme_choice,
            themes,
            theme,
            customs,
            custom_entries,
            custom_run: None,
            ws,
            state_file,
            system: Box::new(MacSystem),
            keymap,
            focus: cx.focus_handle(),
            scrolls: BTreeMap::new(),
            filter_text: None,
            engine: Engine::new(),
            transfers: vec![],
            trashed: vec![],
            hashing: None,
            syncing: None,
            quicklook: None,
            archiving: None,
            searching: None,
            results: None,
            shelf_on: false,
            preview_on: false,
            preview: None,
            term: None,
            term_focus: false,
            term_cwd: None,
            term_shell: None,
            archive_list_only,
            info: None,
            notice,
            palette: None,
            prompt: None,
        };
        // First run, or the first run after the one-file-per-setting layout: write config.json so
        // it exists to be found and edited.
        let mut view = view;
        if let Some(d) = view.state_dir() {
            if view.config_ok && !d.join(tessera_core::config::FILE).exists() {
                view.save_config();
            }
        }
        view
    }

    /// Tab titles and the active index of every pane, in layout order (left to right, top to bottom).
    pub fn tab_strips(&self) -> Vec<(Vec<String>, usize)> {
        self.ws.layout.rects().into_iter().filter_map(|(id, _)| self.ws.tab_strip(id)).collect()
    }

    /// The label of the chosen theme ("System", "Dark", "Light" or a custom name).
    pub fn theme_label(&self) -> String {
        self.theme_choice.label()
    }

    /// The colors the view last drew with.
    pub fn current_theme(&self) -> tessera_core::theme::Theme {
        self.theme
    }

    /// Names of the rows the focused pane is showing, after hiding and filtering.
    pub fn visible_names(&self) -> Vec<String> {
        let p = self.ws.focused();
        (0..p.len()).filter_map(|i| p.row(i)).map(|e| e.name.to_string_lossy().into_owned()).collect()
    }

    /// The message currently on the status line, if any.
    pub fn notice(&self) -> Option<String> {
        self.notice.clone()
    }

    /// Whether the shelf panel is showing, and the names of what is on the shelf.
    pub fn shelf_visible(&self) -> bool {
        self.shelf_on
    }

    pub fn shelf_items(&self) -> Vec<PathBuf> {
        self.ws.shelf().items().to_vec()
    }

    /// Files dropped on the shelf panel, from a pane or from Finder.
    fn shelf_dropped(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let n = self.ws.shelf_add(paths);
        self.notice = Some(if n == 0 { "Already on the shelf".into() } else { format!("Added {n} to the shelf") });
        self.changed(cx);
    }

    fn shelf_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let items = self.ws.shelf().items();
        let rows: Vec<_> = items
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let is_dir = p.is_dir();
                make_draggable(
                    div()
                        .id(gpui::ElementId::Name(format!("shelf-{i}").into()))
                        .px_2()
                        .h(px(22.))
                        .whitespace_nowrap()
                        .when(is_dir, |d| d.text_color(rgb(th().accent)))
                        .child(if is_dir { format!("{name}/") } else { name }),
                    vec![(p.clone(), is_dir)],
                )
            })
            .collect();
        div()
            .id("shelf-panel")
            .w_full()
            .flex_1()
            .border_t_1()
            .border_color(rgb(th().border))
            .flex()
            .flex_col()
            .overflow_hidden()
            // The whole panel is a drop zone for files from a pane or from Finder.
            .on_drop(cx.listener(|this, d: &DragFiles, _, cx| {
                this.shelf_dropped(d.0.iter().map(|(p, _)| p.clone()).collect(), cx)
            }))
            .on_drop(cx.listener(|this, e: &ExternalPaths, _, cx| this.shelf_dropped(e.paths().to_vec(), cx)))
            .child(
                div()
                    .px_2()
                    .py_1()
                    .bg(rgb(th().bar_deep))
                    .text_color(rgb(th().dim))
                    .child(format!("Shelf · {} item{}", items.len(), if items.len() == 1 { "" } else { "s" })),
            )
            .when(items.is_empty(), |d| {
                d.child(div().px_2().py_2().text_color(rgb(th().faint)).child("Drop files here, or press ⌘E on a selection"))
            })
            .children(rows)
    }

    /// A Nerd Font glyph in a fixed-width cell; plain symbols when no Nerd Font is installed.
    fn glyph_el(&self, icon: icons::Icon, plain: &'static str) -> gpui::Div {
        let cell = div().w(px(20.)).flex_none().flex().justify_center();
        match &self.icon_font {
            Some(font) => cell.font_family(font.clone()).text_color(rgb(icon.color)).child(icon.glyph.to_string()),
            None => cell.text_color(rgb(icon.color)).child(plain),
        }
    }

    /// The icon of a row, by folder name, file name or extension.
    fn icon_el(&self, e: &tessera_fs::Entry) -> gpui::Div {
        self.glyph_el(icons::icon_for(e), if e.is_dir() { "▣" } else { "▫" })
    }

    /// Opens or closes the folder in row `i` in place (the disclosure arrow).
    fn toggle_expand_row(&mut self, pane: PaneId, i: usize, cx: &mut Context<Self>) {
        self.ctx_menu = None;
        self.ws.layout.set_focus(pane);
        if let Some(m) = self.ws.pane_mut(pane) {
            m.toggle_expand_at(i);
        }
        cx.notify();
    }

    /// A click on a row: select it (⌘ toggles, Shift extends a range); a double-click opens it.
    fn row_clicked(&mut self, pane: PaneId, i: usize, ev: &gpui::ClickEvent, cx: &mut Context<Self>) {
        self.ctx_menu = None;
        self.ws.layout.set_focus(pane);
        let mods = ev.modifiers();
        if let Some(m) = self.ws.pane_mut(pane) {
            if i < m.len() {
                m.cursor = i;
                if mods.platform {
                    m.selection.toggle(i);
                } else if mods.shift {
                    m.selection.range_to(i);
                } else {
                    m.selection.click(i);
                }
            }
        }
        if ev.click_count() >= 2 && !mods.platform && !mods.shift {
            return self.run_action("nav.open", cx);
        }
        cx.notify();
    }

    /// Opens the context menu for a row (or for the empty space of a pane when `row` is None).
    fn row_context(
        &mut self,
        pane: PaneId,
        row: Option<usize>,
        pos: gpui::Point<gpui::Pixels>,
        win: gpui::Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.ws.layout.set_focus(pane);
        let mut items: Vec<(String, MenuCmd)> = vec![];
        let act = |t: &str, id: &'static str| (t.to_string(), MenuCmd::Action(id));
        match row {
            Some(i) => {
                let Some(m) = self.ws.pane_mut(pane) else { return };
                let Some(e) = m.row(i).cloned() else { return };
                // Right-clicking inside a selection keeps it; elsewhere it selects just that row.
                if !m.selection.contains(i) {
                    m.selection.click(i);
                }
                m.cursor = i;
                items.push(act("Open", "nav.open"));
                items.push(act("Open With…", "file.open_with"));
                if e.is_dir() {
                    items.push(("Open in Terminal (kitty)".into(), MenuCmd::Terminal(e.path.clone())));
                    items.push(("Add to Favorites".into(), MenuCmd::AddFavorite(e.path.clone())));
                } else {
                    items.push(act("Quick Look", "view.quick_look"));
                }
                items.push(act("Reveal in Finder", "nav.reveal_in_finder"));
                items.push(act("Copy Path", "file.copy_path"));
                if !e.is_dir() {
                    items.push(act("Compute Hashes", "file.hash"));
                }
                items.push(act("Add to Drop Zone (Shelf)", "shelf.add"));
                items.push(act("Rename", "file.rename"));
                items.push(act("Compress to Zip", "file.archive"));
                items.push(act("Move to Trash", "file.trash"));
            }
            None => {
                let here = self.ws.focused().tab.path.clone();
                items.push(act("New Folder", "file.new_folder"));
                items.push(act("Paste from Drop Zone (Shelf)", "shelf.copy_here"));
                items.push(act("Select All", "select.all"));
                items.push(act("Show or Hide Hidden Files", "view.toggle_hidden"));
                items.push(act("Reload", "view.reload"));
                items.push(("Open Terminal Here (kitty)".into(), MenuCmd::Terminal(here.clone())));
                items.push(("Add This Folder to Favorites".into(), MenuCmd::AddFavorite(here)));
                items.push(act("Keyboard Shortcuts and Help", "help.shortcuts"));
            }
        }
        self.open_menu(pos, win, items, cx);
    }

    /// Shows a menu at `pos`, nudged to stay inside the window.
    fn open_menu(&mut self, pos: gpui::Point<gpui::Pixels>, win: gpui::Size<gpui::Pixels>, items: Vec<(String, MenuCmd)>, cx: &mut Context<Self>) {
        let (w, h) = (MENU_W, items.len() as f32 * MENU_ROW + 12.);
        let x = f32::from(pos.x).min((f32::from(win.width) - w - 4.).max(0.));
        let y = f32::from(pos.y).min((f32::from(win.height) - h - 4.).max(0.));
        self.ctx_menu = Some(CtxMenu { pos: gpui::point(px(x), px(y)), items });
        cx.notify();
    }

    fn run_menu(&mut self, cmd: MenuCmd, cx: &mut Context<Self>) {
        self.ctx_menu = None;
        match cmd {
            MenuCmd::Action(id) => self.run_action(id, cx),
            MenuCmd::RemoveFavorite(p) => {
                self.config.bookmarks.remove(&p);
                self.save_config();
                self.notice = Some(format!("Removed {} from Favorites", tessera_core::favorites::Favorites::label(&p)));
                cx.notify();
            }
            MenuCmd::AddFavorite(p) => {
                self.notice = Some(match self.config.bookmarks.add(&p) {
                    Ok(()) => format!("Added {} to Favorites", tessera_core::favorites::Favorites::label(&p)),
                    Err(tessera_core::favorites::Refused::Already) => "Already in Favorites".into(),
                    Err(_) => "Only folders can be favorites".into(),
                });
                self.save_config();
                cx.notify();
            }
            MenuCmd::ToggleColumn(c) => {
                self.toggle_column(c);
                cx.notify();
            }
            MenuCmd::ApplyView(n) => {
                self.apply_view(&n);
                cx.notify();
            }
            MenuCmd::RemoveView(n) => {
                self.config.views.retain(|v| v.name != n);
                for ts in self.ws.layout.rects() {
                    if self.ws.pane(ts.0).and_then(|p| p.view_name()) == Some(n.as_str()) {
                        if let Some(p) = self.ws.pane_mut(ts.0) {
                            p.set_view(None);
                        }
                    }
                }
                self.save_config();
                self.notice = Some(format!("Removed view {n}"));
                cx.notify();
            }
            MenuCmd::Terminal(dir) => {
                self.notice = Some(match self.system.open_terminal(&dir) {
                    Ok(()) => format!("Opened kitty in {}", dir.display()),
                    Err(e) => format!("Could not open kitty: {e}"),
                });
                cx.notify();
            }
        }
    }

    /// The open context menu with a click-away backdrop under it.
    fn menu_view(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let menu = self.ctx_menu.as_ref()?;
        let rows: Vec<_> = menu
            .items
            .iter()
            .enumerate()
            .map(|(n, (label, cmd))| {
                let cmd = cmd.clone();
                div()
                    .id(gpui::ElementId::Name(format!("menu-{n}").into()))
                    .h(px(MENU_ROW))
                    .px_3()
                    .mx_1()
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .whitespace_nowrap()
                    .hover(|s| s.bg(rgb(th().selection)))
                    .child(label.clone())
                    .on_click(cx.listener(move |this, _, _, cx| this.run_menu(cmd.clone(), cx)))
            })
            .collect();
        Some(
            div()
                .absolute()
                .top(px(0.))
                .left(px(0.))
                .size_full()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.ctx_menu = None;
                    cx.notify();
                }))
                .on_mouse_down(gpui::MouseButton::Right, cx.listener(|this, _, _, cx| {
                    this.ctx_menu = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .absolute()
                        .left(menu.pos.x)
                        .top(menu.pos.y)
                        .w(px(MENU_W))
                        // A press on the menu itself must not reach the click-away backdrop.
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .py_1()
                        .rounded(px(self.config.corner_radius))
                        .border_1()
                        .border_color(rgb(th().border))
                        .bg(rgb(th().bar))
                        .shadow_lg()
                        .flex()
                        .flex_col()
                        .children(rows),
                )
                .into_any_element(),
        )
    }

    /// The path bar of a pane: each folder name goes there when clicked, and the empty end of the
    /// bar opens a box to type any path.
    fn path_bar(&self, id: PaneId, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(model) = self.ws.pane(id) else { return div().into_any_element() };
        let bar = div().px_2().py_1().bg(rgb(th().bar)).text_color(rgb(th().dim)).flex().items_center();
        if model.is_remote() {
            return bar.child(breadcrumb(&model.title())).into_any_element();
        }
        let here = model.tab.path.clone();
        let mut crumbs: Vec<(String, PathBuf)> = vec![("This Mac".into(), PathBuf::from("/"))];
        let mut acc = PathBuf::new();
        for c in here.components() {
            acc.push(c);
            if let std::path::Component::Normal(n) = c {
                crumbs.push((n.to_string_lossy().into_owned(), acc.clone()));
            }
        }
        // A long path would push the view chip (and the type-a-path area) off the bar. Fit the
        // crumbs to the pane: drop middle folders for a "…" that goes to the nearest one dropped.
        // The chip is about 9 px per character of the view's name plus its label and padding.
        let chip_room = model.view_name().map_or(0., |n| 70. + 9. * n.chars().count() as f32);
        let budget = ((self.pane_px.get(&id).copied().unwrap_or(900.) - 40. - chip_room) / 8.5).max(20.) as usize;
        let crumbs = fit_crumbs(crumbs, budget);
        let last = crumbs.len() - 1;
        let mut row = bar;
        for (n, (label, path)) in crumbs.into_iter().enumerate() {
            if n > 0 {
                row = row.child(div().px_1().text_color(rgb(th().faint)).child("›"));
            }
            let target = path.display().to_string();
            row = row.child(
                div()
                    .id(gpui::ElementId::Name(format!("crumb-{id}-{n}").into()))
                    .px_1()
                    .rounded(px(4.))
                    .when(n == last, |d| d.text_color(rgb(th().text)))
                    .hover(|s| s.bg(rgb(th().border)))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ws.layout.set_focus(id);
                        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into());
                        let _ = this.ws.go_to(&target, &home);
                        if let Some(f) = this.state_file.clone() {
                            let _ = this.ws.save_to(&f);
                        }
                        this.changed(cx);
                    })),
            );
        }
        let typed = here.display().to_string();
        // A saved view applied to this pane shows as a chip; clicking it clears the view.
        let row = match model.view_name().map(str::to_string) {
            Some(name) => row.child(
                div()
                    .id(gpui::ElementId::Name(format!("viewchip-{id}").into()))
                    .ml_2()
                    .px_2()
                    .rounded(px(10.))
                    .bg(rgb(th().selection))
                    .text_color(rgb(th().text))
                    .text_size(px(11.))
                    .child(format!("view: {name}  ✕"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ws.layout.set_focus(id);
                        this.run_action("view.clear_view", cx)
                    })),
            ),
            None => row,
        };
        row.child(
            div()
                .id(gpui::ElementId::Name(format!("crumb-edit-{id}").into()))
                .flex_1()
                .h_full()
                .min_h(px(18.))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.ws.layout.set_focus(id);
                    this.prompt = Some(Prompt { kind: PromptKind::GoTo, text: typed.clone() });
                    cx.notify();
                })),
        )
        .into_any_element()
    }

    /// Starts a local copy or move as a background job with the given conflict policy.
    fn submit_local(&mut self, mv: bool, sources: Vec<PathBuf>, dest: PathBuf, policy: tessera_ops::ConflictPolicy) {
        if sources.is_empty() {
            return;
        }
        let n = sources.len();
        let mut also: Vec<PathBuf> = if mv { sources.iter().filter_map(|p| p.parent().map(PathBuf::from)).collect() } else { vec![] };
        also.sort();
        also.dedup();
        let mut spec = JobSpec::new(if mv { JobKind::Move } else { JobKind::Copy }, sources, Some(dest.clone()));
        spec.conflict = policy;
        let handle = self.engine.submit(spec);
        self.transfers.push(Transfer {
            label: format!("{} {n} item{}", if mv { "Moving" } else { "Copying" }, if n == 1 { "" } else { "s" }),
            dest,
            also,
            is_move: mv,
            handle,
            finished: false,
        });
    }

    /// Records the answer for the conflict being shown and, when every conflict has one, starts
    /// the work: skipped items are left out, overwritten ones replace what is there, the rest
    /// keep both.
    fn resolve_collision(&mut self, choice: Option<Choice>, cx: &mut Context<Self>) {
        let Some(c) = self.collision.as_mut() else { return };
        let Some(choice) = choice else {
            self.collision = None;
            self.notice = Some("Cancelled; nothing was copied or moved".into());
            return cx.notify();
        };
        if c.apply_all {
            while c.choices.len() < c.conflicts.len() {
                c.choices.push(choice);
            }
        } else {
            c.choices.push(choice);
        }
        if c.choices.len() < c.conflicts.len() {
            return cx.notify();
        }
        let c = self.collision.take().expect("checked");
        let pick = |want: Choice| -> Vec<PathBuf> {
            c.conflicts.iter().zip(&c.choices).filter(|(_, ch)| **ch == want).map(|((s, _), _)| s.clone()).collect()
        };
        let (skip, over) = (pick(Choice::Skip), pick(Choice::Overwrite));
        let rest: Vec<PathBuf> = c.sources.iter().filter(|s| !skip.contains(s) && !over.contains(s)).cloned().collect();
        self.submit_local(c.mv, rest, c.dest.clone(), tessera_ops::ConflictPolicy::KeepBoth);
        self.submit_local(c.mv, over, c.dest.clone(), tessera_ops::ConflictPolicy::Replace);
        if !skip.is_empty() {
            self.notice = Some(format!("Skipped {} item{}", skip.len(), if skip.len() == 1 { "" } else { "s" }));
        }
        self.changed(cx);
    }

    /// The name-collision dialog: both files side by side, with what to do about it.
    fn collision_view(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let c = self.collision.as_ref()?;
        let idx = c.choices.len().min(c.conflicts.len() - 1);
        let (src, dst) = &c.conflicts[idx];
        let name = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let side = |title: &str, p: &PathBuf| {
            let i = side_info(p);
            let line = |k: &str, v: String| div().flex().gap_2().child(div().w(px(70.)).text_color(rgb(th().faint)).child(k.to_string())).child(div().flex_1().overflow_hidden().child(v));
            div()
                .flex_1()
                .p_3()
                .flex()
                .flex_col()
                .gap_1()
                .overflow_hidden()
                .border_1()
                .border_color(rgb(th().border))
                .rounded(px(6.))
                .child(div().text_color(rgb(th().accent)).child(title.to_string()))
                .when(i.is_image, |d| d.child(gpui::img(p.clone()).w(px(200.)).h(px(120.)).object_fit(gpui::ObjectFit::Contain)))
                .when(!i.text.is_empty(), |d| {
                    d.child(
                        div()
                            .p_1()
                            .h(px(120.))
                            .overflow_hidden()
                            .bg(rgb(th().bar_deep))
                            .rounded(px(4.))
                            .text_size(px(11.))
                            .font_family("Menlo")
                            .children(i.text.iter().cloned().map(|l| div().whitespace_nowrap().child(l))),
                    )
                })
                .child(line("Folder", i.folder))
                .child(line("Kind", i.kind))
                .child(line("Size", i.size))
                .child(line("Modified", i.modified))
                .child(line("Created", i.created))
        };
        let more = c.conflicts.len() - idx - 1;
        let button = |cx: &mut Context<Self>, label: &str, key: &str, choice: Option<Choice>| {
            div()
                .id(gpui::ElementId::Name(format!("coll-{label}").into()))
                .px_3()
                .py_1()
                .rounded(px(6.))
                .bg(rgb(th().selection))
                .hover(|s| s.bg(rgb(th().border)))
                .child(format!("{label}  ({key})"))
                .on_click(cx.listener(move |this, _, _, cx| this.resolve_collision(choice, cx)))
        };
        Some(
            div()
                .absolute()
                .top(px(0.))
                .left(px(0.))
                .size_full()
                .bg(gpui::rgba(0x00000066))
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .w(px(720.))
                        .p_4()
                        .rounded(px(self.config.corner_radius + 2.))
                        .border_1()
                        .border_color(rgb(th().border))
                        .bg(rgb(th().bar))
                        .shadow_lg()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(div().text_size(px(15.)).child(format!("“{name}” already exists in {}", c.dest.display())))
                        .child(div().flex().gap_3().child(side("Incoming", src)).child(side("Existing", dst)))
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .items_center()
                                .child(button(cx, "Skip", "S", Some(Choice::Skip)))
                                .child(button(cx, "Keep Both", "K", Some(Choice::KeepBoth)))
                                .child(button(cx, "Overwrite", "O", Some(Choice::Overwrite)))
                                .child(button(cx, "Abort", "Esc", None))
                                .child(
                                    div()
                                        .id("coll-all")
                                        .ml_auto()
                                        .text_color(rgb(th().dim))
                                        .child(format!("{} Apply to all {} remaining  (A)", if c.apply_all { "☑" } else { "☐" }, more))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(c) = this.collision.as_mut() {
                                                c.apply_all = !c.apply_all;
                                            }
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Jobs: every copy, move and transfer with its progress; a button cancels a running one.
    fn jobs_view(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.jobs_open {
            return None;
        }
        let rows: Vec<_> = self
            .transfers
            .iter()
            .enumerate()
            .rev()
            .map(|(n, t)| {
                let p = t.handle.progress();
                let state = if t.finished { "done" } else { "running" };
                let cancel_handle = t.handle.clone();
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .h(px(26.))
                    .child(div().flex_1().whitespace_nowrap().child(format!("{} → {}", t.label, t.dest.display())))
                    .child(div().w(px(220.)).text_color(rgb(th().dim)).child(format!(
                        "{state} · {} done, {} failed · {}",
                        p.items_done,
                        p.items_failed,
                        human_size(p.bytes_done)
                    )))
                    .when(!t.finished, |d| {
                        d.child(
                            div()
                                .id(gpui::ElementId::Name(format!("job-cancel-{n}").into()))
                                .px_2()
                                .rounded(px(5.))
                                .bg(rgb(th().selection))
                                .child("Cancel")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cancel_handle.cancel();
                                    this.notice = Some("Cancelling…".into());
                                    cx.notify();
                                })),
                        )
                    })
            })
            .collect();
        Some(
            div()
                .absolute()
                .top(px(34.))
                .right(px(12.))
                .w(px(640.))
                .max_h(px(360.))
                .p_3()
                .rounded(px(self.config.corner_radius))
                .border_1()
                .border_color(rgb(th().border))
                .bg(rgb(th().bar))
                .shadow_lg()
                .flex()
                .flex_col()
                .child(div().pb_1().text_color(rgb(th().accent)).child(format!("Jobs ({} total)  — ⌘⌥J closes", self.transfers.len())))
                .when(rows.is_empty(), |d| d.child(div().text_color(rgb(th().faint)).child("No jobs yet. Copies, moves and transfers appear here.")))
                .children(rows)
                .into_any_element(),
        )
    }

    /// The help screen over everything: the user guide, or the keyboard shortcut map.
    fn help_view(&self) -> Option<gpui::AnyElement> {
        let h = self.help.as_ref()?;
        let tab = |label: &str, on: bool| {
            div().px_2().py_1().rounded(px(5.)).when(on, |d| d.bg(rgb(th().selection))).child(label.to_string())
        };
        let mut body = div()
            .id("help-body")
            .flex_1()
            .overflow_y_scroll()
            .px_4()
            .py_2()
            .flex()
            .flex_col();
        if h.guide {
            for line in help::GUIDE.lines() {
                let (text, color, size) = if let Some(t) = line.strip_prefix("# ") {
                    (t.to_string(), th().text, 18.)
                } else if let Some(t) = line.strip_prefix("## ") {
                    (t.to_string(), th().accent, 14.)
                } else {
                    (line.to_string(), th().text, 13.)
                };
                // flex_none: in a scrolling column, flex items would otherwise shrink and wrapped
                // lines would draw over each other (seen on the real screen).
                body = body.child(div().flex_none().w_full().min_h(px(8.)).text_size(px(size)).text_color(rgb(color)).child(text));
            }
        } else {
            let want = h.filter.to_lowercase();
            for (head, rows) in help::shortcut_map(&self.keymap) {
                let rows: Vec<_> = rows
                    .into_iter()
                    .filter(|(t, k)| want.is_empty() || t.to_lowercase().contains(&want) || k.to_lowercase().contains(&want))
                    .collect();
                if rows.is_empty() {
                    continue;
                }
                body = body.child(div().flex_none().pt_3().pb_1().text_color(rgb(th().accent)).child(head));
                for (title, keys) in rows {
                    body = body.child(
                        div()
                            .flex()
                            .flex_none()
                            .h(px(22.))
                            .child(div().flex_1().child(title))
                            .child(div().w(px(260.)).text_color(rgb(th().dim)).child(keys)),
                    );
                }
            }
        }
        Some(
            div()
                .absolute()
                .top(px(36.))
                .left(relative(0.06))
                .w(relative(0.88))
                .h(relative(0.84))
                .rounded(px(self.config.corner_radius + 2.))
                .border_1()
                .border_color(rgb(th().border))
                .bg(rgb(th().bar))
                .shadow_lg()
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(
                    div()
                        .px_4()
                        .py_2()
                        .flex()
                        .gap_2()
                        .items_center()
                        .border_b_1()
                        .border_color(rgb(th().border))
                        .child(tab("Keyboard shortcuts", !h.guide))
                        .child(tab("User guide", h.guide))
                        .child(div().text_color(rgb(th().faint)).child("Tab switches · type to filter · Esc closes"))
                        .when(!h.guide, |d| d.child(div().flex_1().text_right().child(format!("filter: {}_", h.filter)))),
                )
                .child(body)
                .into_any_element(),
        )
    }

    /// The left sidebar, modelled on Cosmil: Favorites and Volumes you click to go there, and the
    /// shelf (a drop zone for temporary files) underneath when it is on.
    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"));
        let here = self.ws.focused().tab.path.clone();
        let favorites: Vec<(&str, PathBuf)> = vec![
            ("Home", home.clone()),
            ("Applications", PathBuf::from("/Applications")),
            ("Desktop", home.join("Desktop")),
            ("Documents", home.join("Documents")),
            ("Downloads", home.join("Downloads")),
        ];
        let mut volumes: Vec<(String, PathBuf)> = std::fs::read_dir("/Volumes")
            .map(|d| d.flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), e.path())).collect())
            .unwrap_or_default();
        volumes.sort();
        // One sidebar row: icon and name; click goes there; right-click on a bookmark removes it.
        let item = |cx: &mut Context<Self>, key: String, name: String, path: PathBuf, glyph: gpui::Div, removable: bool| {
            let active = path == here;
            let target = path.display().to_string();
            let home = home.clone();
            let menu_path = path.clone();
            div()
                .id(gpui::ElementId::Name(format!("side-{key}").into()))
                .mx_1()
                .px_2()
                .h(px(24.))
                .rounded(px(5.))
                .flex()
                .items_center()
                .gap_2()
                .when(active, |d| d.bg(rgb(th().selection)))
                .hover(|s| s.bg(rgb(th().border)))
                .child(glyph)
                .child(div().whitespace_nowrap().child(name))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let _ = this.ws.go_to(&target, &home);
                    this.changed(cx);
                }))
                .when(removable, |d| {
                    d.on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            let items = vec![("Remove from Favorites".to_string(), MenuCmd::RemoveFavorite(menu_path.clone()))];
                            this.open_menu(ev.position, window.bounds().size, items, cx)
                        }),
                    )
                })
        };
        let heading = |t: &str| div().px_3().pt_3().pb_1().text_size(px(11.)).text_color(rgb(th().faint)).child(t.to_string());
        let dir_entry = |name: &str, path: &std::path::Path| tessera_fs::Entry {
            name: name.into(),
            path: path.to_path_buf(),
            kind: tessera_fs::Kind::Dir,
            size: 0,
            modified: None,
            hidden: false,
        };
        let fav_rows: Vec<_> = favorites
            .into_iter()
            .map(|(n, p)| {
                // Home gets a house; the rest take the same icon their folder gets in a pane.
                let icon = if n == "Home" { icons::Icon { glyph: '\u{f015}', color: 0x6CA6F2 } } else { icons::icon_for(&dir_entry(n, &p)) };
                item(cx, format!("fav-{n}"), n.to_string(), p, self.glyph_el(icon, "▣"), false)
            })
            .collect();
        // Bookmarks first, then the user's own named groups; each folder removes with a right-click.
        let mut groups: Vec<(String, Vec<PathBuf>)> = vec![];
        if !self.config.bookmarks.items().is_empty() {
            groups.push(("Bookmarks".into(), self.config.bookmarks.items().to_vec()));
        }
        groups.extend(self.config.categories.iter().map(|c| (c.name.clone(), c.folders.clone())));
        let group_rows: Vec<(String, Vec<_>)> = groups
            .into_iter()
            .enumerate()
            .map(|(g, (name, folders))| {
                let rows: Vec<_> = folders
                    .into_iter()
                    .enumerate()
                    .map(|(n, p)| {
                        let label = tessera_core::favorites::Favorites::label(&p);
                        let icon = icons::icon_for(&dir_entry(&label, &p));
                        item(cx, format!("mark-{g}-{n}"), label, p, self.glyph_el(icon, "▣"), true)
                    })
                    .collect();
                (name, rows)
            })
            .collect();
        // Saved views: click to filter the focused pane; right-click to remove.
        let active_view = self.ws.focused().view_name().map(str::to_string);
        let funnel = icons::Icon { glyph: '\u{f0b0}', color: 0xF9E2AF }; // fa filter
        let view_rows: Vec<_> = self
            .config
            .views
            .iter()
            .enumerate()
            .map(|(n, v)| {
                let (name, apply, remove) = (v.name.clone(), v.name.clone(), v.name.clone());
                let active = active_view.as_deref() == Some(v.name.as_str());
                div()
                    .id(gpui::ElementId::Name(format!("savedview-{n}").into()))
                    .mx_1()
                    .px_2()
                    .h(px(24.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(active, |d| d.bg(rgb(th().selection)))
                    .hover(|s| s.bg(rgb(th().border)))
                    .child(self.glyph_el(funnel, "▽"))
                    .child(div().whitespace_nowrap().child(name))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.apply_view(&apply);
                        cx.notify();
                    }))
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            let items = vec![
                                ("Apply View".to_string(), MenuCmd::ApplyView(remove.clone())),
                                ("Remove View".to_string(), MenuCmd::RemoveView(remove.clone())),
                            ];
                            this.open_menu(ev.position, window.bounds().size, items, cx)
                        }),
                    )
            })
            .collect();
        let disk = icons::Icon { glyph: '\u{f0a0}', color: 0x9399B2 }; // fa hdd
        let vol_rows: Vec<_> =
            volumes.into_iter().map(|(n, p)| item(cx, format!("vol-{n}"), n, p, self.glyph_el(disk, "◉"), false)).collect();
        div()
            .w(px(190.))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .pt(px(30.)) // clear of the traffic lights in the transparent title bar
            .border_r_1()
            .border_color(rgb(th().border))
            .bg(rgb(th().bar))
            .overflow_hidden()
            .child(heading("Favorites"))
            .children(fav_rows)
            .children(group_rows.into_iter().map(|(name, rows)| div().flex().flex_col().child(heading(&name)).children(rows)))
            .when(!view_rows.is_empty(), |d| d.child(heading("Views")).children(view_rows))
            .when(!vol_rows.is_empty(), |d| d.child(heading("Volumes")).children(vol_rows))
            .when(self.shelf_on, |d| d.child(div().flex_1().flex().flex_col().child(self.shelf_panel(cx))))
    }

    /// The Name / Modified / Kind / Size header over a list; clicking one sorts by it.
    fn column_header(&self, id: PaneId, cx: &mut Context<Self>) -> impl IntoElement {
        use tessera_core::columns::Column;
        let (key, order) = self.ws.pane(id).map_or((SortKey::Name, SortOrder::Asc), |m| m.tab.sort);
        let cols = self.visible_cols(id);
        // A title you click to sort by (where the list can sort by it).
        let title = |cx: &mut Context<Self>, c: Column| {
            let k = c.sort_key();
            let arrow = if k == Some(key) && c != Column::Extension { if order == SortOrder::Asc { " ▲" } else { " ▼" } } else { "" };
            div()
                .id(gpui::ElementId::Name(format!("col-{id}-{}", c.key()).into()))
                .whitespace_nowrap()
                .child(format!("{}{arrow}", c.label()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let Some(k) = k else { return };
                    if let Some(m) = this.ws.pane_mut(id) {
                        m.tab.sort = if m.tab.sort.0 == k {
                            (k, if m.tab.sort.1 == SortOrder::Asc { SortOrder::Desc } else { SortOrder::Asc })
                        } else {
                            (k, SortOrder::Asc)
                        };
                        m.reload();
                    }
                    this.changed(cx);
                }))
        };
        let mut row = div()
            .id(gpui::ElementId::Name(format!("header-{id}").into()))
            .h(px(22.))
            .px_2()
            .flex()
            .items_center()
            .text_size(px(11.))
            .text_color(rgb(th().dim))
            .border_b_1()
            .border_color(rgb(th().border))
            // Right-click the header to choose which columns show.
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_column_menu(ev.position, window.bounds().size, cx)
                }),
            )
            .child(div().flex_1().min_w(px(60.)).child(title(cx, Column::Name)));
        for (c, w) in cols {
            let start_w = w;
            row = row.child(
                div()
                    .relative()
                    .w(px(w))
                    .flex_none()
                    .flex()
                    .when(c.right_aligned(), |d| d.justify_end())
                    // The drag handle on the column's left edge: dragging left widens it.
                    .child(
                        div()
                            .id(gpui::ElementId::Name(format!("grip-{id}-{}", c.key()).into()))
                            .absolute()
                            .left(px(-7.))
                            .top(px(-4.))
                            .w(px(14.))
                            .h(px(22.))
                            .cursor(gpui::CursorStyle::ResizeLeftRight)
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.col_drag = Some(ColDrag { col: c, start_x: f32::from(ev.position.x), start_w });
                                    cx.notify();
                                }),
                            ),
                    )
                    .child(title(cx, c)),
            );
        }
        row
    }

    /// The columns to draw after Name in a pane of this width, with their pixel widths: the
    /// configured ones in order, dropping from the right while they would squeeze Name below
    /// about 220 px (seen on the real screen: two panes squeezed the names to nothing).
    fn visible_cols(&self, pane: PaneId) -> Vec<(tessera_core::columns::Column, f32)> {
        let avail = self.pane_px.get(&pane).copied().unwrap_or(900.) - 220.;
        let mut used = 0.;
        let mut out = vec![];
        for c in tessera_core::columns::from_config(&self.config.columns) {
            let w = self.config.width_of(c);
            if used + w > avail {
                break;
            }
            used += w;
            out.push((c, w));
        }
        out
    }

    /// The Choose Columns menu: a tick beside each shown column, and Reset.
    fn open_column_menu(&mut self, pos: gpui::Point<gpui::Pixels>, win: gpui::Size<gpui::Pixels>, cx: &mut Context<Self>) {
        let shown = tessera_core::columns::from_config(&self.config.columns);
        let mut items: Vec<(String, MenuCmd)> = tessera_core::columns::ALL
            .iter()
            .copied()
            .filter(|c| *c != tessera_core::columns::Column::Name)
            .map(|c| (format!("{}  {}", if shown.contains(&c) { "✓" } else { "   " }, c.label()), MenuCmd::ToggleColumn(c)))
            .collect();
        items.push(("Reset Columns to Default".into(), MenuCmd::Action("view.reset_columns")));
        self.open_menu(pos, win, items, cx);
    }

    /// Where the column menu opens from the keyboard: near the middle of the list header.
    fn win_x_hint(&self) -> f32 {
        f32::from(self.win.width) * 0.5
    }

    /// Shows or hides one column and saves the choice. Order follows the chooser's order.
    fn toggle_column(&mut self, c: tessera_core::columns::Column) {
        let mut shown = tessera_core::columns::from_config(&self.config.columns);
        if let Some(i) = shown.iter().position(|s| *s == c) {
            shown.remove(i);
        } else {
            shown.push(c);
        }
        shown.sort_by_key(|c| tessera_core::columns::ALL.iter().position(|a| a == c));
        self.config.columns = shown.into_iter().map(|c| c.key().to_string()).collect();
        self.save_config();
    }

    /// Applies a saved view to the focused pane. A view whose rules no longer parse says why.
    fn apply_view(&mut self, name: &str) {
        let Some(v) = self.config.views.iter().find(|v| v.name == name).cloned() else {
            self.notice = Some(format!("No saved view called {name}"));
            return;
        };
        match tessera_core::views::Filter::parse(&v.rules) {
            Ok(f) => {
                self.ws.focused_mut().set_view(Some((v.name.clone(), f)));
                self.notice = Some(format!("View: {} ({} items)", v.name, self.ws.focused().len()));
            }
            Err(e) => self.notice = Some(format!("View {} is broken: {e}", v.name)),
        }
    }

    /// Whether the preview side panel is showing.
    pub fn preview_visible(&self) -> bool {
        self.preview_on
    }

    /// The item the preview panel last loaded, when it is showing.
    pub fn previewed_path(&self) -> Option<PathBuf> {
        if self.preview_on { self.preview.as_ref().map(|p| p.path.clone()) } else { None }
    }

    /// Replaces how the view talks to the operating system. Tests pass a recorder.
    pub fn with_system(mut self, system: Box<dyn SystemOps>) -> Self {
        self.system = system;
        self
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    fn key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // GPUI (0.3.14) treats every element as un-hovered after a key press until a real mouse
        // event arrives, and a file dragged in from Finder arrives as a FileDrop event, which does
        // not count. So after typing, drops would be silently ignored. This view has no hover
        // effects to protect, so put the window straight back into mouse mode with a synthetic
        // move at the pointer's current position. Deferred, to stay out of the running dispatch.
        window.defer(cx, |window, cx| {
            use gpui::InputEvent as _;
            let event = gpui::MouseMoveEvent {
                position: window.mouse_position(),
                pressed_button: None,
                modifiers: window.modifiers(),
            };
            window.dispatch_event(event.to_platform_input(), cx);
        });

        let k = ev.keystroke.key.as_str();
        let m = &ev.keystroke.modifiers;

        // While the terminal has the keys, everything typed goes to the shell except Cmd
        // shortcuts and the switch-focus key, which stay the app's.
        if self.term_focus && self.term.is_some() && !m.platform && !(m.control && k == "`") {
            let mods = tessera_term::keys::Mods { ctrl: m.control, alt: m.alt, shift: m.shift };
            if let Some(bytes) = tessera_term::keys::key_bytes(k, ev.keystroke.key_char.as_deref(), mods) {
                if let Some(t) = self.term.as_ref() {
                    t.write(&bytes);
                }
            }
            return cx.notify();
        }

        // Escape cancels a running search.
        if self.searching.is_some() && k == "escape" {
            if let Some(s) = self.searching.take() {
                s.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            self.notice = Some("Search cancelled".into());
            return cx.notify();
        }

        // A results list takes the arrow keys, Enter and Escape.
        if let Some(r) = self.results.as_mut() {
            match k {
                "escape" => self.results = None,
                "down" => r.move_selection(1),
                "up" => r.move_selection(-1),
                "enter" => {
                    let target = r.current().map(PathBuf::from);
                    self.results = None;
                    if let Some(t) = target {
                        if let Err(e) = self.ws.reveal_path(&t) {
                            self.notice = Some(e);
                        }
                    }
                }
                _ => return,
            }
            return self.changed(cx);
        }

        // The result panel closes on Escape and otherwise lets the pane keep working behind it.
        if self.info.is_some() && k == "escape" {
            self.info = None;
            return cx.notify();
        }

        // The name-collision dialog takes S, K, O, A and Escape and nothing else.
        if self.collision.is_some() {
            match k {
                "s" => self.resolve_collision(Some(Choice::Skip), cx),
                "k" => self.resolve_collision(Some(Choice::KeepBoth), cx),
                "o" => self.resolve_collision(Some(Choice::Overwrite), cx),
                "escape" => self.resolve_collision(None, cx),
                "a" => {
                    if let Some(c) = self.collision.as_mut() {
                        c.apply_all = !c.apply_all;
                    }
                    cx.notify()
                }
                _ => {}
            }
            return;
        }

        // A right-click menu closes on Escape and otherwise ignores the keyboard.
        if self.ctx_menu.is_some() {
            if k == "escape" {
                self.ctx_menu = None;
            }
            return cx.notify();
        }

        // The help screen: Esc closes, Tab flips between the guide and the shortcut map, and
        // typing filters the map.
        if let Some(h) = self.help.as_mut() {
            match k {
                "escape" | "f1" => self.help = None,
                "tab" => h.guide = !h.guide,
                "backspace" => {
                    h.filter.pop();
                }
                _ => {
                    if let Some(c) = ev.keystroke.key_char.as_deref().filter(|_| !m.platform && !m.control) {
                        h.filter.push_str(c);
                        h.guide = false;
                    }
                }
            }
            return cx.notify();
        }

        // The palette swallows all keys while open.
        if let Some(p) = self.palette.as_mut() {
            match k {
                "escape" => self.palette = None,
                "enter" => {
                    let id = p.accept();
                    self.palette = None;
                    if let Some(id) = id {
                        self.run_action(id, cx);
                    }
                }
                "down" => p.move_selection(1),
                "up" => p.move_selection(-1),
                "backspace" => p.backspace(),
                _ => {
                    if let Some(c) = ev.keystroke.key_char.as_deref().filter(|_| !m.platform && !m.control) {
                        p.type_str(c);
                    }
                }
            }
            return cx.notify();
        }

        // A text prompt (rename, go to folder) swallows keys too.
        if let Some(pr) = self.prompt.as_mut() {
            match k {
                "escape" => self.prompt = None,
                "enter" => {
                    let pr = self.prompt.take().expect("checked");
                    self.submit_prompt(pr);
                }
                "backspace" => {
                    pr.text.pop();
                }
                _ => {
                    if let Some(c) = ev.keystroke.key_char.as_deref().filter(|_| !m.platform && !m.control) {
                        pr.text.push_str(c);
                    }
                }
            }
            return self.changed(cx);
        }

        // Filter-typing mode swallows printable keys.
        if let Some(text) = self.filter_text.as_mut() {
            match k {
                "escape" => {
                    self.filter_text = None;
                    self.ws.focused_mut().set_filter("");
                }
                "enter" => self.filter_text = None,
                "backspace" => {
                    text.pop();
                    let t = text.clone();
                    self.ws.focused_mut().set_filter(&t);
                }
                _ => {
                    if let Some(c) = ev.keystroke.key_char.as_deref().filter(|_| !m.platform && !m.control) {
                        text.push_str(c);
                        let t = text.clone();
                        self.ws.focused_mut().set_filter(&t);
                    }
                }
            }
            return self.changed(cx);
        }

        let stroke = keystroke_string(k, m.platform, m.control, m.alt, m.shift);
        // Vim mode: modal keys first (they take over plain letters), then the ordinary bindings.
        if self.scheme.is_modal() {
            use tessera_core::scheme::ModalOutcome;
            match self.modal.feed(&stroke) {
                ModalOutcome::Action(id) => return self.run_action(id, cx),
                ModalOutcome::Pending => return cx.notify(),
                ModalOutcome::Pass => {}
            }
        }
        let Some(id) = self.keymap.action_for(&stroke) else { return };
        self.run_action(id, cx);
    }

    /// Rebuilds the key bindings for the current scheme, keeping custom actions' keys where they
    /// do not collide with the scheme's own.
    fn rebuild_keymap(&mut self) {
        let mut km = self.scheme.keymap();
        for (a, entry) in self.customs.iter().zip(&self.custom_entries) {
            for k in &a.keys {
                let _ = km.bind_extra(entry.id, k);
            }
        }
        self.keymap = km;
        self.modal.reset();
    }

    /// The active keymap scheme's label ("macOS", "Windows" or "Vim").
    pub fn keymap_label(&self) -> &'static str {
        self.scheme.label()
    }

    /// The first key of an unfinished Vim sequence, if any.
    pub fn modal_pending(&self) -> Option<String> {
        self.modal.pending().map(String::from)
    }

    /// Whether the terminal panel is showing.
    pub fn terminal_visible(&self) -> bool {
        self.term.is_some()
    }

    /// Whether typed keys currently go to the terminal.
    pub fn terminal_has_keys(&self) -> bool {
        self.term.is_some() && self.term_focus
    }

    /// The terminal's screen as text rows (empty when it is not showing).
    pub fn terminal_rows(&self) -> Vec<String> {
        self.term.as_ref().map(|t| t.rows()).unwrap_or_default()
    }

    /// Chooses the program the terminal starts (tests use a plain `/bin/sh`). Applies to the next
    /// time the terminal is opened.
    pub fn set_terminal_shell(&mut self, program: &str, args: &[&str]) {
        self.term_shell = Some((program.to_string(), args.iter().map(|s| s.to_string()).collect()));
    }

    /// Opens the terminal in the focused pane's folder and gives it the keys; or closes it.
    fn toggle_terminal(&mut self) {
        if self.term.take().is_some() {
            self.term_focus = false;
            self.term_cwd = None;
            return;
        }
        let model = self.ws.focused();
        // A remote pane has no local folder to start in; use the last local one.
        let dir = if model.is_remote() { std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/")) } else { model.tab.path.clone() };
        let shell = self.term_shell.as_ref().map(|(p, a)| (p.clone(), a.iter().map(String::as_str).collect::<Vec<_>>()));
        let program = shell.as_ref().map(|(p, a)| (p.as_str(), a.as_slice()));
        match tessera_term::Terminal::spawn(&dir, program, &[("TERM", "xterm-256color")], TERM_SIZE) {
            Ok(t) => {
                self.term = Some(t);
                self.term_focus = true;
                self.term_cwd = Some(dir);
            }
            Err(e) => self.notice = Some(format!("Could not start the terminal: {e}")),
        }
    }

    /// Takes the shell to the focused pane's folder when the pane moved, but only while the
    /// panes have the keys (so a cd never lands in what the user is typing) and the shell is idle.
    fn follow_terminal(&mut self) {
        let Some(t) = self.term.as_ref() else { return };
        let model = self.ws.focused();
        if self.term_focus || model.is_remote() {
            return;
        }
        let dir = model.tab.path.clone();
        if self.term_cwd.as_ref() != Some(&dir) && t.cd_if_idle(&dir) {
            self.term_cwd = Some(dir);
        }
    }

    fn state_dir(&self) -> Option<PathBuf> {
        self.state_file.as_deref().and_then(|f| f.parent()).map(PathBuf::from)
    }

    /// Writes config.json. Nothing is written when the file could not be read at launch, so a
    /// typo in a hand edit is never overwritten with defaults.
    fn save_config(&mut self) {
        let Some(d) = self.state_dir() else { return };
        if !self.config_ok {
            self.notice = Some("config.json has an error, so changes are not saved; fix it and run Reload Config".into());
            return;
        }
        if let Err(e) = self.config.save(&d) {
            self.notice = Some(format!("Could not save config: {e}"));
        }
    }

    /// Re-reads config.json and applies it to the running app (theme, keymap, hidden files,
    /// archive mode, look). A file with an error changes nothing and says what is wrong.
    fn reload_config(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.state_dir() else { return };
        match tessera_core::config::Config::load(&d) {
            Ok(c) => {
                self.config = c;
                self.config_ok = true;
                self.theme_choice = tessera_core::theme::Choice::parse(&self.config.theme);
                self.scheme = tessera_core::scheme::Scheme::parse(&self.config.keymap);
                self.rebuild_keymap();
                self.archive_list_only = self.config.archive_browsing == "listing";
                self.ws.set_show_hidden_all(self.config.show_hidden);
                self.notice = Some("Config reloaded".into());
            }
            Err(e) => {
                // Keep running on what is loaded, and stop saves from overwriting the broken
                // file the user is in the middle of fixing.
                self.config_ok = false;
                self.notice = Some(format!("Config not reloaded: {e}"));
            }
        }
        self.changed(cx);
    }

    /// Whether hidden files are shown (the saved setting).
    pub fn show_hidden_setting(&self) -> bool {
        self.config.show_hidden
    }

    /// The bookmarked folders, in order.
    pub fn favorite_folders(&self) -> Vec<PathBuf> {
        self.config.bookmarks.items().to_vec()
    }

    /// The columns shown after Name, by name, and a column's current width.
    pub fn shown_columns(&self) -> Vec<String> {
        tessera_core::columns::from_config(&self.config.columns).iter().map(|c| c.key().to_string()).collect()
    }

    pub fn column_width(&self, name: &str) -> f32 {
        tessera_core::columns::Column::parse(name).map_or(0., |c| self.config.width_of(c))
    }

    /// The saved views' names, and the one applied to the focused pane.
    pub fn saved_views(&self) -> Vec<String> {
        self.config.views.iter().map(|v| v.name.clone()).collect()
    }

    pub fn focused_view(&self) -> Option<String> {
        self.ws.focused().view_name().map(str::to_string)
    }

    /// Whether a copy or move is waiting on a name-collision answer.
    pub fn collision_active(&self) -> bool {
        self.collision.is_some()
    }

    /// How many panes the window shows.
    pub fn pane_count(&self) -> usize {
        self.ws.layout.rects().len()
    }

    /// Whether the jobs panel is showing.
    pub fn jobs_visible(&self) -> bool {
        self.jobs_open
    }

    /// The sidebar categories you made, as (name, folders).
    pub fn category_list(&self) -> Vec<(String, Vec<PathBuf>)> {
        self.config.categories.iter().map(|c| (c.name.clone(), c.folders.clone())).collect()
    }

    /// The window opacity and corner radius from the config.
    pub fn look(&self) -> (f32, f32) {
        (self.config.window_opacity, self.config.corner_radius)
    }

    /// Names of the rows selected in the focused pane.
    pub fn selected_names(&self) -> Vec<String> {
        let p = self.ws.focused();
        p.selection.indices().filter_map(|i| p.row(i)).map(|e| e.name.to_string_lossy().into_owned()).collect()
    }

    /// The text in the open prompt box, if one is open.
    pub fn prompt_text(&self) -> Option<String> {
        self.prompt.as_ref().map(|p| p.text.clone())
    }

    /// Whether the help screen is showing.
    pub fn help_visible(&self) -> bool {
        self.help.is_some()
    }

    /// Whether a right-click menu is open, and its labels.
    pub fn menu_labels(&self) -> Option<Vec<String>> {
        self.ctx_menu.as_ref().map(|m| m.items.iter().map(|(l, _)| l.clone()).collect())
    }

    /// Whether opening an archive shows a listing instead of unpacking it.
    pub fn archive_list_only(&self) -> bool {
        self.archive_list_only
    }

    /// The lines of the result panel, when one is showing.
    pub fn info_lines(&self) -> Option<Vec<String>> {
        self.info.clone()
    }

    fn run_action(&mut self, id: &'static str, cx: &mut Context<Self>) {
        if id == "view.terminal_kitty" {
            let model = self.ws.focused();
            if model.is_remote() {
                self.notice = Some("A remote folder has no local path to open a terminal in".into());
            } else {
                let dir = model.tab.path.clone();
                self.notice = Some(match self.system.open_terminal(&dir) {
                    Ok(()) => format!("Opened kitty in {}", dir.display()),
                    Err(e) => format!("Could not open kitty: {e}"),
                });
            }
            return cx.notify();
        }
        match id {
            "file.open_with" => {
                let model = self.ws.focused();
                match model.current().map(|e| e.path.clone()) {
                    _ if model.is_remote() => self.notice = Some("Open With works on local files".into()),
                    Some(p) => self.prompt = Some(Prompt { kind: PromptKind::OpenWith(p), text: String::new() }),
                    None => self.notice = Some("Nothing selected to open".into()),
                }
                return self.changed(cx);
            }
            "nav.favorite_add" | "nav.favorite_remove" => {
                let model = self.ws.focused();
                if model.is_remote() {
                    self.notice = Some("Favorites are local folders".into());
                    return cx.notify();
                }
                // The folder under the cursor if the cursor is on one, else the folder being shown.
                let target = model.current().filter(|e| e.is_dir()).map(|e| e.path.clone()).unwrap_or_else(|| model.tab.path.clone());
                self.notice = Some(if id == "nav.favorite_add" {
                    match self.config.bookmarks.add(&target) {
                        Ok(()) => format!("Added {} to Favorites", tessera_core::favorites::Favorites::label(&target)),
                        Err(tessera_core::favorites::Refused::Already) => "Already in Favorites".into(),
                        Err(_) => "Only folders can be favorites".into(),
                    }
                } else if self.config.bookmarks.remove(&target) {
                    format!("Removed {} from Favorites", tessera_core::favorites::Favorites::label(&target))
                } else {
                    "That folder is not in Favorites".into()
                });
                self.save_config();
                return cx.notify();
            }
            "nav.category_add" => {
                let model = self.ws.focused();
                if model.is_remote() {
                    self.notice = Some("Categories hold local folders".into());
                } else {
                    let target = model.current().filter(|e| e.is_dir()).map(|e| e.path.clone()).unwrap_or_else(|| model.tab.path.clone());
                    self.prompt = Some(Prompt { kind: PromptKind::Category(target), text: String::new() });
                }
                return self.changed(cx);
            }
            "file.new_file" => {
                let model = self.ws.focused();
                if model.is_remote() {
                    self.notice = Some("New File works in local folders".into());
                } else {
                    // Inside the open folder under the cursor, else this folder.
                    let dir = model.target_dir();
                    self.prompt = Some(Prompt { kind: PromptKind::NewFile(dir), text: "untitled.txt".into() });
                }
                return self.changed(cx);
            }
            "file.size_selection" => {
                let model = self.ws.focused();
                let mut targets = model.targets();
                if model.is_remote() || targets.is_empty() {
                    self.notice = Some("Select local items to size".into());
                    return cx.notify();
                }
                targets.truncate(5000);
                let (tx, rx) = std::sync::mpsc::channel();
                self.notice = Some(format!("Sizing {} item(s)…", targets.len()));
                std::thread::spawn(move || {
                    let _ = tx.send(targets.into_iter().map(|p| { let s = tree_size(&p); (p, s) }).collect());
                });
                self.sizing = Some(rx);
                return cx.notify();
            }
            "app.jobs" => {
                self.jobs_open = !self.jobs_open;
                return cx.notify();
            }
            "view.save_view" => {
                self.prompt = Some(Prompt { kind: PromptKind::NewView, text: String::new() });
                return self.changed(cx);
            }
            "view.clear_view" => {
                self.ws.focused_mut().set_view(None);
                self.notice = Some("View cleared".into());
                return self.changed(cx);
            }
            "view.choose_columns" => {
                let (win, pos) = (self.win, gpui::point(px(self.win_x_hint()), px(60.)));
                self.open_column_menu(pos, win, cx);
                return;
            }
            "view.reset_columns" => {
                self.config.columns = tessera_core::columns::DEFAULT.iter().map(|c| c.key().to_string()).collect();
                self.config.column_widths.clear();
                self.save_config();
                self.notice = Some("Columns reset to Modified, Kind and Size".into());
                return cx.notify();
            }
            "app.config_open" => {
                match self.state_dir() {
                    Some(d) => {
                        if !d.join(tessera_core::config::FILE).exists() {
                            self.save_config();
                        }
                        self.system.open(&d.join(tessera_core::config::FILE));
                        self.notice = Some(format!("Opened {}; run Reload Config after editing", d.join(tessera_core::config::FILE).display()));
                    }
                    None => self.notice = Some("No config folder in this session".into()),
                }
                return cx.notify();
            }
            "app.config_reload" => return self.reload_config(cx),
            "app.opacity_next" => {
                const LEVELS: [f32; 4] = [0.6, 0.75, 0.91, 1.0];
                let next = LEVELS.iter().copied().find(|l| *l > self.config.window_opacity + 0.005).unwrap_or(LEVELS[0]);
                self.config.window_opacity = next;
                self.save_config();
                self.notice = Some(format!("Window opacity {:.0}% (saved)", next * 100.));
                return cx.notify();
            }
            "app.corners_next" => {
                const LEVELS: [f32; 5] = [0., 4., 8., 12., 16.];
                let next = LEVELS.iter().copied().find(|l| *l > self.config.corner_radius + 0.01).unwrap_or(LEVELS[0]);
                self.config.corner_radius = next;
                self.save_config();
                self.notice = Some(format!("Corner radius {next:.0} px (saved)"));
                return cx.notify();
            }
            "help.shortcuts" | "help.guide" => {
                self.help = Some(HelpState { guide: id == "help.guide", filter: String::new() });
                return cx.notify();
            }
            "view.toggle_hidden" => {
                self.config.show_hidden = !self.ws.show_hidden();
                self.ws.set_show_hidden_all(self.config.show_hidden);
                self.save_config();
                self.notice = Some(format!("Hidden files: {} (saved)", if self.config.show_hidden { "shown" } else { "hidden" }));
                return self.changed(cx);
            }
            _ => {}
        }
        if id == "app.archive_browse_next" {
            self.archive_list_only = !self.archive_list_only;
            self.config.archive_browsing = if self.archive_list_only { "listing" } else { "unpack" }.into();
            self.save_config();
            self.notice = Some(if self.archive_list_only {
                "Archives open as a listing; nothing is extracted".to_string()
            } else {
                "Archives open by unpacking a temporary copy".to_string()
            });
            return cx.notify();
        }
        if id == "view.terminal" {
            self.toggle_terminal();
            return cx.notify();
        }
        if id == "view.terminal_focus" {
            if self.term.is_some() {
                self.term_focus = !self.term_focus;
            }
            return cx.notify();
        }
        if id == "app.palette" {
            self.palette = Some(Palette::with_extra(self.custom_entries.clone()));
            return cx.notify();
        }
        if id.starts_with("custom.") {
            self.run_custom(id);
            return self.changed(cx);
        }
        if id == "app.keymap_next" {
            self.scheme = self.scheme.next();
            self.rebuild_keymap();
            self.config.keymap = self.scheme.label().into();
            self.save_config();
            self.notice = Some(format!("Keymap: {}", self.scheme.label()));
            return cx.notify();
        }
        if id == "app.theme_next" {
            self.theme_choice = self.theme_choice.next(&self.themes);
            self.config.theme = self.theme_choice.label();
            self.save_config();
            self.notice = Some(format!("Theme: {}", self.theme_choice.label()));
            return cx.notify();
        }
        if id == "shelf.show" {
            self.shelf_on = !self.shelf_on;
            return cx.notify();
        }
        if id == "view.preview" {
            self.preview_on = !self.preview_on;
            return cx.notify();
        }
        if id == "app.settings" {
            self.info = Some(vec![
                "Tessera settings  (Esc to close)".into(),
                format!(
                    "Workspace file: {}",
                    self.state_file.as_ref().map_or("none".into(), |f| f.display().to_string())
                ),
                format!(
                    "{} actions; cmd-shift-p lists them with their keys",
                    tessera_core::actions::REGISTRY.len()
                ),
                "Key rebinding works in the core keymap but is not saved or editable here yet".into(),
                format!(
                    "Hidden files: {}  (⌘⇧. toggles; saved in config.json, as is everything here; palette: Open Config File)",
                    if self.config.show_hidden { "shown" } else { "hidden" }
                ),
                format!("{} bookmarked folder(s); ⌘⇧B adds one; F1 opens help and the shortcut map", self.config.bookmarks.items().len()),
                format!(
                    "Icons: {}",
                    self.icon_font.as_deref().map_or("no Nerd Font installed, using plain symbols".to_string(), |f| format!("{f} (Nerd Fonts glyphs)"))
                ),
                format!(
                    "Archives open as: {}  (switch with the palette: \"Archive Browsing\")",
                    if self.archive_list_only { "a listing, nothing extracted" } else { "an unpacked temporary copy" }
                ),
            ]);
            return cx.notify();
        }
        if id == "workspace.save" || id == "workspace.restore" {
            if let Some(f) = self.state_file.clone() {
                if id == "workspace.save" {
                    let _ = self.ws.save_to(&f);
                } else if let Some(w) = Workspace::load_from(&f, &self.ws.focused().tab.path.clone()) {
                    self.ws = w;
                }
            }
            return self.changed(cx);
        }
        let outcome = self.ws.apply(id);
        // A new tab or pane starts with the saved hidden-files setting, not the built-in default.
        if ["tab.new", "tab.reopen", "pane.split", "layout."].iter().any(|p| id.starts_with(p)) {
            self.ws.set_show_hidden_all(self.config.show_hidden);
        }
        // Autosave after layout and navigation changes, not on every cursor move.
        if matches!(outcome, WsOutcome::Handled)
            && ["pane.", "layout.", "nav.", "tab."].iter().any(|p| id.starts_with(p))
        {
            if let Some(f) = self.state_file.clone() {
                let _ = self.ws.save_to(&f);
            }
        }
        if self.handle_outcome(outcome, cx) {
            self.filter_text = self.filter_text.take().filter(|_| matches!(id, "view.filter"));
            self.changed(cx);
        }
    }

    /// Carries out what a workspace action or drop asked for. False when it was not recognized.
    fn handle_outcome(&mut self, outcome: WsOutcome, cx: &mut Context<Self>) -> bool {
        match outcome {
            WsOutcome::Handled => {}
            WsOutcome::OpenFile(file) => {
                self.system.open(&file);
            }
            WsOutcome::StartFilter => self.filter_text = Some(String::new()),
            WsOutcome::Transfer { mv, sources, dest, via } => {
                // Local copies and moves that would land on an existing name stop and ask first,
                // showing both files side by side.
                if matches!(via, Via::Local) && self.collision.is_none() {
                    let conflicts: Vec<(PathBuf, PathBuf)> = sources
                        .iter()
                        .filter_map(|s| {
                            let dst = dest.join(s.file_name()?);
                            (dst.symlink_metadata().is_ok() && dst != *s).then(|| (s.clone(), dst))
                        })
                        .collect();
                    if !conflicts.is_empty() {
                        self.collision = Some(Collision { mv, sources, dest, conflicts, choices: vec![], apply_all: false });
                        return true;
                    }
                }
                let n = sources.len();
                // A move empties the folders the files came from, so refresh those too.
                let mut also: Vec<PathBuf> = if mv { sources.iter().filter_map(|p| p.parent().map(PathBuf::from)).collect() } else { vec![] };
                also.sort();
                also.dedup();
                let is_local = matches!(via, Via::Local);
                let verb = match (&via, mv) {
                    (Via::Local, true) => "Moving",
                    (Via::Local, false) => "Copying",
                    (Via::Upload(_), _) => "Uploading (verified)",
                    (Via::Download(_), _) => "Downloading (verified)",
                };
                let spec = match via {
                    Via::Local => {
                        JobSpec::new(if mv { JobKind::Move } else { JobKind::Copy }, sources, Some(dest.clone()))
                    }
                    // Remote copies are checksum-verified by default: each file is read back from the
                    // server and compared, so a corrupt transfer is never reported as done.
                    Via::Upload(t) => {
                        let mut s = JobSpec::remote(JobKind::Upload, t, sources, dest.clone());
                        s.verify = true;
                        s
                    }
                    Via::Download(t) => {
                        let mut s = JobSpec::remote(JobKind::Download, t, sources, dest.clone());
                        s.verify = true;
                        s
                    }
                };
                let handle = self.engine.submit(spec);
                self.transfers.push(Transfer {
                    label: format!("{verb} {n} item{}", if n == 1 { "" } else { "s" }),
                    dest,
                    also,
                    is_move: mv && is_local,
                    handle,
                    finished: false,
                });
            }
            WsOutcome::Trash(paths) => {
                let mut batch = vec![];
                let mut failed = 0;
                for p in &paths {
                    match tessera_ops::trash(p) {
                        Ok(t) => batch.push(t),
                        Err(_) => failed += 1,
                    }
                }
                for p in &paths {
                    if let Some(parent) = p.parent() {
                        self.ws.refresh_folder(parent);
                    }
                }
                self.notice = Some(format!(
                    "Moved {} to Trash{}",
                    batch.len(),
                    if failed > 0 { format!(", {failed} failed") } else { String::new() }
                ));
                if !batch.is_empty() {
                    self.trashed.push(Undo::Trash(batch));
                }
            }
            WsOutcome::Undo => {
                self.notice = Some(match self.trashed.pop() {
                    None => "Nothing to undo".into(),
                    Some(Undo::Move(pairs)) => {
                        let r = tessera_ops::undo_moves(&pairs);
                        for (orig, now) in pairs.iter() {
                            for p in [orig, now] {
                                if let Some(parent) = p.parent() {
                                    self.ws.refresh_folder(parent);
                                }
                            }
                        }
                        let n_left = r.left.len();
                        if !r.left.is_empty() {
                            self.trashed.push(Undo::Move(r.left)); // retry after freeing the name
                        }
                        format!(
                            "Moved back {}{}",
                            r.restored,
                            if n_left > 0 { format!(", {n_left} could not be moved back") } else { String::new() }
                        )
                    }
                    Some(Undo::Rename(done)) => match tessera_tools::rename::undo(&done) {
                        Ok(()) => {
                            for (_, to) in &done {
                                if let Some(parent) = to.parent() {
                                    self.ws.refresh_folder(parent);
                                }
                            }
                            format!("Undid rename of {}", done.len())
                        }
                        Err(e) => {
                            self.trashed.push(Undo::Rename(done));
                            format!("Could not undo rename: {e}")
                        }
                    },
                    Some(Undo::Trash(batch)) => {
                        let mut ok = 0;
                        let mut left = vec![];
                        for t in batch {
                            match tessera_ops::put_back(&t) {
                                Ok(()) => {
                                    ok += 1;
                                    if let Some(parent) = t.original.parent() {
                                        self.ws.refresh_folder(parent);
                                    }
                                }
                                Err(_) => left.push(t),
                            }
                        }
                        let n_left = left.len();
                        if !left.is_empty() {
                            self.trashed.push(Undo::Trash(left)); // retry later, e.g. after freeing the name
                        }
                        format!("Put back {ok}{}", if n_left > 0 { format!(", {n_left} could not be restored") } else { String::new() })
                    }
                });
            }
            WsOutcome::Rename(path) => {
                let text = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.prompt = Some(Prompt { kind: PromptKind::Rename(path), text });
            }
            WsOutcome::BatchRename(paths) => {
                self.prompt = Some(Prompt { kind: PromptKind::BatchRename(paths), text: String::new() });
            }
            WsOutcome::Hash(path) => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let _ = tx.send(tessera_tools::hashes::hash_file(&path, &tessera_tools::hashes::Algo::ALL));
                });
                self.notice = Some(format!("Hashing {name}…"));
                self.hashing = Some((name, rx));
            }
            WsOutcome::QuickLook(path) => {
                // Space again closes the preview that is open.
                let was_open = match self.quicklook.take() {
                    Some(mut child) => {
                        let running = matches!(child.try_wait(), Ok(None));
                        if running {
                            let _ = child.kill();
                            let _ = child.wait();
                        }
                        running
                    }
                    None => false,
                };
                if !was_open {
                    match self.system.quick_look(&path) {
                        Ok(child) => self.quicklook = Some(child),
                        Err(e) => self.notice = Some(format!("Quick Look failed: {e}")),
                    }
                }
            }
            WsOutcome::Info(lines) => self.info = Some(lines),
            WsOutcome::ConfirmSync { summary, actions, left, right } => {
                self.prompt = Some(Prompt { kind: PromptKind::ConfirmSync { summary, actions, left, right }, text: String::new() });
            }
            WsOutcome::PromptConnect => {
                self.prompt = Some(Prompt { kind: PromptKind::Connect, text: String::new() });
            }
            WsOutcome::PromptAddRemote => {
                self.prompt = Some(Prompt { kind: PromptKind::AddRemote, text: String::new() });
            }
            WsOutcome::PromptSelectPattern => {
                self.prompt = Some(Prompt { kind: PromptKind::SelectPattern, text: String::new() });
            }
            WsOutcome::ConfirmDelete(paths) => {
                self.prompt = Some(Prompt { kind: PromptKind::ConfirmDelete(paths), text: String::new() });
            }
            WsOutcome::PromptGoTo => {
                self.prompt = Some(Prompt { kind: PromptKind::GoTo, text: String::new() });
            }
            WsOutcome::PromptSearch(scope) => {
                self.prompt = Some(Prompt { kind: PromptKind::Search(scope), text: String::new() });
            }
            WsOutcome::PromptTag { targets, add } => {
                self.prompt = Some(Prompt { kind: PromptKind::Tag { targets, add }, text: String::new() });
            }
            WsOutcome::Compress { sources, out } => self.begin_compress(sources, out, None),
            WsOutcome::PromptArchivePassword { sources, out } => {
                self.prompt = Some(Prompt { kind: PromptKind::ArchivePassword { sources, out }, text: String::new() });
            }
            WsOutcome::Extract { archive, dest } => {
                if tessera_archive::is_encrypted(&archive).unwrap_or(false) {
                    self.prompt = Some(Prompt { kind: PromptKind::OpenPassword { archive, purpose: OpenPurpose::Extract(dest) }, text: String::new() });
                } else {
                    self.begin_extract(archive, dest, None);
                }
            }
            WsOutcome::BrowseArchive(archive) => {
                if self.archive_list_only {
                    self.show_archive_listing(&archive);
                } else if tessera_archive::is_encrypted(&archive).unwrap_or(false) {
                    self.prompt = Some(Prompt { kind: PromptKind::OpenPassword { archive, purpose: OpenPurpose::Browse }, text: String::new() });
                } else {
                    self.begin_browse(archive, None);
                }
            }
            WsOutcome::Reveal(path) => {
                self.system.reveal(&path);
            }
            WsOutcome::CopyPath(text) => {
                let n = text.lines().count();
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                self.notice = Some(format!("Copied {n} path{}", if n == 1 { "" } else { "s" }));
            }
            WsOutcome::Notice(msg) => self.notice = Some(msg),
            WsOutcome::Unhandled => return false,
        }
        true
    }

    /// Files dropped on a pane, from the other pane or from Finder.
    /// A tab chip dropped on another tab (`slot` is that tab's position) or on a pane body.
    fn tab_dropped(&mut self, d: DragTab, to_pane: PaneId, slot: Option<usize>, cx: &mut Context<Self>) {
        if d.pane == to_pane {
            if let Some(slot) = slot {
                self.ws.reorder_tab(to_pane, d.index, slot);
            }
        } else {
            match self.ws.move_tab_to_pane(d.pane, d.index, to_pane) {
                Ok(()) => {
                    // Dropped on a particular tab: land the moved tab in that slot.
                    if let Some(slot) = slot {
                        let last = self.ws.tab_strip(to_pane).map_or(0, |(n, _)| n.len().saturating_sub(1));
                        self.ws.reorder_tab(to_pane, last, slot.min(last));
                    }
                }
                Err(e) => self.notice = Some(e),
            }
        }
        if let Some(f) = self.state_file.clone() {
            let _ = self.ws.save_to(&f);
        }
        self.changed(cx);
    }

    fn dropped(&mut self, pane: PaneId, paths: Vec<PathBuf>, force_copy: bool, cx: &mut Context<Self>) {
        self.ws.layout.set_focus(pane);
        let outcome = self.ws.drop_files(pane, paths, force_copy);
        self.handle_outcome(outcome, cx);
        self.changed(cx);
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        if self.ws.take_history_dirty() {
            if let Some(f) = self.state_file.as_deref().and_then(|f| f.parent()).map(|d| d.join("jump.json")) {
                let _ = self.ws.history().save(&f);
            }
        }
        if self.ws.take_shelf_dirty() {
            if let Some(f) = self.state_file.as_deref().and_then(|f| f.parent()).map(|d| d.join("shelf.json")) {
                let _ = self.ws.shelf().save(&f);
            }
        }
        let f = self.ws.layout.focus();
        let pane = self.ws.focused();
        // In the icon view each list row is a grid row of tiles.
        let row = if pane.tab.view == ViewMode::Icons { pane.cursor / ICON_COLS } else { pane.cursor };
        self.scrolls.entry(f).or_default().scroll_to_item(row, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn pane_body(&self, id: PaneId, scroll: UniformListScrollHandle, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(model) = self.ws.pane(id) else { return div().into_any_element() };
        match model.tab.view {
            ViewMode::List => self.list_view(id, scroll, cx).into_any_element(),
            ViewMode::Icons => self.icon_view(id, scroll, cx).into_any_element(),
            ViewMode::Columns => {
                // The list, plus a column previewing the folder under the cursor.
                let preview: Vec<String> = match model.current().filter(|e| e.is_dir()) {
                    Some(e) => {
                        let mut kids = tessera_fs::list_dir(&e.path).unwrap_or_default();
                        kids.retain(|k| !k.hidden || model.tab.show_hidden);
                        tessera_fs::sort_entries(&mut kids, model.tab.sort.0, model.tab.sort.1);
                        kids.iter()
                            .take(200)
                            .map(|k| format!("{}{}", k.name.to_string_lossy(), if k.is_dir() { "/" } else { "" }))
                            .collect()
                    }
                    None => vec![],
                };
                div()
                    .flex_1()
                    .flex()
                    .child(div().w(relative(0.55)).h_full().flex().flex_col().child(self.list_view(id, scroll, cx)))
                    .child(
                        div()
                            .id(gpui::ElementId::Name(format!("preview-{id}").into()))
                            .w(relative(0.45))
                            .h_full()
                            .overflow_y_scroll()
                            .border_l_1()
                            .border_color(rgb(th().border))
                            .text_color(rgb(th().dim))
                            .children(preview.into_iter().map(|n| div().h(px(22.)).px_2().child(n))),
                    )
                    .into_any_element()
            }
        }
    }

    fn list_view(&self, id: PaneId, scroll: UniformListScrollHandle, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.ws.pane(id).map_or(0, |m| m.len());
        uniform_list(
            gpui::ElementId::Name(format!("rows-{id}").into()),
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let Some(m) = this.ws.pane(id) else { return vec![] };
                let is_focused = id == this.ws.layout.focus();
                let cols = this.visible_cols(id);
                range
                    .filter_map(|i| {
                        let e = m.row(i)?;
                        let cursor = is_focused && i == m.cursor;
                        let sel = m.selection.contains(i);
                        let name = e.name.to_string_lossy().into_owned();
                        let size = match (e.is_dir(), this.folder_sizes.get(&e.path)) {
                            (true, Some(s)) => human_size(*s),
                            (true, None) => String::new(),
                            (false, _) => human_size(e.size),
                        };
                        let date = tessera_fs::edit::format_modified(e.modified);
                        Some(make_draggable(
                            div()
                                .id(gpui::ElementId::Name(format!("row-{id}-{i}").into()))
                                // Click selects (⌘ toggles, Shift extends), double-click opens,
                                // right-click opens the context menu.
                                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| this.row_clicked(id, i, ev, cx)))
                                .on_mouse_down(
                                    gpui::MouseButton::Right,
                                    cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                                        cx.stop_propagation();
                                        this.row_context(id, Some(i), ev.position, window.bounds().size, cx)
                                    }),
                                )
                                .h(px(24.))
                                .w_full()
                                .px_2()
                                .flex()
                                .items_center()
                                .when(sel, |d| d.bg(rgb(th().selection)))
                                .when(i == m.cursor && !is_focused, |d| d.bg(rgb(th().border)))
                                .when(cursor, |d| d.bg(rgb(th().cursor)))
                                .child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .gap_2()
                                        .items_center()
                                        .overflow_hidden()
                                        .child(div().w(px(f32::from(m.depth(i)) * 16.)).flex_none())
                                        .child(if e.is_dir() && !m.is_remote() {
                                            // The disclosure arrow opens the folder in place.
                                            div()
                                                .id(gpui::ElementId::Name(format!("disc-{id}-{i}").into()))
                                                .w(px(14.))
                                                .flex_none()
                                                .text_color(rgb(th().dim))
                                                .child(if m.is_expanded(&e.path) { "▾" } else { "▸" })
                                                .on_mouse_down(
                                                    gpui::MouseButton::Left,
                                                    cx.listener(move |this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        this.toggle_expand_row(id, i, cx)
                                                    }),
                                                )
                                                .into_any_element()
                                        } else {
                                            div().w(px(14.)).flex_none().into_any_element()
                                        })
                                        .child(this.icon_el(e))
                                        .child(div().whitespace_nowrap().child(name))
                                        .children(tag_dots(m.is_remote(), &e.path)),
                                )
                                .children(cols.iter().map(|(c, w)| {
                                    use tessera_core::columns::Column;
                                    let text = match c {
                                        Column::Modified => date.clone(),
                                        Column::Kind => kind_label(e),
                                        Column::Size => size.clone(),
                                        other => tessera_core::columns::extra_cell(*other, e, m.is_remote()),
                                    };
                                    div()
                                        .w(px(*w))
                                        .flex_none()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_color(rgb(th().dim))
                                        .when(c.right_aligned(), |d| d.flex().justify_end())
                                        .child(text)
                                })),
                            this.ws.drag_payload(id, i),
                        ))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&scroll)
        .flex_1()
    }

    fn icon_view(&self, id: PaneId, scroll: UniformListScrollHandle, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.ws.pane(id).map_or(0, |m| m.len().div_ceil(ICON_COLS));
        uniform_list(
            gpui::ElementId::Name(format!("tiles-{id}").into()),
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _, _| {
                let Some(m) = this.ws.pane(id) else { return vec![] };
                let is_focused = id == this.ws.layout.focus();
                range
                    .map(|r| {
                        let tiles = (r * ICON_COLS..((r + 1) * ICON_COLS).min(m.len())).filter_map(|i| {
                            let e = m.row(i)?;
                            let cursor = is_focused && i == m.cursor;
                            let sel = m.selection.contains(i);
                            Some(make_draggable(
                                div()
                                    .id(gpui::ElementId::Name(format!("tile-{id}-{i}").into()))
                                    .w(relative(1.0 / ICON_COLS as f32))
                                    .h_full()
                                    .p_1()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .overflow_hidden()
                                    .when(sel, |d| d.bg(rgb(th().selection)))
                                    .when(cursor, |d| d.bg(rgb(th().cursor)))
                                    .when(e.is_dir(), |d| d.text_color(rgb(th().accent)))
                                    .child(div().text_size(px(30.)).child(if e.is_dir() { "📁" } else { "📄" }))
                                    .child(div().text_size(px(12.)).child(e.name.to_string_lossy().into_owned())),
                                this.ws.drag_payload(id, i),
                            ))
                        });
                        div().h(px(76.)).w_full().flex().children(tiles)
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&scroll)
        .flex_1()
    }

    /// Saved connections: profiles next to the workspace file, secrets in the Keychain.
    fn connections(&self) -> tessera_secrets::Connections {
        let file = self
            .state_file
            .as_ref()
            .and_then(|f| f.parent())
            .map(|d| d.join("connections.json"))
            .unwrap_or_else(|| PathBuf::from("connections.json"));
        tessera_secrets::Connections::new(file, tessera_secrets::Vault::new(KEYCHAIN_SERVICE))
    }

    /// Opens a saved connection in the focused pane. Listing happens now, so a slow server
    /// pauses the window until it answers or fails.
    fn connect_saved(&mut self, name: &str) -> Result<(), String> {
        let store = self.connections();
        let conn = store
            .list()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|c| c.name == name)
            .ok_or_else(|| format!("No saved connection named '{name}'"))?;
        let secret = if conn.protocol.needs_secret() { store.secret_for(name).map_err(|e| e.to_string())? } else { String::new() };
        let remote = tessera_remote::Remote::connect(&conn, &secret).map_err(|e| e.to_string())?.with_label(name);
        self.ws.attach_remote(std::sync::Arc::new(remote));
        Ok(())
    }

    /// Runs the action a prompt was asking about. Success keeps any notice the action set;
    /// failure shows its message.
    fn submit_prompt(&mut self, pr: Prompt) {
        let result: Result<(), String> = match pr.kind {
            PromptKind::Category(folder) => match self.config.categorize(&pr.text, &folder) {
                Ok(added) => {
                    self.notice = Some(if added {
                        format!("Added {} to {}", tessera_core::favorites::Favorites::label(&folder), pr.text.trim())
                    } else {
                        "Already in that category".into()
                    });
                    self.save_config();
                    Ok(())
                }
                Err(e) => Err(e.into()),
            },
            PromptKind::NewView => match pr.text.split_once(':') {
                None => Err("Type the view as  Name: rules  (for example  Recent PDFs: ext is pdf AND modified within 14d)".into()),
                Some((name, rules)) => {
                    let (name, rules) = (name.trim().to_string(), rules.trim().to_string());
                    if name.is_empty() {
                        Err("A view needs a name before the colon".into())
                    } else {
                        match tessera_core::views::Filter::parse(&rules) {
                            Err(e) => Err(e),
                            Ok(_) => {
                                self.config.views.retain(|v| v.name != name);
                                self.config.views.push(tessera_core::config::SavedView { name: name.clone(), rules });
                                self.save_config();
                                self.apply_view(&name);
                                Ok(())
                            }
                        }
                    }
                }
            },
            PromptKind::NewFile(dir) => {
                let name = pr.text.trim();
                if name.is_empty() || name == "." || name == ".." || name.contains('/') {
                    Err("A file name cannot be empty or contain /".into())
                } else {
                    let path = dir.join(name);
                    match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                        Ok(_) => {
                            self.ws.refresh_folder(&dir);
                            let n = std::ffi::OsString::from(name);
                            if self.ws.focused().tab.path == dir {
                                self.ws.focused_mut().reload_and_select(&n);
                            }
                            self.notice = Some(format!("Created {name}"));
                            Ok(())
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(format!("{name} already exists")),
                        Err(e) => Err(format!("Could not create {name}: {e}")),
                    }
                }
            }
            PromptKind::OpenWith(path) => {
                // Take the first installed app the typed text names, else use the text as typed.
                let typed = pr.text.trim().to_string();
                let app = matching_apps(&typed).into_iter().next().unwrap_or(typed);
                if app.is_empty() {
                    Err("No application named".into())
                } else {
                    self.notice = Some(format!("Opening with {app}"));
                    self.system.open_with(&app, &path)
                }
            }
            PromptKind::ConfirmSync { actions, left, right, .. } => {
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let _ = tx.send(tessera_tools::compare::execute(&Engine::new(), &actions));
                });
                self.syncing = Some((rx, vec![left, right]));
                self.notice = Some("Syncing…".into());
                Ok(())
            }
            PromptKind::BatchRename(paths) => batch_plan(&paths, &pr.text).and_then(|plans| {
                if !plans.iter().any(|p| p.changed()) {
                    return Err("Nothing would change".into());
                }
                if let Some(p) = plans.iter().find_map(|p| p.problem.clone()) {
                    return Err(p);
                }
                let done = tessera_tools::rename::apply(&plans).map_err(|e| e.to_string())?;
                for (_, to) in &done {
                    if let Some(parent) = to.parent() {
                        self.ws.refresh_folder(parent);
                    }
                }
                self.notice = Some(format!("Renamed {} item{}", done.len(), if done.len() == 1 { "" } else { "s" }));
                self.trashed.push(Undo::Rename(done));
                Ok(())
            }),
            PromptKind::Connect => {
                self.notice = None;
                let name = pr.text.trim().to_string();
                self.connect_saved(&name)
            }
            PromptKind::AddRemote => match tessera_secrets::parse_connection_spec(&pr.text) {
                Err(e) => Err(e),
                Ok(conn) if conn.protocol.needs_secret() => {
                    self.prompt = Some(Prompt { kind: PromptKind::AddRemoteSecret(conn), text: String::new() });
                    Ok(())
                }
                Ok(conn) => {
                    let name = conn.name.clone();
                    self.connections().save_profile(conn).map_err(|e| e.to_string()).map(|()| {
                        self.notice = Some(format!("Saved {name}. Use Connect Pane to Remote to open it"));
                    })
                }
            },
            PromptKind::AddRemoteSecret(conn) => {
                let name = conn.name.clone();
                self.connections().save(conn, &pr.text).map_err(|e| e.to_string()).map(|()| {
                    self.notice = Some(format!("Saved {name}; the secret is in the Keychain"));
                })
            }
            PromptKind::ArchivePassword { sources, out } => {
                if pr.text.is_empty() {
                    Err("No password typed; nothing was created".to_string())
                } else {
                    self.begin_compress(sources, out, Some(pr.text));
                    Ok(())
                }
            }
            PromptKind::OpenPassword { archive, purpose } => {
                let pw = Some(pr.text);
                match purpose {
                    OpenPurpose::Extract(dest) => self.begin_extract(archive, dest, pw),
                    OpenPurpose::Browse => self.begin_browse(archive, pw),
                }
                Ok(())
            }
            PromptKind::Tag { targets, add } => {
                let name = pr.text.trim().to_string();
                self.ws.apply_tag(&targets, &name, add).map(|n| {
                    self.notice = Some(if add {
                        format!("Tagged {n} item{} \"{name}\"", if n == 1 { "" } else { "s" })
                    } else {
                        format!("Removed \"{name}\" from {n} item{}", if n == 1 { "" } else { "s" })
                    });
                })
            }
            PromptKind::Search(scope) => {
                let text = pr.text.trim().to_string();
                if text.is_empty() {
                    Err("Type something to search for".into())
                } else {
                    self.start_search(text, scope);
                    Ok(())
                }
            }
            PromptKind::SelectPattern => self.ws.select_pattern(&pr.text).map(|n| {
                self.notice = Some(format!("Selected {n} more"));
            }),
            PromptKind::ConfirmCustom { title, inv } => {
                self.start_custom(title, inv);
                Ok(())
            }
            PromptKind::ConfirmDelete(paths) => {
                let n = paths.len();
                let dest = paths.first().and_then(|p| p.parent()).map(PathBuf::from).unwrap_or_default();
                let handle = self.engine.submit(JobSpec::new(JobKind::Delete, paths, None));
                self.transfers.push(Transfer {
                    label: format!("Deleting {n} item{}", if n == 1 { "" } else { "s" }),
                    dest,
                    also: vec![],
                    is_move: false,
                    handle,
                    finished: false,
                });
                self.notice = None;
                Ok(())
            }
            PromptKind::Rename(from) => {
                self.notice = None;
                self.ws.rename(&from, &pr.text)
            }
            PromptKind::GoTo => {
                self.notice = None;
                let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into());
                self.ws.go_to(&pr.text, &home)
            }
        };
        if let Err(e) = result {
            self.notice = Some(e);
        }
    }

    /// Loads the preview for the item under the cursor when it changed. Remote panes have nothing
    /// local to preview.
    fn refresh_preview(&mut self) {
        let pane = self.ws.focused();
        let want = if pane.is_remote() { None } else { pane.current().map(|e| e.path.clone()) };
        match (&want, self.preview.as_ref().map(|p| &p.path)) {
            (Some(w), Some(have)) if w == have => {}
            (Some(w), _) => self.preview = Some(tessera_core::preview::load(w)),
            (None, _) => self.preview = None,
        }
    }

    /// The terminal at the bottom: its text rows with the cursor cell inverted. Colors from the
    /// program are interpreted by the backend but not drawn yet.
    fn terminal_panel(&self) -> impl IntoElement {
        let t = self.term.as_ref().expect("only drawn while open");
        let (cx_, cy) = t.cursor();
        let title = if t.has_exited() {
            tessera_core::i18n::Strings::english().get("terminal.exited")
        } else if self.term_focus {
            tessera_core::i18n::Strings::english().get("terminal.typing")
        } else {
            tessera_core::i18n::Strings::english().get("terminal.following")
        };
        let rows: Vec<_> = t
            .rows()
            .into_iter()
            .enumerate()
            .map(|(r, text)| {
                let line = div().h(px(TERM_ROW_PX)).flex().flex_row().whitespace_nowrap().overflow_hidden();
                if r == cy && self.term_focus {
                    let chars: Vec<char> = text.chars().collect();
                    let before: String = chars.iter().take(cx_).collect();
                    let at = chars.get(cx_).copied().unwrap_or(' ');
                    let after: String = chars.iter().skip(cx_ + 1).collect();
                    line.child(before)
                        .child(div().bg(rgb(th().text)).text_color(rgb(th().bg)).child(at.to_string()))
                        .child(after)
                } else {
                    line.child(if text.is_empty() { " ".to_string() } else { text })
                }
            })
            .collect();
        div()
            .id("terminal")
            .w_full()
            .flex()
            .flex_col()
            .bg(rgb(th().bar_deep))
            .border_t_1()
            .border_color(rgb(if self.term_focus { th().accent } else { th().dim }))
            .child(div().px_2().text_color(rgb(th().dim)).child(title))
            .child(div().px_2().font_family("Menlo").flex().flex_col().children(rows))
    }

    fn preview_panel(&self) -> impl IntoElement {
        use tessera_core::preview::{tokenize, Class, Kind};
        let note = |s: String| div().px_2().py_2().text_color(rgb(th().dim)).child(s);
        let body = match &self.preview {
            None => div().id("preview-scroll").child(note("Nothing selected".into())),
            Some(p) => {
                let head = div()
                    .px_2()
                    .py_1()
                    .bg(rgb(th().bar_deep))
                    .flex()
                    .justify_between()
                    .child(p.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
                    .child(div().text_color(rgb(th().dim)).child(if matches!(p.kind, Kind::Folder { .. }) {
                        String::new()
                    } else {
                        human_size(p.size)
                    }));
                let content = match &p.kind {
                    Kind::Text { lines, truncated, lang } => {
                        let rows = lines.iter().map(|line| {
                            div().flex().h(px(18.)).whitespace_nowrap().children(tokenize(*lang, line).into_iter().map(
                                |(text, class)| {
                                    let color = match class {
                                        Class::Keyword => th().keyword,
                                        Class::String => th().ok,
                                        Class::Comment => th().faint,
                                        Class::Number => th().number,
                                        Class::Heading => th().accent,
                                        Class::Plain => th().text,
                                    };
                                    div().text_color(rgb(color)).child(text)
                                },
                            ))
                        });
                        div()
                            .px_2()
                            .py_1()
                            .text_size(px(12.))
                            .children(rows)
                            .when(*truncated, |d| d.child(note("… preview cut here".into())))
                            .when(lines.is_empty(), |d| d.child(note("Empty file".into())))
                    }
                    Kind::Image => div().p_2().child(gpui::img(p.path.clone()).max_w_full()),
                    Kind::Folder { items, more } => {
                        div().child(note(format!("Folder · {items}{} items", if *more { "+" } else { "" })))
                    }
                    Kind::Binary => div().child(note(format!("No preview for this binary file ({})", human_size(p.size)))),
                    Kind::Unreadable(e) => div().child(note(format!("Cannot preview: {e}"))),
                };
                div()
                    .id("preview-scroll")
                    .size_full()
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .child(head)
                    .child(content)
            }
        };
        div().w(relative(0.38)).h_full().border_l_1().border_color(rgb(th().border)).bg(rgb(th().bar)).overflow_hidden().child(body)
    }

    /// Starts a custom action on the selection (or the cursor item), asking first unless the
    /// user's own definition says not to. Local panes only: a remote path names no local file.
    fn run_custom(&mut self, id: &str) {
        let Some(action) = self.customs.iter().find(|a| a.action_id() == id).cloned() else {
            self.notice = Some(format!("Unknown custom action {id}"));
            return;
        };
        if self.ws.focused().is_remote() {
            self.notice = Some("Custom actions are not available in a remote pane".into());
            return;
        }
        if self.custom_run.is_some() {
            self.notice = Some("Another custom action is still running".into());
            return;
        }
        let folder = self.ws.focused().tab.path.clone();
        let inv = tessera_core::custom::expand(&action, &self.ws.focused().targets(), &folder);
        if action.confirm {
            self.prompt = Some(Prompt { kind: PromptKind::ConfirmCustom { title: action.title, inv }, text: String::new() });
        } else {
            self.start_custom(action.title, inv);
        }
    }

    /// Runs an expanded custom action on a worker thread.
    fn start_custom(&mut self, title: String, inv: tessera_core::custom::Invocation) {
        let folder = inv.cwd.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(tessera_core::custom::run(&inv));
        });
        self.notice = Some(format!("Running {title}…"));
        self.custom_run = Some(CustomRun { title, folder, rx });
    }

    /// Shows a finished custom action's result and refreshes the folder it ran in. True while running.
    /// Collects a finished size calculation: folder sizes go in the Size column, and the status
    /// line says the total. True while one is still running.
    fn poll_sizing(&mut self) -> bool {
        use std::sync::mpsc::TryRecvError;
        let Some(rx) = &self.sizing else { return false };
        let sizes = match rx.try_recv() {
            Ok(s) => s,
            Err(TryRecvError::Empty) => return true,
            Err(TryRecvError::Disconnected) => vec![],
        };
        self.sizing = None;
        let total: u64 = sizes.iter().map(|(_, s)| *s).sum();
        let n = sizes.len();
        for (p, s) in sizes {
            self.folder_sizes.insert(p, s);
        }
        self.notice = Some(format!("{n} item{}: {} in total", if n == 1 { "" } else { "s" }, human_size(total)));
        false
    }

    /// The sizes worked out so far, for tests.
    pub fn folder_size(&self, p: &std::path::Path) -> Option<u64> {
        self.folder_sizes.get(p).copied()
    }

    fn poll_custom(&mut self) -> bool {
        use std::sync::mpsc::TryRecvError;
        let Some(run) = &self.custom_run else { return false };
        let result = match run.rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return true,
            Err(TryRecvError::Disconnected) => Err(std::io::Error::other("the action's worker stopped unexpectedly")),
        };
        let run = self.custom_run.take().expect("checked");
        self.ws.refresh_folder(&run.folder);
        match result {
            Err(e) => self.notice = Some(format!("{} could not start: {e}", run.title)),
            Ok(r) => {
                let status = match (r.timed_out, r.code) {
                    (true, _) => "stopped at its time limit".to_string(),
                    (false, Some(0)) => "finished".to_string(),
                    (false, Some(c)) => format!("exited with code {c}"),
                    (false, None) => "was stopped".to_string(),
                };
                self.notice = Some(format!("{} {status}", run.title));
                let mut lines = vec![format!("{} {status}  (Esc to close)", run.title)];
                lines.extend(r.output.lines().take(40).map(str::to_string));
                if r.truncated || r.output.lines().count() > 40 {
                    lines.push("… output cut".into());
                }
                if r.output.trim().is_empty() {
                    lines.push("(no output)".into());
                }
                self.info = Some(lines);
            }
        }
        false
    }

    /// Whether a custom action is still running.
    pub fn is_running_custom(&self) -> bool {
        self.custom_run.is_some()
    }

    /// Where archives opened as folders are unpacked: beside the other app state.
    fn begin_compress(&mut self, sources: Vec<PathBuf>, out: PathBuf, password: Option<String>) {
        let name = out.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let parent = out.parent().map(PathBuf::from).unwrap_or_default();
        let locked = password.is_some();
        self.start_archive(
            format!("Compressing to {name}…"),
            format!("Created {name}{}", if locked { " (password protected)" } else { "" }),
            AfterArchive::Refresh(parent),
            move || {
                tessera_archive::create_with(tessera_archive::Format::Zip, &sources, &out, password.as_deref()).map_err(|e| {
                    let _ = std::fs::remove_file(&out); // never leave a half-written archive
                    e.to_string()
                })
            },
        );
    }

    fn begin_extract(&mut self, archive: PathBuf, dest: PathBuf, password: Option<String>) {
        let name = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let parent = dest.parent().map(PathBuf::from).unwrap_or_default();
        self.start_archive(
            format!("Extracting to {name}…"),
            format!("Extracted to {name}"),
            AfterArchive::Refresh(parent),
            move || {
                tessera_archive::extract_with(&archive, &dest, password.as_deref()).map(|_| ()).map_err(|e| {
                    let _ = std::fs::remove_dir_all(&dest); // the folder is new and ours; drop the partial result
                    e.to_string()
                })
            },
        );
    }

    /// Opens an archive as a folder by unpacking it to a cache first (the "unpack" browse mode).
    fn begin_browse(&mut self, archive: PathBuf, password: Option<String>) {
        let name = archive.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match tessera_core::archives::cache_dir_for(&archive, &self.cache_root()) {
            Err(e) => self.notice = Some(format!("Cannot open {name}: {e}")),
            Ok(cache) => {
                let target = cache.clone();
                self.start_archive(
                    format!("Opening {name}…"),
                    format!("Browsing a temporary copy of {name}; changes are not saved back"),
                    AfterArchive::Enter(cache),
                    move || {
                        // Reuse an earlier unpacking of the same, unchanged archive.
                        if std::fs::read_dir(&target).map(|mut d| d.next().is_some()).unwrap_or(false) {
                            return Ok(());
                        }
                        let _ = std::fs::remove_dir_all(&target); // clear a failed earlier attempt
                        tessera_archive::extract_with(&archive, &target, password.as_deref()).map(|_| ()).map_err(|e| {
                            let _ = std::fs::remove_dir_all(&target);
                            e.to_string()
                        })
                    },
                );
            }
        }
    }

    /// Shows what is inside an archive as a read-only panel, from its index alone: nothing is
    /// extracted and no password is needed (names and sizes of a protected zip are readable).
    fn show_archive_listing(&mut self, archive: &std::path::Path) {
        const SHOWN: usize = 200;
        let name = archive.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match tessera_archive::list_info(archive) {
            Err(e) => self.notice = Some(format!("Cannot read {name}: {e}")),
            Ok(entries) => {
                let locked = entries.iter().any(|e| e.encrypted);
                let files = entries.iter().filter(|e| !e.is_dir).count();
                let mut lines = vec![format!(
                    "{name}: {files} files{}  (listing only, nothing extracted; Esc to close)",
                    if locked { ", contents password protected" } else { "" }
                )];
                for e in entries.iter().take(SHOWN) {
                    let size = if e.is_dir { "      —".to_string() } else { format!("{:>7}", human_size(e.size)) };
                    lines.push(format!("{size}  {}{}", e.name, if e.encrypted { "  🔒" } else { "" }));
                }
                if entries.len() > SHOWN {
                    lines.push(format!("… and {} more", entries.len() - SHOWN));
                }
                self.info = Some(lines);
            }
        }
    }

    fn cache_root(&self) -> PathBuf {
        self.state_file
            .as_deref()
            .and_then(|f| f.parent())
            .map(|d| d.join("archive-cache"))
            .unwrap_or_else(|| std::env::temp_dir().join("tessera-archive-cache"))
    }

    /// Runs `work` on a background thread and applies `after` when it finishes. One at a time.
    fn start_archive(
        &mut self,
        label: String,
        done: String,
        after: AfterArchive,
        work: impl FnOnce() -> Result<(), String> + Send + 'static,
    ) {
        if self.archiving.is_some() {
            self.notice = Some("Still working on another archive; try again in a moment".into());
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(work());
        });
        self.notice = Some(label.clone());
        self.archiving = Some(ArchiveJob { label, done, rx, after });
    }

    /// Applies a finished archive job. True while one is still running.
    fn poll_archive(&mut self) -> bool {
        use std::sync::mpsc::TryRecvError;
        let Some(job) = &self.archiving else { return false };
        let result = match job.rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return true,
            Err(TryRecvError::Disconnected) => Err("the archive job stopped unexpectedly".into()),
        };
        let job = self.archiving.take().expect("checked");
        match result {
            Err(e) => self.notice = Some(format!("{} failed: {e}", job.label.trim_end_matches('…'))),
            Ok(()) => {
                self.notice = Some(job.done);
                match job.after {
                    AfterArchive::Refresh(dir) => self.ws.refresh_folder(&dir),
                    AfterArchive::Enter(dir) => {
                        let p = self.ws.focused_mut();
                        p.tab.go(dir);
                        p.reload();
                    }
                }
            }
        }
        false
    }

    /// Whether a compress, extract or open-as-folder is still running.
    pub fn is_archiving(&self) -> bool {
        self.archiving.is_some()
    }

    /// Searches `scope` and below on a background thread, so a big tree never freezes the window.
    fn start_search(&mut self, query: String, scope: PathBuf) {
        if let Some(old) = self.searching.take() {
            old.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();
        let q = tessera_fs::search::Query { text: query.clone(), scope: scope.clone(), include_hidden: false };
        let flag = cancel.clone();
        std::thread::spawn(move || {
            let _ = tx.send(tessera_fs::search::walk_search(&q, 200, std::time::Duration::from_secs(8), &flag));
        });
        self.results = None;
        self.notice = Some(format!("Searching for \"{query}\"… (Esc cancels)"));
        self.searching = Some(Searching { query, scope, rx, cancel });
    }

    /// Turns a finished search into the results list. True while one is still running.
    fn poll_search(&mut self) -> bool {
        use std::sync::mpsc::TryRecvError;
        let Some(s) = &self.searching else { return false };
        match s.rx.try_recv() {
            Ok(r) => {
                let s = self.searching.take().expect("checked");
                self.notice = None;
                if r.hits.is_empty() {
                    self.notice = Some(format!("No matches for \"{}\"{}", s.query, if r.timed_out { " (stopped at the time limit)" } else { "" }));
                } else {
                    self.results = Some(tessera_core::results::ResultList {
                        query: s.query,
                        scope: s.scope,
                        hits: r.hits.into_iter().map(|h| h.path).collect(),
                        selected: 0,
                        truncated: r.truncated,
                        timed_out: r.timed_out,
                    });
                }
                false
            }
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) => {
                self.searching = None;
                self.notice = Some("Search stopped unexpectedly".into());
                false
            }
        }
    }

    /// The focused pane's folder and the name under its cursor.
    pub fn focused_location(&self) -> (PathBuf, Option<String>) {
        let p = self.ws.focused();
        (p.tab.path.clone(), p.current().map(|e| e.name.to_string_lossy().into_owned()))
    }

    /// Whether a search is still running.
    pub fn is_searching(&self) -> bool {
        self.searching.is_some()
    }

    /// The listed hits of the last search, relative to where it started, if a list is showing.
    pub fn result_labels(&self) -> Option<Vec<String>> {
        self.results.as_ref().map(|r| (0..r.hits.len()).map(|i| r.label(i)).collect())
    }

    /// Collects a finished sync and refreshes both folders. True while one is running.
    fn poll_sync(&mut self) -> bool {
        use std::sync::mpsc::TryRecvError;
        let Some((rx, dirs)) = &self.syncing else { return false };
        match rx.try_recv() {
            Ok(failed) => {
                let dirs = dirs.clone();
                for d in dirs {
                    self.ws.refresh_folder(&d);
                }
                self.notice = Some(if failed == 0 { "Sync finished".into() } else { format!("Sync finished, {failed} actions failed") });
                self.syncing = None;
                false
            }
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) => {
                self.notice = Some("Sync stopped unexpectedly".into());
                self.syncing = None;
                false
            }
        }
    }

    /// Collects a finished hash job into the result panel. True while one is still running.
    fn poll_hash(&mut self) -> bool {
        use std::sync::mpsc::TryRecvError;
        let Some((name, rx)) = &self.hashing else { return false };
        match rx.try_recv() {
            Ok(Ok(hashes)) => {
                let mut lines = vec![format!("Hashes of {name}  (Esc to close)")];
                lines.extend(hashes.into_iter().map(|(a, h)| format!("{:<8} {h}", a.name())));
                self.info = Some(lines);
                self.notice = None;
                self.hashing = None;
                false
            }
            Ok(Err(e)) => {
                self.notice = Some(format!("Could not hash {name}: {e}"));
                self.hashing = None;
                false
            }
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) => {
                self.notice = Some(format!("Hashing {name} stopped unexpectedly"));
                self.hashing = None;
                false
            }
        }
    }

    /// Marks finished jobs and refreshes the folders they touched.
    fn poll_transfers(&mut self) -> bool {
        let mut active = false;
        let mut touched = vec![];
        let mut moved_steps = vec![];
        for t in &mut self.transfers {
            if t.finished {
                continue;
            }
            match t.handle.progress().state {
                JobState::Done | JobState::Cancelled => {
                    t.finished = true;
                    touched.push(t.dest.clone());
                    touched.extend(t.also.iter().cloned());
                    if t.is_move {
                        // The job is over, so its report is ready; keep what actually moved.
                        let pairs: Vec<(PathBuf, PathBuf)> = t
                            .handle
                            .wait()
                            .results
                            .into_iter()
                            .filter(|r| r.error.is_none())
                            .filter_map(|r| r.dest.map(|d| (r.path, d)))
                            .collect();
                        if !pairs.is_empty() {
                            moved_steps.push(pairs);
                        }
                    }
                }
                _ => active = true,
            }
        }
        for d in touched {
            self.ws.refresh_folder(&d);
        }
        for pairs in moved_steps {
            self.trashed.push(Undo::Move(pairs));
        }
        active
    }
}

impl Focusable for WorkspaceView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Installed application names (without `.app`) that contain the typed text, best matches first
/// (names that start with it come before names that merely contain it).
fn matching_apps(typed: &str) -> Vec<String> {
    let want = typed.trim().to_lowercase();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut dirs = vec![PathBuf::from("/Applications"), PathBuf::from("/System/Applications"), PathBuf::from("/Applications/Utilities")];
    if let Some(h) = home {
        dirs.push(h.join("Applications"));
    }
    let mut names: Vec<String> = dirs
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flat_map(|rd| rd.flatten())
        .filter_map(|e| e.file_name().to_string_lossy().strip_suffix(".app").map(String::from))
        .filter(|n| want.is_empty() || n.to_lowercase().contains(&want))
        .collect();
    names.sort_by_key(|n| (!n.to_lowercase().starts_with(&want), n.to_lowercase()));
    names.dedup();
    names
}

/// Shortens a path bar's crumbs to about `budget` characters by replacing the middle folders
/// with one "…" crumb that goes to the nearest folder it hides. The first crumb and the last two
/// always stay, so where you are is always readable.
fn fit_crumbs(mut crumbs: Vec<(String, PathBuf)>, budget: usize) -> Vec<(String, PathBuf)> {
    let width = |c: &[(String, PathBuf)]| c.iter().map(|(l, _)| l.chars().count() + 3).sum::<usize>();
    let mut dropped: Option<PathBuf> = None;
    while crumbs.len() > 3 && width(&crumbs) > budget {
        let (_, p) = crumbs.remove(1);
        dropped = Some(p);
    }
    if let Some(p) = dropped {
        crumbs.insert(1, ("…".into(), p));
    }
    crumbs
}

/// "Folder", "JSON File", or "Unknown" for a name with no extension.
fn kind_label(e: &tessera_fs::Entry) -> String {
    if e.is_dir() {
        return "Folder".into();
    }
    match std::path::Path::new(&e.name).extension().and_then(|x| x.to_str()) {
        Some(x) if !x.is_empty() => format!("{} File", x.to_uppercase()),
        _ => "Unknown".into(),
    }
}

/// A path shown as "This Mac › Users › name" the way Cosmil's path bar does; remote titles
/// (`label:path`) keep their label.
fn breadcrumb(title: &str) -> String {
    match title.strip_prefix('/') {
        Some(rest) if !rest.is_empty() => format!("This Mac › {}", rest.split('/').collect::<Vec<_>>().join(" › ")),
        Some(_) => "This Mac".into(),
        None => title.replace('/', " › "),
    }
}

fn human_size(n: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let (mut v, mut i) = (n as f64, 0);
    while v >= 1000.0 && i < U.len() - 1 {
        v /= 1000.0;
        i += 1;
    }
    if i == 0 { format!("{n} B") } else { format!("{v:.1} {}", U[i]) }
}

impl Render for WorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Resolve the theme first (System follows the OS appearance) and publish it for the
        // drawing closures built below.
        let dark = matches!(window.appearance(), gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark);
        self.theme = self.theme_choice.resolve(&self.themes, dark);
        CURRENT.with(|c| c.set(self.theme));

        let hashing = self.poll_hash();
        let syncing = self.poll_sync() || self.poll_search() || self.poll_archive() || self.poll_custom() || self.poll_sizing();
        // Remote listings arrive on background threads; keep frames coming until they land.
        let (_, listing) = self.ws.poll_listings();
        let active = self.poll_transfers() || hashing || syncing || listing;
        if active {
            window.request_animation_frame();
        }
        // The terminal's output arrives on its own thread; keep frames coming while it shows.
        self.follow_terminal();
        if self.term.is_some() {
            window.request_animation_frame();
        }
        let focus_id = self.ws.layout.focus();
        let rects = self.ws.layout.rects();
        // Pane widths in pixels: the window minus the 190 px sidebar (and the preview panel),
        // times each pane's share.
        self.win = window.bounds().size;
        let usable = f32::from(window.bounds().size.width) - 190. - if self.preview_on { 0.38 * f32::from(window.bounds().size.width) } else { 0. };
        self.pane_px = rects.iter().map(|(id, r)| (*id, usable * r.w)).collect();
        for (id, _) in &rects {
            self.scrolls.entry(*id).or_default();
        }

        if self.preview_on {
            self.refresh_preview();
        }
        let mut panes = div().relative().flex_1().h_full();
        for (id, r) in rects {
            let id_n = id;
            let model = self.ws.pane(id).expect("pane state exists");
            let focused = id == focus_id;
            let status = match (&model.error, focused.then_some(&self.filter_text).and_then(|f| f.as_ref())) {
                _ if model.loading() => tessera_core::i18n::Strings::english().get("status.loading"),
                (Some(e), _) => e.clone(),
                (None, Some(t)) => format!("filter: {t}_"),
                (None, None) => tessera_core::i18n::Strings::english().fmt("status.items", &[("n", &model.len().to_string()), ("sel", &model.selection.len().to_string())]),
            };
            let scroll = self.scrolls[&id].clone();
            panes = panes.child(
                div()
                    .id(gpui::ElementId::Name(format!("pane-{id}").into()))
                    // Files dragged from the other pane, or from Finder, are copied in here.
                    // Option held forces a copy; otherwise the drop moves within a volume, like Finder.
                    .on_drop(cx.listener(move |this, d: &DragFiles, window, cx| {
                        let copy = window.modifiers().alt;
                        this.dropped(id_n, d.0.iter().map(|(p, _)| p.clone()).collect(), copy, cx)
                    }))
                    .on_drop(cx.listener(move |this, d: &DragTab, _, cx| this.tab_dropped(*d, id_n, None, cx)))
                    .on_drop(cx.listener(move |this, e: &ExternalPaths, window, cx| {
                        let copy = window.modifiers().alt;
                        this.dropped(id_n, e.paths().to_vec(), copy, cx)
                    }))
                    // Clicking anywhere in a pane makes it the active one; right-clicking empty
                    // space opens the folder's menu (rows stop their own right-clicks first).
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        if this.ws.layout.focus() != id_n {
                            this.ws.layout.set_focus(id_n);
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                        this.row_context(id_n, None, ev.position, window.bounds().size, cx)
                    }))
                    .absolute()
                    .left(relative(r.x))
                    .top(relative(r.y))
                    .w(relative(r.w))
                    .h(relative(r.h))
                    .p(px(1.))
                    .child(
                        div()
                            .size_full()
                            .flex()
                            .flex_col()
                            .rounded(px(self.config.corner_radius))
                            .overflow_hidden()
                            .border_1()
                            .border_color(if focused { rgb(th().accent) } else { rgb(th().border) })
                            .when_some(self.ws.tab_strip(id).filter(|(n, _)| n.len() > 1), |d, (names, active)| {
                                d.child(div().flex().bg(rgb(th().bar_deep)).children(names.into_iter().enumerate().map(
                                    |(i, n)| {
                                        let ghost = n.clone();
                                        div()
                                            .id(gpui::ElementId::Name(format!("tab-{id_n}-{i}").into()))
                                            .px_2()
                                            .py_1()
                                            .when(i == active, |t| t.bg(rgb(th().border)).text_color(rgb(th().text)))
                                            .when(i != active, |t| t.text_color(rgb(th().subtle)))
                                            .child(n)
                                            // Click selects; drag moves it to another tab's slot or another pane.
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.ws.select_tab(id_n, i);
                                                this.changed(cx);
                                            }))
                                            .on_drag(DragTab { pane: id_n, index: i }, move |_, _, _, cx| {
                                                let label = ghost.clone();
                                                cx.new(|_| DragGhost(label))
                                            })
                                            .on_drop(cx.listener(move |this, d: &DragTab, _, cx| {
                                                this.tab_dropped(*d, id_n, Some(i), cx)
                                            }))
                                    },
                                )))
                            })
                            .child(self.path_bar(id_n, cx))
                            .when(matches!(model.tab.view, ViewMode::List | ViewMode::Columns), |d| {
                                d.child(self.column_header(id_n, cx))
                            })
                            .child(self.pane_body(id_n, scroll, cx))
                            .child(div().px_2().py_1().bg(rgb(th().bar)).text_color(rgb(th().dim)).child(status)),
                    ),
            );
        }

        let prompt_line = self.prompt.as_ref().map(|p| match &p.kind {
            PromptKind::Rename(_) => format!("Rename: {}_", p.text),
            PromptKind::Category(f) => {
                let names: Vec<_> = self.config.categories.iter().map(|c| c.name.clone()).collect();
                format!(
                    "Add {} to category: {}_   {}",
                    tessera_core::favorites::Favorites::label(f),
                    p.text,
                    if names.is_empty() { "type a new name".into() } else { format!("existing: {}", names.join(" · ")) }
                )
            }
            PromptKind::NewFile(dir) => format!("New file in {}: {}_   (any extension)", tessera_core::favorites::Favorites::label(dir), p.text),
            PromptKind::NewView => match p.text.split_once(':') {
                Some((_, rules)) if !rules.trim().is_empty() => match tessera_core::views::Filter::parse(rules) {
                    Ok(_) => format!("New view: {}_   Enter saves and applies it", p.text),
                    Err(e) => format!("New view: {}_   [{e}]", p.text),
                },
                _ => format!(
                    "New view (Name: rules): {}_   e.g. Recent PDFs: ext is pdf AND modified within 14d   fields: name kind ext size modified tag",
                    p.text
                ),
            },
            PromptKind::OpenWith(path) => {
                let apps = matching_apps(&p.text);
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let shown: Vec<_> = apps.iter().take(6).cloned().collect();
                format!("Open {name} with: {}_   {}", p.text, if shown.is_empty() { "type an app name".into() } else { shown.join(" · ") })
            }
            PromptKind::GoTo => {
                let home = std::env::var("HOME").unwrap_or_default();
                let tidy = |p: &std::path::Path| {
                    let s = p.display().to_string();
                    if !home.is_empty() && s.starts_with(&home) { s.replacen(&home, "~", 1) } else { s }
                };
                let sugg: Vec<String> = self.ws.suggest_folders(&p.text, 3).iter().map(|d| tidy(d)).collect();
                if sugg.is_empty() {
                    format!("Go to folder: {}_", p.text)
                } else {
                    format!("Go to folder: {}_   Enter goes to a real path, else to {}   also: {}", p.text, sugg[0], sugg[1..].join(", "))
                }
            }
            PromptKind::Search(scope) => format!("Search {} and below: {}_", scope.display(), p.text),
            PromptKind::Tag { targets, add } => format!(
                "{} tag {} {} item{}: {}_   (Red, Orange, Yellow, Green, Blue, Purple, Gray are Finder's colors; filter with tag:name)",
                if *add { "Add" } else { "Remove" },
                if *add { "to" } else { "from" },
                targets.len(),
                if targets.len() == 1 { "" } else { "s" },
                p.text
            ),
            PromptKind::ConfirmSync { summary, .. } => summary.clone(),
            PromptKind::Connect => {
                let saved = self.connections().list().map(|c| c.into_iter().map(|c| c.name).collect::<Vec<_>>().join(", "));
                format!("Connect to: {}_   saved: {}", p.text, saved.unwrap_or_default())
            }
            PromptKind::AddRemote => format!(
                "Add: {}_   name sftp|s3|webdav user@host key=value (root, key, bucket, region, endpoint)",
                p.text
            ),
            PromptKind::AddRemoteSecret(c) => {
                format!("Secret for {} (stored in the Keychain only): {}_", c.name, "•".repeat(p.text.chars().count()))
            }
            PromptKind::ArchivePassword { out, .. } => format!(
                "Password for {} (zip, AES-256; typed hidden, not saved anywhere): {}_",
                out.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                "•".repeat(p.text.chars().count())
            ),
            PromptKind::OpenPassword { archive, .. } => format!(
                "Password for {}: {}_",
                archive.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                "•".repeat(p.text.chars().count())
            ),
            PromptKind::SelectPattern => format!("Select by pattern: {}_   (* and ? wildcards, e.g. *.jpg)", p.text),
            PromptKind::ConfirmCustom { title, inv } => {
                format!("Run \"{title}\":  {}   Enter to run, Esc to cancel", inv.describe())
            }
            PromptKind::ConfirmDelete(paths) => format!(
                "Permanently delete {} item{}? This cannot be undone. Enter to delete, Esc to cancel",
                paths.len(),
                if paths.len() == 1 { "" } else { "s" }
            ),
            PromptKind::BatchRename(paths) => {
                let name = |p: &std::path::Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                match batch_plan(paths, &p.text) {
                    Err(_) if p.text.is_empty() => {
                        format!("Rename {} items: _   (e.g. s/IMG/Photo/; lower; num:1:1:3)", paths.len())
                    }
                    Err(e) => format!("Rename {} items: {}_   [{e}]", paths.len(), p.text),
                    Ok(plans) => {
                        let bad = plans.iter().filter(|x| x.problem.is_some()).count();
                        let sample = plans
                            .iter()
                            .find(|x| x.changed())
                            .map(|x| format!("{} → {}", name(&x.from), name(&x.to)))
                            .unwrap_or_else(|| "no change".into());
                        let issues = if bad > 0 { format!(" · {bad} problems") } else { String::new() };
                        format!("Rename {} items: {}_ · {sample}{issues}", plans.len(), p.text)
                    }
                }
            }
        });
        // An unfinished Vim sequence shows as its first key so the user can see it is waiting.
        let prompt_line = prompt_line.or_else(|| self.modal.pending().map(|p| format!("{p}…")));
        let queue = prompt_line.or_else(|| self.transfers
            .iter()
            .rev()
            .find(|t| !t.finished)
            .map(|t| {
                let p = t.handle.progress();
                format!("{} · {} done, {} failed · {}", t.label, p.items_done, p.items_failed, human_size(p.bytes_done))
            })
            .or_else(|| self.notice.clone())
            .or_else(|| {
                self.transfers.last().map(|t| {
                    let p = t.handle.progress();
                    format!("{} finished · {} done, {} failed", t.label, p.items_done, p.items_failed)
                })
            }));

        div()
            .id("workspace")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            // Dragging a column border: the pointer anywhere in the window drives it, and
            // letting go (or moving with the button up) ends it and saves the width.
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _, cx| {
                let Some(d) = this.col_drag else { return };
                if ev.pressed_button == Some(gpui::MouseButton::Left) {
                    let w = (d.start_w - (f32::from(ev.position.x) - d.start_x)).clamp(40., 700.);
                    this.config.column_widths.insert(d.col.key().to_string(), w);
                    cx.notify();
                } else {
                    this.col_drag = None;
                    this.save_config();
                    cx.notify();
                }
            }))
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.col_drag.take().is_some() {
                        this.save_config();
                        cx.notify();
                    }
                }),
            )
            .size_full()
            .flex()
            .flex_col()
            .bg(gpui::rgba((th().bg << 8) | (self.config.window_opacity * 255.0) as u32))
            .text_color(rgb(th().text))
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .flex()
                    .child(self.sidebar(cx))
                    .child(panes)
                    .when(self.preview_on, |d| d.child(self.preview_panel())),
            )
            .when(self.term.is_some(), |d| d.child(self.terminal_panel()))
            .children(self.help_view())
            .children(self.jobs_view(cx))
            .children(self.menu_view(cx))
            .children(self.collision_view(cx))
            .when_some(self.info.as_ref(), |d, lines| {
                d.child(
                    div()
                        .absolute()
                        .top(px(60.))
                        .left(relative(0.05))
                        .w(relative(0.9))
                        .bg(rgb(th().bar))
                        .border_1()
                        .border_color(rgb(th().ok))
                        .p_2()
                        .flex()
                        .flex_col()
                        .children(lines.iter().cloned().map(|l| div().child(l))),
                )
            })
            .when_some(self.results.as_ref(), |d, r| {
                let first = r.selected.saturating_sub(7); // keep the selection in view
                let rows: Vec<_> = (first..r.hits.len().min(first + 14))
                    .map(|i| {
                        div()
                            .px_2()
                            .h(px(22.))
                            .whitespace_nowrap()
                            .when(i == r.selected, |row| row.bg(rgb(th().cursor)))
                            .child(r.label(i))
                    })
                    .collect();
                d.child(
                    div()
                        .absolute()
                        .top(px(60.))
                        .left(relative(0.1))
                        .w(relative(0.8))
                        .bg(rgb(th().bar))
                        .border_1()
                        .border_color(rgb(th().accent))
                        .flex()
                        .flex_col()
                        .child(div().px_2().py_1().text_color(rgb(th().dim)).child(format!("{}  ·  ↑↓ Enter Esc", r.summary())))
                        .children(rows),
                )
            })
            .when_some(self.palette.as_ref(), |d, p| {
                let rows: Vec<_> = p
                    .results()
                    .into_iter()
                    .take(12)
                    .enumerate()
                    .map(|(i, a)| {
                        div()
                            .px_2()
                            .h(px(24.))
                            .when(i == p.selected(), |r| r.bg(rgb(th().cursor)))
                            .child(Palette::label(a, &self.keymap))
                    })
                    .collect();
                d.child(
                    div()
                        .absolute()
                        .top(px(60.))
                        .left(relative(0.2))
                        .w(relative(0.6))
                        .bg(rgb(th().bar))
                        .border_1()
                        .border_color(rgb(th().accent))
                        .flex()
                        .flex_col()
                        .child(div().px_2().py_1().child(format!("> {}_", p.query())))
                        .children(rows),
                )
            })
            .when_some(queue, |d, q| d.child(div().px_2().py_1().bg(rgb(th().bar_deep)).text_color(rgb(th().ok)).child(q)))
            .child(self.footer(cx))
    }
}

impl WorkspaceView {
    /// The bottom strip: a reminder of the help key, the pane-count switcher (1 to 4 panes side
    /// by side) and the Jobs button.
    fn footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let panes = self.ws.layout.rects().len();
        let running = self.transfers.iter().filter(|t| !t.finished).count();
        let count_button = |cx: &mut Context<Self>, n: usize, id: &'static str| {
            div()
                .id(gpui::ElementId::Name(format!("panes-{n}").into()))
                .w(px(24.))
                .h(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.))
                .when(panes == n, |d| d.bg(rgb(th().selection)).text_color(rgb(th().text)))
                .hover(|s| s.bg(rgb(th().border)))
                .child(n.to_string())
                .on_click(cx.listener(move |this, _, _, cx| this.run_action(id, cx)))
        };
        div()
            .h(px(26.))
            .px_2()
            .flex()
            .items_center()
            .justify_between()
            .border_t_1()
            .border_color(rgb(th().border))
            .text_size(px(11.))
            .text_color(rgb(th().dim))
            .child("F1 Help  ·  ⌘⇧P Commands  ·  right-click for menus")
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().pr_1().child("Panes"))
                    .child(count_button(cx, 1, "layout.single"))
                    .child(count_button(cx, 2, "layout.two_columns"))
                    .child(count_button(cx, 3, "layout.three_columns"))
                    .child(count_button(cx, 4, "layout.four_columns"))
                    .child(
                        div()
                            .id("jobs-button")
                            .ml_2()
                            .px_2()
                            .h(px(20.))
                            .flex()
                            .items_center()
                            .rounded(px(5.))
                            .when(self.jobs_open, |d| d.bg(rgb(th().selection)).text_color(rgb(th().text)))
                            .hover(|s| s.bg(rgb(th().border)))
                            .child(if running > 0 { format!("Jobs ({running})") } else { "Jobs".to_string() })
                            .on_click(cx.listener(|this, _, _, cx| this.run_action("app.jobs", cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{breadcrumb, fit_crumbs, human_size};
    use std::path::PathBuf;

    #[test]
    fn a_long_path_keeps_its_ends_and_hides_the_middle() {
        let mk = |names: &[&str]| -> Vec<(String, PathBuf)> {
            let mut acc = PathBuf::from("/");
            names
                .iter()
                .map(|n| {
                    acc.push(n);
                    (n.to_string(), acc.clone())
                })
                .collect()
        };
        let short = mk(&["This Mac", "Users", "me"]);
        assert_eq!(fit_crumbs(short.clone(), 40), short, "a short path is untouched");
        let long = mk(&["This Mac", "private", "tmp", "claude-501", "some-long-folder-name", "another-long-name", "scratchpad", "ta"]);
        let fit = fit_crumbs(long.clone(), 40);
        let labels: Vec<&str> = fit.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(labels.first(), Some(&"This Mac"));
        assert!(labels.contains(&"…") && labels.ends_with(&["scratchpad", "ta"]), "{labels:?}");
        let hidden = fit.iter().find(|(l, _)| l == "…").unwrap().1.clone();
        assert!(long.iter().any(|(_, p)| *p == hidden), "the … crumb goes to a real hidden folder");
        assert!(fit_crumbs(long, 1).len() >= 3, "never fewer than the first and last two");
    }

    #[test]
    fn the_path_bar_reads_like_cosmils() {
        assert_eq!(breadcrumb("/Users/alice"), "This Mac › Users › alice");
        assert_eq!(breadcrumb("/"), "This Mac");
        assert_eq!(breadcrumb("nas:/media/film"), "nas: › media › film");
    }

    #[test]
    fn sizes_read_naturally() {
        assert_eq!(human_size(999), "999 B");
        assert_eq!(human_size(1_500), "1.5 KB");
        assert_eq!(human_size(2_000_000_000), "2.0 GB");
    }
}
