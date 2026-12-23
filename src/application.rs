use crate::image_cache;
use crate::image_cache::ImageCache;
use crate::jpeg_loader;
use crate::marks::Marks;
use crate::plugins;
use crate::plugins::Plugin;
use crate::raw;
use crate::recovery;
use crate::recovery::Recovery;
use crate::sort;
use crate::sort::Details;
use crate::sort::SortBy;
use crate::tiles::Tiles;
use crate::usage;
use crate::usage::Feature;
use crate::usage::Usage;
use egui::Key;
use log::error;
use std::collections::HashMap;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::io;
use std::ops::RangeInclusive;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::SystemTime;

/// Names the window and the directory of the saved state.
pub const APP_ID: &str = "iv";
const SHOW_DOTTED_KEY: &str = "show_dotted";
const EXTENSIONS_KEY: &str = "extensions";
const ORIGINAL_SIZE_KEY: &str = "original_size";
const DIRECTORY_ROWS_KEY: &str = "directory_rows";
const SELECTED_KEY: &str = "selected";
const HISTORY_KEY: &str = "history";
const LAST_DIR_KEY: &str = "last_dir";
const HISTORY_LIMIT: usize = 100;
const MARKED_KEY: &str = "marked";
const MARK_UNDO_KEY: &str = "mark_undo";
const FILTER_KEY: &str = "filter";
const SHOW_OVERLAY_KEY: &str = "show_overlay";
const ROTATIONS_KEY: &str = "rotations";
/// Touchpads report points instead of lines; this many make one line.
const POINTS_PER_LINE: f32 = 50.0;
const CACHE_LIMIT_KEY: &str = "cache_limit_mb";
const DEFAULT_CACHE_LIMIT_MB: usize = 2048;
/// The highest cache limit, if the amount of installed memory is unknown.
const FALLBACK_MAX_CACHE_LIMIT_MB: usize = 16384;
const MEGABYTE: usize = 1024 * 1024;
const SORT_BY_KEY: &str = "sort_by";
const SORT_ASCENDING_KEY: &str = "sort_ascending";
const SKIP_EMPTY_KEY: &str = "skip_empty";
const NEXT_AFTER_MARK_KEY: &str = "next_after_mark";
/// Distances the arrow keys scroll the image by in fullscreen, in screen pixels.
const SCROLL_STEP_KEY: &str = "scroll_step";
const SHIFT_SCROLL_STEP_KEY: &str = "shift_scroll_step";
const CTRL_SCROLL_STEP_KEY: &str = "ctrl_scroll_step";
const CTRL_SHIFT_SCROLL_STEP_KEY: &str = "ctrl_shift_scroll_step";
const DEFAULT_SCROLL_STEP: u32 = 50;
const DEFAULT_SHIFT_SCROLL_STEP: u32 = 200;
const DEFAULT_CTRL_SCROLL_STEP: u32 = 250;
const DEFAULT_CTRL_SHIFT_SCROLL_STEP: u32 = 1;
const SCROLL_STEP_RANGE: RangeInclusive<u32> = 1..=10000;
/// Stops skipping in case symbolic links form a cycle.
const MAX_SKIPPED: usize = 64;
const DEFAULT_DIRECTORY_ROWS: usize = 10;
const DIRECTORY_ROWS_RANGE: RangeInclusive<usize> = 1..=50;
const DEFAULT_EXTENSIONS: &str = "jpg, jpeg, png, gif, webp, jxl, cr3, nef";

/// Keys listed in the help window; keep in sync with the handling of input.
const KEY_BINDINGS: [(&str, &str); 28] = [
    ("F1", "Show or close this help"),
    ("PgDown / Space", "Next image"),
    ("PgUp / Backspace", "Previous image"),
    ("Home", "First image"),
    ("End", "Last image"),
    ("Mouse wheel", "Next/previous image"),
    ("Double click", "Original size around the clicked point"),
    ("C", "Open or close the configuration"),
    ("L", "Show or hide the side panel"),
    ("H", "Switch the side panel between files and history"),
    ("X", "Fit to window"),
    ("Z", "Original size"),
    ("]", "Rotate the image left"),
    ("[", "Rotate the image right"),
    ("F", "Enter or leave fullscreen"),
    ("Arrows in fullscreen", "Scroll the image"),
    ("Shift + arrows in fullscreen", "Scroll by a large step"),
    ("Ctrl + arrows in fullscreen", "Scroll by a larger step"),
    ("Ctrl + Shift + arrows in fullscreen", "Scroll precisely"),
    ("I", "Show or hide the position and name of the image"),
    ("S", "Sort by the next criterion"),
    ("Shift + S", "Switch between ascending and descending order"),
    ("Delete", "Move the image to the trash, after confirmation"),
    ("M", "Mark or unmark the image"),
    ("Shift + M", "Show all, marked or unmarked files"),
    ("U / Ctrl + Z", "Undo a change of marks in this directory"),
    ("Enter", "Go to the typed directory"),
    (
        "Esc",
        "Close help, configuration, history or path edit box, leave fullscreen",
    ),
];

/// Which files to list, depending on their marks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Filter {
    #[default]
    All,
    Marked,
    Unmarked,
}

impl Filter {
    const ALL: [Filter; 3] = [Self::All, Self::Marked, Self::Unmarked];

    fn label(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Marked => "marked",
            Self::Unmarked => "unmarked",
        }
    }

    fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|filter| filter.label() == label)
    }

    /// The following one, the last is followed by the first.
    fn next(self) -> Self {
        match self {
            Self::All => Self::Marked,
            Self::Marked => Self::Unmarked,
            Self::Unmarked => Self::All,
        }
    }

    fn accepts(self, marked: bool) -> bool {
        match self {
            Self::All => true,
            Self::Marked => marked,
            Self::Unmarked => !marked,
        }
    }
}

/// Which file to select, relative to the listed ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Move {
    Next,
    Previous,
    First,
    Last,
}

/// Arrow keys and the directions they scroll in.
const SCROLL_KEYS: [(Key, egui::Vec2); 4] = [
    (Key::ArrowLeft, egui::vec2(-1.0, 0.0)),
    (Key::ArrowRight, egui::vec2(1.0, 0.0)),
    (Key::ArrowUp, egui::vec2(0.0, -1.0)),
    (Key::ArrowDown, egui::vec2(0.0, 1.0)),
];

const MOVE_KEYS: [(Key, Move); 6] = [
    (Key::PageDown, Move::Next),
    (Key::Space, Move::Next),
    (Key::PageUp, Move::Previous),
    (Key::Backspace, Move::Previous),
    (Key::Home, Move::First),
    (Key::End, Move::Last),
];

/// Parts of the window which refresh their contents when the cursor enters them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Area {
    Directories,
    /// The file list and the image.
    Files,
}

/// Modification time and size of a file, to detect its changes.
type Stamp = Option<(SystemTime, u64)>;

/// State of the widget which asks for the name of a directory to create.
struct NewDirectory {
    id: egui::Id,
    /// Where the widget is shown.
    position: egui::Pos2,
    /// The directory to create the new one in.
    parent: PathBuf,
    name: String,
    /// Why the directory couldn't be created.
    failure: Option<String>,
    focus: bool,
}

pub struct Application {
    path: Option<PathBuf>,
    current_dir: PathBuf,
    directories: Vec<PathBuf>,
    files: Vec<PathBuf>,
    show_files: bool,
    /// Whether to show the side panel again after leaving fullscreen.
    files_before_fullscreen: bool,
    show_config: bool,
    /// The side panel shows the history instead of directories and files.
    show_history: bool,
    show_dotted: bool,
    /// Extensions as typed by the user, see `parse_extensions`.
    extensions: String,
    /// Show images pixel for pixel instead of scaling them down to the view.
    original_size: bool,
    /// Height of the directory list, in rows.
    directory_rows: usize,
    /// Name of the last selected file of each visited directory.
    selected: HashMap<PathBuf, OsString>,
    /// Bring the selected file into view when the file list is drawn next.
    scroll_to_selected: bool,
    /// Visited directories, the most recent first.
    history: Vec<PathBuf>,
    marks: Marks,
    filter: Filter,
    /// The area under the cursor.
    hovered: Option<Area>,
    /// State of files at the time they were displayed.
    stamps: HashMap<PathBuf, Stamp>,
    /// The image whose stamp has been checked already.
    checked: Option<PathBuf>,
    /// Text of the current directory's edit box, when it's open.
    path_input: Option<String>,
    /// Give the edit box focus when it's drawn for the first time.
    focus_path_input: bool,
    show_help: bool,
    /// Clockwise quarter turns of the images rotated by the user, on top of the
    /// orientation stored in the file.
    rotations: HashMap<PathBuf, u8>,
    /// Show the position and name of the image in its corner.
    show_overlay: bool,
    /// Files to move to the trash once the user confirms.
    trash_request: Option<Vec<PathBuf>>,
    /// The floating widget for creating a directory, when it's open.
    new_directory: Option<NewDirectory>,
    /// Wheel movement which hasn't added up to a whole line yet.
    wheel: f32,
    /// Scroll position of full size images, shared by all of them.
    scroll_offset: egui::Vec2,
    /// The image being zoomed into and the point of it to center, as fractions
    /// of its size; kept until its full size is known.
    zoom_target: Option<(PathBuf, egui::Vec2)>,
    /// How far the image shown last in original size can be scrolled.
    scroll_max: egui::Vec2,
    scroll_step: u32,
    shift_scroll_step: u32,
    ctrl_scroll_step: u32,
    ctrl_shift_scroll_step: u32,
    cache: ImageCache,
    /// Memory allowed for images, in megabytes.
    cache_limit_mb: usize,
    /// Installed memory in megabytes, if known.
    total_memory_mb: Option<usize>,
    /// Sizes and dates of the listed files.
    details: HashMap<PathBuf, Details>,
    sort_by: SortBy,
    sort_ascending: bool,
    /// Pass through directories which only lead to another one.
    skip_empty: bool,
    /// Select the next file after marking or unmarking one.
    next_after_mark: bool,
    /// The image expected to be selected next, until it's loaded.
    prefetch: Option<PathBuf>,
    prefetch_started: bool,
    /// Copy of the unsaved state on the RAM disk, if there is one.
    recovery: Option<Recovery>,
    /// User defined commands, kept in their own file.
    plugins: Vec<Plugin>,
    /// The plugins as they are in the file.
    saved_plugins: Vec<Plugin>,
    plugin_sender: mpsc::Sender<plugins::Finished>,
    plugin_receiver: mpsc::Receiver<plugins::Finished>,
    /// Textures of the image shown in original size, as it is painted in tiles.
    tiles: Tiles,
    /// How often each feature gets used.
    usage: Usage,
    /// The image is being dragged, so it's counted once.
    panning: bool,
}

impl Application {
    pub fn new(cc: &eframe::CreationContext<'_>, path: Option<PathBuf>) -> Self {
        egui_extras::install_image_loaders(&cc.egui_ctx);
        cc.egui_ctx.all_styles_mut(|style| {
            style.scroll_animation = egui::style::ScrollAnimation::none();
            style.animation_time = 0.0;
            style.spacing.scroll.fade.size = 0.0;
            style.spacing.scroll.fade.strength = 0.0;
        });
        cc.egui_ctx
            .add_bytes_loader(std::sync::Arc::new(raw::RawLoader::default()));
        // After the one of egui_extras, so it's asked first.
        cc.egui_ctx.add_image_loader(std::sync::Arc::new(
            crate::jpeg_loader::JpegLoader::default(),
        ));
        cc.egui_ctx
            .add_image_loader(std::sync::Arc::new(crate::jxl_loader::JxlLoader::default()));

        let (recovery, recovered) = open_recovery(cc.storage);
        let saved: Option<&dyn eframe::Storage> = match &recovered {
            Some(state) => Some(state),
            None => cc.storage.map(|storage| storage as &dyn eframe::Storage),
        };

        let with_path = path.is_some();

        // A directory is listed; a file is shown along with its siblings. Without
        // a path the last visited directory is used, or home if it's gone.
        let (dir, path) = match path {
            Some(path) if path.is_dir() => (path, None),
            Some(path) => (
                path.parent().map(Path::to_path_buf).unwrap_or_default(),
                Some(path),
            ),
            None => (
                saved
                    .and_then(|storage| storage.get_string(LAST_DIR_KEY))
                    .map(PathBuf::from)
                    .filter(|dir| dir.is_dir())
                    .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
                    .or_else(|| std::env::current_dir().ok())
                    .unwrap_or_default(),
                None,
            ),
        };

        let (directories, files) = list_directory(&dir).unwrap_or_else(|err| {
            error!("Can't list '{}': {err}", dir.display());
            Default::default()
        });

        let show_dotted = saved
            .and_then(|storage| storage.get_string(SHOW_DOTTED_KEY))
            .is_none_or(|value| value == "true");

        let extensions = saved
            .and_then(|storage| storage.get_string(EXTENSIONS_KEY))
            .unwrap_or_else(|| DEFAULT_EXTENSIONS.to_owned());

        let original_size = saved
            .and_then(|storage| storage.get_string(ORIGINAL_SIZE_KEY))
            .is_some_and(|value| value == "true");

        let directory_rows = saved
            .and_then(|storage| storage.get_string(DIRECTORY_ROWS_KEY))
            .and_then(|value| value.parse().ok())
            .unwrap_or(DEFAULT_DIRECTORY_ROWS)
            .clamp(*DIRECTORY_ROWS_RANGE.start(), *DIRECTORY_ROWS_RANGE.end());

        let selected = saved
            .and_then(|storage| eframe::get_value(storage, SELECTED_KEY))
            .unwrap_or_default();

        let mut history: Vec<PathBuf> = saved
            .and_then(|storage| eframe::get_value(storage, HISTORY_KEY))
            .unwrap_or_default();
        remember_directory(&mut history, &dir);

        let marks = Marks {
            files: saved
                .and_then(|storage| eframe::get_value(storage, MARKED_KEY))
                .unwrap_or_default(),
            undo: saved
                .and_then(|storage| eframe::get_value(storage, MARK_UNDO_KEY))
                .unwrap_or_default(),
        };
        let filter = saved
            .and_then(|storage| storage.get_string(FILTER_KEY))
            .and_then(|value| Filter::from_label(&value))
            .unwrap_or_default();

        let total_memory_mb = std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|meminfo| total_memory(&meminfo))
            .map(|bytes| bytes / MEGABYTE);

        let cache_limit_mb = saved
            .and_then(|storage| storage.get_string(CACHE_LIMIT_KEY))
            .and_then(|value| value.parse().ok())
            .unwrap_or(DEFAULT_CACHE_LIMIT_MB)
            .min(total_memory_mb.unwrap_or(FALLBACK_MAX_CACHE_LIMIT_MB));

        let sort_by = saved
            .and_then(|storage| storage.get_string(SORT_BY_KEY))
            .and_then(|value| SortBy::from_label(&value))
            .unwrap_or_default();
        let sort_ascending = saved
            .and_then(|storage| storage.get_string(SORT_ASCENDING_KEY))
            .is_none_or(|value| value == "true");

        let skip_empty = saved
            .and_then(|storage| storage.get_string(SKIP_EMPTY_KEY))
            .is_none_or(|value| value == "true");

        let next_after_mark = saved
            .and_then(|storage| storage.get_string(NEXT_AFTER_MARK_KEY))
            .is_none_or(|value| value == "true");

        let show_overlay = saved
            .and_then(|storage| storage.get_string(SHOW_OVERLAY_KEY))
            .is_some_and(|value| value == "true");

        let step = |key, default: u32| {
            saved
                .and_then(|storage| storage.get_string(key))
                .and_then(|value| value.parse().ok())
                .unwrap_or(default)
                .clamp(*SCROLL_STEP_RANGE.start(), *SCROLL_STEP_RANGE.end())
        };
        let scroll_step = step(SCROLL_STEP_KEY, DEFAULT_SCROLL_STEP);
        let shift_scroll_step = step(SHIFT_SCROLL_STEP_KEY, DEFAULT_SHIFT_SCROLL_STEP);
        let ctrl_scroll_step = step(CTRL_SCROLL_STEP_KEY, DEFAULT_CTRL_SCROLL_STEP);
        let ctrl_shift_scroll_step =
            step(CTRL_SHIFT_SCROLL_STEP_KEY, DEFAULT_CTRL_SHIFT_SCROLL_STEP);

        let rotations = saved
            .and_then(|storage| eframe::get_value(storage, ROTATIONS_KEY))
            .unwrap_or_default();

        let saved_plugins = plugins_file()
            .map(|file| {
                plugins::load(&file).unwrap_or_else(|err| {
                    error!("Can't read '{}': {err}", file.display());
                    Vec::new()
                })
            })
            .unwrap_or_default();
        let (plugin_sender, plugin_receiver) = mpsc::channel();

        let mut app = Self {
            path: None,
            current_dir: dir,
            directories,
            files: Vec::new(),
            show_files: true,
            files_before_fullscreen: true,
            show_config: false,
            show_history: false,
            show_dotted,
            extensions,
            original_size,
            directory_rows,
            selected,
            scroll_to_selected: false,
            history,
            marks,
            filter,
            hovered: None,
            stamps: HashMap::new(),
            checked: None,
            path_input: None,
            focus_path_input: false,
            show_help: false,
            rotations,
            show_overlay,
            trash_request: None,
            new_directory: None,
            wheel: 0.0,
            scroll_offset: egui::Vec2::ZERO,
            zoom_target: None,
            scroll_max: egui::Vec2::ZERO,
            scroll_step,
            shift_scroll_step,
            ctrl_scroll_step,
            ctrl_shift_scroll_step,
            cache: ImageCache::default(),
            cache_limit_mb,
            total_memory_mb,
            details: HashMap::new(),
            sort_by,
            sort_ascending,
            skip_empty,
            next_after_mark,
            prefetch: None,
            prefetch_started: false,
            recovery,
            plugins: saved_plugins.clone(),
            saved_plugins,
            plugin_sender,
            plugin_receiver,
            tiles: Tiles::default(),
            usage: Usage::open(eframe::storage_dir(APP_ID).map(|dir| dir.join(usage::FILE_NAME))),
            panning: false,
        };
        app.set_files(files);

        match path {
            Some(path) => {
                app.select(path);
                app.scroll_to_selected = true;
            }
            None => app.restore_selection(),
        }
        if with_path {
            app.usage.record(Feature::StartWithPath);
        }

        app
    }

    /// Runs the plugin on the file.
    fn run_plugin(&mut self, ctx: &egui::Context, index: usize, file: &Path) {
        let Some(plugin) = self.plugins.get(index) else {
            return;
        };
        let done = plugin
            .wait
            .then(|| (self.plugin_sender.clone(), ctx.clone()));
        plugins::run(plugin, file, &self.current_dir, done);
    }

    /// Reloads the listings after the plugins which were waited for.
    fn finish_plugins(&mut self, ctx: &egui::Context) {
        let mut finished = false;
        while let Ok(done) = self.plugin_receiver.try_recv() {
            log::info!("Plugin '{}' finished", done.name);
            finished = true;
        }
        if finished {
            self.refresh(Area::Directories, ctx);
            self.refresh(Area::Files, ctx);
        }
    }

    /// Runs the plugin whose shortcut has been pressed.
    fn plugin_shortcuts(&mut self, ctx: &egui::Context) {
        let pressed = self.plugins.iter().position(|plugin| {
            plugins::parse_shortcut(&plugin.shortcut)
                .is_some_and(|(modifiers, key)| ctx.input_mut(|i| i.consume_key(modifiers, key)))
        });
        if let Some(index) = pressed
            && let Some(file) = self.path.clone()
        {
            self.usage.record(Feature::PluginKey);
            self.run_plugin(ctx, index, &file);
        }
    }

    /// Lets the user edit the list of plugins and saves it when it's valid.
    fn plugin_settings(&mut self, ui: &mut egui::Ui) {
        ui.heading("Plugins");
        ui.label(format!(
            "A command is run by the shell in the current directory. Placeholders: {}. \
             Failures are only logged.",
            plugins::PLACEHOLDERS
        ));
        let problems = plugins::problems(&self.plugins);
        let warnings: Vec<Option<String>> = (0..self.plugins.len())
            .map(|index| plugins::shortcut_warning(&self.plugins, index))
            .collect();
        let mut remove = None;
        for (index, plugin) in self.plugins.iter_mut().enumerate() {
            ui.push_id(index, |ui| {
                ui.group(|ui| {
                    egui::Grid::new("plugin").num_columns(2).show(ui, |ui| {
                        ui.label("Name:");
                        ui.text_edit_singleline(&mut plugin.name);
                        ui.end_row();
                        ui.label("Shortcut:");
                        ui.horizontal(|ui| {
                            ui.text_edit_singleline(&mut plugin.shortcut);
                            if let Some(warning) = &warnings[index] {
                                ui.colored_label(ui.visuals().warn_fg_color, warning);
                            }
                        });
                        ui.end_row();
                        ui.label("Command:");
                        ui.add(
                            egui::TextEdit::singleline(&mut plugin.command)
                                .desired_width(f32::INFINITY),
                        );
                        ui.end_row();
                    });
                    ui.checkbox(
                        &mut plugin.wait,
                        "Wait for the command, then reload the files",
                    );
                    if let Some(problem) = &problems[index] {
                        ui.colored_label(ui.visuals().error_fg_color, problem);
                    }
                    if ui.button("Remove").clicked() {
                        remove = Some(index);
                    }
                });
            });
        }
        if let Some(index) = remove {
            self.plugins.remove(index);
        }
        ui.horizontal(|ui| {
            if ui.button("Add plugin").clicked() {
                self.plugins.push(Plugin::default());
            }
            if ui.button("Reload from file").clicked()
                && let Some(file) = plugins_file()
            {
                match plugins::load(&file) {
                    Ok(list) => {
                        self.plugins = list.clone();
                        self.saved_plugins = list;
                    }
                    Err(err) => error!("Can't read '{}': {err}", file.display()),
                }
            }
        });

        if self.plugins != self.saved_plugins && problems.iter().all(Option::is_none) {
            if let Some(file) = plugins_file() {
                match plugins::save(&file, &self.plugins) {
                    Ok(()) => self.saved_plugins = self.plugins.clone(),
                    Err(err) => error!("Can't write '{}': {err}", file.display()),
                }
            }
        } else if self.plugins != self.saved_plugins {
            ui.label("Not saved until the problems are fixed.");
        }
    }

    /// Writes changes of the state to the RAM disk.
    fn keep_copy(&mut self, ctx: &egui::Context) {
        let Some(mut recovery) = self.recovery.take() else {
            return;
        };
        recovery.update(ctx, || self.state());
        self.recovery = Some(recovery);
    }

    /// Everything which gets saved.
    fn state(&mut self) -> recovery::State {
        let mut state = recovery::State::default();
        eframe::App::save(self, &mut state);
        state
    }

    /// Shows the file and remembers it for the current directory.
    fn select(&mut self, path: PathBuf) {
        if let Some(name) = path.file_name() {
            self.selected
                .insert(self.current_dir.clone(), name.to_owned());
        }
        self.path = Some(path);
        self.prefetch = None;
    }

    /// Files which pass the filters, in the order of the list.
    fn visible_files(&self) -> Vec<&PathBuf> {
        let mut files = self.listed_files();
        files.retain(|path| self.filter.accepts(self.marks.contains(path)));
        files
    }

    /// Files which can be listed, regardless of their marks.
    fn listed_files(&self) -> Vec<&PathBuf> {
        let extensions = parse_extensions(&self.extensions);

        self.files
            .iter()
            .filter(|path| self.show_dotted || !is_dotted(path))
            .filter(|path| has_extension(path, &extensions))
            .collect()
    }

    /// Asks to move all listed files to the trash, when they're filtered by marks.
    fn request_trash_listed(&mut self) {
        if self.filter == Filter::All {
            return;
        }

        let files: Vec<PathBuf> = self.visible_files().into_iter().cloned().collect();
        if !files.is_empty() {
            self.trash_request = Some(files);
        }
    }

    fn confirm_trash(&mut self, ctx: &egui::Context) {
        let Some(files) = &self.trash_request else {
            return;
        };

        let mut confirmed = false;
        let mut cancelled = false;
        let modal = egui::Modal::new(egui::Id::unique("trash")).show(ctx, |ui| {
            match files.len() {
                1 => ui.heading("Move to trash?"),
                count => ui.heading(format!("Move {count} files to trash?")),
            };
            ui.separator();
            let height = ui.spacing().interact_size.y;
            egui::ScrollArea::vertical().max_height(200.0).show_rows(
                ui,
                height,
                files.len(),
                |ui, rows| {
                    for path in &files[rows] {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        ui.add(egui::Label::new(monospace(name)).truncate());
                    }
                },
            );
            ui.separator();
            ui.horizontal(|ui| {
                confirmed = ui.button("Move to trash (Enter)").clicked();
                cancelled = ui.button("Cancel (Esc)").clicked();
            });
        });

        // Escape or a click outside of the window. Enter pressed on the focused
        // "Cancel" button cancels.
        if cancelled || modal.should_close() {
            self.trash_request = None;
        } else if confirmed || ctx.input(|i| i.key_pressed(Key::Enter)) {
            let files = self.trash_request.take().unwrap_or_default();
            self.trash_files(ctx, &files);
        }
    }

    /// Opens the widget for creating a directory in the current one.
    fn start_new_directory(&mut self, position: egui::Pos2) {
        self.new_directory = Some(NewDirectory {
            id: egui::Id::unique("new directory"),
            position,
            parent: self.current_dir.clone(),
            name: String::new(),
            failure: None,
            focus: true,
        });
    }

    /// Draws the widget for creating a directory.
    fn new_directory_widget(&mut self, ctx: &egui::Context) {
        let Some(state) = &mut self.new_directory else {
            return;
        };

        let name = state.name.trim().to_owned();
        let problem = state
            .failure
            .clone()
            .or_else(|| directory_name_problem(&state.parent, &name));
        let mut create = false;
        let cancel = ctx.input(|i| i.key_pressed(Key::Escape));

        egui::Area::new(state.id)
            .order(egui::Order::Foreground)
            .fixed_pos(state.position)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let edit = ui.add(
                            egui::TextEdit::singleline(&mut state.name)
                                .hint_text("Directory name")
                                .desired_width(180.0),
                        );
                        if std::mem::take(&mut state.focus) {
                            edit.request_focus();
                        }
                        if edit.changed() {
                            state.failure = None;
                        }
                        let enter = edit.lost_focus() && ctx.input(|i| i.key_pressed(Key::Enter));
                        let ready = !name.is_empty() && problem.is_none();
                        let button = ui.add_enabled(ready, egui::Button::new("Create"));
                        create = ready && (button.clicked() || enter);
                    });
                    if let Some(problem) = &problem {
                        ui.colored_label(ui.visuals().error_fg_color, problem);
                    }
                });
            });

        if cancel {
            self.new_directory = None;
        } else if create {
            let path = state.parent.join(&name);
            match std::fs::create_dir(&path) {
                Ok(()) => {
                    self.usage.record(Feature::NewDirectory);
                    self.new_directory = None;
                    self.refresh(Area::Directories, ctx);
                }
                Err(err) => state.failure = Some(format!("Can't create it: {err}")),
            }
        }
    }

    /// Moves listed files to the system trash. Their marks are kept, so a file
    /// restored from the trash is still marked.
    fn trash_files(&mut self, ctx: &egui::Context, paths: &[PathBuf]) {
        let mut trashed = HashSet::new();
        for path in paths {
            match trash::delete(path) {
                Ok(()) => {
                    trashed.insert(path.as_path());
                }
                Err(err) => error!("Can't move '{}' to the trash: {err}", path.display()),
            }
        }

        self.remove_listed(ctx, &trashed);
    }

    /// Moves, copies or links the files into the directory, skipping those
    /// which can't be, as there is a file of that name already.
    fn transfer_files(
        &mut self,
        ctx: &egui::Context,
        files: &[PathBuf],
        dir: &Path,
        how: Transfer,
    ) {
        let mut moved = HashSet::new();
        for file in files {
            let Some(name) = file.file_name() else {
                continue;
            };
            if file.parent() == Some(dir) {
                continue;
            }
            match transfer(how, file, &dir.join(name)) {
                Ok(()) => {
                    moved.insert(file.as_path());
                }
                Err(err) => error!(
                    "Can't {} '{}' to '{}': {err}",
                    how.verb(),
                    file.display(),
                    dir.display()
                ),
            }
        }
        if how == Transfer::Move {
            self.remove_listed(ctx, &moved);
        }
    }

    /// Marked files of the current directory.
    fn marked_files(&self) -> Vec<PathBuf> {
        self.files
            .iter()
            .filter(|file| self.marks.contains(file))
            .cloned()
            .collect()
    }

    /// Forgets files which are gone from the current directory.
    fn remove_listed(&mut self, ctx: &egui::Context, trashed: &HashSet<&Path>) {
        if let Some(current) = self.path.as_deref()
            && trashed.contains(current)
        {
            let mut remaining = self.visible_files();
            remaining.retain(|path| !trashed.contains(path.as_path()));
            match closest_file(&self.files, current, &remaining).cloned() {
                Some(next) => {
                    self.select(next);
                    self.scroll_to_selected = true;
                }
                None => self.path = None,
            }
        }
        if self
            .prefetch
            .as_deref()
            .is_some_and(|path| trashed.contains(path))
        {
            self.prefetch = None;
        }

        self.files.retain(|file| !trashed.contains(file.as_path()));
        for &path in trashed {
            self.details.remove(path);
            self.stamps.remove(path);
            for original_size in [false, true] {
                image_cache::forget(ctx, &image_uri(path, original_size));
            }
        }
        ctx.request_repaint();
    }

    fn toggle_mark(&mut self) {
        let Some(path) = self.path.clone() else {
            return;
        };

        self.marks.toggle(&self.current_dir, path);
        let still_visible = self
            .path
            .as_ref()
            .is_some_and(|current| self.visible_files().contains(&current));
        if self.next_after_mark && still_visible {
            self.move_selection(Move::Next);
        } else {
            self.keep_selection_visible();
        }
    }

    fn set_filter(&mut self, filter: Filter) {
        if filter == self.filter {
            return;
        }

        self.filter = filter;
        self.update_selection();
    }

    /// Removes marks of all files of the current directory, also of the hidden ones.
    fn clear_marks(&mut self) {
        self.marks.clear(&self.current_dir);
        self.update_selection();
    }

    fn undo_marks(&mut self) {
        let Some(change) = self.marks.undo(&self.current_dir) else {
            return;
        };

        // Go back to the file, if it was the only one changed.
        if let [path] = change.as_slice()
            && self.visible_files().contains(&path)
        {
            self.select(path.clone());
        }
        self.update_selection();
    }

    /// Adjusts the selection after the set of visible files has changed.
    fn update_selection(&mut self) {
        if self.path.is_some() {
            self.keep_selection_visible();
        } else {
            self.restore_selection();
        }
        // The selected file may have moved in the list.
        self.scroll_to_selected = true;
    }

    /// If marks or the filter have hidden the selected file, selects the closest one.
    fn keep_selection_visible(&mut self) {
        let Some(current) = &self.path else {
            return;
        };
        let visible = self.visible_files();
        if visible.contains(&current) {
            return;
        }

        match closest_file(&self.files, current, &visible).cloned() {
            Some(path) => {
                self.select(path);
                self.scroll_to_selected = true;
            }
            None => {
                self.path = None;
                self.prefetch = None;
            }
        }
    }

    fn move_selection(&mut self, step: Move) {
        let files = self.visible_files();
        let current = files
            .iter()
            .position(|&path| self.path.as_ref() == Some(path));
        let Some(index) = moved_index(current, files.len(), step) else {
            return;
        };

        let path = files[index].clone();
        // The one which follows if the user keeps going; none at the ends.
        let following = match step {
            Move::Next | Move::Previous => moved_index(Some(index), files.len(), step)
                .filter(|&following| following != index)
                .map(|following| files[following].clone()),
            Move::First | Move::Last => None,
        };

        self.select(path);
        self.prefetch = following;
        self.prefetch_started = false;
        self.scroll_to_selected = true;
    }

    /// Selects the file last selected in the current directory, or the first one.
    fn restore_selection(&mut self) {
        let remembered = self.selected.get(&self.current_dir);
        let visible = self.visible_files().into_iter();

        self.path = pick_file(visible, remembered.map(OsString::as_os_str)).cloned();
        self.scroll_to_selected = self.path.is_some();
    }

    /// Lists another directory; on error the current one is kept.
    fn change_directory(&mut self, dir: PathBuf) {
        match list_directory(&dir) {
            Ok((directories, files)) => {
                remember_directory(&mut self.history, &dir);
                self.current_dir = dir;
                self.path_input = None;
                self.directories = directories;
                self.set_files(files);
                self.restore_selection();
            }
            Err(err) => error!("Can't list '{}': {err}", dir.display()),
        }
    }

    /// Takes over a new listing of files.
    fn set_files(&mut self, files: Vec<PathBuf>) {
        self.details = files
            .iter()
            .filter_map(|path| Some((path.clone(), Details::read(path)?)))
            .collect();
        self.files = files;
        self.sort_files();
    }

    fn sort_files(&mut self) {
        sort::sort_files(
            &mut self.files,
            &self.details,
            self.sort_by,
            self.sort_ascending,
        );
    }

    fn set_order(&mut self, by: SortBy, ascending: bool) {
        if (by, ascending) == (self.sort_by, self.sort_ascending) {
            return;
        }

        self.sort_by = by;
        self.sort_ascending = ascending;
        self.sort_files();
        // The selected file moved in the list.
        self.scroll_to_selected = true;
    }

    fn sort_controls(&mut self, ui: &mut egui::Ui) {
        let mut by = self.sort_by;
        let mut ascending = self.sort_ascending;
        let mut filter = self.filter;

        let listed = self.listed_files();
        let marked = listed
            .iter()
            .filter(|path| self.marks.contains(path))
            .count();
        let total = listed.len();
        let with_count = |filter: Filter| {
            let count = match filter {
                Filter::All => total,
                Filter::Marked => marked,
                Filter::Unmarked => total - marked,
            };
            format!("{} ({count})", filter.label())
        };

        // With all files listed, also tell how many of them are marked.
        let mut selected = with_count(filter);
        if filter == Filter::All && marked > 0 {
            selected = format!("{selected}, {}", with_count(Filter::Marked));
        }

        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("sort by")
                .selected_text(by.label())
                .show_ui(ui, |ui| {
                    for option in SortBy::ALL {
                        ui.selectable_value(&mut by, option, option.label());
                    }
                });
            let (arrow, hint) = if ascending {
                ("⬆", "Ascending")
            } else {
                ("⬇", "Descending")
            };
            if ui.button(arrow).on_hover_text(hint).clicked() {
                ascending = !ascending;
            }
            egui::ComboBox::from_id_salt("filter")
                .selected_text(selected)
                .show_ui(ui, |ui| {
                    for option in Filter::ALL {
                        ui.selectable_value(&mut filter, option, with_count(option));
                    }
                });
        });

        if by != self.sort_by {
            self.usage.record(Feature::SortList);
        }
        if ascending != self.sort_ascending {
            self.usage.record(Feature::SortOrderButton);
        }
        if filter != self.filter {
            self.usage.record(Feature::FilterList);
        }
        self.set_order(by, ascending);
        self.set_filter(filter);
    }

    /// Reads the current directory again, after the cursor entered the area.
    fn refresh(&mut self, area: Area, ctx: &egui::Context) {
        match list_directory(&self.current_dir) {
            Ok((directories, files)) => match area {
                Area::Directories => self.directories = directories,
                Area::Files => {
                    self.set_files(files);
                    let listed = self
                        .path
                        .as_ref()
                        .is_some_and(|path| self.files.contains(path));
                    if !listed {
                        self.restore_selection();
                    }
                    self.check_image(ctx);
                }
            },
            Err(err) if is_gone(&err) => self.recover(),
            Err(err) => error!("Can't list '{}': {err}", self.current_dir.display()),
        }
        ctx.request_repaint();
    }

    /// Goes to the closest ancestor of the current directory which can be listed.
    fn recover(&mut self) {
        match listable_ancestor(&self.current_dir) {
            Some(dir) => self.change_directory(dir),
            None => error!("No parent of '{}' left", self.current_dir.display()),
        }
    }

    /// Goes to a path typed by the user: a directory, or a file to show.
    fn go_to(&mut self, input: &str) {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let target = resolve_path(input, &self.current_dir, home.as_deref());

        if target.is_file() {
            if let Some(dir) = target.parent() {
                self.change_directory(dir.to_path_buf());
                if self.current_dir == dir {
                    self.select(target);
                    self.scroll_to_selected = true;
                }
            }
            return;
        }

        match std::fs::read_dir(&target) {
            Err(err) if is_gone(&err) => match listable_ancestor(&target) {
                Some(dir) => self.change_directory(dir),
                None => error!("No parent of '{}' left", target.display()),
            },
            // Success, or an error which gets reported.
            _ => self.change_directory(target),
        }
    }

    /// Handles pasted text: a path to a supported file shows that file, any
    /// other existing path just lists its directory; other text is ignored.
    fn paste(&mut self, text: &str) {
        let Some(input) = pasted_path(text) else {
            return;
        };
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let target = resolve_path(&input, &self.current_dir, home.as_deref());
        if target.is_file() || target.is_dir() {
            self.usage.record(Feature::PastedPath);
        }

        if target.is_file() {
            if has_extension(&target, &parse_extensions(&self.extensions)) {
                self.go_to(&input);
            } else if let Some(dir) = target.parent() {
                self.change_directory(dir.to_path_buf());
            }
        } else if target.is_dir() {
            self.change_directory(target);
        }
    }

    fn help(&mut self, ctx: &egui::Context) {
        let modal = egui::Modal::new(egui::Id::unique("help")).show(ctx, |ui| {
            ui.heading("Keyboard shortcuts");
            ui.separator();
            egui::Grid::new("key bindings")
                .num_columns(2)
                .striped(true)
                .show(ui, |ui| {
                    for (key, action) in KEY_BINDINGS {
                        ui.strong(key);
                        ui.label(action);
                        ui.end_row();
                    }
                });
        });

        // Escape or a click outside of the window.
        if modal.should_close() {
            self.show_help = false;
        }
    }

    /// The current directory, which turns into an edit box when clicked.
    fn current_directory(&mut self, ui: &mut egui::Ui) {
        let current = self.current_dir.display().to_string();

        let Some(input) = &mut self.path_input else {
            let text = egui::RichText::new(current.as_str()).strong();
            let label = egui::Label::new(text)
                .truncate()
                .selectable(false)
                .sense(egui::Sense::click());
            let response = ui.add(label).on_hover_cursor(egui::CursorIcon::Text);

            if response.clicked() {
                self.path_input = Some(current);
                self.focus_path_input = true;
            }
            return;
        };

        let response = ui.add(egui::TextEdit::singleline(input).desired_width(f32::INFINITY));
        if std::mem::take(&mut self.focus_path_input) {
            response.request_focus();
        } else if response.lost_focus() {
            // Only Enter accepts the path; Escape or a click elsewhere cancel.
            let accepted = ui.input(|i| i.key_pressed(Key::Enter));
            let input = self.path_input.take().unwrap_or_default();

            if accepted && !input.is_empty() && input != current {
                self.usage.record(Feature::TypedPath);
                self.go_to(&input);
            }
        }
    }

    /// Drops the cached image if its file has changed since it was displayed.
    fn check_image(&mut self, ctx: &egui::Context) {
        self.checked = self.path.clone();
        if let Some(path) = self.path.clone() {
            self.drop_changed(ctx, &path);
        }
    }

    /// Drops the cached image if the file has changed since it was last loaded.
    fn drop_changed(&mut self, ctx: &egui::Context, path: &Path) {
        let stamp = stamp(path);
        if self
            .stamps
            .insert(path.to_owned(), stamp)
            .is_some_and(|old| old != stamp)
        {
            for original_size in [false, true] {
                image_cache::forget(ctx, &image_uri(path, original_size));
            }
        }
    }

    /// Continues loading of the image expected to be selected next.
    fn load_ahead(&mut self, ctx: &egui::Context) {
        let Some(path) = self.prefetch.clone() else {
            return;
        };

        let uri = image_uri(&path, self.original_size);
        if !self.prefetch_started {
            self.prefetch_started = true;
            self.drop_changed(ctx, &path);
            self.cache.used(uri.clone());
            // The displayed image is the last one to be forgotten.
            if let Some(shown) = &self.path {
                self.cache.used(image_uri(shown, self.original_size));
            }
        } else if !self.cache.contains(&uri) {
            // Forgotten to stay within the limit, so don't load it again.
            self.prefetch = None;
            return;
        }
        if image_cache::prefetch(ctx, &uri) {
            self.prefetch = None;
        }
    }

    fn directory_list(&mut self, ui: &mut egui::Ui) {
        let parent = self.current_dir.parent();
        // The parent comes first and is shown as "..".
        let directories: Vec<&Path> = parent
            .into_iter()
            .chain(
                self.directories
                    .iter()
                    .map(PathBuf::as_path)
                    .filter(|path| self.show_dotted || !is_dotted(path)),
            )
            .collect();
        let mut clicked = None;
        let mut moved: Option<(PathBuf, PathBuf)> = None;
        let mut transfer_marked: Option<(Transfer, PathBuf)> = None;
        // Only when the file list shows marked files.
        let has_marked =
            self.filter.accepts(true) && self.files.iter().any(|file| self.marks.contains(file));
        let how = Transfer::from_modifiers(ui.input(|i| i.modifiers));
        let mut new_directory = None;
        let row_height = ui.spacing().interact_size.y;
        let rows = self.directory_rows as f32;
        // The same height no matter how many directories there are.
        let height = rows * row_height + (rows - 1.0) * ui.spacing().item_spacing.y;

        let output = egui::ScrollArea::vertical()
            .id_salt(("directories", &self.current_dir))
            .max_height(height)
            .min_scrolled_height(height)
            .auto_shrink(false)
            .show_rows(ui, row_height, directories.len(), |ui, rows| {
                full_width(ui, |ui| {
                    for &path in &directories[rows] {
                        let name = if Some(path) == parent {
                            "..".into()
                        } else {
                            path.file_name().unwrap_or_default().to_string_lossy()
                        };
                        let button = egui::Button::selectable(false, monospace(name)).truncate();

                        let response = ui.add(button);
                        if response.clicked() {
                            clicked = Some(path.to_path_buf());
                        }
                        // Files dropped here are moved into the directory.
                        if let Some(file) = response.dnd_hover_payload::<PathBuf>() {
                            // Red if the move would fail, because the name is taken.
                            let taken = file
                                .file_name()
                                .is_some_and(|name| path.join(name).symlink_metadata().is_ok());
                            let mut stroke = ui.visuals().selection.stroke;
                            if taken {
                                stroke.color = ui.visuals().error_fg_color;
                            }
                            ui.painter().rect_stroke(
                                response.rect,
                                2.0,
                                stroke,
                                egui::StrokeKind::Inside,
                            );
                        }
                        if let Some(file) = response.dnd_release_payload::<PathBuf>() {
                            moved = Some((file.as_ref().clone(), path.to_path_buf()));
                        }
                        response.context_menu(|ui| {
                            new_directory_item(ui, &mut new_directory);
                            ui.separator();
                            for how in [Transfer::Move, Transfer::Copy, Transfer::Link] {
                                let label = format!("{} here all marked files", how.label());
                                if ui
                                    .add_enabled(has_marked, egui::Button::new(label))
                                    .clicked()
                                {
                                    transfer_marked = Some((how, path.to_path_buf()));
                                }
                            }
                        });
                    }
                });
            });

        if ui.rect_contains_pointer(output.inner_rect) {
            self.hovered = Some(Area::Directories);
        }

        if let Some(position) = new_directory {
            self.start_new_directory(position);
        }

        if let Some((file, dir)) = moved {
            self.usage.record(match how {
                Transfer::Move => Feature::DragMove,
                Transfer::Copy => Feature::DragCopy,
                Transfer::Link => Feature::DragLink,
            });
            self.transfer_files(ui.ctx(), &[file], &dir, how);
        }
        if let Some((how, dir)) = transfer_marked {
            self.usage.record(match how {
                Transfer::Move => Feature::MoveMarked,
                Transfer::Copy => Feature::CopyMarked,
                Transfer::Link => Feature::LinkMarked,
            });
            let files = self.marked_files();
            self.transfer_files(ui.ctx(), &files, &dir, how);
        }
        if let Some(mut dir) = clicked {
            self.usage.record(Feature::DirectoryClick);
            if self.skip_empty {
                let up = Some(dir.as_path()) == self.current_dir.parent();
                let extensions = parse_extensions(&self.extensions);
                dir = skip_empty(dir, up, self.show_dotted, &extensions);
            }
            self.change_directory(dir);
        }
    }

    fn file_list(&mut self, ui: &mut egui::Ui) {
        let scroll = std::mem::take(&mut self.scroll_to_selected);
        let files = self.visible_files();
        let height = ui.spacing().interact_size.y;

        let mut clicked = None;
        let mark_color = ui.visuals().warn_fg_color;
        let can_undo = self.marks.can_undo(&self.current_dir);
        let mut clear_marks = false;
        let mut undo = false;
        let mut trashed = None;
        let mut trash_listed = false;
        let mut new_directory = None;
        let mut plugin_run: Option<(usize, PathBuf)> = None;
        let current = self.path.clone();
        let plugins = &self.plugins;
        let bulk = (self.filter != Filter::All && !files.is_empty())
            .then(|| format!("Move all {} to trash", self.filter.label()));
        let mut context_menu = |response: egui::Response, file: Option<&Path>| {
            response.context_menu(|ui| {
                if let Some(file) = file {
                    let button = egui::Button::new("Move to trash").shortcut_text("Del");
                    if ui.add(button).clicked() {
                        trashed = Some(file.to_path_buf());
                    }
                }
                if let Some(label) = &bulk
                    && ui.button(label).clicked()
                {
                    trash_listed = true;
                }
                if file.is_some() || bulk.is_some() {
                    ui.separator();
                }
                new_directory_item(ui, &mut new_directory);
                // On the clicked file, or on the shown image outside of the files.
                if let Some(target) = file.map(Path::to_path_buf).or_else(|| current.clone())
                    && let Some(index) = plugin_items(ui, plugins)
                {
                    plugin_run = Some((index, target));
                }
                ui.separator();
                if ui.button("Clear marks").clicked() {
                    clear_marks = true;
                }
                let button = egui::Button::new("Undo marks").shortcut_text("U");
                if ui.add_enabled(can_undo, button).clicked() {
                    undo = true;
                }
            });
        };
        // The space not taken by files; added first, so that they are above it.
        let background = ui.interact(
            ui.available_rect_before_wrap(),
            ui.scope_id().with("file list background"),
            egui::Sense::click(),
        );
        context_menu(background, None);

        let mut area = egui::ScrollArea::vertical()
            .id_salt(("files", &self.current_dir, &self.filter))
            .auto_shrink(false);

        if scroll {
            let index = files
                .iter()
                .position(|&path| self.path.as_ref() == Some(path));
            if let Some(index) = index {
                let row = height + ui.spacing().item_spacing.y;
                let view = ui.available_height();
                let offset = centered_offset(index, files.len(), row, view);
                area = area.vertical_scroll_offset(offset);
            }
        }

        let output = area.show_rows(ui, height, files.len(), |ui, rows| {
            full_width(ui, |ui| {
                for &path in &files[rows] {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    let selected = self.path.as_ref() == Some(path);
                    let mut text = monospace(name);
                    if self.marks.contains(path) {
                        text = text.color(mark_color);
                    }
                    let mut button = egui::Button::selectable(selected, text)
                        .truncate()
                        .sense(egui::Sense::click_and_drag());
                    let details = self.details.get(path);
                    let column = match self.sort_by {
                        SortBy::Name => None,
                        SortBy::Size => details.map(|d| sort::human_size(d.size)),
                        SortBy::Date => details.and_then(|d| d.modified).map(sort::timestamp),
                    };
                    if let Some(column) = column {
                        button = button.right_text(monospace(column).weak());
                    }

                    let response = ui.add(button);
                    if response.clicked() {
                        clicked = Some(path.clone());
                    }
                    // Drop it onto a directory to move it there.
                    if response.drag_started() {
                        response.dnd_set_drag_payload(path.clone());
                    }
                    if response.dragged() {
                        let how = Transfer::from_modifiers(ui.input(|i| i.modifiers));
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        egui::Tooltip::for_widget(&response)
                            .at_pointer()
                            .show(|ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    ui.add(
                                        egui::Label::new(format!("{}: ", how.label()))
                                            .wrap_mode(egui::TextWrapMode::Extend),
                                    );
                                    let mut name = monospace(name);
                                    if self.marks.contains(path) {
                                        name = name.color(mark_color);
                                    }
                                    ui.add(
                                        egui::Label::new(name)
                                            .wrap_mode(egui::TextWrapMode::Extend),
                                    );
                                });
                            });
                    }
                    context_menu(response, Some(path));
                }
            });
        });

        if ui.rect_contains_pointer(output.inner_rect) {
            self.hovered = Some(Area::Files);
        }

        if let Some(path) = clicked {
            self.usage.record(Feature::FileClick);
            self.select(path);
        }
        if let Some(position) = new_directory {
            self.start_new_directory(position);
        }
        if let Some((index, file)) = plugin_run {
            self.usage.record(Feature::PluginMenu);
            self.run_plugin(ui.ctx(), index, &file);
        }
        if clear_marks {
            self.usage.record(Feature::ClearMarks);
            self.clear_marks();
        }
        if undo {
            self.usage.record(Feature::UndoMarksMenu);
            self.undo_marks();
        }
        if let Some(path) = trashed {
            self.usage.record(Feature::TrashMenu);
            self.trash_request = Some(vec![path]);
            // The dialog is drawn in the following frame.
            ui.ctx().request_repaint();
        }
        if trash_listed {
            self.usage.record(Feature::TrashListed);
            self.request_trash_listed();
            ui.ctx().request_repaint();
        }
    }

    /// Enters or leaves fullscreen. It starts with just the image; the side
    /// panel can still be shown.
    fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        let enter = !is_fullscreen(ctx);
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(enter));

        if enter {
            self.files_before_fullscreen = self.show_files;
            self.show_files = false;
        } else {
            self.show_files = self.files_before_fullscreen;
        }
    }

    /// Scrolls an image shown in original size with the arrow keys.
    fn scroll_with_keys(&mut self, ctx: &egui::Context) {
        // A fitted image has nothing to scroll.
        if !self.original_size {
            return;
        }

        let (direction, modifiers) = ctx.input(|i| {
            let direction = SCROLL_KEYS
                .iter()
                .fold(egui::Vec2::ZERO, |sum, &(key, direction)| {
                    sum + direction * i.num_presses(key) as f32
                });
            (direction, i.modifiers)
        });
        if modifiers.alt {
            return;
        }
        let step = match (modifiers.command, modifiers.shift) {
            (false, false) => self.scroll_step,
            (false, true) => self.shift_scroll_step,
            (true, false) => self.ctrl_scroll_step,
            (true, true) => self.ctrl_shift_scroll_step,
        };
        if direction != egui::Vec2::ZERO {
            self.usage
                .record(match (modifiers.command, modifiers.shift) {
                    (false, false) => Feature::ArrowScroll,
                    (false, true) => Feature::ShiftArrowScroll,
                    (true, false) => Feature::CtrlArrowScroll,
                    (true, true) => Feature::CtrlShiftArrowScroll,
                });
        }
        // Steps are in screen pixels, offsets in points.
        let delta = direction * step as f32 / ctx.pixels_per_point();

        let (stored, max) = (self.scroll_offset, self.scroll_max);
        self.scroll_offset = egui::vec2(
            scrolled_offset(stored.x, delta.x, max.x),
            scrolled_offset(stored.y, delta.y, max.y),
        );
    }

    /// The context menu of the image area.
    fn image_menu(&mut self, response: &egui::Response) {
        response.context_menu(|ui| {
            let label = if is_fullscreen(ui.ctx()) {
                "Leave fullscreen"
            } else {
                "Fullscreen"
            };
            if ui.button(label).clicked() {
                if !is_fullscreen(ui.ctx()) {
                    self.usage.record(Feature::FullscreenMenu);
                }
                self.toggle_fullscreen(ui.ctx());
            }
            if let Some(file) = self.path.clone()
                && let Some(index) = plugin_items(ui, &self.plugins)
            {
                self.usage.record(Feature::PluginMenu);
                self.run_plugin(ui.ctx(), index, &file);
            }
        });
    }

    /// Turns the displayed image by the given number of clockwise quarters.
    fn rotate(&mut self, quarters: u8) {
        let Some(path) = &self.path else {
            return;
        };

        self.usage.record(Feature::Rotate);
        let turns = (self.rotations.get(path).copied().unwrap_or(0) + quarters) % 4;
        if turns == 0 {
            self.rotations.remove(path);
        } else {
            self.rotations.insert(path.clone(), turns);
        }
    }

    /// Writes the position on the list and the name of the image over its
    /// lower left corner. Returns the covered area.
    fn overlay(&self, ui: &egui::Ui, path: &Path) -> egui::Rect {
        let files = self.visible_files();
        let index = files.iter().position(|&file| file == path);
        // The same color as in the file list.
        let name_color = if self.marks.contains(path) {
            ui.visuals().warn_fg_color
        } else {
            egui::Color32::WHITE
        };

        let mut text = egui::text::LayoutJob::default();
        let parts = [
            (
                overlay_position(index, files.len()),
                egui::TextStyle::Body,
                egui::Color32::WHITE,
            ),
            (
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                egui::TextStyle::Monospace,
                name_color,
            ),
        ];
        for (part, style, color) in parts {
            let space = if text.is_empty() { 0.0 } else { 6.0 };
            let font = style.resolve(ui.style());
            text.append(&part, space, egui::TextFormat::simple(font, color));
        }

        let painter = ui.painter();
        let galley = painter.layout_job(text);
        let corner = ui.max_rect().left_bottom() + egui::vec2(4.0, -4.0);

        label(painter, corner, galley)
    }

    /// Draws the image; returns moves requested with the mouse wheel and the
    /// state of loading.
    fn image(
        &mut self,
        ui: &mut egui::Ui,
        path: &Path,
    ) -> (Vec<Move>, Result<bool, egui::load::LoadError>) {
        let view = ui.available_size();
        // One image pixel per screen pixel, also on HiDPI screens.
        let scale = 1.0 / ui.ctx().pixels_per_point();
        let uri = image_uri(path, self.original_size);
        let preview = uri.starts_with(raw::PREVIEW_SCHEME);
        let turns = self.rotations.get(path).copied().unwrap_or(0);
        // The view as seen by the image before it's turned.
        let unturned_view = turned(view, turns);
        // A small one is painted in the corner instead.
        // A large image is painted in tiles, which take only the pixels.
        if !jpeg_loader::is_tiled(&uri) {
            self.tiles = Tiles::default();
        }
        let tiled = jpeg_loader::is_tiled(&uri)
            .then(|| ui.ctx().try_load_image(&uri, egui::SizeHint::default()));
        let mut image = egui::Image::new(uri.clone())
            .fit_to_original_size(scale)
            .show_loading_spinner(false);
        if preview {
            // Fills the view as the full size image would do.
            image = image.fit_to_exact_size(unturned_view);
        } else if !self.original_size {
            // Limits only images larger than the view, smaller ones are not scaled up.
            image = image.max_size(unturned_view);
        }

        // Size on screen of the image in original size, once it's known.
        let full_size = self.original_size.then(|| match &tiled {
            Some(Ok(egui::load::ImagePoll::Ready { image })) => {
                Some(egui::vec2(image.size[0] as f32, image.size[1] as f32))
            }
            Some(_) => None,
            None => image
                .load_for_size(ui.ctx(), unturned_view)
                .ok()
                .and_then(|poll| poll.size()),
        });
        let full_size = full_size.flatten().map(|size| turned(size * scale, turns));

        // Scrolls to the double clicked point.
        if let Some((target, point)) = &self.zoom_target {
            if target != path || !self.original_size {
                self.zoom_target = None;
            } else if let Some(size) = full_size {
                self.scroll_offset = egui::vec2(
                    centering_offset(point.x, size.x, view.x),
                    centering_offset(point.y, size.y, view.y),
                );
                self.zoom_target = None;
            }
        }

        let mut moves = Vec::new();

        let mut scroll_area = egui::ScrollArea::both()
            // The fitted view must not share the state of the full size one.
            .id_salt(("image", self.original_size))
            .auto_shrink(false)
            // Also drag with the mouse, by default it's only for touch screens.
            // The wheel doesn't scroll, it selects images.
            .scroll_source(egui::scroll_area::ScrollSource {
                mouse_wheel: false,
                ..egui::scroll_area::ScrollSource::ALL
            });
        if self.original_size {
            // The offset may come from a larger image, and egui would draw this
            // one scrolled past its end. Unknown size means nothing to scroll.
            let offset = match full_size {
                Some(size) => {
                    let max = (size - view).max(egui::Vec2::ZERO);
                    self.scroll_offset = self.scroll_offset.min(max);
                    self.scroll_offset
                }
                None => egui::Vec2::ZERO,
            };
            scroll_area = scroll_area.scroll_offset(offset);
        }

        let mut background = None;
        // Where the image is on the screen.
        let mut shown_rect = egui::Rect::NOTHING;
        // Replaced below, by the closure which is always called.
        let mut load = Err(egui::load::LoadError::NotSupported);
        let output = scroll_area.show(ui, |ui| {
            let unturned = match &tiled {
                Some(Ok(egui::load::ImagePoll::Ready { image })) => {
                    load = Ok(true);
                    egui::vec2(image.size[0] as f32, image.size[1] as f32) * scale
                }
                Some(Ok(egui::load::ImagePoll::Pending { .. })) => {
                    load = Ok(false);
                    unturned_view
                }
                Some(Err(err)) => {
                    load = Err(err.clone());
                    unturned_view
                }
                None => {
                    load = image
                        .load_for_size(ui.ctx(), unturned_view)
                        .map(|poll| matches!(poll, egui::load::TexturePoll::Ready { .. }));
                    image
                        .load_and_calc_size(ui, unturned_view)
                        .unwrap_or(unturned_view)
                }
            };
            // The size on screen.
            let size = turned(unturned, turns);
            let (area, response) = ui.allocate_exact_size(size.max(view), egui::Sense::click());
            background = Some(response);
            shown_rect = egui::Rect::from_center_size(area.center(), size);
            let rect = egui::Rect::from_center_size(area.center(), unturned);
            let angle = f32::from(turns) * std::f32::consts::FRAC_PI_2;
            match &tiled {
                Some(Ok(egui::load::ImagePoll::Ready { image })) => {
                    self.tiles.paint(ui, &uri, image, rect, angle);
                }
                Some(_) => {}
                None if turns == 0 => {
                    ui.put(rect, image);
                }
                None => {
                    // Not `put`, which skips the image if the rectangle before the
                    // turn is out of view.
                    image
                        .rotate(angle, egui::Vec2::splat(0.5))
                        .paint_at(ui, rect);
                }
            }

            let draggable = overflows(size, view);
            let hovered = ui.rect_contains_pointer(ui.clip_rect());
            if hovered {
                for lines in ui.input(|i| wheel_lines(&i.events)) {
                    moves.extend(wheel_move(&mut self.wheel, lines));
                }
            }

            if !ui.input(|i| i.pointer.primary_down()) {
                self.panning = false;
            } else if draggable
                && hovered
                && !self.panning
                && ui.input(|i| i.pointer.is_decidedly_dragging())
            {
                self.panning = true;
                self.usage.record(Feature::DragPan);
            }

            if draggable && hovered {
                let cursor = if ui.input(|i| i.pointer.primary_down()) {
                    egui::CursorIcon::Grabbing
                } else {
                    egui::CursorIcon::Grab
                };
                ui.ctx().set_cursor_icon(cursor);
            }
        });

        if let Some(response) = background {
            if !self.original_size
                && matches!(load, Ok(true))
                && response.double_clicked()
                && let Some(pointer) = response.interact_pointer_pos()
            {
                // A click next to the image means its closest point.
                let point = (pointer - shown_rect.min) / shown_rect.size();
                self.zoom_target = Some((
                    path.to_path_buf(),
                    point.clamp(egui::Vec2::ZERO, egui::Vec2::splat(1.0)),
                ));
                self.original_size = true;
                self.usage.record(Feature::DoubleClickZoom);
                ui.ctx().request_repaint();
            }
            self.image_menu(&response);
        }

        // Not right after a double click, when the fitted image is still shown.
        if self.original_size && self.zoom_target.is_none() {
            let max = (output.content_size - output.inner_rect.size()).max(egui::Vec2::ZERO);
            self.scroll_max = max;
            // Keeps the offset while the image is loading.
            if full_size.is_some() {
                self.scroll_offset = output.state.clamped_offset();
            }
        }

        (moves, load)
    }

    fn history(&mut self, ui: &mut egui::Ui) {
        ui.strong("History");
        ui.separator();

        let height = ui.spacing().interact_size.y;
        let mut clicked = None;

        egui::ScrollArea::vertical()
            .id_salt("history")
            .auto_shrink(false)
            .show_rows(ui, height, self.history.len(), |ui, rows| {
                full_width(ui, |ui| {
                    for dir in &self.history[rows] {
                        let selected = *dir == self.current_dir;
                        let name = dir.display().to_string();
                        let button = egui::Button::selectable(selected, name).truncate();

                        if ui.add(button).clicked() {
                            clicked = Some(dir.clone());
                        }
                    }
                });
            });

        if let Some(dir) = clicked {
            self.usage.record(Feature::HistoryClick);
            self.change_directory(dir);
            self.show_history = false;
        }
    }

    fn config(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().show(ui, |ui| self.settings(ui));
    }

    /// How often each feature has been used.
    fn usage_report(&self, ui: &mut egui::Ui) {
        ui.collapsing("Feature usage", |ui| {
            egui::Grid::new("usage")
                .num_columns(3)
                .striped(true)
                .show(ui, |ui| {
                    ui.strong("Feature");
                    ui.strong("Uses");
                    ui.strong("Last used");
                    ui.end_row();
                    for (feature, stats) in self.usage.summary() {
                        ui.label(feature.label());
                        ui.label(stats.count.to_string());
                        ui.label(stats.last);
                        ui.end_row();
                    }
                });
        });
    }

    fn settings(&mut self, ui: &mut egui::Ui) {
        ui.heading("Configuration");
        ui.separator();
        ui.checkbox(&mut self.show_dotted, "Show dotted files");
        ui.checkbox(
            &mut self.skip_empty,
            "Skip directories with no images and a single subdirectory",
        );
        ui.checkbox(
            &mut self.next_after_mark,
            "Select the next file after marking or unmarking",
        );
        ui.label("Supported extensions (comma separated):");
        ui.text_edit_singleline(&mut self.extensions);
        if ui.button("Restore default extensions").clicked() {
            self.extensions = DEFAULT_EXTENSIONS.to_owned();
        }
        ui.horizontal(|ui| {
            ui.label("Directory list height (rows):");
            ui.add(egui::DragValue::new(&mut self.directory_rows).range(DIRECTORY_ROWS_RANGE));
        });
        ui.label("Arrow keys scroll the image in fullscreen by (pixels):");
        ui.horizontal(|ui| {
            for (label, step) in [
                ("Arrow:", &mut self.scroll_step),
                ("Shift + arrow:", &mut self.shift_scroll_step),
                ("Ctrl + arrow:", &mut self.ctrl_scroll_step),
                ("Ctrl + Shift + arrow:", &mut self.ctrl_shift_scroll_step),
            ] {
                ui.label(label);
                ui.add(egui::DragValue::new(step).range(SCROLL_STEP_RANGE));
            }
        });
        ui.horizontal(|ui| {
            ui.label("Image cache limit (MB):");
            let max = self.total_memory_mb.unwrap_or(FALLBACK_MAX_CACHE_LIMIT_MB);
            ui.add(egui::DragValue::new(&mut self.cache_limit_mb).range(0..=max));
            if let Some(total) = self.total_memory_mb {
                ui.label(format!("of {total} MB installed"));
            }
        });
        let in_use = image_cache::byte_size(ui.ctx()) / MEGABYTE;
        ui.label(format!("In use: {in_use} MB"));
        ui.separator();
        self.plugin_settings(ui);
        ui.separator();
        self.usage_report(ui);
        ui.separator();

        if ui.button("Close").clicked() {
            self.show_config = false;
        }
    }
}

/// What dropping a file onto a directory does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Transfer {
    Move,
    /// Held with Ctrl.
    Copy,
    /// A relative symbolic link; held with Shift.
    Link,
}

impl Transfer {
    fn from_modifiers(modifiers: egui::Modifiers) -> Self {
        if modifiers.ctrl {
            Self::Copy
        } else if modifiers.shift {
            Self::Link
        } else {
            Self::Move
        }
    }

    fn verb(self) -> &'static str {
        match self {
            Self::Move => "move",
            Self::Copy => "copy",
            Self::Link => "link",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Move => "Move",
            Self::Copy => "Copy",
            Self::Link => "Symlink",
        }
    }
}

/// Moves (renaming, or copying first if the target is on another file system),
/// copies or links the file. An existing target is never overwritten.
fn transfer(how: Transfer, from: &Path, to: &Path) -> io::Result<()> {
    if to.symlink_metadata().is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "a file of that name exists there",
        ));
    }
    match how {
        Transfer::Move => match std::fs::rename(from, to) {
            Err(err) if err.kind() == io::ErrorKind::CrossesDevices => {
                std::fs::copy(from, to)?;
                std::fs::remove_file(from).inspect_err(|_| {
                    let _ = std::fs::remove_file(to);
                })
            }
            result => result,
        },
        Transfer::Copy => std::fs::copy(from, to).map(drop),
        Transfer::Link => {
            let base = to.parent().unwrap_or(Path::new(""));
            std::os::unix::fs::symlink(relative_path(base, from), to)
        }
    }
}

/// The path to `target` from the directory `base`; both must be absolute and
/// are compared as written, without resolving symbolic links.
fn relative_path(base: &Path, target: &Path) -> PathBuf {
    let base: Vec<_> = base.components().collect();
    let target: Vec<_> = target.components().collect();
    let common = base.iter().zip(&target).take_while(|(a, b)| a == b).count();
    let mut result = PathBuf::new();
    for _ in common..base.len() {
        result.push("..");
    }
    result.extend(&target[common..]);
    result
}

/// Adds the plugins to a context menu after a separator; returns the clicked one.
fn plugin_items(ui: &mut egui::Ui, plugins: &[Plugin]) -> Option<usize> {
    if plugins.is_empty() {
        return None;
    }
    ui.separator();
    ui.label(egui::RichText::new("Plugins").italics());
    let mut clicked = None;
    for (index, plugin) in plugins.iter().enumerate() {
        let mut button = egui::Button::new(&plugin.name);
        if !plugin.shortcut.trim().is_empty() {
            button = button.shortcut_text(plugin.shortcut.trim());
        }
        if ui.add(button).clicked() {
            ui.close();
            clicked = Some(index);
        }
    }
    clicked
}

/// Where the plugins are kept, next to the saved state.
fn plugins_file() -> Option<PathBuf> {
    Some(eframe::storage_dir(APP_ID)?.join(plugins::FILE_NAME))
}

/// Where eframe saves the state.
pub fn disk_file() -> Option<PathBuf> {
    Some(eframe::storage_dir(APP_ID)?.join("app.ron"))
}

/// Opens the RAM disk copy. Also returns the state left by a process which didn't
/// end cleanly, if it's newer than the one on disk or the latter can't be read.
fn open_recovery(
    disk: Option<&dyn eframe::Storage>,
) -> (Option<Recovery>, Option<recovery::State>) {
    let base = Path::new(recovery::RAM_DISK);
    if !base.is_dir() {
        return (None, None);
    }
    let (recovery, found) = match Recovery::open(base) {
        Ok(opened) => opened,
        Err(err) => {
            error!("Can't use '{}': {err}", base.display());
            return (None, None);
        }
    };

    let readable = disk.is_some_and(|disk| disk.get_string(EXTENSIONS_KEY).is_some());
    let saved_at = disk_file()
        .and_then(|path| std::fs::metadata(path).ok())
        .and_then(|metadata| metadata.modified().ok());
    let recovered = found
        .filter(|found| !readable || saved_at.is_none_or(|saved| saved < found.modified))
        .map(|found| found.state);
    if recovered.is_some() {
        log::info!("Restored the state which wasn't saved to disk");
    }

    (Some(recovery), recovered)
}

/// Whether the event comes from holding a key down.
fn is_key_repeat(event: &egui::Event) -> bool {
    matches!(event, egui::Event::Key { repeat: true, .. })
}

fn is_fullscreen(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().fullscreen.unwrap_or(false))
}

/// Paints text on a background, readable over both bright and dark images.
/// Returns the covered area.
fn label(
    painter: &egui::Painter,
    left_bottom: egui::Pos2,
    galley: std::sync::Arc<egui::Galley>,
) -> egui::Rect {
    let padding = egui::vec2(4.0, 2.0);
    let size = galley.size() + 2.0 * padding;
    let area = egui::Rect::from_min_size(left_bottom - egui::vec2(0.0, size.y), size);

    painter.rect_filled(area, 3.0, egui::Color32::from_black_alpha(160));
    painter.galley(area.min + padding, galley, egui::Color32::WHITE);

    area
}

/// Describes the error; egui's message about an unknown format is unreadable.
fn error_text(err: &egui::load::LoadError) -> String {
    let text = err.to_string();
    // It comes as a string, the format error is already formatted by egui.
    if text.ends_with(r#"Some("`Unknown`")"#) {
        "Unrecognized image format".to_owned()
    } else {
        text
    }
}

/// Writes why the image can't be loaded in the lower left corner, or next to the
/// overlay if it's there.
fn load_error(ui: &egui::Ui, overlay: Option<egui::Rect>, err: &egui::load::LoadError) {
    let corner = match overlay {
        Some(area) => area.right_bottom() + egui::vec2(4.0, 0.0),
        None => ui.max_rect().left_bottom() + egui::vec2(4.0, -4.0),
    };
    // Long messages are wrapped to stay in the view.
    let width = ui.max_rect().right() - corner.x - 12.0;
    let galley = ui.painter().layout(
        error_text(err),
        egui::TextStyle::Body.resolve(ui.style()),
        ui.visuals().error_fg_color,
        width,
    );

    label(ui.painter(), corner, galley);
}

/// Paints a small spinner in the lower left corner, or next to the overlay if
/// it's there.
fn loading_spinner(ui: &egui::Ui, overlay: Option<egui::Rect>) {
    let size = ui.spacing().interact_size.y;
    let corner = match overlay {
        Some(area) => area.right_center() + egui::vec2(4.0, -0.5 * size),
        None => ui.max_rect().left_bottom() + egui::vec2(4.0, -4.0 - size),
    };
    egui::Spinner::new().paint_at(
        ui,
        egui::Rect::from_min_size(corner, egui::Vec2::splat(size)),
    );
}

/// "{position}/{count}"; a file which isn't listed has no position.
fn overlay_position(index: Option<usize>, count: usize) -> String {
    let position = index.map_or_else(|| "-".to_owned(), |index| (index + 1).to_string());

    format!("{position}/{count}")
}

/// Installed memory in bytes, from the contents of "/proc/meminfo".
fn total_memory(meminfo: &str) -> Option<usize> {
    let line = meminfo.lines().find(|line| line.starts_with("MemTotal:"))?;
    let kilobytes: usize = line.split_whitespace().nth(1)?.parse().ok()?;

    kilobytes.checked_mul(1024)
}

/// What to load to show the image, either fitted to the view or in original size.
fn image_uri(path: &Path, original_size: bool) -> String {
    let scheme = match has_extension(path, &raw::EXTENSIONS.map(str::to_owned)) {
        true if original_size => raw::SCHEME,
        true => raw::PREVIEW_SCHEME,
        // Fitted to the window, it doesn't need the pixels the screen can't show.
        false if !original_size && has_extension(path, &["jpg".to_owned(), "jpeg".to_owned()]) => {
            jpeg_loader::FIT_SCHEME
        }
        false => "file://",
    };

    format!("{scheme}{}", path.display())
}

fn stamp(path: &Path) -> Stamp {
    let metadata = std::fs::metadata(path).ok()?;

    Some((metadata.modified().ok()?, metadata.len()))
}

/// Whether the error means that the directory no longer exists.
fn is_gone(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// Strips components of the path until a directory which can be listed is found.
fn listable_ancestor(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .skip(1)
        .find(|dir| std::fs::read_dir(dir).is_ok())
        .map(Path::to_path_buf)
}

/// Follows directories which have no listed files and just one subdirectory.
/// Returns the first one which is different: going down the only subdirectory
/// is entered, going `up` the parent.
fn skip_empty(mut dir: PathBuf, up: bool, show_dotted: bool, extensions: &[String]) -> PathBuf {
    let listed = |path: &PathBuf| show_dotted || !is_dotted(path);

    for _ in 0..MAX_SKIPPED {
        let Ok((directories, files)) = list_directory(&dir) else {
            break;
        };
        if files
            .iter()
            .any(|path| listed(path) && has_extension(path, extensions))
        {
            break;
        }

        let mut subdirectories = directories.into_iter().filter(listed);
        let (Some(only), None) = (subdirectories.next(), subdirectories.next()) else {
            break;
        };

        let next = if up {
            dir.parent().map(Path::to_path_buf)
        } else {
            Some(only)
        };
        match next {
            // Stay above a directory which can't be read.
            Some(next) if std::fs::read_dir(&next).is_ok() => dir = next,
            _ => break,
        }
    }

    dir
}

/// Text in the font of the directory and file lists.
fn monospace(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text).monospace()
}

/// Widgets added inside fill the whole width, with text aligned to the left.
fn full_width(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
    let layout = egui::Layout::top_down_justified(egui::Align::LEFT);
    ui.with_layout(layout, add_contents);
}

/// Makes an absolute path out of user input; "~" is the home directory,
/// relative paths start at `base`, and "." and ".." are resolved.
fn resolve_path(input: &str, base: &Path, home: Option<&Path>) -> PathBuf {
    let path = Path::new(input);
    let path = match (path.strip_prefix("~"), home) {
        (Ok(rest), Some(home)) => home.join(rest),
        _ => base.join(path),
    };

    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => (),
            Component::ParentDir => {
                result.pop();
            }
            _ => result.push(component),
        }
    }

    result
}

/// Extracts a path from pasted text: one line, optionally quoted or a
/// "file://" URL, which is absolute or starts with "~".
fn pasted_path(text: &str) -> Option<String> {
    let text = text.trim();
    let text = text
        .strip_prefix("file://")
        .unwrap_or(text)
        .trim_matches(['"', '\'']);
    let looks_like_path = text.starts_with('/') || text == "~" || text.starts_with("~/");
    (looks_like_path && !text.contains('\n')).then(|| text.to_owned())
}

/// The menu entry which opens the widget for creating a directory.
fn new_directory_item(ui: &mut egui::Ui, position: &mut Option<egui::Pos2>) {
    if ui.button("Create new directory").clicked() {
        *position = ui.input(|i| i.pointer.latest_pos());
        // The menu is gone by the next frame, which draws the widget.
        ui.ctx().request_repaint();
    }
}

/// Why a directory with this name can't be created in `parent`, if it can't.
fn directory_name_problem(parent: &Path, name: &str) -> Option<String> {
    if name.is_empty() {
        return None;
    }
    if name == "." || name == ".." || name.contains('/') || name.contains('\0') {
        return Some("Invalid name".to_owned());
    }
    match parent.join(name).symlink_metadata() {
        Ok(meta) if meta.is_dir() => Some(format!("A directory '{name}' already exists")),
        Ok(_) => Some(format!("A file '{name}' already exists")),
        Err(_) => None,
    }
}

/// Moves the directory to the front of the history, without duplicates.
fn remember_directory(history: &mut Vec<PathBuf>, dir: &Path) {
    history.retain(|path| path != dir);
    history.insert(0, dir.to_owned());
    history.truncate(HISTORY_LIMIT);
}

/// Returns the file with the given name; if there's no such file, the first one.
fn pick_file<'a>(
    files: impl Iterator<Item = &'a PathBuf> + Clone,
    name: Option<&OsStr>,
) -> Option<&'a PathBuf> {
    files
        .clone()
        .find(|path| path.file_name() == name)
        .or_else(|| files.clone().next())
}

/// The visible file which follows `current` in the list of all files; if there's
/// none, the last one which precedes it.
fn closest_file<'a>(
    files: &[PathBuf],
    current: &Path,
    visible: &[&'a PathBuf],
) -> Option<&'a PathBuf> {
    let position = |path: &Path| files.iter().position(|file| file == path);
    let current = position(current);

    visible
        .iter()
        .find(|path| position(path) > current)
        .or(visible.last())
        .copied()
}

/// Index of the file to select, `None` if the list is empty. Stops at both ends.
fn moved_index(current: Option<usize>, count: usize, step: Move) -> Option<usize> {
    let last = count.checked_sub(1)?;

    Some(match (step, current) {
        (Move::First, _) | (Move::Next, None) => 0,
        (Move::Last, _) | (Move::Previous, None) => last,
        (Move::Next, Some(index)) => (index + 1).min(last),
        (Move::Previous, Some(index)) => index.saturating_sub(1),
    })
}

/// Size of a rectangle after the given number of quarter turns.
fn turned(size: egui::Vec2, turns: u8) -> egui::Vec2 {
    if turns % 2 == 1 {
        egui::vec2(size.y, size.x)
    } else {
        size
    }
}

/// Scroll offset along one axis after moving by `delta`.
fn scrolled_offset(stored: f32, delta: f32, max: f32) -> f32 {
    // Also keeps the offset while an image is loading.
    if delta == 0.0 || max <= 0.0 {
        return stored;
    }

    (stored + delta).clamp(0.0, max)
}

/// Scroll offset along one axis which puts `point`, a fraction of the image's
/// size, in the middle of the view, as far as the image allows.
fn centering_offset(point: f32, size: f32, view: f32) -> f32 {
    (point * size - view / 2.0).clamp(0.0, (size - view).max(0.0))
}

/// Whether an image of this size needs scrolling. Scaling to the view can exceed
/// it by a rounding error, so differences below half a point don't count.
fn overflows(size: egui::Vec2, view: egui::Vec2) -> bool {
    size.x > view.x + 0.5 || size.y > view.y + 0.5
}

/// Vertical movements of the mouse wheel, in lines; positive is upwards.
fn wheel_lines(events: &[egui::Event]) -> Vec<f32> {
    events
        .iter()
        .filter_map(|event| match event {
            // Ctrl + wheel means zooming.
            egui::Event::MouseWheel {
                unit,
                delta,
                modifiers,
                ..
            } if !modifiers.command => Some(match unit {
                egui::MouseWheelUnit::Point => delta.y / POINTS_PER_LINE,
                egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => delta.y,
            }),
            _ => None,
        })
        .collect()
}

/// Adds up wheel movements; a whole line gives one move.
fn wheel_move(total: &mut f32, lines: f32) -> Option<Move> {
    // Changing direction starts over.
    if *total * lines < 0.0 {
        *total = 0.0;
    }
    *total += lines;

    if total.abs() < 1.0 {
        return None;
    }
    let step = if *total < 0.0 {
        Move::Next
    } else {
        Move::Previous
    };
    *total = 0.0;

    Some(step)
}

/// Scroll offset which puts the row in the middle of the view, as far as the list allows.
fn centered_offset(index: usize, count: usize, row: f32, view: f32) -> f32 {
    let max = (count as f32 * row - view).max(0.0);

    ((index as f32 + 0.5) * row - view / 2.0).clamp(0.0, max)
}

fn is_dotted(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.as_encoded_bytes().starts_with(b"."))
}

/// Splits a list like "jpg, .PNG gif" into lowercase extensions without dots.
fn parse_extensions(list: &str) -> Vec<String> {
    list.split(|c: char| c == ',' || c.is_whitespace())
        .map(|ext| ext.trim_start_matches('.').to_lowercase())
        .filter(|ext| !ext.is_empty())
        .collect()
}

fn has_extension(path: &Path, extensions: &[String]) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| extensions.contains(&ext.to_lowercase()))
}

/// Returns paths of subdirectories and files of the directory, both sorted by name.
fn list_directory(dir: &Path) -> io::Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let mut directories = Vec::new();
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            directories.push(path);
        } else if path.is_file() {
            files.push(path);
        }
    }
    directories.sort();
    files.sort();

    Ok((directories, files))
}

impl eframe::App for Application {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.usage.muted = ctx.input(|i| i.events.iter().any(is_key_repeat));
        self.keys(ctx);
        self.usage.muted = false;
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        storage.set_string(SHOW_DOTTED_KEY, self.show_dotted.to_string());
        storage.set_string(EXTENSIONS_KEY, self.extensions.clone());
        storage.set_string(ORIGINAL_SIZE_KEY, self.original_size.to_string());
        storage.set_string(DIRECTORY_ROWS_KEY, self.directory_rows.to_string());
        storage.set_string(CACHE_LIMIT_KEY, self.cache_limit_mb.to_string());
        storage.set_string(SORT_BY_KEY, self.sort_by.label().to_owned());
        storage.set_string(SORT_ASCENDING_KEY, self.sort_ascending.to_string());
        eframe::set_value(storage, ROTATIONS_KEY, &self.rotations);
        storage.set_string(SHOW_OVERLAY_KEY, self.show_overlay.to_string());
        storage.set_string(SKIP_EMPTY_KEY, self.skip_empty.to_string());
        storage.set_string(NEXT_AFTER_MARK_KEY, self.next_after_mark.to_string());
        storage.set_string(SCROLL_STEP_KEY, self.scroll_step.to_string());
        storage.set_string(SHIFT_SCROLL_STEP_KEY, self.shift_scroll_step.to_string());
        storage.set_string(CTRL_SCROLL_STEP_KEY, self.ctrl_scroll_step.to_string());
        storage.set_string(
            CTRL_SHIFT_SCROLL_STEP_KEY,
            self.ctrl_shift_scroll_step.to_string(),
        );
        eframe::set_value(storage, SELECTED_KEY, &self.selected);
        storage.set_string(
            LAST_DIR_KEY,
            self.current_dir.to_string_lossy().into_owned(),
        );
        eframe::set_value(storage, HISTORY_KEY, &self.history);
        eframe::set_value(storage, MARKED_KEY, &self.marks.files);
        eframe::set_value(storage, MARK_UNDO_KEY, &self.marks.undo);
        storage.set_string(FILTER_KEY, self.filter.label().to_owned());
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
        self.keep_copy(ui.ctx());
    }

    /// Called after the last save to disk.
    fn on_exit(&mut self) {
        let state = self.state();
        if let Some(recovery) = &mut self.recovery
            && let Err(err) = recovery.write(state)
        {
            error!("Can't write the final state: {err}");
        }
    }
}

impl Application {
    /// Handles the keyboard and pasting.
    fn keys(&mut self, ctx: &egui::Context) {
        // The confirmation handles its keys itself.
        if self.trash_request.is_some() || self.new_directory.is_some() {
            return;
        }

        // F1 works also while typing; other keys are blocked by the help window.
        if ctx.input(|i| i.key_pressed(Key::F1)) {
            self.show_help = !self.show_help;
            if self.show_help {
                self.usage.record(Feature::Help);
            }
        }
        if self.show_help {
            return;
        }

        // Letters typed into a text field are not shortcuts.
        if ctx.egui_wants_keyboard_input() {
            return;
        }

        let pasted: Vec<String> = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(|event| match event {
                    egui::Event::Paste(text) => Some(text.clone()),
                    _ => None,
                })
                .collect()
        });
        for text in pasted {
            self.paste(&text);
        }

        if ctx.input(|i| i.key_pressed(Key::C)) {
            self.show_config = !self.show_config;
            if self.show_config {
                self.usage.record(Feature::Configuration);
            }
        }

        if self.show_config {
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.show_config = false;
            }
        } else {
            self.plugin_shortcuts(ctx);

            if ctx.input(|i| i.key_pressed(Key::L)) {
                self.show_files = !self.show_files;
                self.usage.record(Feature::SidePanel);
            }

            if ctx.input(|i| i.key_pressed(Key::H)) {
                // A closed panel opens with the history.
                self.show_history = !(self.show_files && self.show_history);
                self.show_files = true;
                if self.show_history {
                    self.usage.record(Feature::HistoryPanel);
                }
            }

            // Escape closes the history first.
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                if is_fullscreen(ctx) && !(self.show_files && self.show_history) {
                    self.toggle_fullscreen(ctx);
                } else {
                    self.show_history = false;
                }
            }

            // Left is three quarters clockwise.
            for (key, quarters) in [(Key::CloseBracket, 3), (Key::OpenBracket, 1)] {
                if ctx.input(|i| i.key_pressed(key) && i.modifiers.is_none()) {
                    self.rotate(quarters);
                }
            }

            if ctx.input(|i| i.key_pressed(Key::I) && i.modifiers.is_none()) {
                self.show_overlay = !self.show_overlay;
                self.usage.record(Feature::Overlay);
            }

            if ctx.input(|i| i.key_pressed(Key::F) && i.modifiers.is_none()) {
                if !is_fullscreen(ctx) {
                    self.usage.record(Feature::FullscreenKey);
                }
                self.toggle_fullscreen(ctx);
            }

            let (pressed, modifiers) = ctx.input(|i| (i.key_pressed(Key::S), i.modifiers));
            if pressed && !modifiers.command && !modifiers.alt {
                self.usage.record(if modifiers.shift {
                    Feature::SortOrderKey
                } else {
                    Feature::SortKey
                });
                if modifiers.shift {
                    self.set_order(self.sort_by, !self.sort_ascending);
                } else {
                    self.set_order(self.sort_by.next(), self.sort_ascending);
                }
            }

            let (pressed, modifiers) = ctx.input(|i| (i.key_pressed(Key::M), i.modifiers));
            if pressed && !modifiers.command && !modifiers.alt {
                if modifiers.shift {
                    self.usage.record(Feature::FilterKey);
                    self.set_filter(self.filter.next());
                } else {
                    if self.path.is_some() {
                        self.usage.record(Feature::Mark);
                    }
                    self.toggle_mark();
                }
            }

            let (u, z, modifiers) =
                ctx.input(|i| (i.key_pressed(Key::U), i.key_pressed(Key::Z), i.modifiers));
            if (u && !modifiers.command || z && modifiers.command) && !modifiers.alt {
                self.usage.record(Feature::UndoMarksKey);
                self.undo_marks();
            }

            let (pressed, modifiers) = ctx.input(|i| (i.key_pressed(Key::Delete), i.modifiers));
            if pressed && modifiers.is_none() {
                self.trash_request = self.path.clone().map(|path| vec![path]);
                if self.trash_request.is_some() {
                    self.usage.record(Feature::TrashKey);
                }
            }

            if is_fullscreen(ctx) {
                self.scroll_with_keys(ctx);
            }
            for (key, step) in MOVE_KEYS {
                if ctx.input(|i| i.key_pressed(key)) {
                    self.usage.record(match step {
                        Move::Next => Feature::NextImageKey,
                        Move::Previous => Feature::PreviousImageKey,
                        Move::First => Feature::FirstImageKey,
                        Move::Last => Feature::LastImageKey,
                    });
                    self.move_selection(step);
                }
            }

            if ctx.input(|i| i.key_pressed(Key::X)) {
                self.original_size = false;
                self.usage.record(Feature::FitKey);
            }

            if ctx.input(|i| i.key_pressed(Key::Z) && !i.modifiers.command) {
                self.original_size = true;
                self.usage.record(Feature::OriginalSizeKey);
            }
        }
    }

    fn draw(&mut self, ui: &mut egui::Ui) {
        let previous = self.hovered.take();
        self.finish_plugins(ui.ctx());

        if let Some(path) = &self.path {
            self.cache.used(image_uri(path, self.original_size));
        }
        self.cache.trim(ui.ctx(), self.cache_limit_mb * MEGABYTE);

        if self.show_help {
            self.help(ui.ctx());
        }
        self.confirm_trash(ui.ctx());
        self.new_directory_widget(ui.ctx());

        if self.show_config {
            egui::CentralPanel::default().show(ui, |ui| self.config(ui));
            return;
        }

        if self.show_files {
            egui::Panel::left("files")
                .resizable(true)
                .default_size(250.0)
                .show(ui, |ui| {
                    // Under everything else, so that it menus the gaps between widgets.
                    let mut new_directory = None;
                    ui.interact(
                        ui.max_rect(),
                        ui.scope_id().with("panel menu"),
                        egui::Sense::click(),
                    )
                    .context_menu(|ui| new_directory_item(ui, &mut new_directory));
                    if let Some(position) = new_directory {
                        self.start_new_directory(position);
                    }

                    if self.show_history {
                        self.history(ui);
                        return;
                    }

                    // Below the lists; added first to reserve the space.
                    egui::Panel::bottom("sort controls").show(ui, |ui| self.sort_controls(ui));

                    self.current_directory(ui);
                    ui.separator();
                    self.directory_list(ui);
                    ui.separator();
                    self.file_list(ui);
                });
        }

        if self.checked != self.path {
            self.check_image(ui.ctx());
        }

        let mut moves = Vec::new();

        let mut frame = egui::Frame::central_panel(ui.style());
        if is_fullscreen(ui.ctx()) {
            // The image reaches the edges of the screen.
            frame.inner_margin = egui::Margin::ZERO;
        }
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            if ui.rect_contains_pointer(ui.max_rect()) {
                self.hovered = Some(Area::Files);
            }

            match self.path.clone() {
                Some(path) => {
                    let load;
                    (moves, load) = self.image(ui, &path);
                    let overlay = self.show_overlay.then(|| self.overlay(ui, &path));
                    match load {
                        Ok(true) => {}
                        Ok(false) => loading_spinner(ui, overlay),
                        Err(err) => load_error(ui, overlay, &err),
                    }
                }
                None => {
                    let response = ui.interact(
                        ui.max_rect(),
                        ui.scope_id().with("no image"),
                        egui::Sense::click(),
                    );
                    self.image_menu(&response);
                    ui.centered_and_justified(|ui| ui.label("No image selected"));
                }
            }
        });

        for step in moves {
            self.usage.record(Feature::WheelMove);
            self.move_selection(step);
            ui.ctx().request_repaint();
        }

        self.load_ahead(ui.ctx());

        if let Some(area) = self.hovered
            && previous != Some(area)
        {
            self.refresh(area, ui.ctx());
        }
    }
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn moving_files() {
        let base = std::env::temp_dir().join(format!("iv-move-{}", std::process::id()));
        let (src, dst) = (base.join("src"), base.join("dst"));
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&dst).unwrap();
        let (a, b) = (src.join("a.jpg"), dst.join("a.jpg"));
        std::fs::write(&a, "a").unwrap();

        transfer(Transfer::Move, &a, &b).unwrap();
        assert!(!a.exists() && b.exists());

        // An existing file is not overwritten.
        std::fs::write(&a, "other").unwrap();
        let err = transfer(Transfer::Move, &a, &b).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "a");
        assert!(a.exists());

        // Copying and linking keep the original.
        let sub = base.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let copy = sub.join("a.jpg");
        transfer(Transfer::Copy, &a, &copy).unwrap();
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), "other");
        let link = dst.join("b.jpg");
        std::fs::rename(&a, src.join("b.jpg")).unwrap();
        transfer(Transfer::Link, &src.join("b.jpg"), &link).unwrap();
        assert_eq!(
            std::fs::read_link(&link).unwrap(),
            Path::new("../src/b.jpg")
        );
        assert_eq!(std::fs::read_to_string(&link).unwrap(), "other");
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn relative_paths() {
        let rel = |base, target| relative_path(Path::new(base), Path::new(target));
        assert_eq!(rel("/a/b", "/a/c/x.jpg"), Path::new("../c/x.jpg"));
        assert_eq!(rel("/a", "/a/c/x.jpg"), Path::new("c/x.jpg"));
        assert_eq!(rel("/a/b/c", "/x.jpg"), Path::new("../../../x.jpg"));
    }

    #[test]
    fn recovery() {
        let root = std::env::temp_dir().join(format!("iv-test-{}", std::process::id()));
        let deep = root.join("favorite/temporary");
        std::fs::create_dir_all(&deep).unwrap();

        std::fs::remove_dir(&deep).unwrap();
        assert!(is_gone(&list_directory(&deep).unwrap_err()));
        assert_eq!(listable_ancestor(&deep), Some(root.join("favorite")));

        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(listable_ancestor(&deep), Some(std::env::temp_dir()));
        assert_eq!(listable_ancestor(Path::new("/")), None);
    }

    #[test]
    fn moving_selection() {
        assert_eq!(moved_index(Some(1), 3, Move::Next), Some(2));
        assert_eq!(moved_index(Some(2), 3, Move::Next), Some(2));
        assert_eq!(moved_index(Some(0), 3, Move::Previous), Some(0));
        assert_eq!(moved_index(None, 3, Move::Next), Some(0));
        assert_eq!(moved_index(None, 3, Move::Previous), Some(2));
        assert_eq!(moved_index(Some(1), 3, Move::First), Some(0));
        assert_eq!(moved_index(Some(1), 3, Move::Last), Some(2));
        assert_eq!(moved_index(None, 0, Move::Last), None);
    }

    #[test]
    fn closest_visible_file() {
        let files = ["a", "b", "c", "d"].map(PathBuf::from);
        let [a, b, c, d] = &files;
        let closest = |current: &PathBuf, visible: &[_]| closest_file(&files, current, visible);

        assert_eq!(closest(b, &[a, c, d]), Some(c));
        assert_eq!(closest(d, &[a, b]), Some(b));
        assert_eq!(closest(a, &[]), None);
    }

    #[test]
    fn unknown_format_is_readable() {
        // As egui_extras returns it for a file which is not an image.
        let unknown = egui::load::LoadError::FormatNotSupported {
            detected_format: Some("`Unknown`".to_owned()),
        };
        let err = egui::load::LoadError::Loading(unknown.to_string());
        assert_eq!(error_text(&err), "Unrecognized image format");

        let err = egui::load::LoadError::Loading("Format error decoding Jpeg".to_owned());
        assert_eq!(error_text(&err), "Format error decoding Jpeg");
    }

    #[test]
    fn overlay() {
        assert_eq!(overlay_position(Some(0), 12), "1/12");
        assert_eq!(overlay_position(None, 0), "-/0");
    }

    #[test]
    fn memory_size() {
        let meminfo = "MemTotal:       16318412 kB\nMemFree:         123 kB\n";
        assert_eq!(total_memory(meminfo), Some(16318412 * 1024));
        assert_eq!(total_memory("MemFree: 123 kB\n"), None);
    }

    #[test]
    fn turned_sizes() {
        let size = egui::vec2(3.0, 2.0);
        assert_eq!(turned(size, 0), size);
        assert_eq!(turned(size, 1), egui::vec2(2.0, 3.0));
        assert_eq!(turned(size, 2), size);
        assert_eq!(turned(size, 3), egui::vec2(2.0, 3.0));
    }

    #[test]
    fn filters() {
        let shown = |filter: Filter| [true, false].map(|marked| filter.accepts(marked));

        assert_eq!(shown(Filter::All), [true, true]);
        assert_eq!(shown(Filter::Marked), [true, false]);
        assert_eq!(shown(Filter::Unmarked), [false, true]);
        for filter in Filter::ALL {
            assert_eq!(Filter::from_label(filter.label()), Some(filter));
            assert_eq!(filter.next().next().next(), filter);
        }
    }

    #[test]
    fn wheel() {
        let mut total = 0.0;
        assert_eq!(wheel_move(&mut total, -1.0), Some(Move::Next));
        assert_eq!(wheel_move(&mut total, 3.0), Some(Move::Previous));
        assert_eq!(wheel_move(&mut total, -0.5), None);
        assert_eq!(wheel_move(&mut total, -0.5), Some(Move::Next));
        assert_eq!(wheel_move(&mut total, -0.75), None);
        assert_eq!(wheel_move(&mut total, 0.5), None);
    }

    #[test]
    fn scaled_images_fit() {
        let view = egui::vec2(1029.0, 757.0);
        for width in (800..6000).step_by(7) {
            for height in (600..4000).step_by(11) {
                let size = egui::ImageSize {
                    maintain_aspect_ratio: true,
                    max_size: view,
                    fit: egui::ImageFit::Original { scale: 1.0 },
                }
                .calc_size(view, egui::vec2(width as f32, height as f32));
                assert!(!overflows(size, view), "{width}x{height}");
            }
        }
        assert!(overflows(view + egui::vec2(1.0, 0.0), view));
    }

    #[test]
    fn keyboard_scrolling() {
        assert_eq!(scrolled_offset(10.0, 50.0, 100.0), 60.0);
        assert_eq!(scrolled_offset(80.0, 50.0, 100.0), 100.0);
        assert_eq!(scrolled_offset(10.0, -50.0, 100.0), 0.0);
        // Nothing to do along this axis.
        assert_eq!(scrolled_offset(300.0, 0.0, 100.0), 300.0);
        assert_eq!(scrolled_offset(300.0, 50.0, 0.0), 300.0);
    }

    #[test]
    fn zooming_at_point() {
        assert_eq!(centering_offset(0.5, 1000.0, 200.0), 400.0);
        // Points near the edges can't reach the middle.
        assert_eq!(centering_offset(0.0, 1000.0, 200.0), 0.0);
        assert_eq!(centering_offset(1.0, 1000.0, 200.0), 800.0);
        assert_eq!(centering_offset(0.3, 100.0, 200.0), 0.0);
    }

    #[test]
    fn skipping_directories() {
        let root = std::env::temp_dir().join(format!("iv-skip-{}", std::process::id()));
        // root/{a.png, x/y/z/{b.png, c.png}, other/}
        let deep = root.join("top/x/y/z");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::create_dir_all(root.join("top/x/.hidden")).unwrap();
        std::fs::create_dir_all(root.join("other")).unwrap();
        std::fs::write(root.join("top/x/y/notes.txt"), "").unwrap();
        std::fs::write(deep.join("b.png"), "").unwrap();
        let png = ["png".to_owned()];

        let down = skip_empty(root.join("top"), false, false, &png);
        assert_eq!(down, deep);
        // "top" has one subdirectory, `root` has two.
        let up = skip_empty(root.join("top/x/y"), true, false, &png);
        assert_eq!(up, root);
        // A shown hidden directory is a second subdirectory.
        let down = skip_empty(root.join("top"), false, true, &png);
        assert_eq!(down, root.join("top/x"));
        // A listed file stops skipping.
        let txt = ["txt".to_owned()];
        let down = skip_empty(root.join("top"), false, false, &txt);
        assert_eq!(down, root.join("top/x/y"));

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn typed_paths() {
        let resolve = |input| resolve_path(input, Path::new("/a/b"), Some(Path::new("/home/u")));

        assert_eq!(resolve("/x/y/"), Path::new("/x/y"));
        assert_eq!(resolve("c/./d"), Path::new("/a/b/c/d"));
        assert_eq!(resolve("../c"), Path::new("/a/c"));
        assert_eq!(resolve("/../.."), Path::new("/"));
        assert_eq!(resolve("~"), Path::new("/home/u"));
        assert_eq!(resolve("~/p"), Path::new("/home/u/p"));
    }

    #[test]
    fn pasted_paths() {
        assert_eq!(pasted_path(" /a/b.jpg\n").as_deref(), Some("/a/b.jpg"));
        assert_eq!(pasted_path("'/a b/c'").as_deref(), Some("/a b/c"));
        assert_eq!(pasted_path("file:///a/b").as_deref(), Some("/a/b"));
        assert_eq!(pasted_path("~/p").as_deref(), Some("~/p"));
        assert_eq!(pasted_path("hello"), None);
        assert_eq!(pasted_path("/a\n/b"), None);
    }

    #[test]
    fn new_directory_names() {
        let root = std::env::temp_dir().join(format!("iv-newdir-{}", std::process::id()));
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("file"), "").unwrap();

        assert_eq!(directory_name_problem(&root, ""), None);
        assert_eq!(directory_name_problem(&root, "fresh"), None);
        assert!(directory_name_problem(&root, "sub").is_some());
        assert!(directory_name_problem(&root, "file").is_some());
        assert!(directory_name_problem(&root, "a/b").is_some());
        assert!(directory_name_problem(&root, "..").is_some());

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn directory_history() {
        let mut history = Vec::new();
        for dir in ["/a", "/b", "/a"] {
            remember_directory(&mut history, Path::new(dir));
        }
        assert_eq!(history, [Path::new("/a"), Path::new("/b")]);

        for i in 0..2 * HISTORY_LIMIT {
            remember_directory(&mut history, Path::new(&format!("/{i}")));
        }
        assert_eq!(history.len(), HISTORY_LIMIT);
        assert_eq!(history[0], Path::new("/199"));
    }

    #[test]
    fn picking_file() {
        let files = [PathBuf::from("/d/a.png"), PathBuf::from("/d/b.png")];
        let pick = |name: Option<&str>| pick_file(files.iter(), name.map(OsStr::new));

        assert_eq!(pick(Some("b.png")), Some(&files[1]));
        assert_eq!(pick(Some("gone.png")), Some(&files[0]));
        assert_eq!(pick(None), Some(&files[0]));
        assert_eq!(pick_file([].iter(), None), None);
    }

    #[test]
    fn scroll_offset() {
        // 100 rows of height 10, 50 visible units.
        assert_eq!(centered_offset(0, 100, 10.0, 50.0), 0.0);
        assert_eq!(centered_offset(40, 100, 10.0, 50.0), 380.0);
        assert_eq!(centered_offset(99, 100, 10.0, 50.0), 950.0);
        // A list shorter than the view never scrolls.
        assert_eq!(centered_offset(2, 3, 10.0, 50.0), 0.0);
    }

    #[test]
    fn extensions() {
        let list = parse_extensions(" .JPG,png  gif,, ");
        assert_eq!(list, ["jpg", "png", "gif"]);

        assert!(has_extension(Path::new("a.Jpg"), &list));
        assert!(!has_extension(Path::new("a.txt"), &list));
        assert!(!has_extension(Path::new("png"), &list));
    }
}
