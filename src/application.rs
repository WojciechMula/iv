use egui::Key;
use egui::ViewportCommand;
use log::error;
use std::io;
use std::path::Path;
use std::path::PathBuf;

const SHOW_DOTTED_KEY: &str = "show_dotted";

pub struct Application {
    path: Option<PathBuf>,
    files: Vec<PathBuf>,
    show_files: bool,
    show_config: bool,
    show_dotted: bool,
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

        let files = list_files(&dir).unwrap_or_else(|err| {
            error!("Can't list '{}': {err}", dir.display());
            Vec::new()
        });

        let show_dotted = cc
            .storage
            .and_then(|storage| storage.get_string(SHOW_DOTTED_KEY))
            .is_none_or(|value| value == "true");

        Self {
            path,
            files,
            show_files: true,
            show_config: false,
            show_dotted,
        }
    }

    fn file_list(&mut self, ui: &mut egui::Ui) {
        let files: Vec<&PathBuf> = self
            .files
            .iter()
            .filter(|path| self.show_dotted || !is_dotted(path))
            .collect();
        let height = ui.spacing().interact_size.y;

        egui::ScrollArea::vertical().auto_shrink(false).show_rows(
            ui,
            height,
            files.len(),
            |ui, rows| {
                for &path in &files[rows] {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    let selected = self.path.as_ref() == Some(path);
                    let button = egui::Button::selectable(selected, name).truncate();

                    if ui.add(button).clicked() {
                        self.path = Some(path.clone());
                    }
                }
            },
        );
    }

    fn config(&mut self, ui: &mut egui::Ui) {
        ui.heading("Configuration");
        ui.separator();
        ui.checkbox(&mut self.show_dotted, "Show dotted files");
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

/// Returns sorted paths of files in the directory, subdirectories are skipped.
fn list_files(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_file() {
            files.push(path);
        }
    }
    files.sort();

    Ok(files)
}

impl eframe::App for Application {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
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
        } else if ctx.input(|i| i.key_pressed(Key::L)) {
            self.show_files = !self.show_files;
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        storage.set_string(SHOW_DOTTED_KEY, self.show_dotted.to_string());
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
                .show(ui, |ui| self.file_list(ui));
        }

        egui::CentralPanel::default().show(ui, |ui| {
            ui.centered_and_justified(|ui| match &self.path {
                Some(path) => {
                    let uri = format!("file://{}", path.display());
                    ui.add(egui::Image::new(uri).shrink_to_fit());
                }
                None => {
                    ui.label("No image selected");
                }
            });
        });
    }
}
