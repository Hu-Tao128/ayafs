use crate::core::{
    archive::{compress_item, extract_archive, is_supported_archive, ArchiveFormat},
    create_directory, format_size, get_free_space, get_places, is_image_file, list_directory,
    open_with_system,
    ops::{
        copy_item, delete_permanently, is_in_trash, move_item, move_to_trash, rename_item,
        restore_from_trash, ClipboardOp,
    },
    preview::make_thumbnail,
    storage::{list_partitions, mount_device, unmount_device, BlockDevice},
    trim_heap, FileEntry,
};
use fltk::{
    app,
    browser::HoldBrowser,
    button::Button,
    dialog,
    enums::{Align, CallbackTrigger, Color, Event, Font, FrameType, Key},
    frame::Frame,
    group::Flex,
    image::SharedImage,
    input::Input,
    menu::{MenuButton, MenuButtonType},
    prelude::*,
    window::Window,
};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::thread;

const HEX_BASE: u32 = 0x1e1e2e;
const HEX_SIDEBAR: u32 = 0x181825;
const HEX_SURFACE: u32 = 0x252536;
const HEX_BORDER: u32 = 0x313244;
const HEX_SELECTION: u32 = 0x36384f;
const HEX_TEXT: u32 = 0xcdd6f4;
const HEX_MUTED: u32 = 0x8990a8;
const HEX_ACCENT: u32 = 0x89b4fa;

enum BgMessage {
    Extracted(Result<PathBuf, String>),
    Compressed(Result<PathBuf, String>),
    Copied(Result<PathBuf, String>),
    Moved(Result<PathBuf, String>),
    Trashed(Result<PathBuf, String>),
    Restored(Result<PathBuf, String>),
    DeletedPerm(Result<(), String>),
    Mounted(Result<PathBuf, String>),
    Unmounted(Result<String, String>),
}

fn style_button(btn: &mut Button, primary: bool) {
    btn.set_frame(FrameType::BorderBox);
    btn.set_label_size(11);
    btn.set_label_font(Font::Helvetica);
    if primary {
        btn.set_color(Color::from_hex(HEX_ACCENT));
        btn.set_label_color(Color::from_hex(HEX_SIDEBAR));
    } else {
        btn.set_color(Color::from_hex(HEX_SURFACE));
        btn.set_label_color(Color::from_hex(HEX_TEXT));
    }
}

fn style_input(inp: &mut Input, mono: bool) {
    inp.set_frame(FrameType::BorderBox);
    inp.set_color(Color::from_hex(HEX_SURFACE));
    inp.set_text_color(Color::from_hex(HEX_TEXT));
    inp.set_cursor_color(Color::from_hex(HEX_ACCENT));
    if mono {
        inp.set_text_font(Font::Courier);
        inp.set_text_size(12);
    } else {
        inp.set_text_font(Font::Helvetica);
        inp.set_text_size(11);
    }
}

fn style_browser(b: &mut HoldBrowser, bg_hex: u32) {
    b.set_frame(FrameType::FlatBox);
    b.set_color(Color::from_hex(bg_hex));
    b.set_selection_color(Color::from_hex(HEX_SELECTION));
    b.set_label_color(Color::from_hex(HEX_TEXT));
    b.set_text_size(12);
}

fn truncate_pad(s: &str, width: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() > width {
        let mut out: String = chars[..width.saturating_sub(3)].iter().collect();
        out.push_str("...");
        out
    } else {
        format!("{:<width$}", s, width = width)
    }
}

fn entry_badge(item: &FileEntry) -> &'static str {
    if item.is_dir {
        "[DIR]"
    } else if is_supported_archive(&item.path) {
        "[ZIP]"
    } else if is_image_file(&item.path) {
        "[IMG]"
    } else if item.file_type == "Codigo" {
        "[SRC]"
    } else if item.file_type == "Documento PDF" || item.file_type == "Texto / Doc" {
        "[DOC]"
    } else {
        "     "
    }
}

#[derive(Clone, Debug)]
struct VisibleEntry {
    path: PathBuf,
    is_dir: bool,
}

impl VisibleEntry {
    fn name(&self) -> String {
        self.path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string()
    }
}

/// Detecta Ctrl+<letra>. En X11 `event_text()` devuelve el caracter de control
/// (p.ej. \x06 para Ctrl+F), por lo que se compara primero `event_key()`.
fn ctrl_matches(letter: char) -> bool {
    if !app::is_event_ctrl() {
        return false;
    }
    let key = app::event_key().bits();
    let lower = letter.to_ascii_lowercase() as i32;
    let upper = letter.to_ascii_uppercase() as i32;
    if key == lower || key == upper {
        return true;
    }
    let txt = app::event_text();
    let mut chars = txt.chars();
    matches!((chars.next(), chars.next()), (Some(c), None) if c.eq_ignore_ascii_case(&letter))
}

fn open_image_preview(path: &Path, status_left: &mut Frame) {
    let max_w: u32 = 640;
    let max_h: u32 = 410;

    // Genera una miniatura con herramienta externa para no decodificar la imagen
    // completa dentro de este proceso (evita picos de decenas de MiB).
    let thumb = make_thumbnail(path, max_w, max_h);
    let load_path: &Path = thumb
        .as_ref()
        .map(|t| t.path.as_path())
        .unwrap_or(path);

    let mut img = match SharedImage::load(load_path) {
        Ok(i) => i,
        Err(e) => {
            if let Some(t) = &thumb {
                t.remove();
            }
            status_left.set_label(&format!(" No se pudo cargar imagen: {:?}", e));
            return;
        }
    };

    let loaded_w = img.w();
    let loaded_h = img.h();
    if loaded_w <= 0 || loaded_h <= 0 {
        if let Some(t) = &thumb {
            t.remove();
        }
        status_left.set_label(" Imagen vacia o formato no soportado");
        return;
    }

    if thumb.is_none() && (loaded_w > max_w as i32 || loaded_h > max_h as i32) {
        // Respaldo sin herramientas externas: solo cambia el tamano de dibujo.
        img.scale(max_w as i32, max_h as i32, true, true);
    }

    let dims = match &thumb {
        Some(t) => match (t.orig_w, t.orig_h) {
            (Some(w), Some(h)) => Some((w, h)),
            _ => None,
        },
        None => Some((loaded_w as u32, loaded_h as u32)),
    };

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Imagen");

    let mut win = Window::default()
        .with_size(680, 470)
        .with_label(&format!("Vista previa - {}", file_name));
    win.set_color(Color::from_hex(HEX_SIDEBAR));

    let mut col = Flex::default_fill().column();
    col.set_margin(6);
    col.set_pad(6);

    let mut canvas = Frame::default();
    canvas.set_frame(FrameType::BorderBox);
    canvas.set_color(Color::from_hex(HEX_BASE));
    canvas.set_image(Some(img));

    let info_text = match dims {
        Some((w, h)) => format!(" {}  ({} x {} px)  |  Esc: cerrar", file_name, w, h),
        None => format!(" {}  |  Esc: cerrar", file_name),
    };
    let mut footer = Flex::default().row();
    let mut info = Frame::default()
        .with_label(&info_text)
        .with_align(Align::Left | Align::Inside);
    info.set_label_font(Font::Helvetica);
    info.set_label_size(11);
    info.set_label_color(Color::from_hex(HEX_MUTED));

    let mut btn_close = Button::default().with_label("Cerrar");
    style_button(&mut btn_close, true);
    footer.fixed(&btn_close, 70);
    footer.end();
    col.fixed(&footer, 26);

    col.end();
    win.end();
    win.make_modal(true);
    win.show();
    // Asegura que la ventana reciba el teclado (Esc/Enter) aunque el gestor de
    // ventanas no le de el foco automaticamente al mostrarse.
    {
        let mut wf = win.clone();
        let _ = wf.take_focus();
    }

    let mut win_btn = win.clone();
    btn_close.set_callback(move |_| {
        win_btn.hide();
    });

    win.handle(move |w, ev| {
        if ev == Event::KeyDown
            && (app::event_key() == Key::Escape || app::event_key() == Key::Enter)
        {
            w.hide();
            true
        } else {
            false
        }
    });

    while win.shown() {
        app::wait();
    }
    // Liberar recursos de imagen y ventana al cerrar para mantener el RSS minimo
    canvas.set_image(None::<SharedImage>);
    Window::delete(win);
    if let Some(t) = &thumb {
        t.remove();
    }
    trim_heap();
}

pub fn run_gui(start_path: PathBuf) {
    let app = app::App::default();
    app::set_scheme(app::Scheme::Base);
    app::background(0x1e, 0x1e, 0x2e);
    app::background2(0x1e, 0x1e, 0x2e);
    app::foreground(0xcd, 0xd6, 0xf4);
    app::set_selection_color(0x36, 0x38, 0x4f);

    let (sender, receiver) = app::channel::<BgMessage>();

    let mut wind = Window::default()
        .with_size(820, 510)
        .with_label("ayadir - Gestor Ligero");
    wind.set_color(Color::from_hex(HEX_BORDER));

    let mut root_col = Flex::default_fill().column();
    root_col.set_margin(1);
    root_col.set_pad(1);

    // 1. Barra superior
    let mut top_bar = Flex::default().row();
    top_bar.set_frame(FrameType::FlatBox);
    top_bar.set_color(Color::from_hex(HEX_SIDEBAR));
    top_bar.set_margin(4);
    top_bar.set_pad(4);

    let mut btn_back = Button::default().with_label("<");
    let mut btn_fwd = Button::default().with_label(">");
    let mut btn_up = Button::default().with_label("^");
    style_button(&mut btn_back, false);
    style_button(&mut btn_fwd, false);
    style_button(&mut btn_up, false);
    btn_back.set_tooltip("Atras (Alt+Izquierda)");
    btn_fwd.set_tooltip("Adelante (Alt+Derecha)");
    btn_up.set_tooltip("Subir (Alt+Arriba / Retroceso)");

    let mut path_input = Input::default();
    style_input(&mut path_input, true);
    path_input.set_value(&start_path.to_string_lossy());
    path_input.set_trigger(CallbackTrigger::EnterKey);

    let mut filter_input = Input::default();
    style_input(&mut filter_input, false);
    filter_input.set_tooltip("Filtrar archivos en esta carpeta (Ctrl+F)");
    filter_input.set_trigger(CallbackTrigger::Changed);

    let mut btn_hidden = Button::default().with_label("Ocultos");
    let mut btn_compress = Button::default().with_label("Comprimir");
    let mut btn_extract = Button::default().with_label("Extraer");
    let mut btn_mkdir = Button::default().with_label("+ Carpeta");
    style_button(&mut btn_hidden, false);
    style_button(&mut btn_compress, false);
    style_button(&mut btn_extract, false);
    style_button(&mut btn_mkdir, true);

    top_bar.fixed(&btn_back, 24);
    top_bar.fixed(&btn_fwd, 24);
    top_bar.fixed(&btn_up, 24);
    top_bar.fixed(&filter_input, 105);
    top_bar.fixed(&btn_hidden, 56);
    top_bar.fixed(&btn_compress, 68);
    top_bar.fixed(&btn_extract, 56);
    top_bar.fixed(&btn_mkdir, 68);
    top_bar.end();
    root_col.fixed(&top_bar, 34);

    path_input.set_tooltip("Ruta actual (Ctrl+L para enfocar; Enter para ir)");
    btn_hidden.set_tooltip("Mostrar u ocultar archivos (Ctrl+H)");
    btn_compress.set_tooltip("Comprimir seleccion en .zip o .tar.gz");
    btn_extract.set_tooltip("Extraer archivo comprimido seleccionado");
    btn_mkdir.set_tooltip("Crear nueva carpeta");

    // 2. Cuerpo: Barra lateral + Panel principal
    let mut body_row = Flex::default().row();
    body_row.set_margin(0);
    body_row.set_pad(1);

    let mut sidebar = Flex::default().column();
    sidebar.set_color(Color::from_hex(HEX_SIDEBAR));
    sidebar.set_frame(FrameType::FlatBox);
    sidebar.set_margin(5);
    sidebar.set_pad(4);

    let mut lbl_places = Frame::default()
        .with_label(" LUGARES")
        .with_align(Align::Left | Align::Inside);
    lbl_places.set_label_font(Font::Helvetica);
    lbl_places.set_label_size(11);
    lbl_places.set_label_color(Color::from_hex(HEX_MUTED));

    let mut places_browser = HoldBrowser::default();
    style_browser(&mut places_browser, HEX_SIDEBAR);

    let mut lbl_devices = Frame::default()
        .with_label(" DISPOSITIVOS")
        .with_align(Align::Left | Align::Inside);
    lbl_devices.set_label_font(Font::Helvetica);
    lbl_devices.set_label_size(11);
    lbl_devices.set_label_color(Color::from_hex(HEX_MUTED));

    let mut devices_browser = HoldBrowser::default();
    style_browser(&mut devices_browser, HEX_SIDEBAR);

    let mut btn_unmount = Button::default().with_label("Desmontar disco");
    style_button(&mut btn_unmount, false);
    btn_unmount.set_tooltip("Desmontar la particion seleccionada");

    sidebar.fixed(&lbl_places, 20);
    sidebar.fixed(&places_browser, 170);
    sidebar.fixed(&lbl_devices, 20);
    sidebar.fixed(&btn_unmount, 26);
    sidebar.end();
    body_row.fixed(&sidebar, 195);

    // Panel derecho
    let mut main_pane = Flex::default().column();
    main_pane.set_margin(0);
    main_pane.set_pad(1);

    // Sub-barra de acciones
    let mut ops_bar = Flex::default().row();
    ops_bar.set_color(Color::from_hex(HEX_SIDEBAR));
    ops_bar.set_frame(FrameType::FlatBox);
    ops_bar.set_margin(3);
    ops_bar.set_pad(4);

    let mut btn_preview = Button::default().with_label("Vista previa");
    let mut btn_copy = Button::default().with_label("Copiar");
    let mut btn_cut = Button::default().with_label("Cortar");
    let mut btn_paste = Button::default().with_label("Pegar");
    let mut btn_rename = Button::default().with_label("Renombrar");
    let mut btn_trash = Button::default().with_label("Papelera");
    style_button(&mut btn_preview, false);
    style_button(&mut btn_copy, false);
    style_button(&mut btn_cut, false);
    style_button(&mut btn_paste, false);
    style_button(&mut btn_rename, false);
    style_button(&mut btn_trash, false);
    btn_preview.set_tooltip("Vista previa de imagen (Espacio)");
    btn_copy.set_tooltip("Copiar (Ctrl+C)");
    btn_cut.set_tooltip("Cortar (Ctrl+X)");
    btn_paste.set_tooltip("Pegar (Ctrl+V)");
    btn_rename.set_tooltip("Renombrar / restaurar (F2)");
    btn_trash.set_tooltip("Mover a papelera / borrar definitivo (Supr)");

    let mut clip_label = Frame::default()
        .with_label("")
        .with_align(Align::Right | Align::Inside);
    clip_label.set_label_font(Font::Helvetica);
    clip_label.set_label_size(11);
    clip_label.set_label_color(Color::from_hex(HEX_ACCENT));

    ops_bar.fixed(&btn_preview, 76);
    ops_bar.fixed(&btn_copy, 52);
    ops_bar.fixed(&btn_cut, 50);
    ops_bar.fixed(&btn_paste, 50);
    ops_bar.fixed(&btn_rename, 70);
    ops_bar.fixed(&btn_trash, 64);
    ops_bar.end();
    main_pane.fixed(&ops_bar, 28);

    let header_text = format!(
        "  {}  {}  {:>9}  {}",
        truncate_pad("Nombre", 28),
        truncate_pad("Tipo", 14),
        "Tamano",
        "Modificado"
    );
    let mut table_header = Frame::default()
        .with_label(&header_text)
        .with_align(Align::Left | Align::Inside);
    table_header.set_frame(FrameType::FlatBox);
    table_header.set_color(Color::from_hex(HEX_SURFACE));
    table_header.set_label_font(Font::Courier);
    table_header.set_label_size(11);
    table_header.set_label_color(Color::from_hex(HEX_MUTED));

    let mut file_browser = HoldBrowser::default();
    style_browser(&mut file_browser, HEX_BASE);

    main_pane.fixed(&table_header, 24);
    main_pane.end();
    body_row.end();

    // 3. Barra inferior
    let mut status_row = Flex::default().row();
    status_row.set_frame(FrameType::FlatBox);
    status_row.set_color(Color::from_hex(HEX_SIDEBAR));
    status_row.set_margin(4);

    let mut status_left = Frame::default()
        .with_label(" Listo")
        .with_align(Align::Left | Align::Inside);
    status_left.set_label_size(11);
    status_left.set_label_color(Color::from_hex(HEX_MUTED));

    let mut status_right = Frame::default()
        .with_label("F1: atajos | Espacio: imagen | Ctrl+F: filtrar ")
        .with_align(Align::Right | Align::Inside);
    status_right.set_label_size(11);
    status_right.set_label_color(Color::from_hex(HEX_MUTED));
    status_right.set_tooltip("F1 ayuda | F5 recargar | Alt+Izq/Der atras/adelante | Ctrl+L ruta | Ctrl+H ocultos");

    status_row.end();
    root_col.fixed(&status_row, 24);

    root_col.end();

    // Menu contextual oculto para clic derecho
    let mut ctx_menu = MenuButton::new(0, 0, 0, 0, None);
    ctx_menu.set_type(MenuButtonType::Popup3);
    ctx_menu.set_frame(FrameType::BorderBox);
    ctx_menu.set_color(Color::from_hex(HEX_SURFACE));
    ctx_menu.set_selection_color(Color::from_hex(HEX_ACCENT));
    ctx_menu.set_label_color(Color::from_hex(HEX_TEXT));
    ctx_menu.set_text_size(12);

    wind.end();
    wind.show();

    // Estado compartido
    let current_dir = Rc::new(RefCell::new(start_path));
    let show_hidden = Rc::new(RefCell::new(false));
    let back_stack: Rc<RefCell<Vec<PathBuf>>> = Rc::new(RefCell::new(Vec::new()));
    let fwd_stack: Rc<RefCell<Vec<PathBuf>>> = Rc::new(RefCell::new(Vec::new()));
    let visible_entries: Rc<RefCell<Vec<VisibleEntry>>> = Rc::new(RefCell::new(Vec::new()));
    let places_state: Rc<RefCell<Vec<(String, PathBuf)>>> = Rc::new(RefCell::new(get_places()));
    let devices_state: Rc<RefCell<Vec<BlockDevice>>> = Rc::new(RefCell::new(Vec::new()));
    let devices_dirty = Rc::new(Cell::new(true));
    let clipboard: Rc<RefCell<Option<(ClipboardOp, PathBuf)>>> = Rc::new(RefCell::new(None));

    let update_clipboard_ui: Rc<dyn Fn()> = {
        let clipboard = Rc::clone(&clipboard);
        let btn_paste = btn_paste.clone();
        let clip_label = clip_label.clone();

        Rc::new(move || {
            let mut btn_paste = btn_paste.clone();
            let mut clip_label = clip_label.clone();
            let clip_data = clipboard.borrow().clone();
            match clip_data {
                Some((op, path)) => {
                    let tag = if op == ClipboardOp::Copy { "Copiar" } else { "Mover" };
                    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    clip_label.set_label(&format!("[{}: {}] ", tag, truncate_pad(name, 16).trim()));
                    style_button(&mut btn_paste, true);
                }
                None => {
                    clip_label.set_label("");
                    style_button(&mut btn_paste, false);
                }
            }
            btn_paste.redraw();
        })
    };

    let refresh_sidebar: Rc<dyn Fn()> = {
        let places_state = Rc::clone(&places_state);
        let devices_state = Rc::clone(&devices_state);
        let devices_dirty = Rc::clone(&devices_dirty);
        let current_dir = Rc::clone(&current_dir);
        let places_browser = places_browser.clone();
        let devices_browser = devices_browser.clone();

        Rc::new(move || {
            let mut places_browser = places_browser.clone();
            let mut devices_browser = devices_browser.clone();
            let cur = current_dir.borrow().clone();

            if places_browser.size() == 0 {
                let places_list = places_state.borrow();
                for (label, _) in places_list.iter() {
                    places_browser.add(&format!(" {}", label));
                }
            }
            let prev = places_browser.value();
            if prev > 0 {
                places_browser.deselect(prev);
            }
            {
                let places_list = places_state.borrow();
                for (idx, (_, path)) in places_list.iter().enumerate() {
                    if &cur == path {
                        places_browser.select((idx + 1) as i32);
                        break;
                    }
                }
            }

            // list_partitions() ejecuta lsblk; solo se re-consulta bajo demanda
            // (arranque, montaje/desmontaje, F5) para no lanzar procesos en cada refresco.
            if devices_dirty.replace(false) {
                if let Ok(devs) = list_partitions() {
                    *devices_state.borrow_mut() = devs;
                }
                devices_browser.clear();
                let devs = devices_state.borrow();
                for d in devs.iter() {
                    let badge = if d.mountpoint.is_some() { "*" } else { "o" };
                    let lbl = if d.label.is_empty() { &d.name } else { &d.label };
                    devices_browser.add(&format!(" {} {} [{}]", badge, lbl, d.fstype));
                }
            }
        })
    };

    let refresh_files: Rc<dyn Fn()> = {
        let current_dir = Rc::clone(&current_dir);
        let show_hidden = Rc::clone(&show_hidden);
        let visible_entries = Rc::clone(&visible_entries);
        let file_browser = file_browser.clone();
        let path_input = path_input.clone();
        let filter_input = filter_input.clone();
        let status_left = status_left.clone();
        let btn_extract = btn_extract.clone();
        let btn_preview = btn_preview.clone();
        let btn_hidden = btn_hidden.clone();
        let btn_trash = btn_trash.clone();
        let btn_rename = btn_rename.clone();
        let refresh_sidebar = Rc::clone(&refresh_sidebar);

        Rc::new(move || {
            let mut file_browser = file_browser.clone();
            let mut path_input = path_input.clone();
            let mut status_left = status_left.clone();
            let mut btn_extract = btn_extract.clone();
            let mut btn_preview = btn_preview.clone();
            let mut btn_hidden = btn_hidden.clone();
            let mut btn_trash = btn_trash.clone();
            let mut btn_rename = btn_rename.clone();

            let dir = current_dir.borrow().clone();
            let hidden_flag = *show_hidden.borrow();
            let in_trash = is_in_trash(&dir);

            path_input.set_value(&dir.to_string_lossy());
            style_button(&mut btn_extract, false);
            style_button(&mut btn_preview, false);
            style_button(&mut btn_hidden, hidden_flag);
            btn_extract.redraw();
            btn_preview.redraw();
            btn_hidden.redraw();

            if in_trash {
                btn_trash.set_label("Borrar def.");
                btn_rename.set_label("Restaurar");
            } else {
                btn_trash.set_label("Papelera");
                btn_rename.set_label("Renombrar");
            }
            btn_trash.redraw();
            btn_rename.redraw();

            let query = filter_input.value().trim().to_lowercase();
            file_browser.clear();
            file_browser.add("@f  ../");

            match list_directory(&dir, hidden_flag) {
                Ok(items) => {
                    let mut filtered: Vec<VisibleEntry> = Vec::new();
                    for item in items {
                        if !query.is_empty() && !item.name.to_lowercase().contains(&query) {
                            continue;
                        }
                        let badge = entry_badge(&item);
                        let name_col = truncate_pad(&format!("{} {}", badge, item.name), 28);
                        let type_col = truncate_pad(&item.file_type, 14);
                        let size_col = if item.is_dir {
                            format!("{:>9}", "--")
                        } else {
                            format!("{:>9}", format_size(item.size))
                        };
                        let row = format!("@f  {}  {}  {}  {}", name_col, type_col, size_col, item.modified);
                        file_browser.add(&row);
                        // Solo se conserva lo indispensable para las acciones:
                        // el nombre se deriva de la ruta y no se retienen los
                        // strings de tipo/tamano/fecha ya volcados al browser.
                        filtered.push(VisibleEntry {
                            path: item.path,
                            is_dir: item.is_dir,
                        });
                    }

                    filtered.shrink_to_fit();
                    let count = filtered.len();
                    let free = get_free_space(&dir);
                    status_left.set_label(&format!(" {} elementos | Libre: {}", count, free));
                    *visible_entries.borrow_mut() = filtered;
                }
                Err(e) => {
                    {
                        let mut entries = visible_entries.borrow_mut();
                        entries.clear();
                        entries.shrink_to_fit();
                    }
                    status_left.set_label(&format!(" Error: {}", e));
                }
            }

            refresh_sidebar();
        })
    };

    let navigate_to: Rc<dyn Fn(PathBuf)> = {
        let current_dir = Rc::clone(&current_dir);
        let back_stack = Rc::clone(&back_stack);
        let fwd_stack = Rc::clone(&fwd_stack);
        let filter_input = filter_input.clone();
        let refresh_files = Rc::clone(&refresh_files);

        Rc::new(move |new_path: PathBuf| {
            let mut filter_input = filter_input.clone();
            let old = current_dir.borrow().clone();
            if old != new_path && new_path.is_dir() {
                back_stack.borrow_mut().push(old);
                fwd_stack.borrow_mut().clear();
                *current_dir.borrow_mut() = new_path;
                filter_input.set_value("");
                refresh_files();
            }
        })
    };

    refresh_files();

    let do_back: Rc<dyn Fn()> = {
        let current_dir = Rc::clone(&current_dir);
        let back_stack = Rc::clone(&back_stack);
        let fwd_stack = Rc::clone(&fwd_stack);
        let refresh_files = Rc::clone(&refresh_files);
        Rc::new(move || {
            let prev_opt = back_stack.borrow_mut().pop();
            if let Some(prev) = prev_opt {
                let cur = current_dir.borrow().clone();
                fwd_stack.borrow_mut().push(cur);
                *current_dir.borrow_mut() = prev;
                refresh_files();
            }
        })
    };

    let do_forward: Rc<dyn Fn()> = {
        let current_dir = Rc::clone(&current_dir);
        let back_stack = Rc::clone(&back_stack);
        let fwd_stack = Rc::clone(&fwd_stack);
        let refresh_files = Rc::clone(&refresh_files);
        Rc::new(move || {
            let next_opt = fwd_stack.borrow_mut().pop();
            if let Some(next) = next_opt {
                let cur = current_dir.borrow().clone();
                back_stack.borrow_mut().push(cur);
                *current_dir.borrow_mut() = next;
                refresh_files();
            }
        })
    };

    let do_up: Rc<dyn Fn()> = {
        let current_dir = Rc::clone(&current_dir);
        let navigate_to = Rc::clone(&navigate_to);
        Rc::new(move || {
            let parent = current_dir.borrow().parent().map(|p| p.to_path_buf());
            if let Some(p) = parent {
                navigate_to(p);
            }
        })
    };

    let do_help: Rc<dyn Fn()> = Rc::new(|| {
        dialog::message_title("ayadir - Atajos");
        dialog::message_default(
            "Atajos de ayadir\n\n\
             Enter / doble clic          Abrir carpeta o archivo\n\
             Retroceso                   Subir a la carpeta superior\n\
             Alt+Izquierda               Atras\n\
             Alt+Derecha                 Adelante\n\
             Alt+Arriba                  Subir\n\
             Espacio                     Vista previa de imagen\n\
             F2                          Renombrar / restaurar\n\
             Supr                        Mover a papelera / borrar\n\
             Ctrl+C / Ctrl+X / Ctrl+V    Copiar / cortar / pegar\n\
             Ctrl+H                      Mostrar u ocultar archivos ocultos\n\
             Ctrl+L                      Editar la ruta\n\
             Ctrl+F                      Enfocar el filtro\n\
             F5                          Refrescar carpeta y dispositivos\n\
             F1                          Esta ayuda\n\
             Ctrl+Q                      Salir",
        );
    });

    let do_refresh: Rc<dyn Fn()> = {
        let refresh_files = Rc::clone(&refresh_files);
        let devices_dirty = Rc::clone(&devices_dirty);
        Rc::new(move || {
            devices_dirty.set(true);
            refresh_files();
        })
    };

    // Helper seguro para leer el VisibleEntry seleccionado (libera borrow de inmediato)
    let get_selected_entry = {
        let file_browser = file_browser.clone();
        let visible_entries = Rc::clone(&visible_entries);
        move || -> Option<VisibleEntry> {
            let idx = file_browser.value();
            if idx > 1 {
                let item = visible_entries.borrow().get((idx - 2) as usize).cloned();
                item
            } else {
                None
            }
        }
    };

    let sync_selection_buttons: Rc<dyn Fn()> = {
        let file_browser = file_browser.clone();
        let visible_entries = Rc::clone(&visible_entries);
        let btn_extract = btn_extract.clone();
        let btn_preview = btn_preview.clone();
        Rc::new(move || {
            let mut btn_extract = btn_extract.clone();
            let mut btn_preview = btn_preview.clone();
            let idx = file_browser.value();
            let (is_archive, is_img) = if idx > 1 {
                match visible_entries.borrow().get((idx - 2) as usize) {
                    Some(e) if !e.is_dir => (is_supported_archive(&e.path), is_image_file(&e.path)),
                    _ => (false, false),
                }
            } else {
                (false, false)
            };
            style_button(&mut btn_extract, is_archive);
            style_button(&mut btn_preview, is_img);
            btn_extract.redraw();
            btn_preview.redraw();
        })
    };

    // Accion: Vista previa de imagen
    let do_preview: Rc<dyn Fn()> = {
        let get_selected_entry = get_selected_entry.clone();
        let status_left = status_left.clone();

        Rc::new(move || {
            let mut status_left = status_left.clone();
            let entry_opt = get_selected_entry();
            if let Some(entry) = entry_opt {
                if !entry.is_dir && is_image_file(&entry.path) {
                    open_image_preview(&entry.path, &mut status_left);
                } else {
                    status_left.set_label(" Selecciona una imagen (.png, .jpg, .gif, .bmp, .svg)");
                }
            } else {
                status_left.set_label(" Selecciona una imagen para previsualizar");
            }
        })
    };

    // Accion: Copiar o Cortar
    let do_set_clipboard: Rc<dyn Fn(ClipboardOp)> = {
        let get_selected_entry = get_selected_entry.clone();
        let clipboard = Rc::clone(&clipboard);
        let update_clipboard_ui = Rc::clone(&update_clipboard_ui);
        let status_left = status_left.clone();

        Rc::new(move |op: ClipboardOp| {
            let mut status_left = status_left.clone();
            let entry_opt = get_selected_entry();
            if let Some(entry) = entry_opt {
                let name = entry.name();
                *clipboard.borrow_mut() = Some((op, entry.path));
                update_clipboard_ui();
                status_left.set_label(&format!(
                    " Listo para {}: {}",
                    if op == ClipboardOp::Copy { "pegar copia de" } else { "mover" },
                    name
                ));
            } else {
                status_left.set_label(" Selecciona un archivo o carpeta primero");
            }
        })
    };

    // Accion: Pegar
    let do_paste: Rc<dyn Fn()> = {
        let clipboard = Rc::clone(&clipboard);
        let current_dir = Rc::clone(&current_dir);
        let update_clipboard_ui = Rc::clone(&update_clipboard_ui);
        let status_left = status_left.clone();
        let sender = sender;

        Rc::new(move || {
            let mut status_left = status_left.clone();
            let item = clipboard.borrow().clone();
            if let Some((op, src)) = item {
                let dest_dir = current_dir.borrow().clone();
                if op == ClipboardOp::Cut {
                    *clipboard.borrow_mut() = None;
                    update_clipboard_ui();
                    status_left.set_label(" Moviendo...");
                    thread::spawn(move || {
                        let res = move_item(&src, &dest_dir);
                        sender.send(BgMessage::Moved(res));
                    });
                } else {
                    status_left.set_label(" Copiando...");
                    thread::spawn(move || {
                        let res = copy_item(&src, &dest_dir);
                        sender.send(BgMessage::Copied(res));
                    });
                }
            } else {
                status_left.set_label(" Portapapeles vacio");
            }
        })
    };

    // Accion: Renombrar o Restaurar
    let do_rename_or_restore: Rc<dyn Fn()> = {
        let get_selected_entry = get_selected_entry.clone();
        let current_dir = Rc::clone(&current_dir);
        let refresh_files = Rc::clone(&refresh_files);
        let status_left = status_left.clone();
        let sender = sender;

        Rc::new(move || {
            let mut status_left = status_left.clone();
            let Some(entry) = get_selected_entry() else {
                status_left.set_label(" Selecciona un elemento");
                return;
            };
            let name = entry.name();

            let in_trash = {
                let dir = current_dir.borrow().clone();
                is_in_trash(&dir)
            };

            if in_trash {
                status_left.set_label(&format!(" Restaurando {}...", name));
                thread::spawn(move || {
                    let res = restore_from_trash(&entry.path);
                    sender.send(BgMessage::Restored(res));
                });
            } else if let Some(new_name) = dialog::input_default("Nuevo nombre:", &name) {
                if new_name.trim() != name {
                    match rename_item(&entry.path, &new_name) {
                        Ok(_) => {
                            refresh_files();
                            status_left.set_label(&format!(" Renombrado a: {}", new_name.trim()));
                        }
                        Err(e) => status_left.set_label(&format!(" {}", e)),
                    }
                }
            }
        })
    };

    // Accion: Papelera o Borrar definitivo
    let do_trash_or_delete: Rc<dyn Fn()> = {
        let get_selected_entry = get_selected_entry.clone();
        let current_dir = Rc::clone(&current_dir);
        let status_left = status_left.clone();
        let sender = sender;

        Rc::new(move || {
            let mut status_left = status_left.clone();
            let Some(entry) = get_selected_entry() else {
                status_left.set_label(" Selecciona un elemento");
                return;
            };
            let name = entry.name();

            let in_trash = {
                let dir = current_dir.borrow().clone();
                is_in_trash(&dir)
            };

            if in_trash {
                let msg = format!(
                    "Eliminar definitivamente '{}'?\nEsta accion no se puede deshacer.",
                    name
                );
                if dialog::choice2_default(&msg, "Cancelar", "Eliminar definitivo", "") == Some(1) {
                    status_left.set_label(&format!(" Eliminando {}...", name));
                    thread::spawn(move || {
                        let res = delete_permanently(&entry.path);
                        sender.send(BgMessage::DeletedPerm(res));
                    });
                }
            } else {
                let msg = format!("Mover '{}' a la Papelera?", name);
                if dialog::choice2_default(&msg, "Cancelar", "Mover a Papelera", "") == Some(1) {
                    status_left.set_label(&format!(" Moviendo '{}' a la papelera...", name));
                    thread::spawn(move || {
                        let res = move_to_trash(&entry.path);
                        sender.send(BgMessage::Trashed(res));
                    });
                }
            }
        })
    };

    // Accion: Comprimir
    let do_compress: Rc<dyn Fn()> = {
        let get_selected_entry = get_selected_entry.clone();
        let current_dir = Rc::clone(&current_dir);
        let status_left = status_left.clone();
        let sender = sender;

        Rc::new(move || {
            let mut status_left = status_left.clone();
            let Some(entry) = get_selected_entry() else {
                status_left.set_label(" Selecciona un archivo o carpeta para comprimir");
                return;
            };
            let name = entry.name();

            let msg = format!("Formato de compresion para '{}':", name);
            let choice = dialog::choice2_default(&msg, "Cancelar", "ZIP (.zip)", "TAR.GZ (.tar.gz)");
            let format = match choice {
                Some(1) => ArchiveFormat::Zip,
                Some(2) => ArchiveFormat::TarGz,
                _ => return,
            };

            let parent_dir = current_dir.borrow().clone();
            status_left.set_label(&format!(" Comprimiendo {}...", name));
            thread::spawn(move || {
                let res = compress_item(&entry.path, &parent_dir, format);
                sender.send(BgMessage::Compressed(res));
            });
        })
    };

    // Accion: Extraer
    let do_extract: Rc<dyn Fn()> = {
        let get_selected_entry = get_selected_entry.clone();
        let current_dir = Rc::clone(&current_dir);
        let status_left = status_left.clone();
        let sender = sender;

        Rc::new(move || {
            let mut status_left = status_left.clone();
            let entry_opt = get_selected_entry();
            if let Some(entry) = entry_opt {
                if !entry.is_dir && is_supported_archive(&entry.path) {
                    let name = entry.name();
                    let dest_parent = current_dir.borrow().clone();
                    status_left.set_label(&format!(" Extrayendo {}...", name));
                    thread::spawn(move || {
                        let res = extract_archive(&entry.path, &dest_parent);
                        sender.send(BgMessage::Extracted(res));
                    });
                    return;
                }
            }
            status_left.set_label(" Selecciona un archivo .zip o .tar.* para extraer");
        })
    };

    // Accion: Nueva carpeta
    let do_mkdir: Rc<dyn Fn()> = {
        let current_dir = Rc::clone(&current_dir);
        let refresh_files = Rc::clone(&refresh_files);
        let status_left = status_left.clone();

        Rc::new(move || {
            let mut status_left = status_left.clone();
            if let Some(name) = dialog::input_default("Nombre de la nueva carpeta:", "") {
                let parent = current_dir.borrow().clone();
                match create_directory(&parent, &name) {
                    Ok(_) => {
                        refresh_files();
                        status_left.set_label(&format!(" Carpeta creada: {}", name.trim()));
                    }
                    Err(e) => status_left.set_label(&format!(" {}", e)),
                }
            }
        })
    };

    // Accion: Toggle archivos ocultos
    let do_toggle_hidden: Rc<dyn Fn()> = {
        let show_hidden = Rc::clone(&show_hidden);
        let refresh_files = Rc::clone(&refresh_files);
        Rc::new(move || {
            {
                let mut h = show_hidden.borrow_mut();
                *h = !*h;
            }
            refresh_files();
        })
    };

    // Conectar botones
    {
        let cb = Rc::clone(&do_preview);
        btn_preview.set_callback(move |_| cb());
    }
    {
        let cb = Rc::clone(&do_set_clipboard);
        btn_copy.set_callback(move |_| cb(ClipboardOp::Copy));
    }
    {
        let cb = Rc::clone(&do_set_clipboard);
        btn_cut.set_callback(move |_| cb(ClipboardOp::Cut));
    }
    {
        let cb = Rc::clone(&do_paste);
        btn_paste.set_callback(move |_| cb());
    }
    {
        let cb = Rc::clone(&do_rename_or_restore);
        btn_rename.set_callback(move |_| cb());
    }
    {
        let cb = Rc::clone(&do_trash_or_delete);
        btn_trash.set_callback(move |_| cb());
    }
    {
        let cb = Rc::clone(&do_compress);
        btn_compress.set_callback(move |_| cb());
    }
    {
        let cb = Rc::clone(&do_extract);
        btn_extract.set_callback(move |_| cb());
    }
    {
        let cb = Rc::clone(&do_mkdir);
        btn_mkdir.set_callback(move |_| cb());
    }
    {
        let cb = Rc::clone(&do_toggle_hidden);
        btn_hidden.set_callback(move |_| cb());
    }

    // Navegacion superior
    {
        let cb = Rc::clone(&do_back);
        btn_back.set_callback(move |_| cb());
    }
    {
        let cb = Rc::clone(&do_forward);
        btn_fwd.set_callback(move |_| cb());
    }
    {
        let cb = Rc::clone(&do_up);
        btn_up.set_callback(move |_| cb());
    }

    {
        let navigate_to = Rc::clone(&navigate_to);
        let status_left = status_left.clone();
        path_input.set_callback(move |inp| {
            let mut status_left = status_left.clone();
            let candidate = PathBuf::from(inp.value().trim());
            if candidate.is_dir() {
                navigate_to(candidate);
            } else {
                status_left.set_label(" Ruta no valida");
            }
        });
    }

    {
        let refresh_files = Rc::clone(&refresh_files);
        filter_input.set_callback(move |_| refresh_files());
    }

    // Lugares y Dispositivos
    {
        let places_state = Rc::clone(&places_state);
        let navigate_to = Rc::clone(&navigate_to);
        places_browser.set_callback(move |b| {
            let idx = b.value();
            if idx >= 1 {
                let item = places_state.borrow().get((idx - 1) as usize).cloned();
                if let Some((_, path)) = item {
                    navigate_to(path);
                }
            }
        });
    }

    {
        let devices_state = Rc::clone(&devices_state);
        let navigate_to = Rc::clone(&navigate_to);
        let status_left = status_left.clone();
        let sender = sender;

        devices_browser.set_callback(move |b| {
            let mut status_left = status_left.clone();
            let idx = b.value();
            if idx >= 1 {
                let dev_opt = devices_state.borrow().get((idx - 1) as usize).cloned();
                if let Some(dev) = dev_opt {
                    if let Some(mp) = dev.mountpoint {
                        navigate_to(mp);
                    } else if app::event_clicks() || app::event_key() == Key::Enter {
                        status_left.set_label(&format!(" Montando {} ({})...", dev.dev_path, dev.fstype));
                        let path_str = dev.dev_path.clone();
                        thread::spawn(move || {
                            let res = mount_device(&path_str);
                            sender.send(BgMessage::Mounted(res));
                        });
                    } else {
                        status_left.set_label(&format!(
                            " {} ({}, {}) - doble clic o Enter para montar",
                            dev.dev_path, dev.fstype, dev.size
                        ));
                    }
                }
            }
        });
    }

    {
        let devices_state = Rc::clone(&devices_state);
        let devices_browser = devices_browser.clone();
        let status_left = status_left.clone();
        let sender = sender;

        btn_unmount.set_callback(move |_| {
            let mut status_left = status_left.clone();
            let idx = devices_browser.value();
            if idx < 1 {
                status_left.set_label(" Selecciona una particion montada");
                return;
            }
            let dev_opt = devices_state.borrow().get((idx - 1) as usize).cloned();
            if let Some(dev) = dev_opt {
                if dev.mountpoint.is_none() {
                    status_left.set_label(" Esa particion ya esta desmontada");
                    return;
                }
                let msg = format!(
                    "Desmontar {} ({})?\nAsegurate de cerrar archivos abiertos en esa particion.",
                    dev.dev_path, dev.fstype
                );
                if dialog::choice2_default(&msg, "Cancelar", "Desmontar", "") == Some(1) {
                    status_left.set_label(&format!(" Desmontando {}...", dev.dev_path));
                    let path_str = dev.dev_path.clone();
                    thread::spawn(move || {
                        let res = unmount_device(&path_str).map(|_| path_str);
                        sender.send(BgMessage::Unmounted(res));
                    });
                }
            }
        });
    }

    // Accion de abrir elemento seleccionado (doble clic / Enter / menu)
    let open_selected_entry: Rc<dyn Fn()> = {
        let file_browser = file_browser.clone();
        let current_dir = Rc::clone(&current_dir);
        let visible_entries = Rc::clone(&visible_entries);
        let navigate_to = Rc::clone(&navigate_to);
        let do_extract = Rc::clone(&do_extract);
        let do_preview = Rc::clone(&do_preview);

        Rc::new(move || {
            let idx = file_browser.value();
            if idx == 1 {
                let parent = current_dir.borrow().parent().map(|p| p.to_path_buf());
                if let Some(p) = parent {
                    navigate_to(p);
                }
            } else if idx > 1 {
                let entry_opt = visible_entries.borrow().get((idx - 2) as usize).cloned();
                if let Some(entry) = entry_opt {
                    if entry.is_dir {
                        navigate_to(entry.path);
                    } else if is_supported_archive(&entry.path) {
                        do_extract();
                    } else if is_image_file(&entry.path) {
                        do_preview();
                    } else {
                        open_with_system(&entry.path);
                    }
                }
            }
        })
    };

    // Tabla principal: resaltado contextual y doble clic / Enter
    {
        let sync_selection_buttons = Rc::clone(&sync_selection_buttons);
        let open_selected_entry = Rc::clone(&open_selected_entry);

        file_browser.set_callback(move |_b| {
            sync_selection_buttons();

            if app::event_clicks() || app::event_key() == Key::Enter {
                open_selected_entry();
            }
        });
    }

    // Atajos de teclado + Clic derecho (menu contextual) en la lista de archivos
    {
        let current_dir = Rc::clone(&current_dir);
        let visible_entries = Rc::clone(&visible_entries);
        let clipboard = Rc::clone(&clipboard);
        let navigate_to = Rc::clone(&navigate_to);
        let open_selected_entry = Rc::clone(&open_selected_entry);
        let do_preview = Rc::clone(&do_preview);
        let do_extract = Rc::clone(&do_extract);
        let do_compress = Rc::clone(&do_compress);
        let do_set_clipboard = Rc::clone(&do_set_clipboard);
        let do_paste = Rc::clone(&do_paste);
        let do_rename_or_restore = Rc::clone(&do_rename_or_restore);
        let do_trash_or_delete = Rc::clone(&do_trash_or_delete);
        let do_mkdir = Rc::clone(&do_mkdir);
        let do_toggle_hidden = Rc::clone(&do_toggle_hidden);
        let do_back = Rc::clone(&do_back);
        let do_forward = Rc::clone(&do_forward);
        let do_up = Rc::clone(&do_up);
        let do_refresh = Rc::clone(&do_refresh);
        let do_help = Rc::clone(&do_help);
        let sync_selection_buttons = Rc::clone(&sync_selection_buttons);
        let filter_input = filter_input.clone();
        let path_input = path_input.clone();
        let mut ctx_menu = ctx_menu.clone();

        file_browser.handle(move |b, ev| match ev {
            Event::Push if app::event_mouse_button() == app::MouseButton::Right => {
                // FLTK ya selecciono la fila bajo el cursor en su handle nativo
                // (Widget_Derived ejecuta el handle de Fl_Browser_ antes que este).
                sync_selection_buttons();

                let idx = b.value();
                let entry_opt = if idx > 1 {
                    visible_entries.borrow().get((idx - 2) as usize).cloned()
                } else {
                    None
                };
                let has_clip = clipboard.borrow().is_some();
                let in_trash = {
                    let dir = current_dir.borrow().clone();
                    is_in_trash(&dir)
                };

                ctx_menu.clear();
                if let Some(ref entry) = entry_opt {
                    ctx_menu.add_choice("Abrir");
                    if !entry.is_dir && is_image_file(&entry.path) {
                        ctx_menu.add_choice("Vista previa imagen");
                    }
                    if !entry.is_dir && is_supported_archive(&entry.path) {
                        ctx_menu.add_choice("Extraer aqui");
                    }
                    ctx_menu.add_choice("Comprimir (.zip / .tar.gz)");
                    ctx_menu.add_choice("Copiar");
                    ctx_menu.add_choice("Cortar");
                    if has_clip {
                        ctx_menu.add_choice("Pegar aqui");
                    }
                    if in_trash {
                        ctx_menu.add_choice("Restaurar");
                        ctx_menu.add_choice("Eliminar definitivo");
                    } else {
                        ctx_menu.add_choice("Renombrar");
                        ctx_menu.add_choice("Mover a Papelera");
                    }
                } else {
                    if has_clip {
                        ctx_menu.add_choice("Pegar aqui");
                    }
                    ctx_menu.add_choice("Nueva carpeta");
                    ctx_menu.add_choice("Mostrar / ocultar ocultos");
                }

                if let Some(picked) = ctx_menu.popup() {
                    if let Some(label) = picked.label() {
                        match label.as_str() {
                            "Abrir" => open_selected_entry(),
                            "Vista previa imagen" => do_preview(),
                            "Extraer aqui" => do_extract(),
                            "Comprimir (.zip / .tar.gz)" => do_compress(),
                            "Copiar" => do_set_clipboard(ClipboardOp::Copy),
                            "Cortar" => do_set_clipboard(ClipboardOp::Cut),
                            "Pegar aqui" => do_paste(),
                            "Renombrar" | "Restaurar" => do_rename_or_restore(),
                            "Mover a Papelera" | "Eliminar definitivo" => do_trash_or_delete(),
                            "Nueva carpeta" => do_mkdir(),
                            "Mostrar / ocultar ocultos" => do_toggle_hidden(),
                            _ => {}
                        }
                    }
                }
                true
            }
            Event::KeyDown => {
                let key = app::event_key();

                if app::is_event_alt() && key == Key::Left {
                    do_back();
                    return true;
                }
                if app::is_event_alt() && key == Key::Right {
                    do_forward();
                    return true;
                }
                if app::is_event_alt() && key == Key::Up {
                    do_up();
                    return true;
                }

                if key == Key::BackSpace {
                    let parent = current_dir.borrow().parent().map(|p| p.to_path_buf());
                    if let Some(p) = parent {
                        navigate_to(p);
                    }
                    true
                } else if key == Key::Delete {
                    do_trash_or_delete();
                    true
                } else if key == Key::F1 {
                    do_help();
                    true
                } else if key == Key::F2 {
                    do_rename_or_restore();
                    true
                } else if key == Key::F5 {
                    do_refresh();
                    true
                } else if app::event_text() == " " {
                    do_preview();
                    true
                } else if ctrl_matches('l') {
                    let mut path_input = path_input.clone();
                    let _ = path_input.take_focus();
                    true
                } else if ctrl_matches('f') {
                    let mut filter_input = filter_input.clone();
                    let _ = filter_input.take_focus();
                    true
                } else if ctrl_matches('h') {
                    do_toggle_hidden();
                    true
                } else if ctrl_matches('c') {
                    do_set_clipboard(ClipboardOp::Copy);
                    true
                } else if ctrl_matches('x') {
                    do_set_clipboard(ClipboardOp::Cut);
                    true
                } else if ctrl_matches('v') {
                    do_paste();
                    true
                } else if ctrl_matches('q') {
                    app::quit();
                    true
                } else {
                    false
                }
            }
            _ => false,
        });
    }

    // Atajos globales de la ventana (funcionan aunque el foco este en un input o boton)
    {
        let do_back = Rc::clone(&do_back);
        let do_forward = Rc::clone(&do_forward);
        let do_up = Rc::clone(&do_up);
        let do_refresh = Rc::clone(&do_refresh);
        let do_help = Rc::clone(&do_help);
        let filter_input = filter_input.clone();
        let path_input = path_input.clone();

        wind.handle(move |_w, ev| {
            if ev != Event::KeyDown {
                return false;
            }
            let key = app::event_key();
            if key == Key::F1 {
                do_help();
                return true;
            }
            if key == Key::F5 {
                do_refresh();
                return true;
            }
            if app::is_event_alt() {
                match key {
                    Key::Left => {
                        do_back();
                        return true;
                    }
                    Key::Right => {
                        do_forward();
                        return true;
                    }
                    Key::Up => {
                        do_up();
                        return true;
                    }
                    _ => {}
                }
            }
            if ctrl_matches('q') {
                app::quit();
                return true;
            }
            if ctrl_matches('f') {
                let mut filter_input = filter_input.clone();
                let _ = filter_input.take_focus();
                return true;
            }
            if ctrl_matches('l') {
                let mut path_input = path_input.clone();
                let _ = path_input.take_focus();
                return true;
            }
            false
        });
    }

    // Foco inicial en la lista para que los atajos funcionen sin usar el raton.
    {
        let mut fb = file_browser.clone();
        let _ = fb.take_focus();
    }

    // Bucle principal
    while app.wait() {
        if let Some(msg) = receiver.recv() {
            match msg {
                BgMessage::Extracted(Ok(dest)) => {
                    refresh_files();
                    status_left.set_label(&format!(" Extraido en: {}", dest.to_string_lossy()));
                }
                BgMessage::Compressed(Ok(dest)) => {
                    refresh_files();
                    status_left.set_label(&format!(" Comprimido: {}", dest.to_string_lossy()));
                }
                BgMessage::Copied(Ok(dest)) => {
                    refresh_files();
                    status_left.set_label(&format!(" Copiado: {}", dest.to_string_lossy()));
                }
                BgMessage::Moved(Ok(dest)) => {
                    refresh_files();
                    status_left.set_label(&format!(" Movido a: {}", dest.to_string_lossy()));
                }
                BgMessage::Trashed(Ok(_)) => {
                    refresh_files();
                    status_left.set_label(" Movido a la Papelera");
                }
                BgMessage::Restored(Ok(dest)) => {
                    refresh_files();
                    status_left.set_label(&format!(" Restaurado en: {}", dest.to_string_lossy()));
                }
                BgMessage::DeletedPerm(Ok(())) => {
                    refresh_files();
                    status_left.set_label(" Eliminado definitivamente");
                }
                BgMessage::Mounted(Ok(mp)) => {
                    devices_dirty.set(true);
                    navigate_to(mp.clone());
                    refresh_sidebar();
                    status_left.set_label(&format!(" Montado en: {}", mp.to_string_lossy()));
                }
                BgMessage::Unmounted(Ok(dev)) => {
                    devices_dirty.set(true);
                    refresh_sidebar();
                    status_left.set_label(&format!(" Desmontado: {}", dev));
                }
                BgMessage::Extracted(Err(e))
                | BgMessage::Compressed(Err(e))
                | BgMessage::Copied(Err(e))
                | BgMessage::Moved(Err(e))
                | BgMessage::Trashed(Err(e))
                | BgMessage::Restored(Err(e))
                | BgMessage::DeletedPerm(Err(e))
                | BgMessage::Mounted(Err(e))
                | BgMessage::Unmounted(Err(e)) => {
                    status_left.set_label(&format!(" {}", e));
                }
            }
        }
    }
}
