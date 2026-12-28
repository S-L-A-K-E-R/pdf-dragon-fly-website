//! Line icons, drawn after the Lucide set (ISC license).

use leptos::prelude::*;

pub fn icon(name: &'static str) -> impl IntoView {
    let d = match name {
        "edit" => r#"<path d="M12 20h9"/><path d="M16.4 3.6a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z"/>"#,
        "cursor" => {
            r#"<path d="M17 22h-1a4 4 0 0 1-4-4V6a4 4 0 0 1 4-4h1"/><path d="M7 22h1a4 4 0 0 0 4-4v-1"/><path d="M7 2h1a4 4 0 0 1 4 4v1"/><path d="M9 12h6"/>"#
        }
        "text" => r#"<path d="M4 7V5h16v2"/><path d="M12 5v14"/><path d="M9 19h6"/>"#,
        "picture" => {
            r#"<rect x="3" y="3" width="18" height="18" rx="3"/><circle cx="9" cy="9" r="2"/><path d="m21 15-4.6-4.6a1.5 1.5 0 0 0-2 0L5 20"/>"#
        }
        "sign" => {
            r#"<path d="M3 17c3-1 5-10 8-10 2.500 0-2 9 0 9s2-4 4-4 .5 3 2 3 1.500-1 4-1"/><path d="M3 21h18"/>"#
        }
        "highlight" => {
            r#"<path d="m9 11-5 5v3h7l2-3"/><path d="m21 11-5.500 5.500a2 2 0 0 1-2.800 0L8.500 12.300a2 2 0 0 1 0-2.800L14 4Z"/>"#
        }
        "draw" => r#"<path d="M3 17c4-12 7-12 7-7s-4 9 0 9 4-9 8-9c2 0 3 1 3 3"/>"#,
        "shape" => {
            r#"<rect x="3" y="3" width="11" height="11" rx="2"/><circle cx="15.500" cy="15.500" r="5.500"/>"#
        }
        "rect" => r#"<rect x="3" y="5" width="18" height="14" rx="1"/>"#,
        "ellipse" => r#"<ellipse cx="12" cy="12" rx="9" ry="7"/>"#,
        "line" => r#"<path d="M5 19 19 5"/>"#,
        "arrow" => r#"<path d="M5 19 19 5"/><path d="M9 5h10v10"/>"#,
        "check" => r#"<path d="M20 6 9 17l-5-5"/>"#,
        "cross" => r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#,
        "undo" => r#"<path d="M9 14 4 9l5-5"/><path d="M4 9h10.500a5.500 5.500 0 0 1 0 11H11"/>"#,
        "redo" => r#"<path d="m15 14 5-5-5-5"/><path d="M20 9H9.500a5.500 5.500 0 0 0 0 11H13"/>"#,
        "search" => r#"<circle cx="11" cy="11" r="7"/><path d="m21 21-4.300-4.300"/>"#,
        "plus" => r#"<path d="M12 5v14"/><path d="M5 12h14"/>"#,
        "minus" => r#"<path d="M5 12h14"/>"#,
        "save" => r#"<path d="M12 3v12"/><path d="m7 10 5 5 5-5"/><path d="M5 21h14"/>"#,
        "share" => {
            r#"<path d="M12 15V3"/><path d="m7 8 5-5 5 5"/><path d="M5 13v6a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2v-6"/>"#
        }
        "trash" => {
            r#"<path d="M3 6h18"/><path d="M19 6v13a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6"/><path d="M8 6V4a1 1 0 0 1 1-1h6a1 1 0 0 1 1 1v2"/>"#
        }
        "turn" => r#"<path d="M21 12a9 9 0 1 1-3-6.700L21 8"/><path d="M21 3v5h-5"/>"#,
        "copy" => {
            r#"<rect x="9" y="9" width="12" height="12" rx="2"/><path d="M5 15a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h8a2 2 0 0 1 2 2"/>"#
        }
        "pages" => {
            r#"<rect x="3" y="3" width="7" height="8" rx="1.500"/><rect x="14" y="3" width="7" height="8" rx="1.500"/><rect x="3" y="14" width="7" height="7" rx="1.500"/><rect x="14" y="14" width="7" height="7" rx="1.500"/>"#
        }
        "side" => r#"<rect x="3" y="4" width="18" height="16" rx="3"/><path d="M9 4v16"/>"#,
        "merge" => {
            r#"<path d="M6 3v5a4 4 0 0 0 4 4h8"/><path d="M6 21v-5a4 4 0 0 1 4-4"/><path d="m15 8 4 4-4 4"/>"#
        }
        "split" => {
            r#"<path d="M12 3v18" stroke-dasharray="3 3"/><path d="M8 8 4 12l4 4"/><path d="m16 8 4 4-4 4"/>"#
        }
        "info" => r#"<circle cx="12" cy="12" r="9"/><path d="M12 11v5"/><path d="M12 8h.01"/>"#,
        "lock" => r#"<rect x="4" y="11" width="16" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/>"#,
        "shrink" => {
            r#"<path d="M4 14h6v6"/><path d="M20 10h-6V4"/><path d="m14 10 7-7"/><path d="m3 21 7-7"/>"#
        }
        "stamp" => {
            r#"<path d="M5 21h14"/><path d="M6 17h12v-2a2 2 0 0 0-2-2h-2.500c0-3 2-4 2-6.500a3.500 3.500 0 0 0-7 0c0 2.500 2 3.500 2 6.500H8a2 2 0 0 0-2 2Z"/>"#
        }
        "sun" => {
            r#"<circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.900 4.900l1.400 1.400M17.700 17.700l1.400 1.400M2 12h2M20 12h2M4.900 19.100l1.400-1.400M17.700 6.300l1.400-1.400"/>"#
        }
        "command" => r#"<path d="M15 6v12a3 3 0 1 0 3-3H6a3 3 0 1 0 3 3V6a3 3 0 1 0-3 3h12a3 3 0 1 0-3-3"/>"#,
        "font" => {
            r#"<path d="m3 19 6-14 6 14"/><path d="M5.200 14h7.600"/><path d="M21 13v6"/><circle cx="18.500" cy="16" r="2.800"/>"#
        }
        "broom" => r#"<path d="m19 4-7 8"/><path d="M8 11c3 0 6 3 6 6-2 3-6 4-11 4 2-2 2-3 2-5s1-5 3-5Z"/>"#,
        "move" => {
            r#"<path d="M12 3v18M3 12h18"/><path d="m9 6 3-3 3 3M9 18l3 3 3-3M6 9l-3 3 3 3M18 9l3 3-3 3"/>"#
        }
        "down" => r#"<path d="m6 9 6 6 6-6"/>"#,
        "up" => r#"<path d="m6 15 6-6 6 6"/>"#,
        "file" => {
            r#"<path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8Z"/><path d="M14 3v5h5"/>"#
        }
        "folder" => {
            r#"<path d="M4 20h16a1.500 1.500 0 0 0 1.500-1.500V8.500A1.500 1.500 0 0 0 20 7h-8L10 4H4a1.500 1.500 0 0 0-1.500 1.500v13A1.500 1.500 0 0 0 4 20Z"/>"#
        }
        _ => "",
    };
    view! {
        <svg class="icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8"
            stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" inner_html=d></svg>
    }
}

/// The dragonfly.
pub fn logo() -> impl IntoView {
    view! {
        <svg class="logo" viewBox="0 0 64 64" aria-hidden="true">
            <defs>
                <linearGradient id="wing" x1="0" y1="0" x2="1" y2="1">
                    <stop offset="0" stop-color="#19c6b0"/>
                    <stop offset=".55" stop-color="#2f8fe8"/>
                    <stop offset="1" stop-color="#7a5cf5"/>
                </linearGradient>
            </defs>
            <g fill="url(#wing)">
                <path opacity=".92" d="M30 25C22 12 9 7 3 11c-3 6 10 15 27 17Z"/>
                <path opacity=".92" d="M34 25C42 12 55 7 61 11c3 6-10 15-27 17Z"/>
                <path opacity=".7" d="M30 30C19 30 8 36 7 42c3 5 16 1 23-8Z"/>
                <path opacity=".7" d="M34 30c11 0 22 6 23 12-3 5-16 1-23-8Z"/>
            </g>
            <path class="body" d="M32 15a4.500 4.500 0 0 1 3.600 7.200c.9 1.500 1.200 4.300.9 7.300L33.600 58a1.600 1.600 0 0 1-3.200 0l-2.900-28.500c-.3-3 0-5.800.9-7.300A4.500 4.500 0 0 1 32 15Z"/>
        </svg>
    }
}
