//! World editor popup definition
//!
//! Allows editing world-specific settings (MUD, Slack, Discord).

use crate::popup::{
    Button, ButtonId, Field, FieldId, FieldKind, PopupDefinition, PopupId, PopupLayout,
    PopupState, SelectOption,
};
use crate::websocket::ChatDirectoryMsg;

// Field IDs - common
pub const WORLD_FIELD_NAME: FieldId = FieldId(1);
pub const WORLD_FIELD_TYPE: FieldId = FieldId(2);
// Field IDs - MUD
pub const WORLD_FIELD_HOSTNAME: FieldId = FieldId(10);
pub const WORLD_FIELD_PORT: FieldId = FieldId(11);
pub const WORLD_FIELD_USER: FieldId = FieldId(12);
pub const WORLD_FIELD_PASSWORD: FieldId = FieldId(13);
pub const WORLD_FIELD_USE_SSL: FieldId = FieldId(14);
pub const WORLD_FIELD_LOG_ENABLED: FieldId = FieldId(15);
pub const WORLD_FIELD_ENCODING: FieldId = FieldId(16);
pub const WORLD_FIELD_AUTO_CONNECT: FieldId = FieldId(17);
/// Auto Login Custom's Character String and Password String (shown for Custom only).
pub const WORLD_FIELD_LOGIN_USER_MATCH: FieldId = FieldId(54);
pub const WORLD_FIELD_LOGIN_PASSWORD_MATCH: FieldId = FieldId(55);
pub const WORLD_FIELD_KEEP_ALIVE: FieldId = FieldId(18);
pub const WORLD_FIELD_KEEP_ALIVE_CMD: FieldId = FieldId(19);
pub const WORLD_FIELD_GMCP_PACKAGES: FieldId = FieldId(20);
pub const WORLD_FIELD_AUTO_RECONNECT: FieldId = FieldId(21);
/// Only visible for `WorldType::MudTimedPrompt` - see `update_field_visibility`'s dedicated
/// rule for it (not folded into `mud_fields`, which covers both MUD-family types).
pub const WORLD_FIELD_PROMPT_WAIT_MS: FieldId = FieldId(22);
pub const WORLD_FIELD_MSP_ENABLED: FieldId = FieldId(23);
pub const WORLD_FIELD_MCP_ENABLED: FieldId = FieldId(24);
pub const WORLD_FIELD_MCCP2_ENABLED: FieldId = FieldId(25);
pub const WORLD_FIELD_TF_TYPE: FieldId = FieldId(26);
/// Under KA Command: `telnet::KEEP_ALIVE_RAND_WARNING`, while a Custom keepalive's
/// command has no `##rand##` (`refresh_keep_alive_rows`).
pub const WORLD_FIELD_KEEP_ALIVE_WARNING: FieldId = FieldId(27);
/// A Custom keepalive's own reply to gag. Its checkbox is the label's `[✓]`/`[ ]`
/// (Space flips it, `toggle_keep_alive_gag`), held in `custom_data`.
pub const WORLD_FIELD_KEEP_ALIVE_GAG: FieldId = FieldId(28);
/// Status Line: the world's own Status Panel switch (`WorldSettings::status_panel`).
pub const WORLD_FIELD_STATUS_LINE: FieldId = FieldId(29);
/// Pueblo: answer a game's Pueblo banner (`WorldSettings::pueblo_enabled`).
pub const WORLD_FIELD_PUEBLO: FieldId = FieldId(36);
/// ANSI Music: play the game's ANSI music sequences (`WorldSettings::ansi_music`; was a
/// global Setup switch until 2026-12-03).
pub const WORLD_FIELD_ANSI_MUSIC: FieldId = FieldId(52);
/// Walk Cmd: what a map walk sends for each step (`WorldSettings::walk_command`, user
/// request 2026-12-04).
pub const WORLD_FIELD_WALK_COMMAND: FieldId = FieldId(53);
// Field IDs - Slack
pub const WORLD_FIELD_SLACK_TOKEN: FieldId = FieldId(30);
pub const WORLD_FIELD_SLACK_CHANNEL: FieldId = FieldId(31);
pub const WORLD_FIELD_SLACK_WORKSPACE: FieldId = FieldId(32);
pub const WORLD_FIELD_SLACK_APP_TOKEN: FieldId = FieldId(33);
pub const WORLD_FIELD_SLACK_CHANNELS: FieldId = FieldId(34);
pub const WORLD_FIELD_SLACK_CHANNEL_PICK: FieldId = FieldId(35);
// Field IDs - Discord
pub const WORLD_FIELD_DISCORD_TOKEN: FieldId = FieldId(40);
pub const WORLD_FIELD_DISCORD_GUILD: FieldId = FieldId(41);
pub const WORLD_FIELD_DISCORD_CHANNEL: FieldId = FieldId(42);
/// Legacy (pre-overhaul DM-only worlds); never shown - migration folds it into
/// Send To / Show Only.
pub const WORLD_FIELD_DISCORD_DM_USER: FieldId = FieldId(43);
pub const WORLD_FIELD_DISCORD_CHANNELS: FieldId = FieldId(44);
pub const WORLD_FIELD_DISCORD_SERVER_PICK: FieldId = FieldId(45);
pub const WORLD_FIELD_DISCORD_CHANNEL_PICK: FieldId = FieldId(46);
/// Fetch result / progress line for chat worlds (Slack and Discord share it).
pub const WORLD_FIELD_CHAT_STATUS: FieldId = FieldId(47);
/// MUD worlds: the Login Command, three lines run after Clay's auto-login.
pub const WORLD_FIELD_LOGIN_COMMAND: FieldId = FieldId(48);
pub const WORLD_FIELD_FIRST_COMMAND: FieldId = FieldId(49);
/// Hide: a shell world's (`WorldSettings::hidden`) - out of cycling, the connected-world
/// lists and activity; shown for a Shell world only.
pub const WORLD_FIELD_HIDE: FieldId = FieldId(50);
/// Hide Input: a shell world's (`WorldSettings::hide_input`) - no input area or status
/// bar while its shell runs; shown for a Shell world only.
pub const WORLD_FIELD_HIDE_INPUT: FieldId = FieldId(51);
/// Start In: the folder a shell world's shell starts in (`WorldSettings::start_in`); shown
/// for a Shell world only.
pub const WORLD_FIELD_START_IN: FieldId = FieldId(56);

// Button IDs
pub const WORLD_BTN_SAVE: ButtonId = ButtonId(1);
pub const WORLD_BTN_CANCEL: ButtonId = ButtonId(2);
pub const WORLD_BTN_DELETE: ButtonId = ButtonId(3);
pub const WORLD_BTN_CONNECT: ButtonId = ButtonId(4);
/// Chat worlds only: look up the bot's servers/channels to fill the pick lists.
pub const WORLD_BTN_FETCH: ButtonId = ButtonId(5);

/// World type for the popup
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WorldType {
    Mud,
    MudTimedPrompt,
    Slack,
    Discord,
    Shell,
}

impl WorldType {
    pub fn parse(s: &str) -> Self {
        match s.to_lowercase().as_str() {
            "mud_timed_prompt" => WorldType::MudTimedPrompt,
            "slack" => WorldType::Slack,
            "discord" => WorldType::Discord,
            "shell" => WorldType::Shell,
            _ => WorldType::Mud,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            WorldType::Mud => "mud",
            WorldType::MudTimedPrompt => "mud_timed_prompt",
            WorldType::Slack => "slack",
            WorldType::Discord => "discord",
            WorldType::Shell => "shell",
        }
    }

    /// True for any MUD-family type (`Mud` and `MudTimedPrompt`) - see the identical
    /// method on the other `WorldType` enum in `main.rs`.
    pub fn is_mud(&self) -> bool {
        matches!(self, WorldType::Mud | WorldType::MudTimedPrompt)
    }

    /// A local terminal world (see src/shell).
    pub fn is_shell(&self) -> bool {
        matches!(self, WorldType::Shell)
    }
}

/// World type options. Shell is offered only by a server that can run one (built with
/// the `shell-worlds` feature) or for a world that already is a shell world, so editing
/// it never changes its type behind the user's back. It is the last entry, so leaving it
/// out moves no other index.
pub fn world_type_options(offer_shell: bool) -> Vec<SelectOption> {
    let mut options = vec![
        SelectOption::new("mud", "MUD"),
        SelectOption::new("mud_timed_prompt", "MUD - Timed Prompt"),
        SelectOption::new("slack", "Slack"),
        SelectOption::new("discord", "Discord"),
    ];
    if offer_shell {
        options.push(SelectOption::new("shell", "Shell"));
    }
    options
}

/// Encoding options
pub fn encoding_options() -> Vec<SelectOption> {
    vec![
        SelectOption::new("utf8", "UTF-8"),
        SelectOption::new("latin1", "Latin-1"),
        SelectOption::new("fansi", "FANSI"),
    ]
}

/// Auto-connect options: every type, its value the settings name lower-cased.
pub fn auto_connect_options() -> Vec<SelectOption> {
    crate::telnet::AutoConnectType::ALL.iter().map(|t| SelectOption::new(t.name().to_lowercase(), t.label())).collect()
}

/// Keep-alive options
pub fn keep_alive_options() -> Vec<SelectOption> {
    vec![
        SelectOption::new("nop", "NOP"),
        SelectOption::new("custom", "Custom"),
        SelectOption::new("generic", "Generic"),
    ]
}

/// World settings for the popup
#[derive(Debug, Clone, Default)]
pub struct WorldSettings {
    // Common
    pub name: String,
    pub world_type: String,
    // MUD
    pub hostname: String,
    pub port: String,
    pub user: String,
    pub password: String,
    pub use_ssl: bool,
    pub log_enabled: bool,
    pub encoding: String,
    pub auto_connect: String,
    pub keep_alive: String,
    pub keep_alive_cmd: String,
    pub keep_alive_gag_enabled: bool,
    pub keep_alive_gag: String,
    /// The Login Command (`WorldSettings::login_command` in main.rs).
    pub login_command: String,
    /// The First Command (`WorldSettings::first_command` in main.rs): sent before the
    /// login, `%host%` = the connecting client's address.
    pub first_command: String,
    /// Auto Login Custom's Character String and Password String.
    pub login_user_match: String,
    pub login_password_match: String,
    pub gmcp_packages: String,
    pub auto_reconnect_secs: String,
    pub msp_enabled: bool,
    pub mcp_enabled: bool,
    pub mccp2_enabled: bool,
    /// The world's Status Panel switch, "Status Line" here.
    pub status_panel: bool,
    pub pueblo_enabled: bool,
    /// ANSI Music (`WorldSettings::ansi_music`).
    pub ansi_music: bool,
    /// Walk Command (`WorldSettings::walk_command`).
    pub walk_command: String,
    /// A shell world's Hide (`WorldSettings::hidden`).
    pub hidden: bool,
    /// A shell world's Hide Input (`WorldSettings::hide_input`).
    pub hide_input: bool,
    /// A shell world's Start In (`WorldSettings::start_in`).
    pub start_in: String,
    /// Only meaningful for `world_type == "mud_timed_prompt"` - see the matching
    /// `WorldSettings::prompt_wait_ms` (main.rs) doc comment.
    pub prompt_wait_ms: u64,
    /// TinyFugue world type (`/addworld -T`); empty = untyped.
    pub tf_type: String,
    // Slack
    pub slack_token: String,
    pub slack_app_token: String,
    pub slack_channel: String,
    pub slack_channels: String,
    pub slack_workspace: String,
    // Discord
    pub discord_token: String,
    pub discord_guild: String,
    pub discord_channel: String,
    pub discord_channels: String,
    pub discord_dm_user: String,
    /// The server can run a shell world (`App::server_shell_worlds`).
    pub offer_shell: bool,
}

/// Create the world editor popup definition with current values
pub fn create_world_editor_popup(settings: &WorldSettings) -> PopupDefinition {
    let world_type = WorldType::parse(&settings.world_type);
    let world_type_idx = match world_type {
        WorldType::Mud => 0,
        WorldType::MudTimedPrompt => 1,
        WorldType::Slack => 2,
        WorldType::Discord => 3,
        WorldType::Shell => 4,
    };

    let encoding_idx = match settings.encoding.as_str() {
        "latin1" => 1,
        "fansi" => 2,
        _ => 0,
    };

    let auto_connect_idx = auto_connect_options().iter().position(|o| o.value == settings.auto_connect).unwrap_or(0);

    let keep_alive_idx = match settings.keep_alive.as_str() {
        "custom" => 1,
        "generic" => 2,
        _ => 0,
    };

    let show_keep_alive_cmd = settings.keep_alive == "custom";

    let mut def = PopupDefinition::new(PopupId("world_editor"), "World Settings")
        // Common fields
        .with_field(Field::new(
            WORLD_FIELD_NAME,
            "World",
            FieldKind::text(&settings.name),
        ))
        .with_field(Field::new(
            WORLD_FIELD_TYPE,
            "Type",
            FieldKind::select(world_type_options(settings.offer_shell || world_type.is_shell()), world_type_idx),
        ))
        // MUD fields
        .with_field(Field::new(
            WORLD_FIELD_HOSTNAME,
            "Hostname",
            FieldKind::text(&settings.hostname),
        ))
        // A shell world's only other settings (update_field_visibility shows them there).
        .with_field(Field::new(
            WORLD_FIELD_START_IN,
            "Start In",
            FieldKind::text_with_placeholder(&settings.start_in, "home folder, or e.g. ~/src"),
        ))
        .with_field(Field::new(
            WORLD_FIELD_HIDE,
            "Hide",
            FieldKind::toggle(settings.hidden),
        ))
        .with_field(Field::new(
            WORLD_FIELD_HIDE_INPUT,
            "Hide Input",
            FieldKind::toggle(settings.hide_input),
        ))
        .with_field(Field::new(
            WORLD_FIELD_PORT,
            "Port",
            FieldKind::text(&settings.port),
        ))
        .with_field(Field::new(
            WORLD_FIELD_USER,
            "User",
            FieldKind::text(&settings.user),
        ))
        .with_field(Field::new(
            WORLD_FIELD_PASSWORD,
            "Password",
            FieldKind::text(&settings.password),
        ))
        .with_field(Field::new(
            WORLD_FIELD_USE_SSL,
            "Use SSL",
            FieldKind::toggle(settings.use_ssl),
        ))
        // Beside Use SSL (user request 2026-12-02); off unless turned on.
        .with_field(Field::new(
            WORLD_FIELD_PUEBLO,
            "Pueblo",
            FieldKind::toggle(settings.pueblo_enabled),
        ))
        // Per world, off unless turned on (user request 2026-12-03).
        .with_field(Field::new(
            WORLD_FIELD_ANSI_MUSIC,
            "ANSI Music",
            FieldKind::toggle(settings.ansi_music),
        ))
        .with_field(Field::new(
            WORLD_FIELD_LOG_ENABLED,
            "Log File",
            FieldKind::toggle(settings.log_enabled),
        ))
        .with_field(Field::new(
            WORLD_FIELD_ENCODING,
            "Encoding",
            FieldKind::select(encoding_options(), encoding_idx),
        ))
        .with_field(Field::new(
            WORLD_FIELD_AUTO_CONNECT,
            "Auto Login",
            FieldKind::select(auto_connect_options(), auto_connect_idx),
        ))
        .with_field(Field::new(
            WORLD_FIELD_LOGIN_USER_MATCH,
            "Char String",
            FieldKind::text_with_placeholder(&settings.login_user_match, crate::login_watch::USER_PATTERNS[0]),
        ))
        .with_field(Field::new(
            WORLD_FIELD_LOGIN_PASSWORD_MATCH,
            "Pass String",
            FieldKind::text_with_placeholder(&settings.login_password_match, crate::login_watch::PASSWORD_PATTERN),
        ))
        .with_field(Field::new(
            WORLD_FIELD_TF_TYPE,
            "TF Type",
            FieldKind::text_with_placeholder(&settings.tf_type, "(none)"),
        ))
        .with_field(Field::new(
            WORLD_FIELD_PROMPT_WAIT_MS,
            "Prompt Wait (ms)",
            // Text, not Number: this popup enters every numeric value (port,
            // auto-reconnect) as text parsed on save, and a Number field can only be
            // stepped by 1 with Left/Right - 1500 keypresses to reach 2500 ms.
            FieldKind::text(settings.prompt_wait_ms.to_string()),
        ))
        .with_field(Field::new(
            WORLD_FIELD_KEEP_ALIVE,
            "Keep Alive",
            FieldKind::select(keep_alive_options(), keep_alive_idx),
        ))
        .with_field(Field::new(
            WORLD_FIELD_KEEP_ALIVE_CMD,
            "KA Command",
            FieldKind::text(&settings.keep_alive_cmd),
        ))
        .with_field(Field::new(
            WORLD_FIELD_KEEP_ALIVE_WARNING,
            "",
            // Two lines, to fit the popup's narrowest width.
            FieldKind::ErrorText { text: crate::telnet::KEEP_ALIVE_RAND_WARNING.replacen(" and ", "\nand ", 1) },
        ))
        .with_field(Field::new(
            WORLD_FIELD_KEEP_ALIVE_GAG,
            keep_alive_gag_label(settings.keep_alive_gag_enabled),
            FieldKind::text(&settings.keep_alive_gag),
        ))
        .with_field(Field::new(
            WORLD_FIELD_GMCP_PACKAGES,
            "GMCP",
            FieldKind::text(&settings.gmcp_packages),
        ))
        .with_field(Field::new(
            WORLD_FIELD_WALK_COMMAND,
            "Walk Cmd",
            FieldKind::text_with_placeholder(&settings.walk_command, "exit alone, or e.g. go %exit%"),
        ))
        .with_field(Field::new(
            WORLD_FIELD_AUTO_RECONNECT,
            "Reconnect",
            FieldKind::text(&settings.auto_reconnect_secs),
        ))
        .with_field(Field::new(
            WORLD_FIELD_MSP_ENABLED,
            "MSP Sound",
            FieldKind::toggle(settings.msp_enabled),
        ))
        .with_field(Field::new(
            WORLD_FIELD_MCP_ENABLED,
            "MCP Edit",
            FieldKind::toggle(settings.mcp_enabled),
        ))
        .with_field(Field::new(
            WORLD_FIELD_MCCP2_ENABLED,
            "MCCP2",
            FieldKind::toggle(settings.mccp2_enabled),
        ))
        .with_field(Field::new(
            WORLD_FIELD_STATUS_LINE,
            "Status Line",
            FieldKind::toggle(settings.status_panel),
        ))
        .with_field(Field::new(
            WORLD_FIELD_LOGIN_COMMAND,
            "Login Cmd",
            FieldKind::multiline(&settings.login_command, 3),
        ))
        // Sent first, before the login; %host% is the connecting client's address.
        .with_field(Field::new(
            WORLD_FIELD_FIRST_COMMAND,
            "First Cmd",
            FieldKind::multiline(&settings.first_command, 2),
        ))
        // Slack fields
        .with_field(Field::new(
            WORLD_FIELD_SLACK_TOKEN,
            "Bot Token",
            FieldKind::password(&settings.slack_token),
        ))
        .with_field(Field::new(
            WORLD_FIELD_SLACK_APP_TOKEN,
            "App Token",
            FieldKind::password(&settings.slack_app_token),
        ))
        .with_field(Field::new(
            WORLD_FIELD_SLACK_WORKSPACE,
            "Workspace",
            FieldKind::text_with_placeholder(&settings.slack_workspace, "(filled in by Fetch)"),
        ))
        .with_field(Field::new(
            WORLD_FIELD_SLACK_CHANNEL,
            "Send To",
            FieldKind::text_with_placeholder(&settings.slack_channel, "#channel or @user"),
        ))
        .with_field(Field::new(
            WORLD_FIELD_SLACK_CHANNEL_PICK,
            "  pick",
            FieldKind::select(vec![SelectOption::new("", "(press Fetch)")], 0),
        ))
        .with_field(Field::new(
            WORLD_FIELD_SLACK_CHANNELS,
            "Show Only",
            FieldKind::text_with_placeholder(&settings.slack_channels, "blank = all, or #general,#dev"),
        ))
        // Discord fields
        .with_field(Field::new(
            WORLD_FIELD_DISCORD_TOKEN,
            "Token",
            FieldKind::password(&settings.discord_token),
        ))
        .with_field(Field::new(
            WORLD_FIELD_DISCORD_GUILD,
            "Server",
            FieldKind::text_with_placeholder(&settings.discord_guild, "server name (or Fetch)"),
        ))
        .with_field(Field::new(
            WORLD_FIELD_DISCORD_SERVER_PICK,
            "  pick",
            FieldKind::select(vec![SelectOption::new("", "(press Fetch)")], 0),
        ))
        .with_field(Field::new(
            WORLD_FIELD_DISCORD_CHANNEL,
            "Send To",
            FieldKind::text_with_placeholder(&settings.discord_channel, "#channel or @user"),
        ))
        .with_field(Field::new(
            WORLD_FIELD_DISCORD_CHANNEL_PICK,
            "  pick",
            FieldKind::select(vec![SelectOption::new("", "(press Fetch)")], 0),
        ))
        .with_field(Field::new(
            WORLD_FIELD_DISCORD_CHANNELS,
            "Show Only",
            FieldKind::text_with_placeholder(&settings.discord_channels, "blank = all, or #general,#dev"),
        ))
        .with_field(Field::new(
            WORLD_FIELD_DISCORD_DM_USER,
            "DM User",
            FieldKind::text(&settings.discord_dm_user),
        ))
        .with_field(Field::new(
            WORLD_FIELD_CHAT_STATUS,
            "",
            FieldKind::label(""),
        ))
        // Buttons cycle left-to-right within each group: right-aligned group is
        // Save -> Cancel -> Connect; left-aligned group (after the ? help button
        // is inserted by with_help() below) is ? -> Delete; then wraps to the
        // first field.
        .with_button(Button::new(WORLD_BTN_SAVE, "Save").primary().with_shortcut('S'))
        .with_button(Button::new(WORLD_BTN_CANCEL, "Cancel").with_shortcut('C'))
        .with_button(Button::new(WORLD_BTN_DELETE, "Delete").danger().with_shortcut('D').left_align())
        .with_button(Button::new(WORLD_BTN_CONNECT, "Connect").with_shortcut('O'))
        .with_button(Button::new(WORLD_BTN_FETCH, "Fetch").with_shortcut('F').left_align())
        .with_layout(PopupLayout {
            label_width: 12,
            min_width: 50,
            max_width_percent: 70,
            center_horizontal: true,
            // Top-aligned (matches world_selector.rs / setup.rs) — this popup has 25 fields
            // and can otherwise size/position itself to overlap the input pane on a short
            // terminal (same fix as the /setup popup, see plan
            // `the-android-app-is-steady-sphinx.md`).
            center_vertical: false,
            modal: true,
            buttons_right_align: false,
            blank_line_before_list: false,
            tab_buttons_only: true,
            anchor_bottom_left: false,
            anchor_x: 0,
        });

    def.custom_data.insert(KEEP_ALIVE_GAG_KEY.to_string(), if settings.keep_alive_gag_enabled { "1" } else { "0" }.to_string());

    // Set field visibility based on world type
    update_field_visibility(&mut def, world_type, show_keep_alive_cmd);

    def.with_help(world_editor_help_text())
}

/// Help text for the World Editor popup
fn world_editor_help_text() -> Vec<String> {
    vec![
        "World Settings - Configure a Connection",
        "",
        "World: A unique name for this connection.",
        "",
        "Type: MUD (telnet game server), MUD - Timed Prompt, Slack, Discord, or Shell.",
        "",
        "Shell: a local terminal running your login shell (or the Command). Every key",
        "goes to it except the world-switch keys. Anyone who can log in to Clay remotely",
        "gets this shell as you - do not expose Clay to untrusted networks with a shell",
        "world. Not allowed in multiuser mode.",
        "",
        "Start In (a Shell world's): the folder the shell starts in, on the machine",
        "Clay runs on. Blank: your home folder. ~ works. Used at the next connect.",
        "",
        "Hide (a Shell world's): leaves the world out of the switch-world keys, the",
        "tabs, the world menu, /connections and Recent Worlds, and its text is never",
        "activity. /sh, its name and the World Selector still reach it.",
        "",
        "Hide Input (a Shell world's): while its shell runs, no input area and no",
        "status bar - the terminal fills the window. The world-switch keys still",
        "switch; when the shell exits the input comes back.",
        "",
        "--- Slack / Discord ---",
        "",
        "A Discord world is one server; a Slack world is one",
        "workspace. Every channel the bot can read is shown,",
        "each line tagged: #general <Alice> hello (DMs: @alice).",
        "",
        "Token (Discord): the bot token - Developer Portal,",
        "  your application, Bot, Reset Token.",
        "Bot Token / App Token (Slack): xoxb-... and xapp-...",
        "  tokens from your Slack app (Socket Mode on).",
        "Workspace (Slack): filled in by Fetch.",
        "",
        "Fetch: asks Discord/Slack which servers and channels",
        "  the bot can see and fills pick lists - no ids needed.",
        "  It also warns about missing permissions and shows",
        "  an invite link for adding the bot to a server.",
        "",
        "Server: which Discord server (a name works too).",
        "Send To: where typed text goes (#channel or @user).",
        "  Change it any time with /chat to <channel>.",
        "Show Only: blank = every channel; or a list such as",
        "  #general,#dev. Direct messages always show.",
        "",
        "Commands: /chat channels, /chat to, /chat help.",
        "",
        "--- MUD Settings ---",
        "",
        "Hostname: The server address (e.g. mud.example.com).",
        "",
        "Port: The server port number (e.g. 4000, 23).",
        "",
        "User: Your character/login name. Used for auto-login.",
        "",
        "Password: Your password. Used for auto-login.",
        "",
        "Use SSL: Enable TLS/SSL encryption for the connection.",
        "  Required if the MUD uses a secure port.",
        "",
        "Pueblo: Answer a MUSH that offers Pueblo. Its text then",
        "  carries links that send a command - choose one with",
        "  /links (Esc-k) - and pictures, which are links here.",
        "  Off (the default): its text stays plain. Takes effect",
        "  at the next connect. /help links has more.",
        "",
        "ANSI Music: Play the music a game sends as ANSI music",
        "  sequences (/help music). Off (the default): the",
        "  sequences stay in the text, unplayed.",
        "",
        "Log File: Save all output to a timestamped log file.",
        "",
        "Encoding: Character encoding for the connection.",
        "  UTF-8: Modern standard (most MUDs).",
        "  Latin-1: Western European (older MUDs).",
        "  FANSI: Extended ANSI art encoding.",
        "",
        "Auto Login: How Clay logs in when the world connects",
        "  (with both User and Password set).",
        "  Connect: Sends 'connect user password'.",
        "  Lines: Sends user and password as two lines (LP/Diku).",
        "  Prompt: Sends user at the 1st prompt, password at",
        "    the 2nd.",
        "  MOO Prompt: Like Prompt, then user again at the 3rd.",
        "  String Match: Sends user on a line holding",
        "    Character...name or User...name, then password on",
        "    a line holding Password (any case).",
        "  Custom: The same with Char String and Pass String.",
        "  None: Doesn't log in.",
        "  Prompt, MOO Prompt, String Match and Custom send the",
        "  user only in the first 5 seconds, and each later",
        "  answer only within 3 lines (blank ones not counted)",
        "  of the one before; a line asking for both gets",
        "  nothing.",
        "",
        "Char String: Custom only. The line asking for your",
        "  name, as a pattern: * any text, ? one character, any",
        "  case (*name:* matches 'Your name: '). Blank: String",
        "  Match's *Character*name* or *User*name*.",
        "",
        "Pass String: Custom only. The line asking for your",
        "  password, the same way. Blank: *Password*.",
        "",
        "TF Type: The TinyFugue world type (/addworld -T), such",
        "  as tiny, lp, diku or telnet. /def -T and hooks match",
        "  it. Blank = untyped.",
        "",
        "Prompt Wait (ms): MUD - Timed Prompt worlds only. How long",
        "  to wait, after a line with no trailing newline stops",
        "  growing, before promoting it to the input-area prompt.",
        "  Default 1000. A plain MUD world never infers a prompt",
        "  from silence at all - if the continuation arrives after",
        "  the wait, the promoted prompt stays in the input area",
        "  and the continuation displays as a new line; raise this",
        "  value if that happens often.",
        "",
        "Keep Alive: Prevents idle disconnects.",
        "  NOP: Sends a telnet NOP (invisible to server).",
        "  Custom: Sends KA Command, the command you specify.",
        "  Generic: Sends help commands with a marker.",
        "",
        "KA Command: Custom only. Write ##rand## where Clay",
        "  should put a marker (###_idler_message_<n>_###);",
        "  the MUD's reply that repeats it is /gagged.",
        "  Example: help ##rand##. Without ##rand## nothing",
        "  is gagged, and the editor warns you.",
        "",
        "KA Gag: Custom only. Space ticks its box. Ticked,",
        "  a line holding this text (any case, colours",
        "  ignored) within 30 seconds of a keepalive is",
        "  gagged too, for a MUD whose reply doesn't",
        "  repeat the command, such as Huh?.",
        "",
        "GMCP: Comma-separated GMCP packages to request from",
        "  the server (e.g. Char 1, Room 1). Room is what the",
        "  map is built from.",
        "",
        "Walk Cmd: What a map walk sends for each step, the",
        "  exit put at %exit%: go %exit% for a game that moves",
        "  only with go (an exit with a space is quoted:",
        "  go \"climb rope\"). Blank sends the exit alone.",
        "",
        "Reconnect: When/how to reconnect after disconnect.",
        "  0 = disabled, 30 = reconnect after 30 seconds,",
        "  web = reconnect when a web/Android client connects,",
        "  web,30 = both. Only reconnects if the world had",
        "  been connected at least once.",
        "",
        "MSP Sound: Play !!SOUND(...)/!!MUSIC(...) triggers the",
        "  MUD sends in its output (MUD Sound Protocol). Turn",
        "  off to ignore them completely - no sound is played",
        "  and the trigger text is not removed from the display.",
        "",
        "MCP Edit: Support MCP (MUD Client Protocol), mainly used",
        "  by MOOs. Makes @edit open a real text editor instead of",
        "  dumping a verb into the scrollback. Turn off to ignore",
        "  #$#-prefixed protocol lines completely (they display as",
        "  plain text instead).",
        "",
        "MCCP2: Accept the MUD's offer to compress output (MUD",
        "  Client Compression Protocol v2). Turn off to decline",
        "  compression - the connection still works, just",
        "  uncompressed. Toggling this on a live connection asks",
        "  the server to start/stop compressing immediately.",
        "",
        "Status Line: Show the stats this game sends (HP, mana...",
        "  over GMCP or MSDP) for this world, in every interface",
        "  (the GUIs call it the Status Panel). /stats lists them",
        "  either way; Status Line in /setup hides it everywhere.",
        "",
        "Login Cmd: Commands run once Clay has logged in (sent",
        "  the connect line, or answered the login prompts):",
        "  one per line, and ; between commands on one line",
        "  (\\; sends a ;). say hello;say bye then look is three",
        "  commands. A /command runs as typed; anything else",
        "  goes to the MUD. Not run when Clay doesn't log in",
        "  (no User or Password, Auto Login None, /worlds -l,",
        "  TF's %login off).",
        "",
        "First Cmd: Sent first, before the login, as typed (one",
        "  line or several). %host% becomes the address of the",
        "  client whose command connected the world.",
    ].into_iter().map(|s| s.to_string()).collect()
}

/// Update field visibility based on world type
pub fn update_field_visibility(def: &mut PopupDefinition, world_type: WorldType, show_keep_alive_cmd: bool) {
    // MUD fields
    let mud_fields = [
        WORLD_FIELD_HOSTNAME, WORLD_FIELD_PORT, WORLD_FIELD_USER, WORLD_FIELD_PASSWORD,
        WORLD_FIELD_USE_SSL, WORLD_FIELD_LOG_ENABLED, WORLD_FIELD_ENCODING,
        WORLD_FIELD_AUTO_CONNECT, WORLD_FIELD_TF_TYPE, WORLD_FIELD_KEEP_ALIVE, WORLD_FIELD_GMCP_PACKAGES,
        WORLD_FIELD_WALK_COMMAND,
        WORLD_FIELD_MSP_ENABLED,
        WORLD_FIELD_MCP_ENABLED, WORLD_FIELD_MCCP2_ENABLED, WORLD_FIELD_STATUS_LINE, WORLD_FIELD_PUEBLO,
        WORLD_FIELD_ANSI_MUSIC, WORLD_FIELD_LOGIN_COMMAND, WORLD_FIELD_FIRST_COMMAND,
    ];

    // Slack fields
    let slack_fields = [
        WORLD_FIELD_SLACK_TOKEN, WORLD_FIELD_SLACK_APP_TOKEN, WORLD_FIELD_SLACK_CHANNEL,
        WORLD_FIELD_SLACK_CHANNELS, WORLD_FIELD_SLACK_WORKSPACE,
    ];

    // Discord fields (DM User is legacy and never shown; the pick lists are only
    // shown once a Fetch has filled them - see `set_pick_visibility`).
    let discord_fields = [
        WORLD_FIELD_DISCORD_TOKEN, WORLD_FIELD_DISCORD_GUILD,
        WORLD_FIELD_DISCORD_CHANNEL, WORLD_FIELD_DISCORD_CHANNELS,
    ];

    // Show/hide based on world type
    for id in mud_fields {
        if let Some(field) = def.get_field_mut(id) {
            field.visible = world_type.is_mud();
        }
    }

    // A shell world (src/shell) shows only the Hostname row, relabelled "Command" (blank
    // runs the login shell), its Start In, its Hide and its Hide Input. Every other MUD
    // field stays hidden.
    if let Some(field) = def.get_field_mut(WORLD_FIELD_HOSTNAME) {
        field.label = if world_type.is_shell() { "Command".to_string() } else { "Hostname".to_string() };
        if world_type.is_shell() {
            field.visible = true;
        }
    }
    for id in [WORLD_FIELD_START_IN, WORLD_FIELD_HIDE, WORLD_FIELD_HIDE_INPUT] {
        if let Some(field) = def.get_field_mut(id) {
            field.visible = world_type.is_shell();
        }
    }

    // Auto Login Custom's two strings, only for Custom (read from the select, so every
    // select change that re-runs this shows or hides them).
    let custom_login = def.get_field(WORLD_FIELD_AUTO_CONNECT).and_then(|f| f.kind.get_selected()) == Some("custom");
    for id in [WORLD_FIELD_LOGIN_USER_MATCH, WORLD_FIELD_LOGIN_PASSWORD_MATCH] {
        if let Some(field) = def.get_field_mut(id) {
            field.visible = world_type.is_mud() && custom_login;
        }
    }

    // Keep-alive command and gag only visible for MUD with custom keep-alive
    for id in [WORLD_FIELD_KEEP_ALIVE_CMD, WORLD_FIELD_KEEP_ALIVE_GAG] {
        if let Some(field) = def.get_field_mut(id) {
            field.visible = world_type.is_mud() && show_keep_alive_cmd;
        }
    }
    refresh_keep_alive_rows(def);

    // Prompt Wait only applies to Timed Prompt worlds - a plain MUD world never infers
    // a prompt from silence at all, so the setting would be meaningless there (unlike
    // mud_fields above, which cover both MUD-family types identically).
    if let Some(field) = def.get_field_mut(WORLD_FIELD_PROMPT_WAIT_MS) {
        field.visible = world_type == WorldType::MudTimedPrompt;
    }

    // Log file and Reconnect are visible for all types except shell (a shell world logs
    // nothing and never reconnects); chat worlds reconnect too.
    for id in [WORLD_FIELD_LOG_ENABLED, WORLD_FIELD_AUTO_RECONNECT] {
        if let Some(field) = def.get_field_mut(id) {
            field.visible = !world_type.is_shell();
        }
    }

    for id in slack_fields {
        if let Some(field) = def.get_field_mut(id) {
            field.visible = world_type == WorldType::Slack;
        }
    }

    for id in discord_fields {
        if let Some(field) = def.get_field_mut(id) {
            field.visible = world_type == WorldType::Discord;
        }
    }
    if let Some(field) = def.get_field_mut(WORLD_FIELD_DISCORD_DM_USER) {
        field.visible = false;
    }
    let is_chat = matches!(world_type, WorldType::Slack | WorldType::Discord);
    if let Some(b) = def.get_button_mut(WORLD_BTN_FETCH) {
        b.enabled = is_chat;
    }
    set_pick_visibility(def, world_type);
}

/// `custom_data` key: the KA Gag checkbox, "1" when ticked.
const KEEP_ALIVE_GAG_KEY: &str = "keep_alive_gag_enabled";

/// KA Gag's label: its checkbox, then its name (the console's own toggle marks).
fn keep_alive_gag_label(on: bool) -> String {
    #[cfg(not(windows))]
    let mark = if on { "[✓]" } else { "[ ]" };
    #[cfg(windows)]
    let mark = if on { "[x]" } else { "[ ]" };
    format!("{} KA Gag", mark)
}

/// Whether the KA Gag checkbox is ticked.
pub fn keep_alive_gag_enabled(def: &PopupDefinition) -> bool {
    def.custom_data.get(KEEP_ALIVE_GAG_KEY).is_some_and(|v| v == "1")
}

/// Tick or untick the KA Gag checkbox.
pub fn toggle_keep_alive_gag(def: &mut PopupDefinition) {
    let on = !keep_alive_gag_enabled(def);
    def.custom_data.insert(KEEP_ALIVE_GAG_KEY.to_string(), if on { "1" } else { "0" }.to_string());
    if let Some(field) = def.get_field_mut(WORLD_FIELD_KEEP_ALIVE_GAG) {
        field.label = keep_alive_gag_label(on);
    }
}

/// Show the `##rand##` warning while KA Command is shown and lacks it. Run after a
/// change to either Keep Alive field.
pub fn refresh_keep_alive_rows(def: &mut PopupDefinition) {
    let shown = def.get_field(WORLD_FIELD_KEEP_ALIVE_CMD).is_some_and(|f| f.visible);
    let cmd = def.get_field(WORLD_FIELD_KEEP_ALIVE_CMD).and_then(|f| f.kind.get_text()).unwrap_or("").to_string();
    if let Some(field) = def.get_field_mut(WORLD_FIELD_KEEP_ALIVE_WARNING) {
        field.visible = shown && crate::telnet::keep_alive_rand_missing("custom", &cmd);
    }
}

fn has_picks(def: &PopupDefinition, id: FieldId) -> bool {
    matches!(def.get_field(id).map(|f| &f.kind), Some(FieldKind::Select { options, .. }) if options.len() > 1)
}

/// Pick lists and the status line show only for their world type, and only once a
/// Fetch has put something in them.
fn set_pick_visibility(def: &mut PopupDefinition, world_type: WorldType) {
    for (id, ty) in [
        (WORLD_FIELD_SLACK_CHANNEL_PICK, WorldType::Slack),
        (WORLD_FIELD_DISCORD_SERVER_PICK, WorldType::Discord),
        (WORLD_FIELD_DISCORD_CHANNEL_PICK, WorldType::Discord),
    ] {
        let show = world_type == ty && has_picks(def, id);
        if let Some(f) = def.get_field_mut(id) {
            f.visible = show;
        }
    }
    let is_chat = matches!(world_type, WorldType::Slack | WorldType::Discord);
    let has_status = matches!(def.get_field(WORLD_FIELD_CHAT_STATUS).map(|f| &f.kind), Some(FieldKind::Label { text }) if !text.is_empty());
    if let Some(f) = def.get_field_mut(WORLD_FIELD_CHAT_STATUS) {
        f.visible = is_chat && has_status;
    }
}

/// Word-wrap `text` to `width` columns (for the status label, which does not wrap).
fn wrap(text: &str, width: usize) -> String {
    let mut out: Vec<String> = Vec::new();
    for para in text.split('\n') {
        let mut line = String::new();
        for word in para.split_whitespace() {
            if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > width {
                out.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        out.push(line);
    }
    out.join("\n")
}

/// Set the chat status line (e.g. "Fetching...").
pub fn set_chat_status(state: &mut PopupState, text: &str) {
    if let Some(f) = state.definition.get_field_mut(WORLD_FIELD_CHAT_STATUS) {
        if let FieldKind::Label { text: t } = &mut f.kind {
            *t = if text.is_empty() {
                String::new()
            } else {
                wrap(text, 56).lines().map(|l| format!(" {}", l)).collect::<Vec<_>>().join("\n")
            };
        }
    }
    let ty = WorldType::parse(state.get_selected(WORLD_FIELD_TYPE).unwrap_or("mud"));
    set_pick_visibility(&mut state.definition, ty);
}

fn fill_select(state: &mut PopupState, id: FieldId, items: &[crate::websocket::ChatPickItem], current: &str) {
    let current_spec = crate::chat::spec::parse(crate::chat::ChatKind::Discord, current)
        .or_else(|| crate::chat::spec::parse(crate::chat::ChatKind::Slack, current));
    let mut options = vec![SelectOption::new("", "(choose...)")];
    let mut selected = 0;
    for (i, it) in items.iter().enumerate() {
        options.push(SelectOption::new(it.value.clone(), it.label.clone()));
        if let Some(sp) = &current_spec {
            let hit = sp.id.as_deref() == Some(it.id.as_str()) || (sp.id.is_none() && !sp.name.is_empty() && it.name.to_lowercase() == sp.name);
            if hit && selected == 0 {
                selected = i + 1;
            }
        }
    }
    if let Some(f) = state.definition.get_field_mut(id) {
        f.kind = FieldKind::select(options, selected);
    }
}

/// Apply a Fetch result to an open world editor: fill the pick lists (pre-selecting
/// whatever the text fields already name), and show the bot/errors/warnings/invite
/// link in the status line. Shared by the local console and the SSH remote console.
pub fn apply_chat_directory(state: &mut PopupState, msg: &ChatDirectoryMsg) {
    let ty = WorldType::parse(state.get_selected(WORLD_FIELD_TYPE).unwrap_or("mud"));
    let mut status = Vec::new();
    if !msg.error.is_empty() {
        status.push(msg.error.clone());
    } else if msg.ok {
        let mut s = format!("Bot: {}", msg.bot_name);
        if ty == WorldType::Discord {
            s.push_str(&format!(" - in {} server(s), {} channel(s) listed.", msg.servers.len(), msg.channels.len()));
        } else {
            s.push_str(&format!(" - {} channel(s) listed.", msg.channels.len()));
        }
        status.push(s);
    }
    status.extend(msg.warnings.iter().cloned());
    if !msg.invite_url.is_empty() {
        status.push(format!("Invite link: {}", msg.invite_url));
    }
    match ty {
        WorldType::Discord => {
            let server = state.get_text(WORLD_FIELD_DISCORD_GUILD).unwrap_or("").to_string();
            let server = if server.trim().is_empty() { msg.selected_server.clone() } else { server };
            fill_select(state, WORLD_FIELD_DISCORD_SERVER_PICK, &msg.servers, &server);
            let chan = state.get_text(WORLD_FIELD_DISCORD_CHANNEL).unwrap_or("").to_string();
            fill_select(state, WORLD_FIELD_DISCORD_CHANNEL_PICK, &msg.channels, &chan);
            // An empty Server with exactly one server: fill it in.
            if state.get_text(WORLD_FIELD_DISCORD_GUILD).map(|s| s.trim().is_empty()).unwrap_or(false) && !msg.selected_server.is_empty() {
                state.set_text(WORLD_FIELD_DISCORD_GUILD, msg.selected_server.clone());
            }
        }
        WorldType::Slack => {
            let chan = state.get_text(WORLD_FIELD_SLACK_CHANNEL).unwrap_or("").to_string();
            fill_select(state, WORLD_FIELD_SLACK_CHANNEL_PICK, &msg.channels, &chan);
            if !msg.selected_server.is_empty() {
                state.set_text(WORLD_FIELD_SLACK_WORKSPACE, msg.selected_server.clone());
            }
        }
        _ => {}
    }
    set_chat_status(state, &status.join("\n"));
}

/// After a Select changed: copy a pick into its text field. Returns true when the
/// Discord server pick changed (its channel list is now stale - Fetch again).
pub fn apply_pick(state: &mut PopupState, changed: FieldId) -> bool {
    let target = match changed {
        WORLD_FIELD_DISCORD_SERVER_PICK => WORLD_FIELD_DISCORD_GUILD,
        WORLD_FIELD_DISCORD_CHANNEL_PICK => WORLD_FIELD_DISCORD_CHANNEL,
        WORLD_FIELD_SLACK_CHANNEL_PICK => WORLD_FIELD_SLACK_CHANNEL,
        _ => return false,
    };
    let value = state.get_selected(changed).unwrap_or("").to_string();
    if value.is_empty() {
        return false;
    }
    state.set_text(target, value);
    if changed == WORLD_FIELD_DISCORD_SERVER_PICK {
        if let Some(f) = state.definition.get_field_mut(WORLD_FIELD_DISCORD_CHANNEL_PICK) {
            f.kind = FieldKind::select(vec![SelectOption::new("", "(press Fetch)")], 0);
        }
        set_chat_status(state, "Server changed - press Fetch to list its channels.");
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::popup::PopupState;

    /// The ##rand## warning shows under a Custom keepalive's command without it, and KA
    /// Gag's checkbox is its label, flipped in place.
    #[test]
    fn test_world_editor_offers_shell_only_where_it_can_run() {
        let types = |settings: &WorldSettings| -> Vec<String> {
            let def = create_world_editor_popup(settings);
            match &def.get_field(WORLD_FIELD_TYPE).unwrap().kind {
                FieldKind::Select { options, .. } => options.iter().map(|o| o.value.clone()).collect(),
                other => panic!("the type is a select: {other:?}"),
            }
        };
        let mud = WorldSettings { world_type: "mud".to_string(), ..Default::default() };
        assert!(!types(&mud).contains(&"shell".to_string()), "a server without shell worlds offers none");
        assert_eq!(types(&WorldSettings { offer_shell: true, ..mud }).last().map(String::as_str), Some("shell"));
        // A shell world keeps its type, selected, wherever it is edited.
        let shell = WorldSettings { world_type: "shell".to_string(), ..Default::default() };
        let def = create_world_editor_popup(&shell);
        match &def.get_field(WORLD_FIELD_TYPE).unwrap().kind {
            FieldKind::Select { options, selected_index } => assert_eq!(options[*selected_index].value, "shell"),
            other => panic!("the type is a select: {other:?}"),
        }
    }

    #[test]
    fn test_world_editor_keep_alive_warning_and_gag() {
        let settings = WorldSettings {
            world_type: "mud".to_string(),
            keep_alive: "custom".to_string(),
            keep_alive_cmd: "help thisistheidlemessage".to_string(),
            keep_alive_gag: "thisistheidlemessage".to_string(),
            ..Default::default()
        };
        let mut def = create_world_editor_popup(&settings);
        assert!(def.get_field(WORLD_FIELD_KEEP_ALIVE_WARNING).unwrap().visible);
        assert_eq!(def.get_field(WORLD_FIELD_KEEP_ALIVE_WARNING).unwrap().kind.get_text().unwrap().replace('\n', " "),
            crate::telnet::KEEP_ALIVE_RAND_WARNING);
        assert!(def.get_field(WORLD_FIELD_KEEP_ALIVE_GAG).unwrap().visible);
        assert!(!keep_alive_gag_enabled(&def));
        assert!(def.get_field(WORLD_FIELD_KEEP_ALIVE_GAG).unwrap().label.starts_with("[ ] "));

        toggle_keep_alive_gag(&mut def);
        assert!(keep_alive_gag_enabled(&def));
        assert!(!def.get_field(WORLD_FIELD_KEEP_ALIVE_GAG).unwrap().label.starts_with("[ ] "));
        assert!(def.get_field(WORLD_FIELD_KEEP_ALIVE_GAG).unwrap().label.ends_with(" KA Gag"));

        if let Some(FieldKind::Text { value, .. }) = def.get_field_mut(WORLD_FIELD_KEEP_ALIVE_CMD).map(|f| &mut f.kind) {
            *value = "help ##rand##".to_string();
        }
        refresh_keep_alive_rows(&mut def);
        assert!(!def.get_field(WORLD_FIELD_KEEP_ALIVE_WARNING).unwrap().visible);

        // Not Custom: neither row.
        update_field_visibility(&mut def, WorldType::Mud, false);
        assert!(!def.get_field(WORLD_FIELD_KEEP_ALIVE_GAG).unwrap().visible);
        assert!(!def.get_field(WORLD_FIELD_KEEP_ALIVE_WARNING).unwrap().visible);

        // Opened ticked.
        let def = create_world_editor_popup(&WorldSettings { keep_alive_gag_enabled: true, ..settings });
        assert!(keep_alive_gag_enabled(&def));
    }

    /// Drawn: the warning's two lines under KA Command, and KA Gag's checkbox before its
    /// name, the field lined up with the others.
    #[test]
    fn test_world_editor_keep_alive_rows_drawn() {
        use ratatui::{backend::TestBackend, Terminal};
        let settings = WorldSettings {
            world_type: "mud".to_string(),
            keep_alive: "custom".to_string(),
            keep_alive_cmd: "help thisistheidlemessage".to_string(),
            keep_alive_gag_enabled: true,
            keep_alive_gag: "thisistheidlemessage".to_string(),
            ..Default::default()
        };
        let mut state = PopupState::new(create_world_editor_popup(&settings));
        state.visible = true;
        let mut terminal = Terminal::new(TestBackend::new(100, 50)).unwrap();
        terminal.draw(|f| crate::popup::console_renderer::render_popup(f, &mut state, &crate::Theme::Dark)).unwrap();
        let buf = terminal.backend().buffer();
        let rows: Vec<String> = (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>())
            .collect();
        let find = |needle: &str| rows.iter().position(|r| r.contains(needle)).unwrap_or_else(|| panic!("no {needle:?} in\n{}", rows.join("\n")));
        let cmd = find("KA Command: ");
        assert!(rows[cmd + 1].contains("Keep alive message does not contain ##rand##"), "{}", rows.join("\n"));
        assert!(rows[cmd + 2].contains("and is not /gagged automatically"), "{}", rows.join("\n"));
        let gag = find(" KA Gag: thisistheidlemessage");
        let col = |r: &str, s: &str| r.find(s).map(|b| r[..b].chars().count());
        assert_eq!(col(&rows[gag], "thisistheidlemessage"), col(&rows[cmd], "help"), "the two fields line up:\n{}", rows.join("\n"));
        assert!(rows[gag].contains("] KA Gag") && rows[gag].contains('['), "{}", rows[gag]);
    }

    #[test]
    fn test_world_editor_mud() {
        let settings = WorldSettings {
            name: "TestMUD".to_string(),
            world_type: "mud".to_string(),
            hostname: "mud.example.com".to_string(),
            port: "4000".to_string(),
            ..Default::default()
        };
        let def = create_world_editor_popup(&settings);
        let state = PopupState::new(def);

        assert_eq!(state.definition.id, PopupId("world_editor"));
        assert_eq!(state.get_text(WORLD_FIELD_NAME), Some("TestMUD"));
        assert_eq!(state.get_text(WORLD_FIELD_HOSTNAME), Some("mud.example.com"));

        // MUD fields should be visible
        assert!(state.field(WORLD_FIELD_HOSTNAME).unwrap().visible);
        // Slack fields should be hidden
        assert!(!state.field(WORLD_FIELD_SLACK_TOKEN).unwrap().visible);
        // Job 14 (plan Phase 4): MSP is a telnet-only concept, so it's visible for
        // MUD like WORLD_FIELD_USE_SSL, not universally like WORLD_FIELD_LOG_ENABLED.
        assert!(state.field(WORLD_FIELD_MSP_ENABLED).unwrap().visible);
        // Job 15 (plan Phase 4): same reasoning - MCP is a telnet-only concept.
        assert!(state.field(WORLD_FIELD_MCP_ENABLED).unwrap().visible);
        // Same reasoning again - MCCP2 is a telnet-only concept.
        assert!(state.field(WORLD_FIELD_MCCP2_ENABLED).unwrap().visible);
        // Prompt Wait only applies to MudTimedPrompt, not plain Mud - unlike
        // MSP/MCP/MCCP2 above, this is NOT part of `is_mud()`'s shared visibility.
        assert!(!state.field(WORLD_FIELD_PROMPT_WAIT_MS).unwrap().visible);
    }

    #[test]
    fn test_world_editor_slack() {
        let settings = WorldSettings {
            name: "MySlack".to_string(),
            world_type: "slack".to_string(),
            slack_token: "xoxb-token".to_string(),
            slack_channel: "#general".to_string(),
            ..Default::default()
        };
        let def = create_world_editor_popup(&settings);
        let state = PopupState::new(def);

        // Slack fields should be visible
        assert!(state.field(WORLD_FIELD_SLACK_TOKEN).unwrap().visible);
        assert!(state.field(WORLD_FIELD_SLACK_CHANNEL).unwrap().visible);
        // MUD fields should be hidden
        assert!(!state.field(WORLD_FIELD_HOSTNAME).unwrap().visible);
        assert!(!state.field(WORLD_FIELD_MSP_ENABLED).unwrap().visible);
        assert!(!state.field(WORLD_FIELD_MCP_ENABLED).unwrap().visible);
        assert!(!state.field(WORLD_FIELD_MCCP2_ENABLED).unwrap().visible);
        assert!(!state.field(WORLD_FIELD_PROMPT_WAIT_MS).unwrap().visible);
    }

    /// `WorldType::MudTimedPrompt` must behave exactly like `WorldType::Mud` for field
    /// visibility (`is_mud()`) - MUD fields visible, Slack/Discord fields hidden -
    /// same contract as `test_world_editor_mud` above. The one deliberate exception is
    /// `WORLD_FIELD_PROMPT_WAIT_MS`, which is Timed-only (not folded into `mud_fields`).
    #[test]
    fn test_world_editor_mud_timed_prompt() {
        let settings = WorldSettings {
            name: "TimedMUD".to_string(),
            world_type: "mud_timed_prompt".to_string(),
            hostname: "mud.example.com".to_string(),
            port: "4000".to_string(),
            prompt_wait_ms: 2500,
            ..Default::default()
        };
        let def = create_world_editor_popup(&settings);
        let state = PopupState::new(def);

        assert_eq!(state.get_text(WORLD_FIELD_NAME), Some("TimedMUD"));
        assert_eq!(state.get_text(WORLD_FIELD_HOSTNAME), Some("mud.example.com"));
        assert_eq!(state.get_text(WORLD_FIELD_PROMPT_WAIT_MS), Some("2500"));

        // MUD fields should be visible, same as plain Mud.
        assert!(state.field(WORLD_FIELD_HOSTNAME).unwrap().visible);
        assert!(state.field(WORLD_FIELD_MSP_ENABLED).unwrap().visible);
        assert!(state.field(WORLD_FIELD_MCP_ENABLED).unwrap().visible);
        assert!(state.field(WORLD_FIELD_MCCP2_ENABLED).unwrap().visible);
        // Prompt Wait is the one field visible ONLY for Timed, not plain Mud.
        assert!(state.field(WORLD_FIELD_PROMPT_WAIT_MS).unwrap().visible);
        // Slack fields should be hidden.
        assert!(!state.field(WORLD_FIELD_SLACK_TOKEN).unwrap().visible);
        assert!(!state.field(WORLD_FIELD_DISCORD_TOKEN).unwrap().visible);
    }

    /// `WorldType::parse`/`as_str`/`is_mud` round-trip table for all four variants -
    /// mirrors the identical table test for the other `WorldType` enum in `main.rs`
    /// (`tests::test_world_type_name_from_name_is_mud_table`).
    #[test]
    fn test_world_type_parse_as_str_is_mud_table() {
        let cases: &[(&str, WorldType, bool)] = &[
            ("mud", WorldType::Mud, true),
            ("mud_timed_prompt", WorldType::MudTimedPrompt, true),
            ("slack", WorldType::Slack, false),
            ("discord", WorldType::Discord, false),
        ];
        for &(name, ty, is_mud) in cases {
            assert_eq!(WorldType::parse(name), ty, "parse({name:?})");
            assert_eq!(ty.as_str(), name, "{ty:?}.as_str()");
            assert_eq!(ty.is_mud(), is_mud, "{ty:?}.is_mud()");
        }
        // An unrecognized value falls back to Mud, same contract as the other enum.
        assert_eq!(WorldType::parse("not_a_real_type"), WorldType::Mud);
    }
}
