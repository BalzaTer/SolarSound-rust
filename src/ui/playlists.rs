//! Onglet « Mes Playlists » : port de `ui/playlist_manager_panel.py` et
//! `ui/playlist_dialogs.py`.
//!
//! egui est un GUI « immédiat » : il n'y a pas d'objets widgets qu'on met à
//! jour, tout est redessiné à chaque image à partir de l'état. D'où le schéma
//! suivi ici :
//!   1. on copie ce qu'il faut afficher (`Entry`) ;
//!   2. on dessine, et chaque clic ajoute une `Action` dans une liste ;
//!   3. on applique les actions APRÈS le dessin, quand plus rien n'emprunte
//!      `self` (sinon le vérificateur d'emprunts refuse de le modifier).

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::mpsc::Sender;

use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, FontId, Id, Key, KeyboardShortcut, Layout, Modifiers,
    Rect, Response, Sense, Stroke, TextureHandle, Ui,
};

use super::style::{bold, bold_font, ACCENT_HOVER};
use super::*;

const HINT: Color32 = Color32::from_rgb(0x7a, 0x6a, 0x48);
const COVER_BORDER: Color32 = Color32::from_rgb(0x5a, 0x4a, 0x28);
const TREE_ROW: f32 = 60.0;
const TREE_INDENT: f32 = 20.0;

/// `(nom, octets)` d'une icône embarquée dans l'exécutable à la compilation.
macro_rules! icon {
    ($name:literal) => {
        (
            $name,
            include_bytes!(concat!("../../assets/icons/", $name)).as_slice(),
        )
    };
}
type IconSource = (&'static str, &'static [u8]);
type IconCache = HashMap<&'static str, Arc<[u8]>>;

/// Équivalent de `_tinted_icon` (mode `SourceIn` de Qt) : les SVG sont déjà
/// colorés, et le `tint` d'egui MULTIPLIE les couleurs. On les passe donc en
/// blanc une fois pour toutes, puis `tint` donne exactement la couleur voulue.
fn tinted((name, bytes): IconSource, size: f32, color: Color32) -> egui::Image<'static> {
    static WHITE: OnceLock<std::sync::Mutex<IconCache>> = OnceLock::new();
    let mut cache = WHITE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let data = cache.entry(name).or_insert_with(|| {
        let text = String::from_utf8_lossy(bytes)
            .replace("#f5a623", "#ffffff")
            .replace("#1e1a12", "#ffffff");
        Arc::from(text.into_bytes())
    });
    egui::Image::from_bytes(
        // La taille fait partie de l'adresse : egui 0.29 met la texture en cache
        // par adresse seule, et agrandirait sinon une version 18 px (flou).
        format!("bytes://white-{size}-{name}"),
        egui::load::Bytes::Shared(Arc::clone(data)),
    )
    .fit_to_exact_size(vec2(size, size))
    .tint(color)
}

fn mood_icon(mood: &str) -> IconSource {
    match mood {
        "Triste" => icon!("triste.svg"),
        "Motivation" => icon!("motivation.svg"),
        "Focus" => icon!("focus.svg"),
        "Chill" => icon!("chill.svg"),
        "Soirée" => icon!("soiree.svg"),
        _ => icon!("flow.svg"),
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum ViewMode {
    #[default]
    Tree,
    Details,
    Icons,
}

impl ViewMode {
    /// Mêmes chaînes que `playlist_view_mode` dans la session Python.
    fn from_session(value: &str) -> Self {
        match value {
            "details" => Self::Details,
            "icons" => Self::Icons,
            _ => Self::Tree,
        }
    }

    fn as_session(self) -> &'static str {
        match self {
            Self::Tree => "tree",
            Self::Details => "details",
            Self::Icons => "icons",
        }
    }
}

/// Un élément de la colonne de gauche (sert aussi de charge utile au
/// glisser-déposer).
#[derive(Clone, PartialEq, Eq, Debug)]
enum Node {
    Folder(String),
    Playlist(String),
}

#[derive(Clone, Copy)]
struct TrackDrag(usize);

struct Entry {
    node: Node,
    name: String,
    tracks: usize,
    expanded: bool,
    indented: bool,
}

enum Action {
    Select(Node),
    Browse(Option<String>),
    Toggle(String, bool),
    SetMode(ViewMode),
    New,
    NewFolder,
    Edit,
    RenameFolder,
    Delete,
    Duplicate,
    Step(i8),
    MoveTo,
    LoadFolder,
    AddQueue,
    Backup,
    Scan,
    AddFiles,
    AddFolder,
    Load,
    RemoveTrack,
    SelectTrack(usize),
    MoveTrack(usize, usize),
    DropNode(Node, Option<Node>, bool),
}

struct PlaylistDialog {
    /// `None` = création.
    id: Option<String>,
    name: String,
    name_locked: bool,
    moods: Vec<String>,
    cover_source: Option<PathBuf>,
    preview: Option<TextureHandle>,
    focus: bool,
    error: Option<String>,
}

/// Une seule boîte de dialogue à la fois : un `enum` l'exprime mieux que cinq
/// `Option` indépendantes, et le `match` oblige à traiter tous les cas.
enum Dialog {
    Playlist(PlaylistDialog),
    Folder {
        id: Option<String>,
        name: String,
        focus: bool,
    },
    Move {
        id: String,
        target: Option<String>,
    },
    Delete(Node),
    Load {
        id: String,
        mode: PlaylistLoadMode,
    },
    Message {
        title: String,
        text: String,
    },
}

enum JobUpdate {
    Progress(usize, usize, String),
    Done(JobResult),
}

enum JobResult {
    Added {
        playlist_id: String,
        tracks: Vec<Track>,
        failed: usize,
    },
    Created {
        folder_id: Option<String>,
        playlists: Vec<(String, Vec<Track>)>,
    },
    Relocated {
        missing: usize,
        found: Vec<(String, Track)>,
        lost: Vec<String>,
    },
    Failed(String),
}

/// Tâche longue exécutée dans un thread (équivalent de `TaskWorker`).
struct Job {
    title: &'static str,
    progress: (usize, usize),
    label: String,
    updates: Receiver<JobUpdate>,
}

type CoverRequest = (u64, Option<PathBuf>, Vec<PathBuf>);
type CoverReply = (u64, Option<solarsound::metadata::CoverArtThumbnail>);

#[derive(Default)]
struct Covers {
    /// clé → `None` tant que le chargement est en cours ou sans pochette.
    textures: HashMap<u64, Option<TextureHandle>>,
    worker: Option<(Sender<CoverRequest>, Receiver<CoverReply>)>,
}

impl Covers {
    /// Rend la pochette si elle est prête, sinon la demande au thread de fond.
    fn get(&mut self, playlist: &CustomPlaylist) -> Option<TextureHandle> {
        let mut hasher = DefaultHasher::new();
        playlist.id.hash(&mut hasher);
        playlist.cover_path.hash(&mut hasher);
        for track in &playlist.tracks {
            track.path.hash(&mut hasher);
        }
        let key = hasher.finish();
        if let Some(texture) = self.textures.get(&key) {
            return texture.clone();
        }
        self.textures.insert(key, None);
        let dedicated = (!playlist.cover_path.is_empty())
            .then(|| covers_dir().ok().map(|dir| dir.join(&playlist.cover_path)))
            .flatten();
        let tracks = playlist
            .tracks
            .iter()
            .map(|t| PathBuf::from(&t.path))
            .collect();
        if self.worker.is_none() {
            self.worker = spawn_cover_worker().ok();
        }
        if let Some((requests, _)) = &self.worker {
            // Échec = thread arrêté : on garde simplement la pochette par défaut.
            let _ = requests.send((key, dedicated, tracks));
        }
        None
    }

    fn poll(&mut self, context: &egui::Context) {
        let Some((_, replies)) = &self.worker else {
            return;
        };
        for (key, thumbnail) in replies.try_iter() {
            let texture = thumbnail.map(|thumbnail| load_texture(context, key, &thumbnail));
            self.textures.insert(key, texture);
        }
    }
}

fn load_texture(
    context: &egui::Context,
    key: u64,
    thumbnail: &solarsound::metadata::CoverArtThumbnail,
) -> TextureHandle {
    let image = egui::ColorImage::from_rgba_unmultiplied(thumbnail.size, &thumbnail.rgba);
    context.load_texture(format!("cover-{key}"), image, egui::TextureOptions::LINEAR)
}

fn spawn_cover_worker() -> io::Result<(Sender<CoverRequest>, Receiver<CoverReply>)> {
    let (request_sender, requests) = mpsc::channel::<CoverRequest>();
    let (reply_sender, replies) = mpsc::channel();
    thread::Builder::new()
        .name("solarsound-covers".to_owned())
        .spawn(move || {
            // La boucle se termine quand l'application lâche l'émetteur.
            for (key, dedicated, tracks) in requests {
                let decode = |bytes: Vec<u8>| decode_cover_art_thumbnail(&bytes).ok();
                let thumbnail = dedicated
                    .and_then(|path| std::fs::read(path).ok())
                    .and_then(decode)
                    .or_else(|| {
                        tracks.iter().find_map(|path| {
                            read_audio_metadata(path).ok()?.cover_art.and_then(decode)
                        })
                    });
                if reply_sender.send((key, thumbnail)).is_err() {
                    break;
                }
            }
        })?;
    Ok((request_sender, replies))
}

fn covers_dir() -> io::Result<PathBuf> {
    Ok(paths::user_data_dir()?.join("playlist_covers"))
}

/// Recadrage carré au centre, 256×256 JPEG, comme `CoverHandler.save_cover`.
fn save_cover(source: &Path, name: &str) -> Result<(), Box<dyn std::error::Error>> {
    let dir = covers_dir()?;
    std::fs::create_dir_all(&dir)?;
    let mut rgba = image::open(source)?
        .resize_to_fill(256, 256, image::imageops::FilterType::Lanczos3)
        .to_rgba8();
    // Le JPEG n'a pas de transparence : on compose sur du blanc.
    for pixel in rgba.pixels_mut() {
        let alpha = u16::from(pixel[3]);
        for channel in 0..3 {
            pixel[channel] =
                ((u16::from(pixel[channel]) * alpha + 255 * (255 - alpha)) / 255) as u8;
        }
    }
    image::DynamicImage::ImageRgba8(rgba)
        .to_rgb8()
        .save(dir.join(name))?;
    Ok(())
}

#[derive(Default)]
pub(super) struct PlaylistsUi {
    pub(super) mode: ViewMode,
    /// Dossier parcouru dans les vues Détails / Icônes.
    browse: Option<String>,
    /// Dernière sélection connue, pour suivre celles faites ailleurs (recherche).
    seen: Option<String>,
    selected_track: Option<usize>,
    /// Les raccourcis (Suppr, Ctrl+D…) n'agissent que si la colonne de gauche
    /// a été cliquée en dernier, comme le « focus » Qt.
    focused: bool,
    covers: Covers,
    dialog: Option<Dialog>,
    job: Option<Job>,
}

impl PlaylistsUi {
    pub(super) fn new(session_view_mode: &str) -> Self {
        Self {
            mode: ViewMode::from_session(session_view_mode),
            ..Default::default()
        }
    }
}

// ───────────────────────────── Widgets « façon Qt » ─────────────────────────

/// `QPushButton` avec icône : contenu centré, variante cochée et désactivée.
fn qt_button(
    ui: &mut Ui,
    icon: Option<IconSource>,
    label: &str,
    width: Option<f32>,
    checked: bool,
    enabled: bool,
) -> Response {
    let font = if checked {
        bold_font(13.0)
    } else {
        FontId::proportional(13.0)
    };
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, TEXT);
    let icon_space = if icon.is_some() { 24.0 } else { 0.0 };
    let width = width.unwrap_or(galley.size().x + icon_space + 30.0);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(width, 32.0), sense);
    let hovered = enabled && response.hovered();
    let pressed = enabled && response.is_pointer_button_down_on();
    let (fill, border, text) = if !enabled {
        (BG, BG_SECONDARY, BORDER_BRIGHT)
    } else if pressed {
        (ACCENT, ACCENT, BG)
    } else if checked {
        (ACCENT_DARK, ACCENT, BG)
    } else if hovered {
        (BORDER, ACCENT, ACCENT)
    } else {
        (BG_SECONDARY, BORDER_BRIGHT, TEXT)
    };
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect_filled(rect, 6.0, fill);
    // Rentré d'un demi-pixel : sinon le découpage mange la bordure.
    painter.rect_stroke(rect.shrink(0.5), 6.0, Stroke::new(1.0, border));
    let left = rect.center().x - (galley.size().x + icon_space) * 0.5;
    if let Some(icon) = icon {
        let color = if !enabled {
            BORDER_BRIGHT
        } else if checked || pressed {
            BG
        } else {
            ACCENT
        };
        let icon_rect = Rect::from_min_size(pos2(left, rect.center().y - 9.0), vec2(18.0, 18.0));
        tinted(icon, 18.0, color).paint_at(ui, icon_rect);
    }
    let text_pos = pos2(left + icon_space, rect.center().y - galley.size().y * 0.5);
    painter.galley_with_override_text_color(text_pos, galley, text);
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

/// `QScrollBar` du thème Python : poignée sombre, orange au survol.
fn qt_scrollbar(ui: &mut Ui) {
    ui.spacing_mut().scroll.foreground_color = false;
    let widgets = &mut ui.visuals_mut().widgets;
    widgets.inactive.bg_fill = BORDER_BRIGHT;
    widgets.hovered.bg_fill = ACCENT;
    widgets.active.bg_fill = ACCENT;
}

/// Texte sur une seule ligne, coupé par « … ».
fn elided(ui: &Ui, pos: egui::Pos2, width: f32, text: &str, font: FontId, color: Color32) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    let galley = ui.fonts(|fonts| fonts.layout_job(job));
    ui.painter()
        .galley(pos2(pos.x, pos.y - galley.size().y * 0.5), galley, color);
}

/// Pochette (texture) ou SVG par défaut.
fn paint_cover(ui: &Ui, rect: Rect, texture: Option<&TextureHandle>) {
    match texture {
        Some(texture) => egui::Image::from_texture(texture).paint_at(ui, rect),
        None => svg_image(
            "defaultcover.svg",
            include_bytes!("../../assets/icons/defaultcover.svg"),
            rect.width(),
            Color32::WHITE,
        )
        .paint_at(ui, rect),
    }
}

fn row_fill(ui: &Ui, rect: Rect, selected: bool, hovered: bool) {
    if selected {
        ui.painter().rect_filled(rect, 3.0, HIGHLIGHT_BG);
    } else if hovered {
        ui.painter().rect_filled(rect, 3.0, BG_SECONDARY);
    }
}

fn menu_item(
    ui: &mut Ui,
    label: &str,
    shortcut: &str,
    enabled: bool,
    action: Action,
    actions: &mut Vec<Action>,
) {
    let button = egui::Button::new(label).shortcut_text(shortcut);
    if ui.add_enabled(enabled, button).clicked() {
        actions.push(action);
        ui.close_menu();
    }
}

/// Menu contextuel partagé par les trois vues (`_build_context_menu`).
/// `target` est l'élément cliqué à droite ; `None` = zone vide.
fn context_menu(ui: &mut Ui, target: Option<&Node>, actions: &mut Vec<Action>) {
    ui.set_min_width(260.0);
    let playlist = matches!(target, Some(Node::Playlist(_)));
    let folder = matches!(target, Some(Node::Folder(_)));
    let any = target.is_some();
    menu_item(
        ui,
        "Nouvelle playlist",
        "Ctrl+N",
        true,
        Action::New,
        actions,
    );
    menu_item(
        ui,
        "Nouveau dossier",
        "Ctrl+Maj+N",
        true,
        Action::NewFolder,
        actions,
    );
    ui.separator();
    menu_item(ui, "Supprimer", "Suppr", any, Action::Delete, actions);
    menu_item(
        ui,
        "Dupliquer",
        "Ctrl+D",
        playlist,
        Action::Duplicate,
        actions,
    );
    menu_item(ui, "Monter", "Ctrl+Haut", any, Action::Step(-1), actions);
    menu_item(ui, "Descendre", "Ctrl+Bas", any, Action::Step(1), actions);
    menu_item(
        ui,
        "Déplacer vers un dossier…",
        "Ctrl+Maj+M",
        playlist,
        Action::MoveTo,
        actions,
    );
    if playlist {
        ui.separator();
        menu_item(
            ui,
            "Ajouter la file de lecture",
            "",
            true,
            Action::AddQueue,
            actions,
        );
    }
    if folder {
        ui.separator();
        menu_item(
            ui,
            "Renommer le dossier",
            "",
            true,
            Action::RenameFolder,
            actions,
        );
        menu_item(
            ui,
            "Lire les playlists du dossier",
            "",
            true,
            Action::LoadFolder,
            actions,
        );
    }
}

/// Boîte modale : voile sombre qui bloque les clics + fenêtre centrée.
fn modal(context: &egui::Context, title: &str, width: f32, add: impl FnOnce(&mut Ui)) {
    let screen = context.screen_rect();
    egui::Area::new(Id::new("playlist-modal-veil"))
        .fixed_pos(screen.min)
        .order(egui::Order::Middle)
        .show(context, |ui| {
            ui.allocate_rect(screen, Sense::click_and_drag());
            ui.painter()
                .rect_filled(screen, 0.0, Color32::from_black_alpha(150));
        });
    egui::Window::new(bold(title, 14.0).color(ACCENT))
        .id(Id::new("playlist-modal"))
        .collapsible(false)
        .resizable(false)
        .order(egui::Order::Foreground)
        .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(context, |ui| {
            ui.set_width(width);
            add(ui);
        });
}

/// La première image d'une fenêtre egui est invisible (mesure de sa taille) :
/// on redemande le focus jusqu'à ce que le champ l'ait vraiment.
fn keep_requesting_focus(field: &Response, pending: &mut bool) {
    if *pending {
        field.request_focus();
        *pending = !field.has_focus();
    }
}

/// Rangée « OK / Annuler » ; rend `(validé, annulé)`, Entrée et Échap compris.
fn dialog_buttons(ui: &mut Ui, ok: &str, cancel: bool) -> (bool, bool) {
    let mut accepted = ui.input(|input| input.key_pressed(Key::Enter));
    let mut rejected = ui.input(|input| input.key_pressed(Key::Escape));
    ui.add_space(8.0);
    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
        if cancel && qt_button(ui, None, "Annuler", Some(90.0), false, true).clicked() {
            rejected = true;
        }
        if qt_button(ui, None, ok, None, false, true).clicked() {
            accepted = true;
        }
    });
    (accepted, rejected)
}

// ─────────────────────────────── Modèle ─────────────────────────────────────

fn entry_of(playlist: &CustomPlaylist, indented: bool) -> Entry {
    Entry {
        node: Node::Playlist(playlist.id.clone()),
        name: if playlist.name.is_empty() {
            "(Sans nom)".to_owned()
        } else {
            playlist.name.clone()
        },
        tracks: playlist.tracks.len(),
        expanded: false,
        indented,
    }
}

fn playlists_in<'a>(library: &'a PlaylistLibrary, folder: Option<&str>) -> Vec<&'a CustomPlaylist> {
    let mut playlists: Vec<_> = library
        .playlists
        .iter()
        .filter(|playlist| playlist.folder_id.as_deref() == folder)
        .collect();
    playlists.sort_by_key(|playlist| playlist.order);
    playlists
}

fn sorted_folders(library: &PlaylistLibrary) -> Vec<&PlaylistFolder> {
    let mut folders: Vec<_> = library.folders.iter().collect();
    folders.sort_by_key(|folder| folder.order);
    folders
}

fn folder_entry(folder: &PlaylistFolder) -> Entry {
    Entry {
        node: Node::Folder(folder.id.clone()),
        name: folder.name.clone(),
        tracks: 0,
        expanded: folder.expanded,
        indented: false,
    }
}

/// Arbre complet : dossiers (et leur contenu s'ils sont dépliés), puis racine.
fn tree_entries(library: &PlaylistLibrary) -> Vec<Entry> {
    let mut entries = Vec::new();
    for folder in sorted_folders(library) {
        entries.push(folder_entry(folder));
        if folder.expanded {
            entries.extend(
                playlists_in(library, Some(&folder.id))
                    .into_iter()
                    .map(|playlist| entry_of(playlist, true)),
            );
        }
    }
    entries.extend(
        playlists_in(library, None)
            .into_iter()
            .map(|playlist| entry_of(playlist, false)),
    );
    entries
}

/// Un seul niveau (vues Détails / Icônes).
fn flat_entries(library: &PlaylistLibrary, folder: Option<&str>) -> Vec<Entry> {
    let mut entries: Vec<Entry> = match folder {
        None => sorted_folders(library)
            .into_iter()
            .map(folder_entry)
            .collect(),
        Some(_) => Vec::new(),
    };
    entries.extend(
        playlists_in(library, folder)
            .into_iter()
            .map(|playlist| entry_of(playlist, false)),
    );
    entries
}

/// Résultat d'un glisser-déposer interne. `target = None` : zone vide (racine) ;
/// `after` : lâché sur la moitié basse de la cible.
fn drop_node(
    library: &mut PlaylistLibrary,
    dragged: &Node,
    target: Option<&Node>,
    after: bool,
) -> io::Result<()> {
    match (dragged, target) {
        (Node::Playlist(id), None) => move_playlist_to_folder(library, id, None),
        (Node::Playlist(id), Some(Node::Folder(folder))) => {
            move_playlist_to_folder(library, id, Some(folder))
        }
        (Node::Playlist(id), Some(Node::Playlist(other))) if id != other => {
            let folder = library
                .playlists
                .iter()
                .find(|playlist| &playlist.id == other)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "playlist introuvable"))?
                .folder_id
                .clone();
            move_playlist_to_folder(library, id, folder.as_deref())?;
            let mut order: Vec<String> = playlists_in(library, folder.as_deref())
                .iter()
                .map(|playlist| playlist.id.clone())
                .filter(|sibling| sibling != id)
                .collect();
            let position = order.iter().position(|s| s == other).unwrap_or(order.len());
            order.insert((position + usize::from(after)).min(order.len()), id.clone());
            for playlist in &mut library.playlists {
                if let Some(rank) = order.iter().position(|s| *s == playlist.id) {
                    playlist.order = rank as i64;
                }
            }
            Ok(())
        }
        (Node::Folder(id), Some(Node::Folder(other))) if id != other => {
            let mut order: Vec<String> = sorted_folders(library)
                .iter()
                .map(|folder| folder.id.clone())
                .filter(|sibling| sibling != id)
                .collect();
            let position = order.iter().position(|s| s == other).unwrap_or(order.len());
            order.insert((position + usize::from(after)).min(order.len()), id.clone());
            for folder in &mut library.folders {
                if let Some(rank) = order.iter().position(|s| *s == folder.id) {
                    folder.order = rank as i64;
                }
            }
            Ok(())
        }
        // Les dossiers ne s'imbriquent pas et restent au-dessus des playlists.
        _ => Ok(()),
    }
}

fn duplicate(library: &mut PlaylistLibrary, id: &str) -> io::Result<String> {
    let mut copy = library
        .playlists
        .iter()
        .find(|playlist| playlist.id == id)
        .cloned()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "playlist introuvable"))?;
    let new_id = create_custom_playlist(library, &format!("{} (copie)", copy.name))?;
    let new = library
        .playlists
        .last_mut()
        .ok_or_else(|| io::Error::other("copie impossible"))?;
    copy.id = new_id.clone();
    copy.name = new.name.clone();
    copy.is_favorites = false;
    copy.order = library_order(&library.playlists, &copy.folder_id);
    if let Some(last) = library.playlists.last_mut() {
        *last = copy;
    }
    Ok(new_id)
}

/// Rang de fin de liste (la copie, déjà ajoutée à la racine, ne compte pas).
fn library_order(playlists: &[CustomPlaylist], folder: &Option<String>) -> i64 {
    let others = &playlists[..playlists.len().saturating_sub(1)];
    others.iter().filter(|p| &p.folder_id == folder).count() as i64
}

// ─────────────────────────────── Tâches de fond ─────────────────────────────

fn spawn_job(
    title: &'static str,
    work: impl FnOnce(&dyn Fn(usize, usize, String)) -> JobResult + Send + 'static,
) -> io::Result<Job> {
    let (sender, updates) = mpsc::channel();
    thread::Builder::new()
        .name("solarsound-playlist-job".to_owned())
        .spawn(move || {
            // Un envoi échoue seulement si l'application se ferme.
            let report = |done, total, label| {
                let _ = sender.send(JobUpdate::Progress(done, total, label));
            };
            let result = work(&report);
            let _ = sender.send(JobUpdate::Done(result));
        })?;
    Ok(Job {
        title,
        progress: (0, 0),
        label: "Recherche des fichiers…".to_owned(),
        updates,
    })
}

fn audio_files_in(folder: &Path) -> io::Result<Vec<PathBuf>> {
    match collect_audio_files(folder, &AtomicBool::new(false), |_, _| {})? {
        FolderScanResult::Completed(files) => Ok(files),
        FolderScanResult::Cancelled => Ok(Vec::new()),
    }
}

/// Lit les étiquettes ; rend les pistes lisibles et le nombre d'échecs.
fn read_tracks(
    files: &[PathBuf],
    report: &dyn Fn(usize, usize, String),
    prefix: &str,
) -> (Vec<Track>, usize) {
    let mut tracks = Vec::new();
    for (index, path) in files.iter().enumerate() {
        report(
            index,
            files.len(),
            format!("{prefix} ({}/{})", index + 1, files.len()),
        );
        if let Ok(track) = read_track_from_audio_file(path) {
            tracks.push(track);
        }
    }
    let failed = files.len() - tracks.len();
    (tracks, failed)
}

/// Port de `find_replacement_for_track` : taille + durée, puis titre + artiste.
fn find_replacement<'a>(track: &Track, index: &'a [Track]) -> Option<&'a Track> {
    let same_size = track.file_size.filter(|size| *size > 0).and_then(|size| {
        index.iter().find(|entry| {
            entry.file_size == Some(size)
                && (track.duration <= 0.0 || (entry.duration - track.duration).abs() <= 2.0)
        })
    });
    same_size.or_else(|| {
        let title = track.title.trim().to_lowercase();
        let artist = track.artist.trim().to_lowercase();
        (!title.is_empty()).then_some(())?;
        index.iter().find(|entry| {
            entry.title.trim().to_lowercase() == title
                && (artist.is_empty() || entry.artist.trim().to_lowercase() == artist)
        })
    })
}

fn relocate(
    tracks: Vec<Track>,
    folders: Vec<PathBuf>,
    report: &dyn Fn(usize, usize, String),
) -> JobResult {
    let missing: Vec<Track> = tracks
        .into_iter()
        .filter(|track| !Path::new(&track.path).exists())
        .collect();
    let mut found = Vec::new();
    let mut lost = Vec::new();
    if !missing.is_empty() {
        let mut files = Vec::new();
        for folder in &folders {
            match audio_files_in(folder) {
                Ok(more) => files.extend(more),
                Err(error) => return JobResult::Failed(format!("{} : {error}", folder.display())),
            }
        }
        let (index, _) = read_tracks(&files, report, "Analyse des dossiers de musique…");
        for track in &missing {
            match find_replacement(track, &index) {
                Some(entry) => {
                    let mut fixed = track.clone();
                    fixed.path = entry.path.clone();
                    fixed.file_size = fixed.file_size.or(entry.file_size);
                    found.push((track.path.clone(), fixed));
                }
                None => lost.push(track.title.clone()),
            }
        }
    }
    JobResult::Relocated {
        missing: missing.len(),
        found,
        lost,
    }
}

// ─────────────────────────────── Application ────────────────────────────────

impl SolarSoundApp {
    fn playlist_by_id(&self, id: &str) -> Option<&CustomPlaylist> {
        self.custom_playlists.playlists.iter().find(|p| p.id == id)
    }

    fn selected_node(&self) -> Option<Node> {
        if let Some(id) = &self.selected_custom_playlist_id {
            Some(Node::Playlist(id.clone()))
        } else {
            self.selected_custom_folder_id.clone().map(Node::Folder)
        }
    }

    fn select_node(&mut self, node: Node) {
        self.playlists_ui.selected_track = None;
        match node {
            Node::Playlist(id) => {
                self.playlists_ui.seen = Some(id.clone());
                self.selected_custom_playlist_id = Some(id);
                self.selected_custom_folder_id = None;
            }
            Node::Folder(id) => {
                self.selected_custom_folder_id = Some(id);
                self.selected_custom_playlist_id = None;
            }
        }
    }

    fn show_message(&mut self, title: &str, text: impl Into<String>) {
        self.playlists_ui.dialog = Some(Dialog::Message {
            title: title.to_owned(),
            text: text.into(),
        });
    }

    /// Modifie une COPIE de la bibliothèque, puis l'enregistre : si l'opération
    /// ou l'écriture échoue, l'état en mémoire reste intact.
    fn edit_library<T>(
        &mut self,
        change: impl FnOnce(&mut PlaylistLibrary) -> io::Result<T>,
    ) -> Option<T> {
        let mut updated = self.custom_playlists.clone();
        match change(&mut updated) {
            Ok(value) => self.save_custom_playlists(updated).then_some(value),
            Err(error) => {
                self.error_message = Some(error.to_string());
                None
            }
        }
    }

    /// Dossier où créer un nouvel élément (`_current_scope_folder_id`).
    fn scope_folder(&self) -> Option<String> {
        match self.selected_node() {
            Some(Node::Folder(id)) => Some(id),
            Some(Node::Playlist(id)) => self.playlist_by_id(&id).and_then(|p| p.folder_id.clone()),
            None if self.playlists_ui.mode != ViewMode::Tree => self.playlists_ui.browse.clone(),
            None => None,
        }
    }

    /// Dossiers déposés depuis l'Explorateur alors que l'onglet est ouvert.
    pub(super) fn drop_folders_on_playlists(&mut self, folders: Vec<PathBuf>) {
        if self.playlists_ui.job.is_some() || self.playlists_ui.dialog.is_some() {
            return;
        }
        let folder_id = match self.playlists_ui.mode {
            ViewMode::Tree => self.selected_custom_folder_id.clone(),
            _ => self.playlists_ui.browse.clone(),
        };
        self.start_job("Création de playlists", move |report| {
            let mut playlists = Vec::new();
            for (index, folder) in folders.iter().enumerate() {
                let name = folder.file_name().map_or_else(
                    || folder.display().to_string(),
                    |name| name.to_string_lossy().into_owned(),
                );
                let files = match audio_files_in(folder) {
                    Ok(files) => files,
                    Err(error) => return JobResult::Failed(format!("{name} : {error}")),
                };
                let prefix = format!("Dossier {}/{} : {name}", index + 1, folders.len());
                let (tracks, _) = read_tracks(&files, report, &prefix);
                if !tracks.is_empty() {
                    playlists.push((name, tracks));
                }
            }
            JobResult::Created {
                folder_id,
                playlists,
            }
        });
    }

    fn start_job(
        &mut self,
        title: &'static str,
        work: impl FnOnce(&dyn Fn(usize, usize, String)) -> JobResult + Send + 'static,
    ) {
        match spawn_job(title, work) {
            Ok(job) => self.playlists_ui.job = Some(job),
            Err(error) => self.error_message = Some(format!("impossible de démarrer : {error}")),
        }
    }

    pub(super) fn poll_playlist_job(&mut self, context: &egui::Context) {
        self.playlists_ui.covers.poll(context);
        let Some(job) = &mut self.playlists_ui.job else {
            return;
        };
        let result = loop {
            match job.updates.try_recv() {
                Ok(JobUpdate::Progress(done, total, label)) => {
                    job.progress = (done, total);
                    job.label = label;
                }
                Ok(JobUpdate::Done(result)) => break result,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    break JobResult::Failed("la tâche s’est interrompue".to_owned())
                }
            }
        };
        self.playlists_ui.job = None;
        self.apply_job(result);
    }

    fn apply_job(&mut self, result: JobResult) {
        match result {
            JobResult::Added {
                playlist_id,
                tracks,
                failed,
            } => {
                self.edit_library(|library| {
                    let playlist = library
                        .playlists
                        .iter_mut()
                        .find(|p| p.id == playlist_id)
                        .ok_or_else(|| io::Error::other("playlist introuvable"))?;
                    playlist.tracks.extend(tracks);
                    Ok(())
                });
                if failed > 0 {
                    self.show_message(
                        "Ajout de pistes",
                        format!("{failed} fichier(s) illisible(s)."),
                    );
                }
            }
            JobResult::Created {
                folder_id,
                playlists,
            } => {
                if playlists.is_empty() {
                    self.show_message(
                        "Aucune playlist créée",
                        "Aucun fichier audio n'a été trouvé dans le(s) dossier(s) déposé(s).",
                    );
                    return;
                }
                let names: Vec<String> = playlists
                    .iter()
                    .map(|(name, _)| format!("« {name} »"))
                    .collect();
                let last = self.edit_library(|library| {
                    let mut last = String::new();
                    for (name, tracks) in playlists {
                        last = create_custom_playlist(library, &name)?;
                        if let Some(folder) = &folder_id {
                            move_playlist_to_folder(library, &last, Some(folder))?;
                        }
                        if let Some(playlist) = library.playlists.iter_mut().find(|p| p.id == last)
                        {
                            playlist.tracks = tracks;
                        }
                    }
                    Ok(last)
                });
                if let Some(id) = last {
                    self.select_node(Node::Playlist(id));
                    self.show_message(
                        "Playlists créées",
                        format!(
                            "{} playlist(s) créée(s) : {}",
                            names.len(),
                            names.join(", ")
                        ),
                    );
                }
            }
            JobResult::Relocated {
                missing,
                found,
                lost,
            } => {
                let relocated = found.len();
                if relocated > 0 {
                    self.edit_library(|library| {
                        for playlist in &mut library.playlists {
                            for track in &mut playlist.tracks {
                                if let Some((_, fixed)) =
                                    found.iter().find(|(old, _)| *old == track.path)
                                {
                                    *track = fixed.clone();
                                }
                            }
                        }
                        Ok(())
                    });
                }
                let mut text = if missing == 0 {
                    "Toutes les pistes de vos playlists sont bien présentes, rien à corriger."
                        .to_owned()
                } else {
                    format!("{relocated} piste(s) sur {missing} manquante(s) retrouvée(s).")
                };
                if !lost.is_empty() {
                    text.push_str("\n\nToujours introuvables :");
                    for title in lost.iter().take(15) {
                        text.push_str(&format!("\n• {title}"));
                    }
                    if lost.len() > 15 {
                        text.push_str(&format!("\n… et {} autre(s)", lost.len() - 15));
                    }
                }
                self.show_message("Scanner les dossiers de musique", text);
            }
            JobResult::Failed(error) => {
                self.show_message("Erreur", format!("L'opération a échoué :\n{error}"));
            }
        }
    }

    pub(super) fn draw_playlists_tab(&mut self, ui: &mut Ui) {
        let mut actions = Vec::new();
        self.sync_playlist_selection();
        let width = ui.available_width();

        let left = egui::SidePanel::left("my-playlists-left")
            .resizable(true)
            .default_width(340.0)
            .width_range(300.0..=(width * 0.6).max(300.0))
            .frame(egui::Frame::none().inner_margin(egui::Margin::same(8.0)))
            .show_inside(ui, |ui| self.draw_left_column(ui, &mut actions));
        egui::CentralPanel::default()
            .frame(egui::Frame::none().inner_margin(egui::Margin::same(8.0)))
            .show_inside(ui, |ui| self.draw_playlist_details(ui, &mut actions));

        if let Some(press) = ui.input(|i| {
            i.pointer
                .any_pressed()
                .then(|| i.pointer.interact_pos())
                .flatten()
        }) {
            self.playlists_ui.focused = left.response.rect.contains(press);
        }
        self.read_playlist_shortcuts(ui.ctx(), &mut actions);
        for action in actions {
            self.apply_action(action);
        }
    }

    /// Garde la sélection valide et fait suivre les vues « à plat ».
    fn sync_playlist_selection(&mut self) {
        let library = &self.custom_playlists;
        let folder_exists = |id: &String| library.folders.iter().any(|f| &f.id == id);
        if self
            .playlists_ui
            .browse
            .as_ref()
            .is_some_and(|id| !folder_exists(id))
        {
            self.playlists_ui.browse = None;
        }
        if self
            .selected_custom_folder_id
            .as_ref()
            .is_some_and(|id| !folder_exists(id))
        {
            self.selected_custom_folder_id = None;
        }
        if let Some(id) = self.selected_custom_playlist_id.clone() {
            match self.playlist_by_id(&id).map(|p| p.folder_id.clone()) {
                Some(folder) if self.playlists_ui.seen.as_ref() != Some(&id) => {
                    self.playlists_ui.browse = folder;
                    self.playlists_ui.seen = Some(id);
                    self.playlists_ui.selected_track = None;
                }
                Some(_) => {}
                None => self.selected_custom_playlist_id = None,
            }
        }
        if self.selected_node().is_none() && self.playlists_ui.mode == ViewMode::Tree {
            if let Some(first) = tree_entries(&self.custom_playlists).into_iter().next() {
                self.select_node(first.node);
            }
        }
    }

    fn read_playlist_shortcuts(&self, context: &egui::Context, actions: &mut Vec<Action>) {
        if !self.playlists_ui.focused
            || self.playlists_ui.dialog.is_some()
            || context.wants_keyboard_input()
        {
            return;
        }
        let shift = Modifiers::COMMAND | Modifiers::SHIFT;
        // Les combinaisons avec Maj d'abord : egui ignorerait sinon Maj.
        for (modifiers, key, action) in [
            (shift, Key::N, Action::NewFolder),
            (shift, Key::M, Action::MoveTo),
            (Modifiers::COMMAND, Key::N, Action::New),
            (Modifiers::COMMAND, Key::D, Action::Duplicate),
            (Modifiers::COMMAND, Key::ArrowUp, Action::Step(-1)),
            (Modifiers::COMMAND, Key::ArrowDown, Action::Step(1)),
            (Modifiers::NONE, Key::Delete, Action::Delete),
        ] {
            if context.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(modifiers, key))) {
                actions.push(action);
            }
        }
    }

    fn draw_left_column(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        ui.label(bold("Mes playlists", 14.0));
        ui.label(
            egui::RichText::new(
                "Glissez un ou plusieurs dossiers ici pour créer une playlist par dossier",
            )
            .size(11.0)
            .color(HINT),
        );

        let third = (ui.available_width() - 2.0 * ui.spacing().item_spacing.x) / 3.0;
        ui.horizontal(|ui| {
            for (mode, icon, label) in [
                (ViewMode::Tree, icon!("arbre.svg"), "Arbre"),
                (ViewMode::Details, icon!("detail.svg"), "Détails"),
                (ViewMode::Icons, icon!("icone.svg"), "Icônes"),
            ] {
                let checked = self.playlists_ui.mode == mode;
                if qt_button(ui, Some(icon), label, Some(third), checked, true).clicked() {
                    actions.push(Action::SetMode(mode));
                }
            }
        });

        // Les boutons sont réservés en bas ; la vue prend la place restante.
        egui::TopBottomPanel::bottom("my-playlists-buttons")
            .frame(egui::Frame::none())
            .show_separator_line(false)
            .show_inside(ui, |ui| {
                let full = ui.available_width();
                let half = (full - ui.spacing().item_spacing.x) * 0.5;
                ui.horizontal(|ui| {
                    if qt_button(
                        ui,
                        Some(icon!("ajout.svg")),
                        "Nouvelle",
                        Some(half),
                        false,
                        true,
                    )
                    .on_hover_text("Nouvelle playlist (Ctrl+N)")
                    .clicked()
                    {
                        actions.push(Action::New);
                    }
                    let icon = Some(icon!("dossier.svg"));
                    if qt_button(ui, icon, "Nouveau dossier", Some(half), false, true)
                        .on_hover_text("Nouveau dossier (Ctrl+Maj+N)")
                        .clicked()
                    {
                        actions.push(Action::NewFolder);
                    }
                });
                let icon = Some(icon!("sauvegarde.svg"));
                if qt_button(
                    ui,
                    icon,
                    "Sauvegarder toutes les playlists",
                    Some(full),
                    false,
                    true,
                )
                .clicked()
                {
                    actions.push(Action::Backup);
                }
                qt_button(
                    ui,
                    None,
                    "Analyser les BPM de toutes les playlists",
                    Some(full),
                    false,
                    false,
                )
                .on_hover_text("L’analyse BPM n’est pas encore migrée vers Rust");
                let icon = Some(icon!("loupe.svg"));
                if qt_button(
                    ui,
                    icon,
                    "Scanner les dossiers de musique",
                    Some(full),
                    false,
                    true,
                )
                .on_hover_text("Retrouver les pistes déplacées ou renommées")
                .clicked()
                {
                    actions.push(Action::Scan);
                }
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::none())
            .show_inside(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                match self.playlists_ui.mode {
                    ViewMode::Tree => self.draw_tree(ui, actions),
                    ViewMode::Details => self.draw_flat(ui, false, actions),
                    ViewMode::Icons => self.draw_flat(ui, true, actions),
                }
            });
    }

    fn cover_of(&mut self, id: &str) -> Option<TextureHandle> {
        // Emprunt de deux champs DIFFÉRENTS de `self` : autorisé par Rust.
        let playlist = self
            .custom_playlists
            .playlists
            .iter()
            .find(|p| p.id == id)?;
        self.playlists_ui.covers.get(playlist)
    }

    fn paint_node_icon(&mut self, ui: &Ui, rect: Rect, node: &Node) {
        match node {
            Node::Folder(_) => {
                tinted(icon!("dossier.svg"), rect.width(), ACCENT).paint_at(ui, rect)
            }
            // Hors écran : inutile de lancer la lecture de la pochette.
            Node::Playlist(id) if ui.is_rect_visible(rect) => {
                let texture = self.cover_of(id);
                paint_cover(ui, rect, texture.as_ref());
            }
            Node::Playlist(_) => {}
        }
    }

    /// Clic, clic droit, glisser-déposer : commun aux trois vues.
    fn node_interactions(
        &mut self,
        ui: &Ui,
        response: &Response,
        node: &Node,
        actions: &mut Vec<Action>,
    ) {
        if response.clicked() || response.secondary_clicked() || response.drag_started() {
            actions.push(Action::Select(node.clone()));
        }
        response.context_menu(|ui| context_menu(ui, Some(node), actions));
        if self.playlists_ui.mode != ViewMode::Tree {
            return;
        }
        response.dnd_set_drag_payload(node.clone());
        let after = ui
            .input(|i| i.pointer.interact_pos())
            .is_some_and(|p| p.y > response.rect.center().y);
        if let Some(dragged) = response.dnd_hover_payload::<Node>() {
            let into = matches!((&*dragged, node), (Node::Playlist(_), Node::Folder(_)));
            if into {
                ui.painter()
                    .rect_stroke(response.rect, 3.0, Stroke::new(1.0, ACCENT));
            } else {
                let y = if after {
                    response.rect.bottom()
                } else {
                    response.rect.top()
                };
                ui.painter()
                    .hline(response.rect.x_range(), y, Stroke::new(2.0, ACCENT));
            }
        }
        if let Some(dragged) = response.dnd_release_payload::<Node>() {
            actions.push(Action::DropNode(
                (*dragged).clone(),
                Some(node.clone()),
                after,
            ));
        }
    }

    /// Zone vide sous les éléments : menu contextuel et dépôt à la racine.
    fn empty_area(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let size = vec2(ui.available_width(), ui.available_height().max(40.0));
        let (_, response) = ui.allocate_exact_size(size, Sense::click());
        response.context_menu(|ui| context_menu(ui, None, actions));
        if let Some(dragged) = response.dnd_release_payload::<Node>() {
            actions.push(Action::DropNode((*dragged).clone(), None, true));
        }
    }

    fn draw_tree(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let entries = tree_entries(&self.custom_playlists);
        let selected = self.selected_node();
        qt_scrollbar(ui);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .drag_to_scroll(false)
            .show(ui, |ui| {
                for entry in &entries {
                    let width = ui.available_width();
                    let (rect, _) = ui.allocate_exact_size(vec2(width, TREE_ROW), Sense::hover());
                    let response = ui.interact(
                        rect,
                        Id::new(("tree-row", format!("{:?}", entry.node))),
                        Sense::click_and_drag(),
                    );
                    row_fill(
                        ui,
                        rect,
                        selected.as_ref() == Some(&entry.node),
                        response.hovered(),
                    );
                    let indent = if entry.indented { TREE_INDENT } else { 0.0 };
                    let icon_rect = Rect::from_min_size(
                        pos2(rect.left() + 24.0 + indent, rect.center().y - 24.0),
                        vec2(48.0, 48.0),
                    );
                    self.paint_node_icon(ui, icon_rect, &entry.node);
                    let is_folder = matches!(entry.node, Node::Folder(_));
                    let font = if is_folder {
                        bold_font(13.0)
                    } else {
                        FontId::proportional(13.0)
                    };
                    let text_x = icon_rect.right() + 6.0;
                    let color = if selected.as_ref() == Some(&entry.node) {
                        ACCENT
                    } else {
                        TEXT
                    };
                    let at = pos2(text_x, rect.center().y);
                    elided(
                        ui,
                        at,
                        rect.right() - text_x - 4.0,
                        &entry.name,
                        font,
                        color,
                    );
                    self.node_interactions(ui, &response, &entry.node, actions);

                    if let Node::Folder(id) = &entry.node {
                        // Déclaré APRÈS la ligne : il est au-dessus et prend le clic.
                        let arrow = Rect::from_center_size(
                            pos2(rect.left() + 11.0, rect.center().y),
                            vec2(22.0, 28.0),
                        );
                        let toggle = ui.interact(arrow, Id::new(("arrow", id)), Sense::click());
                        let c = arrow.center();
                        let points = if entry.expanded {
                            vec![
                                c + vec2(-4.0, -2.0),
                                c + vec2(4.0, -2.0),
                                c + vec2(0.0, 3.0),
                            ]
                        } else {
                            vec![
                                c + vec2(-2.0, -4.0),
                                c + vec2(3.0, 0.0),
                                c + vec2(-2.0, 4.0),
                            ]
                        };
                        ui.painter().add(egui::Shape::convex_polygon(
                            points,
                            TEXT_SECONDARY,
                            Stroke::NONE,
                        ));
                        if toggle.clicked() || response.double_clicked() {
                            actions.push(Action::Toggle(id.clone(), !entry.expanded));
                        }
                    }
                }
                self.empty_area(ui, actions);
            });
    }

    fn draw_flat(&mut self, ui: &mut Ui, icons: bool, actions: &mut Vec<Action>) {
        let browse = self.playlists_ui.browse.clone();
        ui.add_space(4.0);
        // Barre de chemin : bouton « remonter », racine, puis dossier courant.
        ui.horizontal(|ui| {
            let up = qt_button(
                ui,
                Some(icon!("racine.svg")),
                "",
                Some(52.0),
                false,
                browse.is_some(),
            );
            if up.on_hover_text("Remonter au dossier parent").clicked() {
                actions.push(Action::Browse(None));
            }
            ui.add(tinted(icon!("racine.svg"), 18.0, ACCENT));
            if let Some(folder) = browse
                .as_ref()
                .and_then(|id| self.custom_playlists.folders.iter().find(|f| &f.id == id))
            {
                ui.label("›");
                ui.add(tinted(icon!("dossier.svg"), 16.0, ACCENT));
                ui.label(&folder.name);
            }
        });
        ui.add_space(4.0);

        let entries = flat_entries(&self.custom_playlists, browse.as_deref());
        let selected = self.selected_node();
        // Colonnes du mode Détails.
        let (type_x, count_x) = {
            let width = ui.available_width();
            (
                (width - 120.0).max(100.0).min(width * 0.6),
                (width - 50.0).max(170.0),
            )
        };
        if !icons {
            let (header, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
            ui.painter().rect_filled(header, 0.0, BG_SECONDARY);
            for (x, label) in [(4.0, "Nom"), (type_x, "Type"), (count_x, "Pistes")] {
                let at = pos2(header.left() + x, header.center().y);
                elided(ui, at, 80.0, label, FontId::proportional(13.0), TEXT);
                if x > 4.0 {
                    ui.painter().vline(
                        at.x - 5.0,
                        header.y_range(),
                        Stroke::new(1.0, BORDER_BRIGHT),
                    );
                }
            }
        }
        qt_scrollbar(ui);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let size = if icons {
                    vec2(120.0, 110.0)
                } else {
                    vec2(ui.available_width(), 27.0)
                };
                let columns = if icons {
                    ((ui.available_width() / size.x) as usize).max(1)
                } else {
                    1
                };
                for chunk in entries.chunks(columns) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        for entry in chunk {
                            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                            let is_selected = selected.as_ref() == Some(&entry.node);
                            row_fill(ui, rect, is_selected, response.hovered());
                            let color = if is_selected { ACCENT } else { TEXT };
                            let font = FontId::proportional(13.0);
                            if icons {
                                let icon_rect = Rect::from_min_size(
                                    pos2(rect.center().x - 36.0, rect.top() + 4.0),
                                    vec2(72.0, 72.0),
                                );
                                self.paint_node_icon(ui, icon_rect, &entry.node);
                                let mut job = egui::text::LayoutJob::simple(
                                    entry.name.clone(),
                                    font,
                                    color,
                                    size.x - 8.0,
                                );
                                job.halign = Align::Center;
                                job.wrap.max_rows = 2;
                                let galley = ui.fonts(|fonts| fonts.layout_job(job));
                                let at = pos2(rect.center().x, icon_rect.bottom() + 2.0);
                                ui.painter().galley(at, galley, color);
                            } else {
                                let icon_rect = Rect::from_min_size(
                                    pos2(rect.left() + 4.0, rect.center().y - 12.0),
                                    vec2(24.0, 24.0),
                                );
                                self.paint_node_icon(ui, icon_rect, &entry.node);
                                let y = rect.center().y;
                                let name_x = icon_rect.right() + 6.0;
                                let width = rect.left() + type_x - name_x - 8.0;
                                elided(
                                    ui,
                                    pos2(name_x, y),
                                    width,
                                    &entry.name,
                                    font.clone(),
                                    color,
                                );
                                let (kind, count) = match entry.node {
                                    Node::Folder(_) => ("Dossier", String::new()),
                                    Node::Playlist(_) => ("Playlist", entry.tracks.to_string()),
                                };
                                let at = pos2(rect.left() + type_x, y);
                                elided(ui, at, count_x - type_x - 4.0, kind, font.clone(), color);
                                let at = pos2(rect.left() + count_x, y);
                                elided(ui, at, 50.0, &count, font, color);
                            }
                            self.node_interactions(ui, &response, &entry.node, actions);
                            if response.double_clicked() {
                                if let Node::Folder(id) = &entry.node {
                                    actions.push(Action::Browse(Some(id.clone())));
                                }
                            }
                        }
                    });
                }
                self.empty_area(ui, actions);
            });
    }

    fn draw_playlist_details(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let id = self.selected_custom_playlist_id.clone();
        let texture = id.as_deref().and_then(|id| self.cover_of(id));
        let playlist = id.as_deref().and_then(|id| self.playlist_by_id(id));
        let enabled = playlist.is_some();
        let favorites = playlist.is_some_and(|p| p.is_favorites);

        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(80.0, 80.0), Sense::hover());
            ui.painter()
                .rect_filled(rect, 0.0, Color32::from_black_alpha(38));
            paint_cover(ui, rect.shrink(1.0), texture.as_ref());
            ui.painter()
                .rect_stroke(rect, 0.0, Stroke::new(1.0, COVER_BORDER));
            ui.add_space(4.0);
            ui.vertical(|ui| {
                let Some(playlist) = playlist else {
                    ui.label(bold("—", 15.0));
                    return;
                };
                ui.label(bold(&playlist.name, 15.0));
                ui.horizontal_wrapped(|ui| {
                    if playlist.moods.is_empty() {
                        ui.label("Aucune humeur associée");
                    }
                    for mood in &playlist.moods {
                        if MOOD_NAMES.contains(&mood.as_str()) {
                            ui.add(tinted(mood_icon(mood), 20.0, ACCENT));
                        }
                        ui.label(mood);
                    }
                });
                let count = playlist.tracks.len();
                let total: f64 = playlist.tracks.iter().map(|t| t.duration.max(0.0)).sum();
                let plural = if count > 1 { "s" } else { "" };
                ui.label(format!(
                    "{count} piste{plural} · {}",
                    format_clock(Duration::from_secs(total as u64))
                ));
            });
        });

        ui.horizontal(|ui| {
            let editable = enabled && !favorites;
            if qt_button(
                ui,
                Some(icon!("editer.svg")),
                "Éditer",
                None,
                false,
                enabled,
            )
            .clicked()
            {
                actions.push(Action::Edit);
            }
            let icon = Some(icon!("ajout.svg"));
            if qt_button(ui, icon, "Fichiers", None, false, editable).clicked() {
                actions.push(Action::AddFiles);
            }
            let icon = Some(icon!("dossier.svg"));
            if qt_button(ui, icon, "Dossier", None, false, editable).clicked() {
                actions.push(Action::AddFolder);
            }
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                if qt_button(ui, Some(icon!("play.svg")), "Charger", None, false, enabled).clicked()
                {
                    actions.push(Action::Load);
                }
            });
        });

        let selected_track = self.playlists_ui.selected_track;
        ui.horizontal(|ui| {
            ui.label("Pistes (glisser pour réordonner) :");
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                let can_remove = !favorites && selected_track.is_some();
                let icon = Some(icon!("retirer.svg"));
                if qt_button(ui, icon, "Retirer la piste", None, false, can_remove).clicked() {
                    actions.push(Action::RemoveTrack);
                }
            });
        });

        egui::Frame::none()
            .fill(BG_LIST)
            .stroke(Stroke::new(1.0, BORDER))
            .rounding(8.0)
            .inner_margin(egui::Margin::same(2.0))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                qt_scrollbar(ui);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .drag_to_scroll(false)
                    .show(ui, |ui| {
                        let tracks = playlist.map_or(&[][..], |p| p.tracks.as_slice());
                        for (index, track) in tracks.iter().enumerate() {
                            draw_track_row(
                                ui,
                                index,
                                track,
                                selected_track == Some(index),
                                actions,
                            );
                        }
                    });
            });
    }

    fn apply_action(&mut self, action: Action) {
        let node = self.selected_node();
        let playlist_id = self.selected_custom_playlist_id.clone();
        match action {
            Action::Select(node) => self.select_node(node),
            Action::Browse(folder) => {
                self.playlists_ui.browse = folder;
                self.selected_custom_playlist_id = None;
                self.selected_custom_folder_id = None;
            }
            Action::Toggle(id, expanded) => self.toggle_custom_folder(&id, expanded),
            Action::SetMode(mode) => {
                self.playlists_ui.mode = mode;
                self.playlists_ui.browse = match &playlist_id {
                    Some(id) => self.playlist_by_id(id).and_then(|p| p.folder_id.clone()),
                    None if self.selected_custom_folder_id.is_some() => None,
                    None => self.playlists_ui.browse.take(),
                };
                self.session.playlist_view_mode = mode.as_session().to_owned();
                self.mark_session_dirty();
            }
            Action::New => {
                self.playlists_ui.dialog = Some(Dialog::Playlist(PlaylistDialog {
                    id: None,
                    name: String::new(),
                    name_locked: false,
                    moods: Vec::new(),
                    cover_source: None,
                    preview: None,
                    focus: true,
                    error: None,
                }));
            }
            Action::Edit => {
                let dialog = playlist_id.and_then(|id| {
                    let preview = self.cover_of(&id);
                    let playlist = self.playlist_by_id(&id)?;
                    Some(PlaylistDialog {
                        name: playlist.name.clone(),
                        name_locked: playlist.is_favorites,
                        moods: playlist.moods.clone(),
                        cover_source: None,
                        preview,
                        focus: true,
                        error: None,
                        id: Some(id),
                    })
                });
                self.playlists_ui.dialog = dialog.map(Dialog::Playlist);
            }
            Action::NewFolder => {
                self.playlists_ui.dialog = Some(Dialog::Folder {
                    id: None,
                    name: String::new(),
                    focus: true,
                });
            }
            Action::RenameFolder => {
                if let Some(Node::Folder(id)) = node {
                    let folder = self.custom_playlists.folders.iter().find(|f| f.id == id);
                    let name = folder.map(|f| f.name.clone()).unwrap_or_default();
                    self.playlists_ui.dialog = Some(Dialog::Folder {
                        id: Some(id),
                        name,
                        focus: true,
                    });
                }
            }
            Action::Delete => {
                let favorites = playlist_id
                    .as_deref()
                    .and_then(|id| self.playlist_by_id(id))
                    .is_some_and(|p| p.is_favorites);
                if favorites {
                    self.show_message(
                        "Favoris",
                        "La playlist de favoris ne peut pas être supprimée.",
                    );
                } else {
                    self.playlists_ui.dialog = node.map(Dialog::Delete);
                }
            }
            Action::Duplicate => {
                if let Some(source) = playlist_id {
                    if let Some(new_id) = self.edit_library(|l| duplicate(l, &source)) {
                        self.copy_cover_after_duplicate(&new_id);
                        self.select_node(Node::Playlist(new_id));
                    }
                }
            }
            Action::Step(direction) => match node {
                Some(Node::Playlist(id)) => self.reorder_custom_playlist(&id, direction),
                Some(Node::Folder(id)) => self.reorder_custom_folder(&id, direction),
                None => {}
            },
            Action::MoveTo => {
                if let Some(id) = playlist_id {
                    let target = self.playlist_by_id(&id).and_then(|p| p.folder_id.clone());
                    self.playlists_ui.dialog = Some(Dialog::Move { id, target });
                }
            }
            Action::LoadFolder => {
                if let Some(Node::Folder(id)) = node {
                    let tracks: Vec<Track> = playlists_in(&self.custom_playlists, Some(&id))
                        .into_iter()
                        .flat_map(|p| p.tracks.iter().cloned())
                        .collect();
                    if tracks.is_empty() {
                        self.show_message(
                            "Dossier vide",
                            "Ce dossier ne contient aucune piste à lire.",
                        );
                    } else {
                        self.play_track_collection(&tracks, "Dossier de playlists");
                    }
                }
            }
            Action::AddQueue => {
                if let Some(id) = playlist_id {
                    self.add_queue_to_custom_playlist(&id);
                }
            }
            Action::Backup => self.export_custom_playlists(),
            Action::Scan => {
                let folders = self.library_folders.clone();
                if folders.is_empty() {
                    self.show_message(
                        "Scanner les dossiers de musique",
                        "Aucun dossier de musique n'est configuré.\nAjoutez-en dans Paramètres → Bibliothèque.",
                    );
                } else {
                    let tracks: Vec<Track> = self
                        .custom_playlists
                        .playlists
                        .iter()
                        .flat_map(|p| p.tracks.iter().cloned())
                        .collect();
                    self.start_job("Recherche des pistes manquantes", move |report| {
                        relocate(tracks, folders, report)
                    });
                }
            }
            Action::AddFiles => {
                let Some(playlist_id) = playlist_id else {
                    return;
                };
                let Some(files) = rfd::FileDialog::new()
                    .add_filter("Fichiers audio", &AUDIO_EXTENSIONS)
                    .pick_files()
                else {
                    return;
                };
                self.add_to_playlist(playlist_id, move || Ok(files));
            }
            Action::AddFolder => {
                let Some(playlist_id) = playlist_id else {
                    return;
                };
                let Some(folder) = rfd::FileDialog::new().pick_folder() else {
                    return;
                };
                self.add_to_playlist(playlist_id, move || audio_files_in(&folder));
            }
            Action::Load => {
                if let Some(id) = playlist_id {
                    if self
                        .playlist_by_id(&id)
                        .is_some_and(|p| p.tracks.is_empty())
                    {
                        self.show_message(
                            "Playlist vide",
                            "Cette playlist ne contient aucune piste.",
                        );
                    } else {
                        self.playlists_ui.dialog = Some(Dialog::Load {
                            id,
                            mode: PlaylistLoadMode::Replace,
                        });
                    }
                }
            }
            Action::RemoveTrack => {
                if let (Some(id), Some(index)) =
                    (playlist_id, self.playlists_ui.selected_track.take())
                {
                    self.remove_track_from_custom_playlist(&id, index);
                }
            }
            Action::SelectTrack(index) => self.playlists_ui.selected_track = Some(index),
            Action::MoveTrack(from, to) => {
                if let Some(id) = playlist_id {
                    let moved = self.edit_library(|library| {
                        let playlist = library.playlists.iter_mut().find(|p| p.id == id);
                        Ok(playlist.is_some_and(|p| move_item(&mut p.tracks, from, to)))
                    });
                    if moved == Some(true) {
                        self.playlists_ui.selected_track = Some(to);
                    }
                }
            }
            Action::DropNode(dragged, target, after) => {
                self.edit_library(|l| drop_node(l, &dragged, target.as_ref(), after));
                self.playlists_ui.seen = None;
            }
        }
    }

    fn add_to_playlist(
        &mut self,
        playlist_id: String,
        files: impl FnOnce() -> io::Result<Vec<PathBuf>> + Send + 'static,
    ) {
        let known: HashSet<String> = self
            .playlist_by_id(&playlist_id)
            .map(|p| p.tracks.iter().map(|t| t.path.clone()).collect())
            .unwrap_or_default();
        self.start_job("Ajout de pistes", move |report| {
            let mut files = match files() {
                Ok(files) => files,
                Err(error) => return JobResult::Failed(error.to_string()),
            };
            files.retain(|path| !path.to_str().is_some_and(|p| known.contains(p)));
            let (tracks, failed) = read_tracks(&files, report, "Ajout des pistes à la playlist…");
            JobResult::Added {
                playlist_id,
                tracks,
                failed,
            }
        });
    }

    /// La copie ne doit pas partager le fichier image de l'original (supprimer
    /// l'une effacerait la pochette de l'autre).
    fn copy_cover_after_duplicate(&mut self, id: &str) {
        let Some(source) = self
            .playlist_by_id(id)
            .map(|p| p.cover_path.clone())
            .filter(|name| !name.is_empty())
        else {
            return;
        };
        let name = format!("{id}.jpg");
        let copied = covers_dir().and_then(|dir| std::fs::copy(dir.join(&source), dir.join(&name)));
        let cover = if copied.is_ok() { name } else { String::new() };
        self.edit_library(|library| {
            if let Some(playlist) = library.playlists.iter_mut().find(|p| p.id == id) {
                playlist.cover_path = cover;
            }
            Ok(())
        });
    }

    pub(super) fn draw_playlist_dialogs(&mut self, context: &egui::Context) {
        if let Some(job) = &self.playlists_ui.job {
            modal(context, job.title, 380.0, |ui| {
                ui.label(&job.label);
                let (done, total) = job.progress;
                let bar = if total == 0 {
                    egui::ProgressBar::new(0.0).animate(true)
                } else {
                    egui::ProgressBar::new(done as f32 / total as f32).show_percentage()
                };
                ui.add(bar.fill(ACCENT_DARK));
            });
            return;
        }
        // `take()` sort le dialogue de `self` ; on le remet s'il reste ouvert.
        // Pendant ce temps on peut librement appeler des méthodes sur `self`.
        let Some(mut dialog) = self.playlists_ui.dialog.take() else {
            return;
        };
        let (mut accepted, mut rejected) = (false, false);
        match &mut dialog {
            Dialog::Playlist(form) => modal(context, "Playlist personnalisée", 400.0, |ui| {
                (accepted, rejected) = playlist_form(ui, form);
            }),
            Dialog::Folder { id, name, focus } => {
                let title = if id.is_some() {
                    "Renommer le dossier"
                } else {
                    "Nouveau dossier"
                };
                modal(context, title, 300.0, |ui| {
                    ui.label("Nom du dossier :");
                    let field =
                        ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY));
                    keep_requesting_focus(&field, focus);
                    (accepted, rejected) = dialog_buttons(ui, "OK", true);
                });
            }
            Dialog::Move { target, .. } => modal(context, "Déplacer la playlist", 300.0, |ui| {
                ui.label("Vers :");
                let folders = sorted_folders(&self.custom_playlists);
                let current = folders
                    .iter()
                    .find(|f| Some(&f.id) == target.as_ref())
                    .map_or("(Racine)", |f| f.name.as_str());
                egui::ComboBox::from_id_salt("move-target")
                    .width(280.0)
                    .selected_text(current)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(target, None, "(Racine)");
                        for folder in &folders {
                            ui.selectable_value(target, Some(folder.id.clone()), &folder.name);
                        }
                    });
                (accepted, rejected) = dialog_buttons(ui, "OK", true);
            }),
            Dialog::Delete(node) => {
                let (title, question) = match node {
                    Node::Playlist(id) => (
                        "Supprimer la playlist",
                        format!(
                            "Voulez-vous vraiment supprimer « {} » ?\nLes fichiers audio ne seront pas supprimés.",
                            self.playlist_by_id(id).map_or("", |p| p.name.as_str())
                        ),
                    ),
                    Node::Folder(id) => (
                        "Supprimer le dossier",
                        format!(
                            "Voulez-vous vraiment supprimer le dossier « {} » ?\nSes playlists seront remontées à la racine.",
                            self.custom_playlists
                                .folders
                                .iter()
                                .find(|f| &f.id == id)
                                .map_or("", |f| f.name.as_str())
                        ),
                    ),
                };
                modal(context, title, 380.0, |ui| {
                    ui.label(question);
                    (accepted, rejected) = dialog_buttons(ui, "Oui", true);
                });
            }
            Dialog::Load { id, mode } => {
                let name = self.playlist_by_id(id).map_or("", |p| p.name.as_str());
                modal(context, "Charger la playlist", 400.0, |ui| {
                    ui.label(format!("Que faire avec « {name} » ?"));
                    ui.radio_value(
                        mode,
                        PlaylistLoadMode::Replace,
                        "Remplacer la liste de lecture actuelle et lancer la lecture",
                    );
                    ui.radio_value(
                        mode,
                        PlaylistLoadMode::Append,
                        "Ajouter à la suite de la liste de lecture actuelle",
                    );
                    (accepted, rejected) = dialog_buttons(ui, "OK", true);
                });
            }
            Dialog::Message { title, text } => modal(context, title, 380.0, |ui| {
                ui.label(text.as_str());
                (accepted, rejected) = dialog_buttons(ui, "OK", false);
            }),
        }
        if rejected {
            return;
        }
        if !accepted {
            self.playlists_ui.dialog = Some(dialog);
            return;
        }
        match dialog {
            Dialog::Playlist(form) => self.submit_playlist_form(form),
            Dialog::Folder { id, name, focus } => {
                if name.trim().is_empty() {
                    self.playlists_ui.dialog = Some(Dialog::Folder { id, name, focus });
                    return;
                }
                let saved = self.edit_library(|library| match &id {
                    Some(id) => rename_playlist_folder(library, id, &name).map(|()| id.clone()),
                    None => create_playlist_folder(library, &name),
                });
                if let Some(id) = saved {
                    self.playlists_ui.browse = None;
                    self.select_node(Node::Folder(id));
                }
            }
            Dialog::Move { id, target } => {
                self.move_playlist_to_folder(&id, target.as_deref());
                self.playlists_ui.seen = None;
            }
            Dialog::Delete(Node::Folder(id)) => {
                self.edit_library(|l| delete_playlist_folder(l, &id));
            }
            Dialog::Delete(Node::Playlist(id)) => {
                let cover = self.playlist_by_id(&id).map(|p| p.cover_path.clone());
                if self
                    .edit_library(|l| delete_custom_playlist(l, &id))
                    .is_some()
                {
                    self.selected_custom_playlist_id = None;
                    if let Some(name) = cover.filter(|name| !name.is_empty()) {
                        // Un fichier orphelin est sans conséquence.
                        let _ = covers_dir().and_then(|dir| std::fs::remove_file(dir.join(name)));
                    }
                }
            }
            Dialog::Load { id, mode } => self.load_custom_playlist_with_mode(&id, mode),
            Dialog::Message { .. } => {}
        }
    }

    fn submit_playlist_form(&mut self, mut form: PlaylistDialog) {
        if form.name.trim().is_empty() {
            form.focus = true;
            self.playlists_ui.dialog = Some(Dialog::Playlist(form));
            return;
        }
        let folder = self.scope_folder();
        let saved = self.edit_library(|library| {
            let id = match &form.id {
                Some(id) => {
                    if !form.name_locked {
                        rename_custom_playlist(library, id, &form.name)?;
                    }
                    id.clone()
                }
                None => {
                    let id = create_custom_playlist(library, &form.name)?;
                    if let Some(folder) = &folder {
                        move_playlist_to_folder(library, &id, Some(folder))?;
                    }
                    id
                }
            };
            let known: Vec<String> = form
                .moods
                .iter()
                .filter(|mood| MOOD_NAMES.contains(&mood.as_str()))
                .cloned()
                .collect();
            set_custom_playlist_moods(library, &id, &known)?;
            Ok(id)
        });
        let Some(id) = saved else {
            form.error = self.error_message.clone();
            self.playlists_ui.dialog = Some(Dialog::Playlist(form));
            return;
        };
        if let Some(source) = &form.cover_source {
            let name = format!("{id}.jpg");
            match save_cover(source, &name) {
                Ok(()) => {
                    self.edit_library(|library| {
                        if let Some(p) = library.playlists.iter_mut().find(|p| p.id == id) {
                            p.cover_path = name.clone();
                        }
                        Ok(())
                    });
                    // Même nom de fichier, contenu différent : vider le cache.
                    self.playlists_ui.covers.textures.clear();
                }
                Err(error) => self.show_message(
                    "Cover non enregistrée",
                    format!("L'image sélectionnée n'a pas pu être enregistrée : {error}"),
                ),
            }
        }
        self.playlists_ui.seen = None;
        self.select_node(Node::Playlist(id));
        self.playlists_ui.seen = None;
    }
}

/// Contenu du dialogue de création / édition (`PlaylistDialog`).
fn playlist_form(ui: &mut Ui, form: &mut PlaylistDialog) -> (bool, bool) {
    ui.label("Nom de la playlist :");
    let field = egui::TextEdit::singleline(&mut form.name)
        .hint_text("Ma playlist")
        .desired_width(f32::INFINITY);
    let field = ui.add_enabled(!form.name_locked, field);
    keep_requesting_focus(&field, &mut form.focus);

    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(64.0, 64.0), Sense::hover());
        paint_cover(ui, rect.shrink(1.0), form.preview.as_ref());
        ui.painter()
            .rect_stroke(rect, 0.0, Stroke::new(1.0, COVER_BORDER));
        if qt_button(ui, None, "Choisir une image…", None, false, true).clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("Images", &["png", "jpg", "jpeg", "bmp", "webp"])
                .pick_file()
            {
                let thumbnail =
                    std::fs::read(&path).and_then(|bytes| decode_cover_art_thumbnail(&bytes));
                match thumbnail {
                    Ok(thumbnail) => {
                        form.preview = Some(load_texture(ui.ctx(), 0, &thumbnail));
                        form.cover_source = Some(path);
                        form.error = None;
                    }
                    Err(error) => form.error = Some(format!("image illisible : {error}")),
                }
            }
        }
    });

    ui.label("Humeurs associées :");
    let width = (ui.available_width() - 2.0 * ui.spacing().item_spacing.x) / 3.0;
    for row in MOOD_NAMES.chunks(3) {
        ui.horizontal(|ui| {
            for &mood in row {
                let checked = form.moods.iter().any(|m| m == mood);
                let icon = Some(mood_icon(mood));
                if qt_button(ui, icon, mood, Some(width), checked, true).clicked() {
                    // Les humeurs inconnues (ajoutées ailleurs) sont conservées.
                    if checked {
                        form.moods.retain(|m| m != mood);
                    } else {
                        form.moods.push(mood.to_owned());
                    }
                }
            }
        });
    }
    if let Some(error) = &form.error {
        ui.colored_label(Color32::from_rgb(255, 115, 115), error);
    }
    dialog_buttons(ui, "OK", true)
}

fn draw_track_row(
    ui: &mut Ui,
    index: usize,
    track: &Track,
    selected: bool,
    actions: &mut Vec<Action>,
) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    let response = ui.interact(rect, Id::new(("track-row", index)), Sense::click_and_drag());
    row_fill(ui, rect, selected, response.hovered());
    if selected {
        let bar = Rect::from_min_size(rect.min, vec2(3.0, rect.height()));
        ui.painter().rect_filled(bar, 0.0, ACCENT);
    }
    ui.painter().hline(
        rect.x_range(),
        rect.bottom(),
        Stroke::new(1.0, BG_SECONDARY),
    );
    let title = if track.title.is_empty() {
        Path::new(&track.path)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    } else {
        track.title.clone()
    };
    let artist = if track.artist.is_empty() {
        String::new()
    } else {
        format!(" — {}", track.artist)
    };
    let duration = if track.duration > 0.0 {
        format_clock(Duration::from_secs(track.duration as u64))
    } else {
        "--:--".to_owned()
    };
    let color = if selected { ACCENT_HOVER } else { TEXT };
    let at = pos2(rect.left() + 12.0, rect.center().y);
    let text = format!("{title}{artist}   {duration}");
    elided(
        ui,
        at,
        rect.width() - 24.0,
        &text,
        FontId::proportional(13.0),
        color,
    );

    if response.clicked() || response.drag_started() {
        actions.push(Action::SelectTrack(index));
    }
    response.dnd_set_drag_payload(TrackDrag(index));
    let after = ui
        .input(|i| i.pointer.interact_pos())
        .is_some_and(|p| p.y > rect.center().y);
    if response.dnd_hover_payload::<TrackDrag>().is_some() {
        let y = if after { rect.bottom() } else { rect.top() };
        ui.painter()
            .hline(rect.x_range(), y, Stroke::new(2.0, ACCENT));
    }
    if let Some(from) = response.dnd_release_payload::<TrackDrag>() {
        // Position d'insertion, corrigée du « trou » laissé par la piste retirée.
        let slot = index + usize::from(after);
        let to = if from.0 < slot { slot - 1 } else { slot };
        if to != from.0 {
            actions.push(Action::MoveTrack(from.0, to));
        }
    }
    response.on_hover_text(&track.path);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library() -> PlaylistLibrary {
        let mut library = PlaylistLibrary::default();
        for name in ["A", "B", "C"] {
            create_custom_playlist(&mut library, name).unwrap();
        }
        create_playlist_folder(&mut library, "Jazz").unwrap();
        library
    }

    fn names(library: &PlaylistLibrary, folder: Option<&str>) -> Vec<String> {
        playlists_in(library, folder)
            .iter()
            .map(|p| p.name.clone())
            .collect()
    }

    #[test]
    fn dropping_a_playlist_reorders_or_moves_it() {
        let mut library = library();
        let id = |n: usize| Node::Playlist(format!("rust-playlist-{n}"));
        drop_node(&mut library, &id(3), Some(&id(1)), false).unwrap();
        assert_eq!(names(&library, None), ["C", "A", "B"]);
        let folder = Node::Folder("rust-folder-1".to_owned());
        drop_node(&mut library, &id(1), Some(&folder), false).unwrap();
        assert_eq!(names(&library, Some("rust-folder-1")), ["A"]);
        drop_node(&mut library, &id(1), None, true).unwrap();
        assert_eq!(names(&library, None), ["C", "B", "A"]);
    }

    #[test]
    fn duplicate_keeps_folder_and_goes_last() {
        let mut library = library();
        move_playlist_to_folder(&mut library, "rust-playlist-1", Some("rust-folder-1")).unwrap();
        duplicate(&mut library, "rust-playlist-1").unwrap();
        assert_eq!(names(&library, Some("rust-folder-1")), ["A", "A (copie)"]);
    }

    #[test]
    fn missing_track_is_found_by_size_then_by_tags() {
        let track = |path: &str, title: &str, size| Track {
            path: path.to_owned(),
            title: title.to_owned(),
            file_size: size,
            ..Default::default()
        };
        let index = [
            track("new1", "x", Some(10)),
            track("new2", "Song", Some(20)),
        ];
        let by_size = find_replacement(&track("old", "other", Some(10)), &index);
        assert_eq!(by_size.map(|t| t.path.as_str()), Some("new1"));
        let by_title = find_replacement(&track("old", " song ", None), &index);
        assert_eq!(by_title.map(|t| t.path.as_str()), Some("new2"));
    }
}
