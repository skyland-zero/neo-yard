//! Drag-resize state for sidebar, right agents dock, outline height, and split ratio.
//! Direct 1:1 tracking with zero spring delay during drag (per `AGENTS.md`).

use nsh_core::prelude::*;

pub const DEFAULT_SIDEBAR_W: f32 = 232.0;
pub const DEFAULT_RIGHT_DOCK_W: f32 = 248.0;
pub const DEFAULT_OUTLINE_H: f32 = 152.0;
pub const DEFAULT_SPLIT_RATIO: f32 = 0.54;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ResizeKind {
    Sidebar,
    RightDock,
    Outline,
    SplitH,
    SplitV,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResizeTarget {
    pub kind: ResizeKind,
    pub start_pos: f32,
    pub start_val: f32,
    pub container_size: f32,
}

#[derive(Clone, Copy)]
pub struct ResizeState {
    pub sidebar_width: Signal<f32>,
    pub right_dock_width: Signal<f32>,
    pub outline_height: Signal<f32>,
    pub split_ratio: Signal<f32>,
    pub active: Signal<Option<ResizeTarget>>,
}

impl ResizeState {
    pub fn new() -> Self {
        Self {
            sidebar_width: signal(DEFAULT_SIDEBAR_W),
            right_dock_width: signal(DEFAULT_RIGHT_DOCK_W),
            outline_height: signal(DEFAULT_OUTLINE_H),
            split_ratio: signal(DEFAULT_SPLIT_RATIO),
            active: signal(None),
        }
    }

    pub fn start(&self, target: ResizeTarget) {
        self.active.set(Some(target));
    }

    pub fn end(&self) {
        self.active.set(None);
    }

    pub fn apply_delta(&self, dx: f32, dy: f32) {
        let Some(t) = self.active.get_untracked() else {
            return;
        };
        match t.kind {
            ResizeKind::Sidebar => {
                self.sidebar_width.set((t.start_val + dx).clamp(204.0, 460.0));
            }
            ResizeKind::RightDock => {
                self.right_dock_width.set((t.start_val - dx).clamp(184.0, 420.0));
            }
            ResizeKind::Outline => {
                self.outline_height.set((t.start_val - dy).clamp(60.0, 380.0));
            }
            ResizeKind::SplitH => {
                if t.container_size > 100.0 {
                    let r = t.start_val + dx / t.container_size;
                    self.split_ratio.set(r.clamp(0.22, 0.78));
                }
            }
            ResizeKind::SplitV => {
                if t.container_size > 100.0 {
                    let r = t.start_val + dy / t.container_size;
                    self.split_ratio.set(r.clamp(0.22, 0.78));
                }
            }
        }
    }

    pub fn handle_move(&self, page_x: f32, page_y: f32) {
        let Some(t) = self.active.get_untracked() else {
            return;
        };
        match t.kind {
            ResizeKind::Sidebar | ResizeKind::RightDock | ResizeKind::SplitH => {
                self.apply_delta(page_x - t.start_pos, 0.0);
            }
            ResizeKind::Outline | ResizeKind::SplitV => {
                self.apply_delta(0.0, page_y - t.start_pos);
            }
        }
    }
}
