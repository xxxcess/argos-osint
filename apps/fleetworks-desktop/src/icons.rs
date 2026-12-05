//! Custom crisp 16px SVG glyphs tailored to Fleetworks destination and telemetry semantics.

use rune::Icon;

/// Workstation telemetry chassis.
pub static WORKSTATION: Icon = Icon {
    name: "fw-workstation",
    view: 16.0,
    body: r#"<rect x="2" y="2.5" width="12" height="9" rx="1.6" stroke="currentColor" stroke-width="1.4" fill="none"/><path d="M3.5 7.5h2.2l1.2-2.2 1.8 4 1.3-1.8h2.5" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" fill="none"/><path d="M5.5 13.5h5M8 11.5v2" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>"#,
};

/// Actor maintenance sprout and seed bed.
pub static SEED: Icon = Icon {
    name: "fw-seed",
    view: 16.0,
    body: r#"<path d="M2.8 13.2h10.4M8 13.2V8.1M8 9.4C4.6 9.4 3.3 7.7 3.3 5c3.1 0 4.7 1.6 4.7 4.4ZM8 8.1c0-3.3 1.9-5 5-5 0 3.1-1.9 5-5 5Z" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

/// Data catalog storage strata.
pub static DATA: Icon = Icon {
    name: "fw-data",
    view: 16.0,
    body: r#"<ellipse cx="8" cy="4" rx="5.2" ry="2" stroke="currentColor" stroke-width="1.4" fill="none"/><path d="M2.8 4v4c0 1.1 2.3 2 5.2 2s5.2-.9 5.2-2V4" stroke="currentColor" stroke-width="1.4" fill="none"/><path d="M2.8 8v4c0 1.1 2.3 2 5.2 2s5.2-.9 5.2-2V8" stroke="currentColor" stroke-width="1.4" fill="none"/>"#,
};

/// Brain intelligence node lattice.
pub static BRAIN: Icon = Icon {
    name: "fw-brain",
    view: 16.0,
    body: r#"<circle cx="8" cy="3.2" r="1.6" stroke="currentColor" stroke-width="1.3" fill="none"/><circle cx="3.4" cy="11.2" r="1.6" stroke="currentColor" stroke-width="1.3" fill="none"/><circle cx="12.6" cy="11.2" r="1.6" stroke="currentColor" stroke-width="1.3" fill="none"/><path d="M7.1 4.6 4.3 9.7M8.9 4.6l2.8 5.1M5.1 11.2h5.8" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};

/// Tool Box case and handle.
pub static TOOLS: Icon = Icon {
    name: "fw-tools",
    view: 16.0,
    body: r#"<rect x="2.1" y="5.4" width="11.8" height="8.1" rx="1.5" fill="none" stroke="currentColor" stroke-width="1.35"/><path d="M5.6 5.4V4.1c0-.6.5-1.1 1.1-1.1h2.6c.6 0 1.1.5 1.1 1.1v1.3M2.1 8.8h11.8m-7.1 0v1.3m2.4-1.3v1.3" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" fill="none"/>"#,
};

/// Vault door with a combination dial.
pub static VAULT: Icon = Icon {
    name: "fw-vault",
    view: 16.0,
    body: r#"<rect x="2.3" y="2.3" width="11.4" height="11.4" rx="1.7" fill="none" stroke="currentColor" stroke-width="1.35"/><circle cx="7.4" cy="8" r="2.8" fill="none" stroke="currentColor" stroke-width="1.35"/><path d="M7.4 6.8V8l1.1.6m3.6-3.8h1.6m-1.6 6.4h1.6" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

/// Roles assigned to routing lanes.
pub static ROLES: Icon = Icon {
    name: "fw-roles",
    view: 16.0,
    body: r#"<rect x="2" y="2.8" width="12" height="10.4" rx="1.6" fill="none" stroke="currentColor" stroke-width="1.35"/><circle cx="5.7" cy="6.6" r="1.35" fill="none" stroke="currentColor" stroke-width="1.2"/><path d="M3.8 10.4a2.1 2.1 0 0 1 3.8 0m2-3.6h2.7m-2.7 2.7h1.9" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};

/// Model routing layers.
pub static MODELS: Icon = Icon {
    name: "fw-models",
    view: 16.0,
    body: r#"<path d="M8 2.2 13.8 5.2 8 8.2 2.2 5.2 8 2.2Z" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round" fill="none"/><path d="M2.2 8 8 11l5.8-3M2.2 10.8 8 13.8l5.8-3" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

/// Jobs & Logs clipboard and records.
pub static JOBS: Icon = Icon {
    name: "fw-jobs",
    view: 16.0,
    body: r#"<path d="M10.5 3.3h1c.9 0 1.5.7 1.5 1.5v7.4c0 .9-.6 1.5-1.5 1.5h-7c-.8 0-1.5-.6-1.5-1.5V4.8c0-.8.7-1.5 1.5-1.5h1m.2 4.6h4.6m-4.6 2.7h3.6" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/><rect x="5.5" y="2" width="5" height="2.6" rx="1.1" fill="none" stroke="currentColor" stroke-width="1.35"/>"#,
};

/// Workstation settings sliders.
pub static SETTINGS: Icon = Icon {
    name: "fw-settings",
    view: 16.0,
    body: r#"<path d="M2.5 4h3m3.1 0h4.9m-11 4h6.8m3.1 0h1.1m-11 4h1.2m3.1 0h6.7" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/><circle cx="7" cy="4" r="1.45" fill="none" stroke="currentColor" stroke-width="1.25"/><circle cx="10.9" cy="8" r="1.45" fill="none" stroke="currentColor" stroke-width="1.25"/><circle cx="5.2" cy="12" r="1.45" fill="none" stroke="currentColor" stroke-width="1.25"/>"#,
};

/// Processor / CPU core.
pub static CPU: Icon = Icon {
    name: "fw-cpu",
    view: 16.0,
    body: r#"<rect x="4.5" y="4.5" width="7" height="7" rx="1" stroke="currentColor" stroke-width="1.35" fill="none"/><rect x="6.5" y="6.5" width="3" height="3" fill="currentColor" opacity="0.8"/><path d="M6.5 2v2.5M9.5 2v2.5M6.5 11.5V14M9.5 11.5V14M2 6.5h2.5M2 9.5h2.5M11.5 6.5H14M11.5 9.5H14" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};

/// Memory module / RAM bank.
pub static MEMORY: Icon = Icon {
    name: "fw-memory",
    view: 16.0,
    body: r#"<rect x="2" y="4" width="12" height="6.5" rx="1.2" stroke="currentColor" stroke-width="1.35" fill="none"/><path d="M4.8 6.2v2.1M8 6.2v2.1M11.2 6.2v2.1M4.5 10.5V13M8 10.5V13M11.5 10.5V13" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};

/// Disk storage platter.
pub static DISK: Icon = Icon {
    name: "fw-disk",
    view: 16.0,
    body: r#"<rect x="2.5" y="3" width="11" height="10" rx="1.6" stroke="currentColor" stroke-width="1.35" fill="none"/><path d="M2.5 9.8h11" stroke="currentColor" stroke-width="1.3"/><circle cx="10.8" cy="11.4" r="0.8" fill="currentColor"/>"#,
};

/// Credential key icon.
pub static KEY: Icon = Icon {
    name: "fw-key",
    view: 16.0,
    body: r#"<circle cx="5.2" cy="8" r="2.6" stroke="currentColor" stroke-width="1.35" fill="none"/><path d="M7.8 8H14M11.5 8v2.2M13.5 8v1.6" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

/// Shielded verification / readiness check.
pub static SHIELD_CHECK: Icon = Icon {
    name: "fw-shield-check",
    view: 16.0,
    body: r#"<path d="M8 2 13 4v3.8c0 3.2-2.1 5.4-5 6.2-2.9-.8-5-3-5-6.2V4l5-2Z" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round" fill="none"/><path d="M5.6 8.1 7.2 9.7l3.3-3.3" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

/// Warning or fault triangle.
pub static ALERT: Icon = Icon {
    name: "fw-alert",
    view: 16.0,
    body: r#"<path d="M8 2.4 13.8 13H2.2L8 2.4Z" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round" fill="none"/><path d="M8 6.4v3.2" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/><circle cx="8" cy="11.3" r="0.75" fill="currentColor"/>"#,
};

/// Gateway server node.
pub static SERVER: Icon = Icon {
    name: "fw-server",
    view: 16.0,
    body: r#"<rect x="2.5" y="2.5" width="11" height="4.5" rx="1.2" stroke="currentColor" stroke-width="1.35" fill="none"/><rect x="2.5" y="9" width="11" height="4.5" rx="1.2" stroke="currentColor" stroke-width="1.35" fill="none"/><circle cx="5" cy="4.75" r="0.75" fill="currentColor"/><circle cx="5" cy="11.25" r="0.75" fill="currentColor"/>"#,
};

/// Power control for the supervised Embedded companion.
pub static POWER: Icon = Icon {
    name: "fw-power",
    view: 16.0,
    body: r#"<path d="M8 2v5.5M4.6 3.8a5.5 5.5 0 1 0 6.8 0" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
};

/// Connect controls for workstation backends.
pub static CONNECT: Icon = Icon {
    name: "fw-connect",
    view: 16.0,
    body: r#"<path d="M5.5 2.5v3m5-3v3M4 5.5h8v2A4 4 0 0 1 8 11.5a4 4 0 0 1-4-4v-2ZM8 11.5v2" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

/// Operator-managed Distributed gateway.
pub static CLOUD: Icon = Icon {
    name: "fw-cloud",
    view: 16.0,
    body: r#"<path d="M4.2 12.2h7.4a2.8 2.8 0 0 0 .2-5.6A4.1 4.1 0 0 0 4 7a2.6 2.6 0 0 0 .2 5.2Z" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

/// Refresh / sync arrows.
pub static REFRESH: Icon = Icon {
    name: "fw-refresh",
    view: 16.0,
    body: r#"<path d="M13 7.5A5 5 0 0 0 4.3 4.6L3 6M3 2.8V6h3.2" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/><path d="M3 8.5a5 5 0 0 0 8.7 2.9L13 10m0 3.2V10H9.8" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

/// Trash / delete glyph.
pub static TRASH: Icon = Icon {
    name: "fw-trash",
    view: 16.0,
    body: r#"<path d="M3 4.5h10M6.2 4.5V3h3.6v1.5M4.5 4.5l.6 8.5h5.8l.6-8.5" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

/// Previous-page chevron.
pub static CHEVRON_LEFT: Icon = Icon {
    name: "fw-chevron-left",
    view: 16.0,
    body: r#"<path d="M10 3.5 5.5 8 10 12.5" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

/// Chevron right indicator for drilldown cards.
pub static CHEVRON_RIGHT: Icon = Icon {
    name: "fw-chevron-right",
    view: 16.0,
    body: r#"<path d="M6 3.5 10.5 8 6 12.5" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

/// Plus / add glyph.
pub static PLUS: Icon = Icon {
    name: "fw-plus",
    view: 16.0,
    body: r#"<path d="M8 3v10M3 8h10" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
};

/// Inbox tray.
pub static INBOX: Icon = Icon {
    name: "fw-inbox",
    view: 16.0,
    body: r#"<path d="M4 3.5h8l2 6v3.2c0 .5-.3.8-.8.8H2.8c-.5 0-.8-.3-.8-.8V9.5l2-6Z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round" fill="none"/><path d="M2 9.5h3.3l1 1.5h3.4l1-1.5H14" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round" fill="none"/>"#,
};

/// Assistant dock: a window with a docked right pane.
pub static ASSISTANT: Icon = Icon {
    name: "fw-assistant",
    view: 16.0,
    body: r#"<rect x="2" y="2.5" width="12" height="11" rx="1.8" stroke="currentColor" stroke-width="1.4" fill="none"/><path d="M10 2.5v11" stroke="currentColor" stroke-width="1.4"/><path d="M12 6.2v1.6M11.2 7h1.6" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/>"#,
};

/// Ask Assistant about the current source.
pub static ASSISTANT_EXPLAIN: Icon = Icon {
    name: "fw-assistant-explain",
    view: 16.0,
    body: r#"<path d="M5.2 5.4a2.8 2.8 0 1 1 4.4 2.3C8.4 8.5 8 9 8 10" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" fill="none"/><circle cx="8" cy="12.7" r=".85" fill="currentColor"/>"#,
};

/// Stacked conversations in the Inbox.
pub static CHAT_THREADS: Icon = Icon {
    name: "fw-chat-threads",
    view: 16.0,
    body: r#"<path d="M3.3 2.5h8.1a1.2 1.2 0 0 1 1.2 1.2v5.1a1.2 1.2 0 0 1-1.2 1.2H7.1L4.6 12v-2H3.3a1.2 1.2 0 0 1-1.2-1.2V3.7a1.2 1.2 0 0 1 1.2-1.2ZM6.5 13.4h6.2a1.2 1.2 0 0 0 1.2-1.2V5.9" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

/// Stacked references cited by an Assistant reply.
pub static SOURCES: Icon = Icon {
    name: "fw-sources",
    view: 16.0,
    body: r#"<path d="M11 4.6h1.1c.8 0 1.4.6 1.4 1.4v6.1c0 .8-.6 1.4-1.4 1.4H7.5" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/><rect x="2.5" y="2.5" width="8.5" height="9.2" rx="1.4" fill="none" stroke="currentColor" stroke-width="1.35"/><path d="M5 5.5h3.5M5 8.4h2.4" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round"/>"#,
};

/// A completed Assistant planning pass.
pub static THINKING: Icon = Icon {
    name: "fw-thinking",
    view: 16.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"><path d="M8 4a2.05 2.05 0 0 0-4.1 0v.4a2.35 2.35 0 0 0-1.3 3.85 2.4 2.4 0 0 0 1.65 4.1A1.9 1.9 0 0 0 8 12V4Zm0 0a2.05 2.05 0 0 1 4.1 0v.4a2.35 2.35 0 0 1 1.3 3.85 2.4 2.4 0 0 1-1.65 4.1A1.9 1.9 0 0 1 8 12"/><path d="M3.9 4.4c.65.1 1.12.45 1.38.98m-2.68 2.87c.46-.34.98-.5 1.57-.46M12.1 4.4c-.65.1-1.12.45-1.38.98m2.68 2.87c-.46-.34-.98-.5-1.57-.46"/></g>"#,
};

/// Return to the previous view.
pub static ARROW_LEFT: Icon = Icon {
    name: "fw-arrow-left",
    view: 16.0,
    body: r#"<path d="M12.75 8h-9.5m4.25-4.25L3.25 8l4.25 4.25" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Elapsed response time.
pub static STOPWATCH: Icon = Icon {
    name: "fw-stopwatch",
    view: 16.0,
    body: r#"<circle cx="8" cy="9.5" r="4.5" fill="none" stroke="currentColor" stroke-width="1.4"/><path d="M8 5V2.25M6.5 2.25h3m2.2 4.3 1.3-1.3M8 7.25V9.5" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>"#,
};

/// Attachment indicator for the Assistant composer.
pub static PAPERCLIP: Icon = Icon {
    name: "fw-paperclip",
    view: 16.0,
    body: r#"<path d="m6 8.8 4-4a1.6 1.6 0 0 1 2.3 2.3L7.7 11.7a2.7 2.7 0 0 1-3.8-3.8L9.2 2.6a3.5 3.5 0 0 1 5 5l-5.4 5.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Expanded record disclosure.
pub static CHEVRON_DOWN: Icon = Icon {
    name: "fw-chevron-down",
    view: 16.0,
    body: r#"<path d="m3.5 6 4.5 4.5L12.5 6" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

/// Standard command symbol, distinct from actor search.
pub static COMMAND: Icon = Icon {
    name: "fw-command",
    view: 16.0,
    body: r#"<path d="M5.5 5.5h5v5h-5zM5.5 5.5H3.75A1.75 1.75 0 1 1 5.5 3.75v1.75Zm5 0V3.75a1.75 1.75 0 1 1 1.75 1.75H10.5Zm0 5h1.75a1.75 1.75 0 1 1-1.75 1.75V10.5Zm-5 0v1.75a1.75 1.75 0 1 1-1.75-1.75H5.5Z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round" fill="none"/>"#,
};

/// Installed apps: a two-by-two tile grid.
pub static APPS: Icon = Icon {
    name: "fw-apps",
    view: 16.0,
    body: r#"<rect x="2.3" y="2.3" width="4.6" height="4.6" rx="1.2" fill="none" stroke="currentColor" stroke-width="1.35"/><rect x="9.1" y="2.3" width="4.6" height="4.6" rx="1.2" fill="none" stroke="currentColor" stroke-width="1.35"/><rect x="2.3" y="9.1" width="4.6" height="4.6" rx="1.2" fill="none" stroke="currentColor" stroke-width="1.35"/><path d="M11.4 9.1v4.6M9.1 11.4h4.6" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

/// BBK: a banner on a pole beside a bomb.
pub static BBK: Icon = Icon {
    name: "fw-bbk",
    view: 16.0,
    body: r#"<path d="M3.2 14V2.4m0 .4h6.4l-1.6 2.3 1.6 2.3H3.2" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/><circle cx="11.2" cy="11.4" r="2.6" fill="none" stroke="currentColor" stroke-width="1.35"/><path d="M12.9 9.4l1-1" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};
