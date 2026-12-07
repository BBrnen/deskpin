//! Tabler-style 24x24 SVG vector icons (`stroke="currentColor"`, `stroke-width="1.75"`, round caps/joins).
//! Zero emojis, zero Unicode UI arrows.

use rune::Icon;

pub static LOCK: Icon = Icon {
    name: "dp-lock",
    view: 24.0,
    body: r#"<rect x="5" y="11" width="14" height="10" rx="2.5" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/><path d="M8 11V7a4 4 0 0 1 8 0v4" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/><circle cx="12" cy="16" r="1" fill="currentColor"/>"#,
};

pub static LOCK_OPEN: Icon = Icon {
    name: "dp-lock-open",
    view: 24.0,
    body: r#"<rect x="5" y="11" width="14" height="10" rx="2.5" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/><path d="M8 11V7a4 4 0 0 1 7.6-1.7" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/><circle cx="12" cy="16" r="1" fill="currentColor"/>"#,
};

pub static SETTINGS: Icon = Icon {
    name: "dp-settings",
    view: 24.0,
    body: r#"<circle cx="12" cy="12" r="3" fill="none" stroke="currentColor" stroke-width="1.75"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.08a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.08a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static PLUS: Icon = Icon {
    name: "dp-plus",
    view: 24.0,
    body: r#"<path d="M12 5v14M5 12h14" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static MINUS: Icon = Icon {
    name: "dp-minus",
    view: 24.0,
    body: r#"<path d="M5 12h14" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static SEARCH: Icon = Icon {
    name: "dp-search",
    view: 24.0,
    body: r#"<circle cx="10.5" cy="10.5" r="6.5" fill="none" stroke="currentColor" stroke-width="1.75"/><path d="M15.5 15.5L20 20" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round"/>"#,
};

pub static CHEVRON_LEFT: Icon = Icon {
    name: "dp-chevron-left",
    view: 24.0,
    body: r#"<path d="M15 6l-6 6 6 6" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static CHEVRON_RIGHT: Icon = Icon {
    name: "dp-chevron-right",
    view: 24.0,
    body: r#"<path d="M9 6l6 6-6 6" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static PENCIL: Icon = Icon {
    name: "dp-pencil",
    view: 24.0,
    body: r#"<path d="M4 20h4l10.5-10.5a2.12 2.12 0 0 0-3-3L5 17v3z" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/><path d="M13.5 6.5l4 4" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static TRASH: Icon = Icon {
    name: "dp-trash",
    view: 24.0,
    body: r#"<path d="M4 7h16M10 11v6M14 11v6M5 7l1 12a2 2 0 0 0 2 2h8a2 2 0 0 0 2-2l1-12M9 7V4a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v3" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static EYE: Icon = Icon {
    name: "dp-eye",
    view: 24.0,
    body: r#"<path d="M2 12s3.8-6.5 10-6.5S22 12 22 12s-3.8 6.5-10 6.5S2 12 2 12z" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/><circle cx="12" cy="12" r="2.5" fill="none" stroke="currentColor" stroke-width="1.75"/>"#,
};

pub static EYE_OFF: Icon = Icon {
    name: "dp-eye-off",
    view: 24.0,
    body: r#"<path d="M3 3l18 18M10.6 10.6a2.5 2.5 0 0 0 2.8 2.8M6.6 6.8C4.2 8.4 2.5 11 2 12c1.2 2.2 4.6 6.5 10 6.5 2.1 0 4-.6 5.6-1.5M14.2 5.7A10.8 10.8 0 0 1 22 12c-.5 1-1.4 2.4-2.8 3.7" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static FILE_PLUS: Icon = Icon {
    name: "dp-file-plus",
    view: 24.0,
    body: r#"<path d="M14 3v4a1 1 0 0 0 1 1h4" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/><path d="M17 21H7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h7l5 5v11a2 2 0 0 1-2 2z" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/><path d="M12 11v6M9 14h6" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static UPLOAD: Icon = Icon {
    name: "dp-upload",
    view: 24.0,
    body: r#"<path d="M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2M7 9l5-5 5 5M12 4v12" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static APP_WINDOW: Icon = Icon {
    name: "dp-app-window",
    view: 24.0,
    body: r#"<rect x="3" y="4" width="18" height="16" rx="3" fill="none" stroke="currentColor" stroke-width="1.75"/><path d="M3 9h18M7 6.5h.01M10 6.5h.01" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round"/>"#,
};

pub static GRIP: Icon = Icon {
    name: "dp-grip",
    view: 24.0,
    body: r#"<g fill="currentColor"><circle cx="9" cy="7" r="1.4"/><circle cx="15" cy="7" r="1.4"/><circle cx="9" cy="12" r="1.4"/><circle cx="15" cy="12" r="1.4"/><circle cx="9" cy="17" r="1.4"/><circle cx="15" cy="17" r="1.4"/></g>"#,
};

pub static BROOM: Icon = Icon {
    name: "dp-broom",
    view: 24.0,
    body: r#"<path d="M19 3l-7 7M12 10l-5.5 1.5L4 19l7.5-2.5L13 11l-1-1zM7 16l2.5 2.5" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static LAYOUT_GRID: Icon = Icon {
    name: "dp-layout-grid",
    view: 24.0,
    body: r#"<rect x="4" y="4" width="6.5" height="6.5" rx="1.5" fill="none" stroke="currentColor" stroke-width="1.75"/><rect x="13.5" y="4" width="6.5" height="6.5" rx="1.5" fill="none" stroke="currentColor" stroke-width="1.75"/><rect x="4" y="13.5" width="6.5" height="6.5" rx="1.5" fill="none" stroke="currentColor" stroke-width="1.75"/><rect x="13.5" y="13.5" width="6.5" height="6.5" rx="1.5" fill="none" stroke="currentColor" stroke-width="1.75"/>"#,
};

pub static ROTATE_CCW: Icon = Icon {
    name: "dp-rotate-ccw",
    view: 24.0,
    body: r#"<path d="M4.05 11a8 8 0 1 1 .5 4m-.5 5v-5h5" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ALERT: Icon = Icon {
    name: "dp-alert",
    view: 24.0,
    body: r#"<path d="M12 9v4M10.36 3.59L2.26 17.13a1.9 1.9 0 0 0 1.64 2.87h16.2a1.9 1.9 0 0 0 1.64-2.87L13.64 3.59a1.9 1.9 0 0 0-3.28 0z" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/><circle cx="12" cy="16.5" r="0.8" fill="currentColor"/>"#,
};

pub static INFO: Icon = Icon {
    name: "dp-info",
    view: 24.0,
    body: r#"<circle cx="12" cy="12" r="9" fill="none" stroke="currentColor" stroke-width="1.75"/><path d="M12 11v5M12 8h.01" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round"/>"#,
};

pub static RESIZE_CORNER: Icon = Icon {
    name: "dp-resize-corner",
    view: 24.0,
    body: r#"<path d="M19 11l-8 8M19 16l-3 3" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round"/>"#,
};

pub static CLOSE: Icon = Icon {
    name: "dp-close",
    view: 24.0,
    body: r#"<path d="M6 6l12 12M18 6L6 18" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round"/>"#,
};

pub static PIN: Icon = Icon {
    name: "dp-pin",
    view: 24.0,
    body: r#"<path d="M15 4.5l-4 4L7 10l-1.5 1.5 7 7L14 17l1.5-4 4-4M9 15l-4.5 4.5M14.5 4l5.5 5.5" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
