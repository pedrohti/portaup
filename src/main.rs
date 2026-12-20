#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod install;
mod source;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};

use eframe::egui::{self, Color32, RichText};
use serde::{Deserialize, Serialize};

use source::{Latest, Repo};

#[derive(Serialize, Deserialize, Clone)]
struct App {
    url: String,
    name: String,
    /// Regex no nome do arquivo do release; vazio = escolha automática.
    filter: String,
    prerelease: bool,
    dir: PathBuf,
    /// Executável relativo a `dir`, detectado na primeira instalação.
    exe: String,
    installed: Option<String>,
    /// Último pré-lançamento instalado, numa pasta ao lado da principal (ver `pre_dir`).
    #[serde(default)]
    pre_installed: Option<String>,
}

/// Versões longas (hash de commit, nome de build) não empurram as outras colunas para fora da janela.
fn short(tag: &str) -> String {
    if tag.chars().count() <= 24 { tag.to_string() } else { format!("{}…", tag.chars().take(23).collect::<String>()) }
}

/// "D:\Apps\PCSX2" + "v2.9.1" => "D:\Apps\PCSX2 (pre-release v2.9.1)". Nova pasta a cada versão.
fn pre_dir(app: &App, tag: &str) -> PathBuf {
    let tag: String = tag.chars().map(|c| if r#"<>:"/\|?*"#.contains(c) { '-' } else { c }).collect();
    let base = app.dir.file_name().map_or(app.name.clone(), |n| n.to_string_lossy().into_owned());
    app.dir.with_file_name(format!("{base} (pre-release {})", tag.trim()))
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Config {
    apps: Vec<App>,
    /// Pastas onde novos apps ganham uma subpasta com o nome do app.
    folders: Vec<PathBuf>,
    /// Versões antigas tinham uma pasta só; vira a primeira de `folders` ao carregar.
    #[serde(skip_serializing)]
    base_dir: Option<PathBuf>,
    github_token: String,
}

impl Default for Config {
    fn default() -> Self {
        Self { apps: Vec::new(), folders: Vec::new(), base_dir: None, github_token: String::new() }
    }
}

fn config_path() -> PathBuf {
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default().join("portaup").join("config.json")
}

impl Config {
    fn load() -> Self {
        Self::parse(&std::fs::read_to_string(config_path()).unwrap_or_default())
    }

    fn parse(json: &str) -> Self {
        let mut cfg: Self = serde_json::from_str(json).unwrap_or_default();
        if let Some(d) = cfg.base_dir.take()
            && !cfg.folders.contains(&d)
        {
            cfg.folders.insert(0, d);
        }
        if cfg.folders.is_empty() {
            let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default();
            cfg.folders.push(local.join("Programs"));
        }
        cfg
    }

    fn save(&self) -> Result<(), String> {
        let path = config_path();
        std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
        // Grava em outro arquivo e renomeia: uma queda no meio não apaga a lista de apps.
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self).unwrap()).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
    }
}

#[derive(Default)]
enum Status {
    #[default]
    Idle,
    Busy(String),
    Error(String),
}

#[derive(Default)]
struct State {
    latest: Option<Latest>,
    status: Status,
}

enum Msg {
    Checked(String, Result<Latest, String>),
    Progress(String, f32),
    Installed(String, String, bool, Result<String, String>),
}

enum Action {
    Check(usize),
    Install(usize),
    InstallPre(usize),
    Remove(usize),
    MarkCurrent(usize),
    Save,
}

struct Ui {
    cfg: Config,
    state: HashMap<String, State>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    ctx: egui::Context,
    new_url: String,
    new_filter: String,
    new_prerelease: bool,
    /// Índice em `cfg.folders`; `None` = `new_custom`.
    new_folder: Option<usize>,
    /// Pasta do app escolhida só para este item; não entra na lista de pastas.
    new_custom: Option<PathBuf>,
    message: Option<(String, bool)>,
}

impl Ui {
    fn new(ctx: egui::Context) -> Self {
        let (tx, rx) = channel();
        let mut ui = Self {
            cfg: Config::load(),
            state: HashMap::new(),
            tx,
            rx,
            ctx,
            new_url: String::new(),
            new_filter: String::new(),
            new_prerelease: false,
            new_folder: Some(0),
            new_custom: None,
            message: None,
        };
        for i in 0..ui.cfg.apps.len() {
            ui.check(i);
        }
        ui
    }

    fn save(&mut self) {
        if let Err(e) = self.cfg.save() {
            self.message = Some((format!("Não consegui salvar a configuração: {e}"), true));
        }
    }

    fn check(&mut self, i: usize) {
        let app = self.cfg.apps[i].clone();
        let (tx, ctx, token) = (self.tx.clone(), self.ctx.clone(), self.cfg.github_token.clone());
        self.state.entry(app.url.clone()).or_default().status = Status::Busy("verificando...".into());
        std::thread::spawn(move || {
            let r = Repo::parse(&app.url).and_then(|r| r.latest(&app.filter, app.prerelease, &token));
            let _ = tx.send(Msg::Checked(app.url, r));
            ctx.request_repaint();
        });
    }

    fn install(&mut self, i: usize, pre: bool) {
        let app = self.cfg.apps[i].clone();
        let st = self.state.entry(app.url.clone()).or_default();
        let channel = st.latest.as_ref().and_then(|l| if pre { l.pre.clone() } else { l.stable.clone() });
        let Some((tag, asset)) = channel else { return };
        let dir = if pre { pre_dir(&app, &tag) } else { app.dir.clone() };
        if matches!(st.status, Status::Busy(_)) {
            return;
        }
        st.status = Status::Busy("baixando...".into());
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let progress = |p: f32| {
                let _ = tx.send(Msg::Progress(app.url.clone(), p));
                ctx.request_repaint();
            };
            let r = install::install(&asset, &dir, &app.exe, &app.name, &progress);
            let _ = tx.send(Msg::Installed(app.url, tag, pre, r));
            ctx.request_repaint();
        });
    }

    fn handle_messages(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Checked(url, r) => {
                    let st = self.state.entry(url).or_default();
                    match r {
                        Ok(latest) => (st.latest, st.status) = (Some(latest), Status::Idle),
                        Err(e) => st.status = Status::Error(e),
                    }
                }
                Msg::Progress(url, p) => {
                    self.state.entry(url).or_default().status = Status::Busy(format!("baixando {:.0}%", p * 100.0));
                }
                Msg::Installed(url, tag, pre, r) => {
                    let st = self.state.entry(url.clone()).or_default();
                    match r {
                        Ok(exe) => {
                            st.status = Status::Idle;
                            if let Some(app) = self.cfg.apps.iter_mut().find(|a| a.url == url) {
                                if pre {
                                    app.pre_installed = Some(tag);
                                } else {
                                    app.installed = Some(tag);
                                }
                                if app.exe.is_empty() || !pre {
                                    app.exe = exe;
                                }
                            }
                            self.save();
                        }
                        Err(e) => st.status = Status::Error(e),
                    }
                }
            }
        }
    }

    fn add(&mut self) {
        let url = self.new_url.trim().to_string();
        let repo = match Repo::parse(&url) {
            Ok(r) => r,
            Err(e) => return self.message = Some((e, true)),
        };
        if self.cfg.apps.iter().any(|a| a.url == url) {
            return self.message = Some(("Esse repositório já está na lista.".into(), true));
        }
        let name = repo.name().to_string();
        let dir = match (self.new_folder.and_then(|i| self.cfg.folders.get(i)), &self.new_custom) {
            (Some(f), _) => f.join(&name),
            (None, Some(c)) => c.clone(),
            (None, None) => return self.message = Some(("Escolha a pasta.".into(), true)),
        };
        self.cfg.apps.push(App {
            dir,
            name,
            url,
            filter: std::mem::take(&mut self.new_filter),
            prerelease: std::mem::take(&mut self.new_prerelease),
            exe: String::new(),
            installed: None,
            pre_installed: None,
        });
        self.new_url.clear();
        self.message = None;
        self.save();
        self.check(self.cfg.apps.len() - 1);
    }

    fn has_update(&self, app: &App) -> bool {
        let st = self.state.get(&app.url);
        let idle = st.is_none_or(|s| !matches!(s.status, Status::Busy(_)));
        idle && st.and_then(|s| s.latest.as_ref()?.stable.as_ref()).is_some_and(|(tag, _)| app.installed.as_ref() != Some(tag))
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            ui.heading("PortaUp");
            ui.add_space(12.0);
            if ui.button("Verificar tudo").clicked() {
                actions.extend((0..self.cfg.apps.len()).map(Action::Check));
            }
            let pending: Vec<usize> =
                (0..self.cfg.apps.len()).filter(|&i| self.has_update(&self.cfg.apps[i])).collect();
            if ui.add_enabled(!pending.is_empty(), egui::Button::new(format!("Atualizar tudo ({})", pending.len()))).clicked() {
                actions.extend(pending.into_iter().map(Action::Install));
            }
        });

        ui.collapsing("Adicionar app", |ui| {
            egui::Grid::new("add").num_columns(2).show(ui, |ui| {
                ui.label("Repositório");
                ui.add(egui::TextEdit::singleline(&mut self.new_url).hint_text("https://github.com/dono/app").desired_width(420.0));
                ui.end_row();
                ui.label("Filtro (regex)");
                ui.add(egui::TextEdit::singleline(&mut self.new_filter).hint_text("vazio = automático, ex.: win64.*\\.zip").desired_width(420.0));
                ui.end_row();
                ui.label("");
                ui.checkbox(&mut self.new_prerelease, "Pré-lançamento como principal")
                    .on_hover_text("Para apps que só publicam pré-lançamentos: instala na pasta principal.");
                ui.end_row();
            });
            ui.horizontal(|ui| {
                ui.label("Pasta");
                let chosen = match (self.new_folder.and_then(|i| self.cfg.folders.get(i)), &self.new_custom) {
                    (Some(f), _) => format!("{}\\<nome>", f.display()),
                    (None, Some(c)) => c.display().to_string(),
                    (None, None) => "escolha...".into(),
                };
                egui::ComboBox::from_id_salt("new_folder").selected_text(chosen).width(420.0).show_ui(ui, |ui| {
                    for (i, f) in self.cfg.folders.iter().enumerate() {
                        ui.selectable_value(&mut self.new_folder, Some(i), format!("{}\\<nome>", f.display()));
                    }
                    if ui.selectable_label(self.new_folder.is_none(), "Outra pasta (só este app)...").clicked()
                        && let Some(d) = rfd::FileDialog::new().pick_folder()
                    {
                        self.new_folder = None;
                        self.new_custom = Some(d);
                    }
                });
            });
            if ui.button("Adicionar").clicked() {
                self.add();
            }
        });

        ui.collapsing("Configurações", |ui| {
            egui::Grid::new("cfg").num_columns(2).show(ui, |ui| {
                ui.label("Pastas");
                ui.vertical(|ui| {
                    let mut remove = None;
                    for (i, f) in self.cfg.folders.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(f.display().to_string());
                            if ui.small_button("Remover").clicked() {
                                remove = Some(i);
                            }
                        });
                    }
                    if let Some(i) = remove {
                        self.cfg.folders.remove(i);
                        self.new_folder = Some(0);
                        actions.push(Action::Save);
                    }
                    if ui.button("Adicionar pasta...").clicked()
                        && let Some(d) = rfd::FileDialog::new().pick_folder()
                        && !self.cfg.folders.contains(&d)
                    {
                        self.cfg.folders.push(d);
                        actions.push(Action::Save);
                    }
                });
                ui.end_row();
                ui.label("Token do GitHub").on_hover_text(
                    "Opcional. Sem token o GitHub permite 60 consultas por hora.\nCrie em github.com/settings/tokens, sem nenhuma permissão.",
                );
                if ui.add(egui::TextEdit::singleline(&mut self.cfg.github_token).password(true)).lost_focus() {
                    actions.push(Action::Save);
                }
                ui.end_row();
            });
            ui.label(format!("Lista salva em {}", config_path().display()));
        });

        if let Some((msg, error)) = &self.message {
            ui.colored_label(if *error { Color32::LIGHT_RED } else { Color32::LIGHT_GREEN }, msg);
        }
        ui.separator();
    }

    fn row(&mut self, ui: &mut egui::Ui, i: usize, actions: &mut Vec<Action>) {
        let update = self.has_update(&self.cfg.apps[i]);
        let app = &mut self.cfg.apps[i];
        let st = self.state.entry(app.url.clone()).or_default();

        ui.label(RichText::new(&app.name).strong()).on_hover_text(&app.url);
        let inst = app.installed.as_deref().unwrap_or("—");
        ui.label(short(inst)).on_hover_text(inst);
        let stable = st.latest.as_ref().and_then(|l| l.stable.as_ref());
        match (&st.status, stable) {
            (Status::Busy(s), _) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(s);
                });
            }
            (Status::Error(e), _) => {
                ui.colored_label(Color32::LIGHT_RED, short(e)).on_hover_text(e);
            }
            (Status::Idle, Some((tag, asset))) if update => {
                ui.colored_label(Color32::from_rgb(255, 200, 80), format!("{} disponível", short(tag)))
                    .on_hover_text(format!("{tag}\n{}", asset.name));
            }
            (Status::Idle, Some(_)) => {
                ui.colored_label(Color32::LIGHT_GREEN, "atualizado");
            }
            (Status::Idle, None) => {
                ui.label("—");
            }
        }

        // Pré-lançamento: só aparece quando é mais novo que o estável.
        let busy = matches!(st.status, Status::Busy(_));
        match st.latest.as_ref().and_then(|l| l.pre.as_ref()) {
            Some((tag, asset)) => {
                ui.horizontal(|ui| {
                    ui.label(short(tag)).on_hover_text(format!("{tag}\n{}", asset.name));
                    let dir = pre_dir(app, tag);
                    let exe = dir.join(&app.exe);
                    if app.pre_installed.as_ref() == Some(tag) && !app.exe.is_empty() && exe.is_file() {
                        if ui.button("Abrir").on_hover_text(dir.display().to_string()).clicked() {
                            let _ = std::process::Command::new(&exe).current_dir(&dir).spawn();
                        }
                    } else if ui
                        .add_enabled(!busy, egui::Button::new("Instalar"))
                        .on_hover_text(format!("Instala separado, em {}", dir.display()))
                        .clicked()
                    {
                        actions.push(Action::InstallPre(i));
                    }
                });
            }
            None => {
                ui.label("—");
            }
        }

        ui.horizontal(|ui| {
            let label = if app.installed.is_some() { "Atualizar" } else { "Instalar" };
            if ui.add_enabled(update, egui::Button::new(label)).clicked() {
                actions.push(Action::Install(i));
            }
            let exe = app.dir.join(&app.exe);
            if ui.add_enabled(!app.exe.is_empty() && exe.is_file(), egui::Button::new("Abrir")).clicked() {
                let _ = std::process::Command::new(&exe).current_dir(&app.dir).spawn();
            }
            if ui.add_enabled(app.dir.is_dir(), egui::Button::new("Pasta")).clicked() {
                let _ = std::process::Command::new("explorer").arg(&app.dir).spawn();
            }
            // Padrão do egui fecha o menu em qualquer clique dentro dele, inclusive nos campos.
            let close = egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
            egui::containers::menu::MenuButton::new("Editar").config(close).ui(ui, |ui| {
                ui.set_min_width(360.0);
                let mut changed = false;
                egui::Grid::new("edit").num_columns(2).show(ui, |ui| {
                    ui.label("Nome");
                    changed |= ui.text_edit_singleline(&mut app.name).lost_focus();
                    ui.end_row();
                    ui.label("Filtro (regex)");
                    changed |= ui.text_edit_singleline(&mut app.filter).lost_focus();
                    ui.end_row();
                    ui.label("Executável");
                    changed |= ui.text_edit_singleline(&mut app.exe).lost_focus();
                    ui.end_row();
                    ui.label("Pasta");
                    ui.horizontal(|ui| {
                        ui.label(app.dir.display().to_string());
                        if ui.button("...").clicked()
                            && let Some(d) = rfd::FileDialog::new().pick_folder()
                        {
                            app.dir = d;
                            changed = true;
                        }
                    });
                    ui.end_row();
                });
                changed |= ui
                    .checkbox(&mut app.prerelease, "Pré-lançamento como principal")
                    .on_hover_text("Para apps que só publicam pré-lançamentos: instala na pasta principal.")
                    .changed();
                if changed {
                    actions.extend([Action::Save, Action::Check(i)]);
                }
                ui.separator();
                if ui.button("Marcar como atualizado").on_hover_text("Para um app que você já tinha na versão mais nova.").clicked() {
                    actions.push(Action::MarkCurrent(i));
                    ui.close();
                }
                if ui.button("Remover da lista").on_hover_text("Os arquivos do app ficam na pasta.").clicked() {
                    actions.push(Action::Remove(i));
                    ui.close();
                }
            });
        });
        ui.end_row();
    }
}

impl eframe::App for Ui {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.handle_messages();
        let mut actions = Vec::new();
        // Frame + set_min_size realimentava a largura a cada quadro: a janela crescia sem parar.
        egui::CentralPanel::default().show(ui, |ui| {
            self.toolbar(ui, &mut actions);
            if self.cfg.apps.is_empty() {
                ui.label("Nenhum app ainda. Abra \"Adicionar app\" e cole o link de um repositório.");
                return;
            }
            egui::ScrollArea::vertical().show(ui, |ui| {
                egui::Grid::new("apps").num_columns(5).striped(true).spacing([16.0, 8.0]).show(ui, |ui| {
                    for h in ["App", "Instalado", "Estável", "Pré-lançamento", ""] {
                        ui.label(RichText::new(h).weak());
                    }
                    ui.end_row();
                    for i in 0..self.cfg.apps.len() {
                        self.row(ui, i, &mut actions);
                    }
                });
            });
        });

        for action in actions {
            match action {
                Action::Check(i) => self.check(i),
                Action::Install(i) => self.install(i, false),
                Action::InstallPre(i) => self.install(i, true),
                Action::Save => self.save(),
                Action::MarkCurrent(i) => {
                    let app = &mut self.cfg.apps[i];
                    if let Some((tag, _)) = self.state.get(&app.url).and_then(|s| s.latest.as_ref()?.stable.as_ref()) {
                        app.installed = Some(tag.clone());
                        self.save();
                    }
                }
                Action::Remove(i) => {
                    let app = self.cfg.apps.remove(i);
                    self.state.remove(&app.url);
                    self.save();
                    break; // índices mudaram
                }
            }
        }
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1224.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native("PortaUp", options, Box::new(|cc| Ok(Box::new(Ui::new(cc.egui_ctx.clone())))))
}

#[cfg(test)]
mod tests {
    #[test]
    fn migra_pasta_base() {
        let c = super::Config::parse(r#"{"apps":[],"base_dir":"D:\\Emu","github_token":""}"#);
        assert_eq!(c.folders, [std::path::PathBuf::from(r"D:\Emu")]);
        let json = serde_json::to_string(&c).unwrap();
        assert!(!json.contains("base_dir"), "{json}");
        assert_eq!(super::Config::parse(&json).folders, c.folders);
        assert_eq!(super::Config::parse("").folders.len(), 1);
    }

    #[test]
    fn pasta_do_pre_lancamento() {
        let app = super::App {
            url: String::new(),
            name: "pcsx2".into(),
            filter: String::new(),
            prerelease: false,
            dir: r"D:\Emu\PCSX2".into(),
            exe: String::new(),
            installed: None,
            pre_installed: None,
        };
        assert_eq!(super::pre_dir(&app, "v2.9.239"), std::path::PathBuf::from(r"D:\Emu\PCSX2 (pre-release v2.9.239)"));
        // Versão de tag fixa traz ":" da data, proibido em nome de pasta.
        let d = super::pre_dir(&app, "nightly (2026-12-10T05:00:00Z)");
        assert_eq!(d.file_name().unwrap(), "PCSX2 (pre-release nightly (2026-12-10T05-00-00Z))");
    }
}
