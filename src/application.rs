use egui::Key;
use egui::ViewportCommand;
use log::error;
use std::io;
use std::ops::RangeInclusive;
use std::path::Path;
use std::path::PathBuf;

const SHOW_DOTTED_KEY: &str = "show_dotted";
const EXTENSIONS_KEY: &str = "extensions";
const ORIGINAL_SIZE_KEY: &str = "original_size";
const DIRECTORY_ROWS_KEY: &str = "directory_rows";
const DEFAULT_DIRECTORY_ROWS: usize = 10;
const DIRECTORY_ROWS_RANGE: RangeInclusive<usize> = 1..=50;
const DEFAULT_EXTENSIONS: &str = "jpg, jpeg, png, gif";

pub struct Application {
    path: Option<PathBuf>,
    current_dir: PathBuf,
    directories: Vec<PathBuf>,
    files: Vec<PathBuf>,
    show_files: bool,
    show_config: bool,
    show_dotted: bool,
    /// Extensions as typed by the user, see `parse_extensions`.
    extensions: String,
    /// Show images pixel for pixel instead of scaling them down to the view.
    original_size: bool,
    /// Height of the directory list, in rows.
    directory_rows: usize,
}

impl Application {
    pub fn new(cc: &eframe::CreationContext<'_>, path: Option<PathBuf>) -> Self {
        egui_extras::install_image_loaders(&cc.egui_ctx);

        // A directory is listed; a file is shown along with its siblings.
        let (dir, path) = match path {
            Some(path) if path.is_dir() => (path, None),
            Some(path) => (
                path.parent().map(Path::to_path_buf).unwrap_or_default(),
                Some(path),
            ),
            None => (std::env::current_dir().unwrap_or_default(), None),
        };

        let (directories, files) = list_directory(&dir).unwrap_or_else(|err| {
            error!("Can't list '{}': {err}", dir.display());
            Default::default()
        });

        let show_dotted = cc
            .storage
            .and_then(|storage| storage.get_string(SHOW_DOTTED_KEY))
            .is_none_or(|value| value == "true");

        let extensions = cc
            .storage
            .and_then(|storage| storage.get_string(EXTENSIONS_KEY))
            .unwrap_or_else(|| DEFAULT_EXTENSIONS.to_owned());

        let original_size = cc
            .storage
            .and_then(|storage| storage.get_string(ORIGINAL_SIZE_KEY))
            .is_some_and(|value| value == "true");

        let directory_rows = cc
            .storage
            .and_then(|storage| storage.get_string(DIRECTORY_ROWS_KEY))
            .and_then(|value| value.parse().ok())
            .unwrap_or(DEFAULT_DIRECTORY_ROWS)
            .clamp(*DIRECTORY_ROWS_RANGE.start(), *DIRECTORY_ROWS_RANGE.end());

        Self {
            path,
            current_dir: dir,
            directories,
            files,
            show_files: true,
            show_config: false,
            show_dotted,
            extensions,
            original_size,
            directory_rows,
        }
    }

    /// Lists another directory; on error the current one is kept.
    fn change_directory(&mut self, dir: PathBuf) {
        match list_directory(&dir) {
            Ok((directories, files)) => {
                self.current_dir = dir;
                self.directories = directories;
                self.files = files;
                self.path = None;
            }
            Err(err) => error!("Can't list '{}': {err}", dir.display()),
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
        let row_height = ui.text_style_height(&egui::TextStyle::Body);
        let rows = self.directory_rows as f32;
        // The same height no matter how many directories there are.
        let height = rows * row_height + (rows - 1.0) * ui.spacing().item_spacing.y;

        egui::ScrollArea::vertical()
            .id_salt(("directories", &self.current_dir))
            .max_height(height)
            .min_scrolled_height(height)
            .auto_shrink(false)
            .show_rows(ui, row_height, directories.len(), |ui, rows| {
                for &path in &directories[rows] {
                    let name = if Some(path) == parent {
                        "..".into()
                    } else {
                        path.file_name().unwrap_or_default().to_string_lossy()
                    };
                    // A label rather than a button, to keep the row height.
                    let label = egui::Label::new(name)
                        .truncate()
                        .selectable(false)
                        .sense(egui::Sense::click());

                    if ui.add(label).clicked() {
                        clicked = Some(path.to_path_buf());
                    }
                }
            });

        if let Some(dir) = clicked {
            self.change_directory(dir);
        }
    }

    fn file_list(&mut self, ui: &mut egui::Ui) {
        let extensions = parse_extensions(&self.extensions);
        let files: Vec<&PathBuf> = self
            .files
            .iter()
            .filter(|path| self.show_dotted || !is_dotted(path))
            .filter(|path| has_extension(path, &extensions))
            .collect();
        let height = ui.spacing().interact_size.y;

        egui::ScrollArea::vertical()
            .id_salt(("files", &self.current_dir))
            .auto_shrink(false)
            .show_rows(ui, height, files.len(), |ui, rows| {
                for &path in &files[rows] {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    let selected = self.path.as_ref() == Some(path);
                    let button = egui::Button::selectable(selected, name).truncate();

                    if ui.add(button).clicked() {
                        self.path = Some(path.clone());
                    }
                }
            });
    }

    fn image(&self, ui: &mut egui::Ui, path: &Path) {
        let view = ui.available_size();
        // One image pixel per screen pixel, also on HiDPI screens.
        let scale = 1.0 / ui.ctx().pixels_per_point();
        let mut image =
            egui::Image::new(format!("file://{}", path.display())).fit_to_original_size(scale);
        if !self.original_size {
            // Limits only images larger than the view, smaller ones are not scaled up.
            image = image.max_size(view);
        }

        egui::ScrollArea::both()
            .id_salt(path)
            .auto_shrink(false)
            .show(ui, |ui| {
                let size = image.load_and_calc_size(ui, view).unwrap_or(view);
                let (area, _) = ui.allocate_exact_size(size.max(view), egui::Sense::hover());
                ui.put(egui::Rect::from_center_size(area.center(), size), image);
            });
    }

    fn config(&mut self, ui: &mut egui::Ui) {
        ui.heading("Configuration");
        ui.separator();
        ui.checkbox(&mut self.show_dotted, "Show dotted files");
        ui.label("Supported extensions (comma separated):");
        ui.text_edit_singleline(&mut self.extensions);
        if ui.button("Restore default extensions").clicked() {
            self.extensions = DEFAULT_EXTENSIONS.to_owned();
        }
        ui.horizontal(|ui| {
            ui.label("Directory list height (rows):");
            ui.add(egui::DragValue::new(&mut self.directory_rows).range(DIRECTORY_ROWS_RANGE));
        });
        ui.separator();

        if ui.button("Close").clicked() {
            self.show_config = false;
        }
    }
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
        // Letters typed into a text field are not shortcuts.
        if ctx.egui_wants_keyboard_input() {
            return;
        }

        if ctx.input(|i| i.key_pressed(Key::Q)) {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }

        if ctx.input(|i| i.key_pressed(Key::C)) {
            self.show_config = !self.show_config;
        }

        if self.show_config {
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.show_config = false;
            }
        } else {
            if ctx.input(|i| i.key_pressed(Key::L)) {
                self.show_files = !self.show_files;
            }

            if ctx.input(|i| i.key_pressed(Key::S)) {
                self.original_size = !self.original_size;
            }
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        storage.set_string(SHOW_DOTTED_KEY, self.show_dotted.to_string());
        storage.set_string(EXTENSIONS_KEY, self.extensions.clone());
        storage.set_string(ORIGINAL_SIZE_KEY, self.original_size.to_string());
        storage.set_string(DIRECTORY_ROWS_KEY, self.directory_rows.to_string());
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if self.show_config {
            egui::CentralPanel::default().show(ui, |ui| self.config(ui));
            return;
        }

        if self.show_files {
            egui::Panel::left("files")
                .resizable(true)
                .default_size(250.0)
                .show(ui, |ui| {
                    let current = self.current_dir.display().to_string();
                    ui.add(egui::Label::new(egui::RichText::new(current).strong()).truncate());
                    ui.separator();
                    self.directory_list(ui);
                    ui.separator();
                    self.file_list(ui);
                });
        }

        egui::CentralPanel::default().show(ui, |ui| match &self.path {
            Some(path) => self.image(ui, path),
            None => {
                ui.centered_and_justified(|ui| ui.label("No image selected"));
            }
        });
    }
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn extensions() {
        let list = parse_extensions(" .JPG,png  gif,, ");
        assert_eq!(list, ["jpg", "png", "gif"]);

        assert!(has_extension(Path::new("a.Jpg"), &list));
        assert!(!has_extension(Path::new("a.txt"), &list));
        assert!(!has_extension(Path::new("png"), &list));
    }
}
