use std::collections::HashMap;
use std::sync::Mutex;
use x11rb::connection::Connection;
use x11rb::errors::ReplyError;
use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt as _};

#[derive(Debug, Clone)]
pub struct X11Atoms {
    pub clipboard: Atom,
    pub targets: Atom,
    pub timestamp: Atom,
    pub multiple: Atom,
    pub incr: Atom,
    pub save_targets: Atom,
    pub delete: Atom,
    pub insert_selection: Atom,
    pub insert_property: Atom,
    pub net_active_window: Atom,
    pub net_wm_pid: Atom,
    pub wm_class: Atom,
    pub utf8_string: Atom,
    pub string: Atom,
    pub text: Atom,
    pub text_plain_utf8: Atom,
    pub text_plain: Atom,
    pub text_html: Atom,
    pub image_png: Atom,
    pub text_uri_list: Atom,
    pub atom_type: Atom,
    pub cardinal: Atom,
    pub window_type: Atom,
    pub integer: Atom,

    // Cache atom -> name mapping
    atom_names: std::sync::Arc<Mutex<HashMap<Atom, String>>>,
    name_atoms: std::sync::Arc<Mutex<HashMap<String, Atom>>>,
}

pub fn is_service_atom(name: &str) -> bool {
    matches!(
        name,
        "TARGETS"
            | "TIMESTAMP"
            | "MULTIPLE"
            | "SAVE_TARGETS"
            | "INCR"
            | "DELETE"
            | "INSERT_SELECTION"
            | "INSERT_PROPERTY"
    )
}

impl X11Atoms {
    pub fn intern_all<C: Connection>(conn: &C) -> Result<Self, ReplyError> {
        let clipboard = conn.intern_atom(false, b"CLIPBOARD")?.reply()?.atom;
        let targets = conn.intern_atom(false, b"TARGETS")?.reply()?.atom;
        let timestamp = conn.intern_atom(false, b"TIMESTAMP")?.reply()?.atom;
        let multiple = conn.intern_atom(false, b"MULTIPLE")?.reply()?.atom;
        let incr = conn.intern_atom(false, b"INCR")?.reply()?.atom;
        let save_targets = conn.intern_atom(false, b"SAVE_TARGETS")?.reply()?.atom;
        let delete = conn.intern_atom(false, b"DELETE")?.reply()?.atom;
        let insert_selection = conn.intern_atom(false, b"INSERT_SELECTION")?.reply()?.atom;
        let insert_property = conn.intern_atom(false, b"INSERT_PROPERTY")?.reply()?.atom;
        let net_active_window = conn
            .intern_atom(false, b"_NET_ACTIVE_WINDOW")?
            .reply()?
            .atom;
        let net_wm_pid = conn.intern_atom(false, b"_NET_WM_PID")?.reply()?.atom;
        let wm_class = Atom::from(AtomEnum::WM_CLASS);
        let utf8_string = conn.intern_atom(false, b"UTF8_STRING")?.reply()?.atom;
        let string = Atom::from(AtomEnum::STRING);
        let text = conn.intern_atom(false, b"TEXT")?.reply()?.atom;
        let text_plain_utf8 = conn
            .intern_atom(false, b"text/plain;charset=utf-8")?
            .reply()?
            .atom;
        let text_plain = conn.intern_atom(false, b"text/plain")?.reply()?.atom;
        let text_html = conn.intern_atom(false, b"text/html")?.reply()?.atom;
        let image_png = conn.intern_atom(false, b"image/png")?.reply()?.atom;
        let text_uri_list = conn.intern_atom(false, b"text/uri-list")?.reply()?.atom;
        let atom_type = Atom::from(AtomEnum::ATOM);
        let cardinal = Atom::from(AtomEnum::CARDINAL);
        let window_type = Atom::from(AtomEnum::WINDOW);
        let integer = Atom::from(AtomEnum::INTEGER);

        let mut names = HashMap::new();
        let mut atoms = HashMap::new();

        let pairs: Vec<(Atom, &str)> = vec![
            (clipboard, "CLIPBOARD"),
            (targets, "TARGETS"),
            (timestamp, "TIMESTAMP"),
            (multiple, "MULTIPLE"),
            (incr, "INCR"),
            (save_targets, "SAVE_TARGETS"),
            (delete, "DELETE"),
            (insert_selection, "INSERT_SELECTION"),
            (insert_property, "INSERT_PROPERTY"),
            (net_active_window, "_NET_ACTIVE_WINDOW"),
            (net_wm_pid, "_NET_WM_PID"),
            (wm_class, "WM_CLASS"),
            (utf8_string, "UTF8_STRING"),
            (string, "STRING"),
            (text, "TEXT"),
            (text_plain_utf8, "text/plain;charset=utf-8"),
            (text_plain, "text/plain"),
            (text_html, "text/html"),
            (image_png, "image/png"),
            (text_uri_list, "text/uri-list"),
            (atom_type, "ATOM"),
            (cardinal, "CARDINAL"),
            (window_type, "WINDOW"),
            (integer, "INTEGER"),
        ];

        for (atom, name) in pairs {
            names.insert(atom, name.to_string());
            atoms.insert(name.to_string(), atom);
        }

        Ok(Self {
            clipboard,
            targets,
            timestamp,
            multiple,
            incr,
            save_targets,
            delete,
            insert_selection,
            insert_property,
            net_active_window,
            net_wm_pid,
            wm_class,
            utf8_string,
            string,
            text,
            text_plain_utf8,
            text_plain,
            text_html,
            image_png,
            text_uri_list,
            atom_type,
            cardinal,
            window_type,
            integer,
            atom_names: std::sync::Arc::new(Mutex::new(names)),
            name_atoms: std::sync::Arc::new(Mutex::new(atoms)),
        })
    }

    pub fn atom_to_name<C: Connection>(&self, conn: &C, atom: Atom) -> Option<String> {
        if let Some(name) = self.atom_names.lock().unwrap().get(&atom) {
            return Some(name.clone());
        }
        if let Some(reply) = conn.get_atom_name(atom).ok().and_then(|c| c.reply().ok()) {
            let name = String::from_utf8_lossy(&reply.name).into_owned();
            self.atom_names.lock().unwrap().insert(atom, name.clone());
            self.name_atoms.lock().unwrap().insert(name.clone(), atom);
            return Some(name);
        }
        None
    }

    pub fn name_to_atom<C: Connection>(&self, conn: &C, name: &str) -> Option<Atom> {
        if let Some(&atom) = self.name_atoms.lock().unwrap().get(name) {
            return Some(atom);
        }
        if let Some(reply) = conn
            .intern_atom(false, name.as_bytes())
            .ok()
            .and_then(|c| c.reply().ok())
        {
            let atom = reply.atom;
            self.name_atoms
                .lock()
                .unwrap()
                .insert(name.to_string(), atom);
            self.atom_names
                .lock()
                .unwrap()
                .insert(atom, name.to_string());
            return Some(atom);
        }
        None
    }
}
