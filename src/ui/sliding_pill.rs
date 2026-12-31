//! Shared Liquid Glass sliding pill indicator (displacement + width morphing).
//!
//! Backed by NSH `0.11.1`'s native `View::follow` + `View::follow_transition`
//! so `Core` places the indicator synchronously after every layout with zero
//! async `measure().await` lag or scroll-offset drift, animating only the
//! indicator's own frame via `spring_for(mode, "liquid")` when switching items.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use nsh_core::LayoutTransition;
use nsh_core::prelude::*;

use crate::state::store::AppState;
use crate::ui::glass::{selected_pill_bg, selected_pill_shadow};
use crate::ui::tokens::{motion_enabled, spring_for};

#[derive(Clone)]
pub struct SlidingPillTrack {
    container: ElementRef,
    items: Rc<RefCell<HashMap<String, ElementRef>>>,
    active_target: Signal<Option<ElementRef>>,
    visible: Signal<bool>,
    allow_anim: Signal<bool>,
    seq: Rc<Cell<u64>>,
    state: AppState,
    pad_y: f32,
}

impl SlidingPillTrack {
    pub fn new(state: AppState, pad_y: f32) -> Self {
        Self {
            container: element_ref(),
            items: Rc::new(RefCell::new(HashMap::new())),
            active_target: signal(None),
            visible: signal(true),
            allow_anim: signal(true),
            seq: Rc::new(Cell::new(0)),
            state,
            pad_y,
        }
    }

    pub fn container_ref(&self) -> &ElementRef {
        &self.container
    }

    pub fn register(&self, key: impl Into<String>) -> ElementRef {
        // Always create a fresh `ElementRef` owned by the caller's live reactive scope:
        // caching an `ElementRef` across `dynamic` rebuilds leaves `Kept<Target>` disposed
        // (`target() == None`), which breaks `View::follow` for rebuilt siblings.
        let key = key.into();
        let er = element_ref();
        self.items.borrow_mut().insert(key, er);
        er
    }

    pub fn retain_keys(&self, keep: &[String]) {
        self.items.borrow_mut().retain(|k, _| keep.iter().any(|x| x == k));
    }

    pub fn set_visible(&self, vis: bool) {
        if self.visible.get_untracked() != vis {
            self.visible.set(vis);
        }
    }

    /// Moves the indicator pill to `key` via native `View::follow`.
    /// First placement snaps cleanly with zero fly-in; switching keys animates
    /// both position and width with the active Liquid Glass spring.
    /// Signal writes are deferred into `spawn` so callers inside `effect(...)`
    /// never trigger synchronous write warnings.
    pub fn move_to(&self, key: Option<String>, animate: bool) {
        let g = self.seq.get().wrapping_add(1);
        self.seq.set(g);
        let item_ref = key.and_then(|k| self.items.borrow().get(&k).copied());
        let target_sig = self.active_target;
        let visible_sig = self.visible;
        let anim_sig = self.allow_anim;
        let gen_ref = self.seq.clone();
        spawn(async move {
            if gen_ref.get() != g {
                return;
            }
            if anim_sig.get_untracked() != animate {
                anim_sig.set(animate);
            }
            match item_ref {
                Some(er) => {
                    if target_sig.get_untracked() != Some(er) {
                        target_sig.set(Some(er));
                    }
                    if !visible_sig.get_untracked() {
                        visible_sig.set(true);
                    }
                }
                None => {
                    if visible_sig.get_untracked() {
                        visible_sig.set(false);
                    }
                }
            }
        });
    }

    pub fn indicator(&self) -> impl IntoElement {
        let state = self.state;
        let target_sig = self.active_target;
        let visible_sig = self.visible;
        let anim_sig = self.allow_anim;
        let pad_y = self.pad_y;
        // Paint bg + shadow directly on the `follow` view itself: `View::follow` updates
        // only this node's frame after layout (children sized via `inset_0()` stay 0px wide).
        dynamic(move || {
            let app = state.appearance.get();
            let glass = state.glass_on.get();
            let mut v = view()
                .absolute()
                .top(px(pad_y))
                .bottom(px(pad_y))
                .left(px(0.0))
                .w(px(0.0))
                .rounded_full()
                .pointer_events(PointerEvents::None)
                .bg(selected_pill_bg(app, glass))
                .follow(move || target_sig.get())
                .follow_transition(move || {
                    let mode = state.motion_mode.get();
                    if anim_sig.get() && motion_enabled(mode) {
                        Some(LayoutTransition::spring(spring_for(mode, "liquid")))
                    } else {
                        None
                    }
                })
                .opacity(move || {
                    if target_sig.get().is_some() && visible_sig.get() {
                        1.0_f32
                    } else {
                        0.0_f32
                    }
                });
            let sh_layers = selected_pill_shadow(app, glass);
            if !sh_layers.is_empty() {
                v = v.shadow(sh_layers);
            }
            v.into_element()
        })
    }

    /// Re-runs `move_to` whenever `key_fn()` changes (safe: defers signal writes into `spawn`).
    pub fn bind_active(
        &self,
        key_fn: impl Fn() -> Option<String> + 'static,
        animate_fn: impl Fn() -> bool + 'static,
    ) {
        let this = self.clone();
        effect(move || {
            let key = key_fn();
            let anim = animate_fn();
            this.move_to(key, anim);
        });
    }

    pub fn ready_value(&self) -> bool {
        self.active_target.get().is_some() && self.visible.get()
    }
}
