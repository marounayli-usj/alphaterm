//! Builds the draw list for a frame: tab bar, panes, sidebar, status bar and overlays.

mod boxdraw;
mod color;
mod overlays;
mod painter;
mod pane;
mod profile_menu;
mod settings;
mod shortcuts;
mod sidebar;
mod status;
mod tabbar;
mod text;

use std::sync::Arc;

use crate::app::{App, Hit, HitRegion};
use crate::config::with_alpha;
use crate::draw::{DrawList, LAYER_CONTENT, LAYER_OVERLAY};
use crate::graphics::ImageData;
use crate::layout::Rect;

pub use color::indexed_color;

pub const BLINK_MS: u64 = 530;

impl App {
    pub fn build_frame(&mut self) -> (DrawList, Vec<Arc<ImageData>>) {
        let mut list = DrawList::new();
        let mut uploads = Vec::new();
        let hovered = if self.mouse.inside { self.hits_at_mouse() } else { None };
        self.hits.clear();

        let theme = self.theme.clone();
        // An opaque surface would show the translucent colors darkened, so draw them solid.
        let transparent = self.renderer.as_ref().is_some_and(|r| r.transparent);
        let op = if transparent { self.config.window.opacity.clamp(0.0, 1.0) } else { 1.0 };
        let f = self.frame.clone();

        list.set_layer(LAYER_CONTENT);
        // Each pane gets its own background, since a tab opened with a profile has its colors.
        list.rect(f.content.x, f.content.y, f.content.w, f.content.h, with_alpha(theme.background, op));
        for (id, rect) in &f.panes {
            if let Some(own) = self.panes.get(id).and_then(|p| p.theme.as_ref()) {
                list.rect(rect.x, rect.y, rect.w, rect.h, with_alpha(own.background, op));
            }
        }
        list.rect(f.tabbar.x, f.tabbar.y, f.tabbar.w, f.tabbar.h, with_alpha(theme.chrome_background, op));
        list.rect(f.status.x, f.status.y, f.status.w, f.status.h, with_alpha(theme.chrome_background, op));
        if let Some(sb) = f.sidebar {
            list.rect(sb.x, sb.y, sb.w, sb.h, with_alpha(theme.chrome_background, op));
        }

        self.draw_tabbar(&mut list, &hovered);
        let focused = self.focused_pane_id();
        for (id, rect) in f.panes.clone() {
            self.draw_pane(&mut list, id, rect, Some(id) == focused, &hovered, &mut uploads);
        }
        self.draw_dividers(&mut list);
        self.draw_sidebar(&mut list, &hovered);
        self.draw_status(&mut list, &hovered);
        self.draw_toast(&mut list);
        self.draw_entry_drag(&mut list);
        self.draw_shortcuts(&mut list, &hovered);
        self.draw_settings(&mut list, &hovered);
        self.draw_profile_menu(&mut list, &hovered);

        // Borderless windows get no frame or shadow from KWin; outline the edge instead.
        let maximized = self.window.as_ref().is_some_and(|w| w.is_maximized());
        if !maximized {
            list.set_layer(LAYER_OVERLAY);
            let c = with_alpha(theme.chrome_highlight, 1.0);
            list.rect(0.0, 0.0, f.width, 1.0, c);
            list.rect(0.0, f.height - 1.0, f.width, 1.0, c);
            list.rect(0.0, 0.0, 1.0, f.height, c);
            list.rect(f.width - 1.0, 0.0, 1.0, f.height, c);
        }
        (list, uploads)
    }

    fn hits_at_mouse(&self) -> Option<Hit> {
        let (x, y) = self.mouse.pos;
        self.hits.iter().rev().find(|h| h.rect.contains(x, y)).map(|h| h.hit.clone())
    }

    /// Register a clickable area. Later regions win where they overlap.
    fn add_hit(&mut self, rect: Rect, hit: Hit) {
        self.hits.push(HitRegion { rect, hit });
    }

    fn add_hits(&mut self, hits: Vec<(Rect, Hit)>) {
        for (rect, hit) in hits {
            self.add_hit(rect, hit);
        }
    }
}
