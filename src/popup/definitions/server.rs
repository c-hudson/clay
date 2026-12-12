//! The Server popup: a bare `/server` in the console and the SSH console (user request
//! 2026-11-21: the Android app's server settings in every program that starts Clay).
//! This machine's default server and its login, which a bare `clay` attaches to, saved to
//! this machine's client.dat (src/clientconf.rs) - never to settings.dat or a server, so
//! an attached console edits its own machine's, not the one it is attached to.
//!
//! The passwords and the auth key are masked, as `/import`'s are: they are the far
//! Clay's login, not something shown again for editing. A pasted SSH key is many lines
//! and can't be masked; it is shown as pasted, as the Android app shows it.

use crate::clientconf::{Connection, ServerPage};
use crate::popup::{Button, ButtonId, Field, FieldId, FieldKind, PopupDefinition, PopupId, PopupLayout, PopupState, SelectOption};

pub const SERVER_FIELD_HOST: FieldId = FieldId(1);
pub const SERVER_FIELD_PORT: FieldId = FieldId(2);
pub const SERVER_FIELD_USERNAME: FieldId = FieldId(3);
pub const SERVER_FIELD_PASSWORD: FieldId = FieldId(4);
pub const SERVER_FIELD_AUTH_KEY: FieldId = FieldId(5);
pub const SERVER_FIELD_CONNECTION: FieldId = FieldId(6);
pub const SERVER_FIELD_SSH_USER: FieldId = FieldId(7);
pub const SERVER_FIELD_SSH_PORT: FieldId = FieldId(8);
pub const SERVER_FIELD_SSH_KEY: FieldId = FieldId(9);
pub const SERVER_FIELD_SSH_KEY_PASSPHRASE: FieldId = FieldId(10);
pub const SERVER_FIELD_SSH_PASSWORD: FieldId = FieldId(11);

pub const SERVER_BTN_SAVE: ButtonId = ButtonId(1);
pub const SERVER_BTN_CANCEL: ButtonId = ButtonId(2);

pub const SERVER_POPUP_ID: PopupId = PopupId("server");

/// The page's title in every interface (user request 2026-12-03).
pub const TITLE: &str = "Remote Server";

/// The fields only a Direct connection uses, and only an SSH one.
const DIRECT_FIELDS: [FieldId; 4] = [SERVER_FIELD_PORT, SERVER_FIELD_USERNAME, SERVER_FIELD_PASSWORD, SERVER_FIELD_AUTH_KEY];
const SSH_FIELDS: [FieldId; 5] = [SERVER_FIELD_SSH_USER, SERVER_FIELD_SSH_PORT, SERVER_FIELD_SSH_KEY, SERVER_FIELD_SSH_KEY_PASSPHRASE, SERVER_FIELD_SSH_PASSWORD];

fn masked_with_placeholder(value: &str, placeholder: &str) -> FieldKind {
    FieldKind::Text { value: value.to_string(), masked: true, placeholder: Some(placeholder.to_string()) }
}

/// The popup, filled from client.dat's Server page.
pub fn create_server_popup(page: &ServerPage) -> PopupDefinition {
    let options: Vec<SelectOption> = Connection::ALL.iter().map(|c| SelectOption::new(c.name(), c.label())).collect();
    let selected = Connection::ALL.iter().position(|c| *c == page.connection).unwrap_or(0);
    let mut def = PopupDefinition::new(SERVER_POPUP_ID, TITLE)
        .with_field(Field::new(SERVER_FIELD_HOST, "Host", FieldKind::text_with_placeholder(&page.host, "Hostname")))
        .with_field(Field::new(SERVER_FIELD_CONNECTION, "Connection Type", FieldKind::select(options, selected)))
        .with_field(Field::new(SERVER_FIELD_PORT, "Port", FieldKind::text_with_placeholder(&page.port, "9000")))
        .with_field(Field::new(SERVER_FIELD_USERNAME, "Username", FieldKind::text_with_placeholder(&page.username, "Optional username")))
        .with_field(Field::new(SERVER_FIELD_PASSWORD, "Password", FieldKind::password(&page.password)))
        .with_field(Field::new(SERVER_FIELD_AUTH_KEY, "Auth Key", masked_with_placeholder(&page.auth_key, "Clay Auth Key")))
        .with_field(Field::new(SERVER_FIELD_SSH_USER, "SSH User", FieldKind::text_with_placeholder(&page.ssh_user, "Optional username")))
        .with_field(Field::new(SERVER_FIELD_SSH_PORT, "SSH Port", FieldKind::text_with_placeholder(&page.ssh_port, "22")))
        .with_field(Field::new(SERVER_FIELD_SSH_KEY, "SSH Private Key", FieldKind::multiline(page.ssh_key.as_str(), 3)))
        .with_field(Field::new(SERVER_FIELD_SSH_KEY_PASSPHRASE, "Key Passphrase", masked_with_placeholder(&page.ssh_key_passphrase, "Optional")))
        .with_field(Field::new(SERVER_FIELD_SSH_PASSWORD, "SSH Password", masked_with_placeholder(&page.ssh_password, "Optional; asked when blank")))
        .with_button(Button::new(SERVER_BTN_CANCEL, "Cancel").with_shortcut('C'))
        .with_button(Button::new(SERVER_BTN_SAVE, "Save").primary().with_shortcut('S'))
        .with_layout(PopupLayout {
            label_width: 18,
            min_width: 50,
            max_width_percent: 70,
            center_horizontal: true,
            center_vertical: true,
            modal: true,
            buttons_right_align: true,
            blank_line_before_list: false,
            tab_buttons_only: false,
            anchor_bottom_left: false,
            anchor_x: 0,
        })
        .with_help(help_lines());
    show_rows_for(&mut def, page.connection);
    def
}

/// Each Connection Type's rows shown, the other's hidden (their values kept).
fn show_rows_for(def: &mut PopupDefinition, connection: Connection) {
    for id in DIRECT_FIELDS {
        if let Some(f) = def.get_field_mut(id) {
            f.visible = connection == Connection::Direct;
        }
    }
    for id in SSH_FIELDS {
        if let Some(f) = def.get_field_mut(id) {
            f.visible = connection == Connection::Ssh;
        }
    }
}

/// After the Connection Type changed: its rows.
pub fn update_server_visibility(state: &mut PopupState) {
    let connection = connection_of(state);
    show_rows_for(&mut state.definition, connection);
}

fn connection_of(state: &PopupState) -> Connection {
    state.get_selected(SERVER_FIELD_CONNECTION).and_then(Connection::from_name).unwrap_or_default()
}

/// What the fields say now.
pub fn page_of(state: &PopupState) -> ServerPage {
    let text = |id| state.get_text(id).unwrap_or("").to_string();
    ServerPage {
        host: text(SERVER_FIELD_HOST).trim().to_string(),
        connection: connection_of(state),
        port: text(SERVER_FIELD_PORT).trim().to_string(),
        username: text(SERVER_FIELD_USERNAME).trim().to_string(),
        password: text(SERVER_FIELD_PASSWORD),
        auth_key: text(SERVER_FIELD_AUTH_KEY).trim().to_string(),
        ssh_user: text(SERVER_FIELD_SSH_USER).trim().to_string(),
        ssh_port: text(SERVER_FIELD_SSH_PORT).trim().to_string(),
        ssh_key: crate::clientconf::normalize_key_text(&text(SERVER_FIELD_SSH_KEY)),
        ssh_key_passphrase: text(SERVER_FIELD_SSH_KEY_PASSPHRASE),
        ssh_password: text(SERVER_FIELD_SSH_PASSWORD),
    }
}

fn help_lines() -> Vec<String> {
    crate::clientconf::SERVER_PAGE_HELP.iter().map(|s| s.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_popup_shows_the_page_and_reads_it_back() {
        let page = ServerPage {
            host: "mud.example".into(),
            connection: Connection::Direct,
            port: "4000".into(),
            username: "alice".into(),
            password: "pw".into(),
            auth_key: "key".into(),
            ssh_user: "bob".into(),
            ssh_port: "2222".into(),
            ssh_key: "-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n-----END OPENSSH PRIVATE KEY-----".into(),
            ssh_key_passphrase: "phrase".into(),
            ssh_password: "sshpw".into(),
        };
        let state = PopupState::new(create_server_popup(&page));
        assert_eq!(state.definition.id, SERVER_POPUP_ID);
        assert_eq!(state.definition.title, TITLE);
        assert_eq!(page_of(&state), page);
    }

    /// Each Connection Type shows its own rows (user request 2026-12-03), and the hints are
    /// the user's words.
    #[test]
    fn the_connection_type_shows_its_own_rows() {
        let visible = |state: &PopupState, id| state.definition.get_field(id).unwrap().visible;
        let mut state = PopupState::new(create_server_popup(&ServerPage::default()));
        assert!(visible(&state, SERVER_FIELD_PORT) && visible(&state, SERVER_FIELD_AUTH_KEY));
        assert!(!visible(&state, SERVER_FIELD_SSH_USER) && !visible(&state, SERVER_FIELD_SSH_PORT));
        let at = Connection::ALL.iter().position(|c| *c == Connection::Ssh).unwrap();
        if let Some(FieldKind::Select { selected_index, .. }) = state.definition.get_field_mut(SERVER_FIELD_CONNECTION).map(|f| &mut f.kind) {
            *selected_index = at;
        }
        update_server_visibility(&mut state);
        for id in SSH_FIELDS {
            assert!(visible(&state, id), "{id:?} shows for SSH");
        }
        for id in DIRECT_FIELDS {
            assert!(!visible(&state, id));
        }
        assert_eq!(page_of(&state).connection, Connection::Ssh);
        let hint = |id| match &state.definition.get_field(id).unwrap().kind {
            FieldKind::Text { placeholder, .. } => placeholder.clone().unwrap_or_default(),
            _ => String::new(),
        };
        assert_eq!(hint(SERVER_FIELD_HOST), "Hostname");
        assert_eq!(hint(SERVER_FIELD_USERNAME), "Optional username");
        assert_eq!(hint(SERVER_FIELD_AUTH_KEY), "Clay Auth Key");
        assert_eq!(hint(SERVER_FIELD_SSH_PASSWORD), "Optional; asked when blank");
        let masked = |id| matches!(&state.definition.get_field(id).unwrap().kind, FieldKind::Text { masked: true, .. });
        assert!(masked(SERVER_FIELD_SSH_PASSWORD) && masked(SERVER_FIELD_SSH_KEY_PASSPHRASE));
        assert!(matches!(&state.definition.get_field(SERVER_FIELD_SSH_KEY).unwrap().kind, FieldKind::MultilineText { .. }));
    }
}
