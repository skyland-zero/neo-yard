//! In-app file/directory drag from the sidebar tree into visible terminal panes.
//!
//! - Uses the app's existing global mouse-move / mouse-up / Escape dispatch pattern.
//! - Measures mounted terminal drop zones concurrently when crossing the drag threshold,
//!   then performs zero-latency synchronous hit-testing during the drag.
//! - Formats dragged paths as **absolute paths** with shell-safe single-quoting (only
//!   when needed) and a trailing space — ideal for `pi` TUI and other LLM CLI agents.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use nsh_core::prelude::*;

use crate::state::store::AppState;

const DRAG_THRESHOLD_PX: f32 = 5.0;

#[derive(Debug, Clone, PartialEq)]
pub struct FileDragOverlay {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
    pub x: f32,
    pub y: f32,
    pub over_terminal: bool,
}

#[derive(Debug, Clone)]
struct PendingDrag {
    path: String,
    name: String,
    is_dir: bool,
    host_id: String,
    start_x: f32,
    start_y: f32,
    active: bool,
}

#[derive(Clone)]
struct TermDropZone {
    group_id: String,
    session_id: String,
    host_id: String,
    is_posix: bool,
    el_ref: ElementRef,
}

#[derive(Debug, Clone)]
struct MeasuredDropZone {
    group_id: String,
    session_id: String,
    host_id: String,
    is_posix: bool,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
}

#[derive(Clone, Copy)]
struct FileDragSignals {
    overlay: Signal<Option<FileDragOverlay>>,
    target_session: Signal<Option<String>>,
}

thread_local! {
    static DRAG_SIGNALS: RefCell<Option<FileDragSignals>> = const { RefCell::new(None) };
    static PENDING_DRAG: RefCell<Option<PendingDrag>> = const { RefCell::new(None) };
    static DROP_ZONES: RefCell<HashMap<String, TermDropZone>> = RefCell::new(HashMap::new());
    static MEASURED_ZONES: RefCell<Vec<MeasuredDropZone>> = const { RefCell::new(Vec::new()) };
    static MEASURE_GEN: Cell<u64> = const { Cell::new(0) };
    static LAST_POS: Cell<(f32, f32)> = const { Cell::new((0.0, 0.0)) };
    static SUPPRESS_PRESS_PATH: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Initializes global drag signals under `App()`'s root owner (call once at startup).
pub fn init_file_drag() {
    let sigs = FileDragSignals {
        overlay: signal(None),
        target_session: signal(None),
    };
    DRAG_SIGNALS.with(|slot| *slot.borrow_mut() = Some(sigs));
}

pub fn drag_overlay() -> Option<FileDragOverlay> {
    DRAG_SIGNALS.with(|slot| slot.borrow().and_then(|s| s.overlay.get()))
}

pub fn is_drop_target(session_id: &str) -> bool {
    DRAG_SIGNALS.with(|slot| {
        slot.borrow()
            .and_then(|s| s.target_session.get())
            .as_deref()
            == Some(session_id)
    })
}

/// Registers a visible terminal pane as a drop zone; returns a guard key to unregister on cleanup.
pub fn register_terminal_drop_zone(
    key: String,
    group_id: String,
    session_id: String,
    host_id: String,
    is_posix: bool,
    el_ref: ElementRef,
) {
    DROP_ZONES.with(|map| {
        map.borrow_mut().insert(
            key,
            TermDropZone {
                group_id,
                session_id,
                host_id,
                is_posix,
                el_ref,
            },
        );
    });
}

pub fn unregister_terminal_drop_zone(key: &str) {
    DROP_ZONES.with(|map| {
        map.borrow_mut().remove(key);
    });
}

/// Records pointer-down on a sidebar file/directory row. Drag only activates past `5px`.
pub fn begin_file_drag(
    path: String,
    name: String,
    is_dir: bool,
    host_id: String,
    x: f32,
    y: f32,
) {
    LAST_POS.set((x, y));
    SUPPRESS_PRESS_PATH.with(|s| *s.borrow_mut() = None);
    PENDING_DRAG.with(|slot| {
        *slot.borrow_mut() = Some(PendingDrag {
            path,
            name,
            is_dir,
            host_id,
            start_x: x,
            start_y: y,
            active: false,
        });
    });
}

/// Returns `true` (and clears the flag) if the row just finished a drag, suppressing `on_press`.
pub fn consume_drag_press(path: &str) -> bool {
    SUPPRESS_PRESS_PATH.with(|slot| {
        if slot.borrow().as_deref() == Some(path) {
            *slot.borrow_mut() = None;
            true
        } else {
            false
        }
    })
}

/// Cancels any pending or active drag (e.g. on `Escape`). Returns `true` if one was cancelled.
pub fn cancel_file_drag() -> bool {
    let had = PENDING_DRAG.with(|slot| slot.borrow_mut().take().is_some());
    if !had {
        return false;
    }
    MEASURE_GEN.set(MEASURE_GEN.get().wrapping_add(1));
    MEASURED_ZONES.with(|z| z.borrow_mut().clear());
    clear_ui();
    true
}

fn clear_ui() {
    DRAG_SIGNALS.with(|slot| {
        if let Some(s) = *slot.borrow() {
            if s.overlay.get_untracked().is_some() {
                s.overlay.set(None);
            }
            if s.target_session.get_untracked().is_some() {
                s.target_session.set(None);
            }
        }
    });
}

fn measure_zones_now() {
    let zones: Vec<TermDropZone> = DROP_ZONES.with(|map| map.borrow().values().cloned().collect());
    let g = MEASURE_GEN.get().wrapping_add(1);
    MEASURE_GEN.set(g);
    MEASURED_ZONES.with(|m| m.borrow_mut().clear());
    if zones.is_empty() {
        return;
    }
    // Launch all `.measure()` calls concurrently before awaiting so every rect comes from the same frame.
    let futs: Vec<_> = zones.into_iter().map(|z| (z.el_ref.measure(), z)).collect();
    spawn(async move {
        let mut measured = Vec::with_capacity(futs.len());
        for (fut, z) in futs {
            if let Some(m) = fut.await {
                measured.push(MeasuredDropZone {
                    group_id: z.group_id,
                    session_id: z.session_id,
                    host_id: z.host_id,
                    is_posix: z.is_posix,
                    x0: m.page.x.0,
                    y0: m.page.y.0,
                    x1: m.page.x.0 + m.frame.size.width.0,
                    y1: m.page.y.0 + m.frame.size.height.0,
                });
            }
        }
        if MEASURE_GEN.get() != g {
            return;
        }
        MEASURED_ZONES.with(|m| *m.borrow_mut() = measured);
        let (x, y) = LAST_POS.get();
        let hit = hit_test_zone(x, y).map(|z| z.session_id);
        DRAG_SIGNALS.with(|slot| {
            if let Some(s) = *slot.borrow() {
                let over = hit.is_some();
                if s.target_session.get_untracked() != hit {
                    s.target_session.set(hit);
                }
                s.overlay.update(|ov| {
                    if let Some(o) = ov {
                        o.over_terminal = over;
                    }
                });
            }
        });
    });
}

fn hit_test_zone(x: f32, y: f32) -> Option<MeasuredDropZone> {
    MEASURED_ZONES.with(|list| {
        list.borrow()
            .iter()
            .find(|z| x >= z.x0 && x <= z.x1 && y >= z.y0 && y <= z.y1)
            .cloned()
    })
}

pub fn handle_file_drag_move(state: AppState, x: f32, y: f32) {
    LAST_POS.set((x, y));
    let mut activated_now = false;
    let mut active_snap: Option<(String, String, bool)> = None;

    PENDING_DRAG.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let Some(drag) = borrow.as_mut() else {
            return;
        };
        if !drag.active {
            if !exceeded_threshold(drag.start_x, drag.start_y, x, y) {
                return;
            }
            drag.active = true;
            activated_now = true;
            SUPPRESS_PRESS_PATH.with(|sp| *sp.borrow_mut() = Some(drag.path.clone()));
        }
        active_snap = Some((drag.path.clone(), drag.name.clone(), drag.is_dir));
    });

    if activated_now {
        state.file_hover.set(None);
        measure_zones_now();
    }

    let Some((path, name, is_dir)) = active_snap else {
        return;
    };
    let hit = hit_test_zone(x, y).map(|z| z.session_id);
    let over = hit.is_some();
    DRAG_SIGNALS.with(|slot| {
        if let Some(s) = *slot.borrow() {
            if s.target_session.get_untracked() != hit {
                s.target_session.set(hit);
            }
            s.overlay.set(Some(FileDragOverlay {
                path,
                name,
                is_dir,
                x,
                y,
                over_terminal: over,
            }));
        }
    });
}

pub fn handle_file_drag_up(state: AppState) {
    let Some(drag) = PENDING_DRAG.with(|slot| slot.borrow_mut().take()) else {
        return;
    };
    let (x, y) = LAST_POS.get();
    let target = if drag.active {
        hit_test_zone(x, y)
    } else {
        None
    };
    MEASURE_GEN.set(MEASURE_GEN.get().wrapping_add(1));
    MEASURED_ZONES.with(|z| z.borrow_mut().clear());
    clear_ui();

    if let Some(zone) = target {
        let formatted = format_dropped_path(&drag.path, zone.is_posix);
        if crate::native::terminal::paste_to_session(&zone.session_id, &formatted) {
            state.select_group(&zone.group_id);
            if drag.host_id != zone.host_id {
                let host = state.host_display_name_untracked(&drag.host_id);
                state.flash_status(format!("已插入 {host} 路径（跨主机）"));
            }
        }
    }
}

pub fn exceeded_threshold(x0: f32, y0: f32, x1: f32, y1: f32) -> bool {
    let dx = x1 - x0;
    let dy = y1 - y0;
    dx * dx + dy * dy >= DRAG_THRESHOLD_PX * DRAG_THRESHOLD_PX
}

fn is_safe_unquoted_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric()
        || matches!(
            ch,
            '/' | '\\' | '.' | '-' | '_' | ':' | '~' | '+' | ',' | '=' | '@'
        )
}

/// Formats an absolute file or directory path for pasting into a terminal/TUI prompt:
/// - Keeps safe paths unquoted;
/// - Wraps paths containing spaces or shell metacharacters in single quotes (POSIX `'\''`
///   or PowerShell `''`);
/// - Always appends a single trailing space so prompts/additional files can follow immediately.
pub fn format_dropped_path(abs_path: &str, is_posix: bool) -> String {
    let trimmed = abs_path.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() {
        return String::new();
    }
    let needs_quote = !trimmed.chars().all(is_safe_unquoted_char);
    if !needs_quote {
        return format!("{trimmed} ");
    }
    if is_posix {
        let escaped = trimmed.replace('\'', "'\\''");
        format!("'{escaped}' ")
    } else {
        let escaped = trimmed.replace('\'', "''");
        format!("'{escaped}' ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_absolute_paths_with_shell_quoting_and_trailing_space() {
        assert_eq!(
            format_dropped_path(r"D:\repo\neo-yard\src\lib.rs", false),
            r"D:\repo\neo-yard\src\lib.rs "
        );
        assert_eq!(
            format_dropped_path(r"D:\My Projects\it's here\file.rs", false),
            r"'D:\My Projects\it''s here\file.rs' "
        );
        assert_eq!(
            format_dropped_path("/home/dev/app/src/main.rs", true),
            "/home/dev/app/src/main.rs "
        );
        assert_eq!(
            format_dropped_path("/home/dev/my app/a'b.txt", true),
            r"'/home/dev/my app/a'\''b.txt' "
        );
        assert_eq!(
            format_dropped_path(r"D:\tmp\a$b(1).md", false),
            r"'D:\tmp\a$b(1).md' "
        );
        assert_eq!(
            format_dropped_path("/home/dev/中文目录/说明.md", true),
            "'/home/dev/中文目录/说明.md' "
        );
    }

    #[test]
    fn drag_threshold_guards_normal_clicks() {
        assert!(!exceeded_threshold(10.0, 10.0, 12.0, 12.0));
        assert!(!exceeded_threshold(10.0, 10.0, 14.0, 10.0));
        assert!(exceeded_threshold(10.0, 10.0, 15.0, 10.0));
        assert!(exceeded_threshold(10.0, 10.0, 14.0, 14.0));
    }
}
