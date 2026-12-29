//! Mobile-first Liquid Glass & Liquid Glass GIF layout for Android phones.
//! Reuses all Rustify pages, playback controls, themes, equalizer, lyrics and queue
//! inside a touch-friendly single-column shell with floating glass mini-player and bottom tabs.
use super::*;
use rust_glass::context::Order;

const TOP_BAR_H: f32 = 48.;
const NAV_BAR_H: f32 = 62.;
const MINI_BAR_H: f32 = 62.;
const PAD: f32 = 12.;

impl Desk {
    /// Handles Android hardware/gesture Back press cleanly before letting Android minimize.
    pub fn mobile_back(&mut self, ctx: &mut Context) -> bool {
        if self.v.cover_view.is_some() {
            self.close_cover(ctx.time);
            return true;
        }
        if self.v.credits.is_some() {
            if let Some(m) = self.v.credits.as_mut() {
                if m.closing.is_none() {
                    m.closing = Some(ctx.time);
                }
            }
            return true;
        }
        if self.v.artist_modal.is_some() {
            let now = ctx.time;
            self.close_artist_modal(now);
            return true;
        }
        if ctx.close_popups() {
            return true;
        }
        if self.v.expanded {
            self.v.expanded = false;
            ctx.request_repaint();
            return true;
        }
        if self.v.pane != Pane::None {
            self.v.pane = Pane::None;
            ctx.request_repaint();
            return true;
        }
        if !self.v.past.is_empty() {
            self.history_back();
            ctx.request_repaint();
            return true;
        }
        false
    }

    pub fn mobile_layout(&mut self, ctx: &mut Context) {
        let s = ctx.screen;
        let [top_inset, right_inset, bottom_inset, left_inset] = ctx.safe_insets;
        let top = s.top() + top_inset.max(24.);
        let bottom = s.bottom() - bottom_inset.max(14.);
        let left = s.left() + left_inset + PAD;
        let right = s.right() - right_inset - PAD;
        let w = (right - left).max(200.);
        let t = self.look;
        // Keep Library in full-page cover/list mode on mobile.
        self.v.rail = true;
        self.v.library_typing = false;
        self.v.floating = Default::default();

        let has_song = self.audio.now_playing.is_some();
        let expand = shell::player_slide(ctx, self.v.expanded && has_song);

        if expand >= 0.999 && has_song {
            self.mobile_now_playing(ctx, rect(left, top, w, (bottom - top).max(240.)));
            return;
        }

        // 1. Top navigation bar (Back, title or Search field, Queue/Lyrics/Settings)
        let top_rect = rect(left, top, w, TOP_BAR_H);
        self.mobile_top_bar(ctx, top_rect);

        // 2. Bottom floating Liquid Glass navigation bar + optional floating Mini-Player
        let nav_rect = rect(left, bottom - NAV_BAR_H, w, NAV_BAR_H);
        let mini_h = if has_song { MINI_BAR_H + 8. } else { 0. };
        let mini_rect = rect(left, nav_rect.top() - MINI_BAR_H - 8., w, MINI_BAR_H);
        let bottom_reserve = NAV_BAR_H + mini_h + bottom_inset.max(14.) + 16.;

        // 3. Content area or open inspector sheet (Queue / Lyrics / Devices)
        let body = Rect {
            min: vec2(left, top_rect.bottom() + 6.),
            max: vec2(right, s.bottom()),
        };
        if self.v.pane != Pane::None {
            let sheet_rect = Rect {
                min: body.min,
                max: vec2(right, if has_song { mini_rect.top() } else { nav_rect.top() } - 8.),
            };
            let dense = Material { dark_range: (0.05, 0.22), ..ctx.theme.thick };
            Panel::new("mobile-pane", sheet_rect)
                .padding(14.)
                .corner(t.radius.min(22.))
                .material(dense)
                .show(ctx, |ui| {
                    self.inspector(ui);
                });
        } else {
            let insets = (8., bottom_reserve);
            self.content(ctx, body, 1. - expand, insets, insets, (16., 52.), 1., 0.);
        }

        // 4. Floating Mini-Player
        if has_song && expand < 0.999 {
            self.v.floating[0] = mini_rect;
            self.mobile_mini_player(ctx, mini_rect, 1. - expand);
        }

        // 5. Floating Bottom Tab Bar
        self.mobile_bottom_nav(ctx, nav_rect, 1. - expand);

        // 6. Expanded Now Playing overlay while animating
        if expand > 0.001 && has_song {
            let full = rect(left, top, w, (bottom - top).max(240.));
            let y_off = (1. - expand) * s.height() * 0.35;
            let animated = full.translate(vec2(0., y_off));
            self.mobile_now_playing(ctx, animated);
        }

        self.recent_searches(ctx);
        self.more_menu(ctx, w);
        self.key_menu(ctx);
        self.tempo_menu(ctx);
    }

    fn mobile_top_bar(&mut self, ctx: &mut Context, a: Rect) {
        let dense = Material { dark_range: (0.05, 0.2), ..ctx.theme.thick };
        let show_search = matches!(self.route, Route::Search(_)) && self.v.pane == Pane::None;
        let can_back = self.v.pane != Pane::None || !self.v.past.is_empty();

        if show_search {
            let back_w = if can_back { 44. } else { 0. };
            if can_back {
                let b = rect(a.left(), a.top() + 2., 40., 40.);
                Panel::new("m-back", b).corner(Corner::Capsule).padding(0.).material(dense).show(ctx, |ui| {
                    if icon(ui, "mobile-back", b, Icon::ChevronLeft, tr("Back"), false) {
                        self.mobile_back(ui.ctx);
                    }
                });
            }
            let field = rect(a.left() + back_w, a.top() + 2., (a.width() - back_w).max(120.), 42.);
            Panel::new("m-search", field).corner(Corner::Capsule).padding(4.).material(dense).show(ctx, |ui| {
                self.search_box(ui, field.width() - 8., tr("Search"));
            });
            return;
        }

        Panel::new("mobile-top", a).corner(22.).padding(6.).material(dense).show(ctx, |ui| {
            let mut x = a.left() + 6.;
            if can_back {
                let b = rect(x, a.center().y - 18., 36., 36.);
                if icon(ui, "mobile-back", b, Icon::ChevronLeft, tr("Back"), false) {
                    self.mobile_back(ui.ctx);
                }
                x += 40.;
            }
            // Right action icons: Lyrics, Queue, Settings
            let mut rx = a.right() - 6.;
            let settings_on = self.route == Route::Settings && self.v.pane == Pane::None;
            rx -= 36.;
            if icon(ui, "m-settings", rect(rx, a.center().y - 18., 36., 36.), Icon::Gear, tr("Settings"), settings_on) {
                self.v.pane = Pane::None;
                self.visit(Route::Settings);
            }
            rx -= 38.;
            if icon(ui, "m-queue", rect(rx, a.center().y - 18., 36., 36.), Icon::MusicQueue, tr("Queue"), self.v.pane == Pane::Queue) {
                self.flip(Pane::Queue);
            }
            rx -= 38.;
            if icon(ui, "m-lyrics", rect(rx, a.center().y - 18., 36., 36.), Icon::Lyrics, tr("Lyrics"), self.v.pane == Pane::Lyrics) {
                self.flip(Pane::Lyrics);
            }

            let title = self.mobile_title();
            let title_rect = rect(x + 4., a.top() + 8., (rx - x - 10.).max(40.), a.height() - 16.);
            text(ui, title_rect, title, 16.5, Weight::Bold, text_color());
        });
    }

    fn mobile_title(&self) -> &'static str {
        match self.v.pane {
            Pane::Queue => return tr("Queue"),
            Pane::Lyrics => return tr("Lyrics"),
            Pane::Connect => return tr("Devices"),
            Pane::AudioOutput => return tr("Audio output"),
            Pane::Details => return tr("Song details"),
            Pane::Friends => return tr("Friends"),
            Pane::None => {}
        }
        match &self.route {
            Route::Home(_) => tr("Home"),
            Route::Search(_) => tr("Search"),
            Route::Library(_) => tr("Library"),
            Route::Themes | Route::Theme(_) => tr("Themes"),
            Route::Settings => tr("Settings"),
            Route::Profile | Route::User(_) => tr("Profile"),
            Route::Files => tr("Local Files"),
            Route::Recents(_) => tr("Recents"),
            Route::Lyrics(_) => tr("Lyrics"),
            _ => "Rustify",
        }
    }

    fn mobile_mini_player(&mut self, ctx: &mut Context, a: Rect, presence: f32) {
        let Some(song) = self.audio.now_playing.clone() else { return };
        let dense = Material { dark_range: (0.06, 0.22), ..ctx.theme.thick };
        let playing = self.audio.is_playing();
        let busy = self.audio.audio_loading || self.v.pending_play.is_some();
        let liked = self.likes.contains(&song.uri);
        let prog = if self.audio.duration_ms > 0 {
            (self.audio.position_ms as f32 / self.audio.duration_ms as f32).clamp(0., 1.)
        } else {
            0.
        };

        Panel::new("mobile-mini", a)
            .padding(0.)
            .corner(18.)
            .material(dense)
            .presence(presence)
            .show(ctx, |ui| {
                let art = sub(a, 9., 9., 44., 44.);
                self.now_cover(ui, art);

                let play_r = sub(a, a.width() - 46., 11., 38., 38.);
                let like_r = sub(a, a.width() - 86., 13., 34., 34.);
                let tap_r = Rect { min: vec2(a.left() + 6., a.top() + 4.), max: vec2(like_r.left() - 4., a.bottom() - 4.) };
                let (tap, _) = hit(ui, "mobile-expand", tap_r, tr("Expand player"));
                if tap.clicked() {
                    self.v.pane = Pane::None;
                    self.v.expanded = true;
                    ui.ctx.request_repaint();
                }

                let text_w = (like_r.left() - art.right() - 14.).max(40.);
                text(ui, sub(a, 62., 12., text_w, 20.), &song.title, 14.5, Weight::Semibold, text_color());
                text(ui, sub(a, 62., 32., text_w, 18.), &song.artist_names, 12.5, Weight::Regular, muted_color());

                if icon(ui, "m-like", like_r, if liked { Icon::Heart } else { Icon::HeartOutline }, tr("Like"), liked) {
                    self.like(ui.ctx, &song);
                }
                if play(ui, "m-play", play_r, playing, busy) {
                    self.toggle();
                }

                // Thin accent progress line along the bottom of the mini-player
                let bar = rect(a.left() + 16., a.bottom() - 3., (a.width() - 32.).max(0.), 2.5);
                let mut p = ui.painter();
                p.fill(bar, Corner::Capsule, Color::white(0.14));
                if prog > 0.002 {
                    p.fill(rect(bar.left(), bar.top(), bar.width() * prog, bar.height()), Corner::Capsule, accent_color());
                }
            });
    }

    fn mobile_bottom_nav(&mut self, ctx: &mut Context, a: Rect, presence: f32) {
        let dense = Material { dark_range: (0.06, 0.22), ..ctx.theme.thick };
        let tabs = [
            ("m-tab-home", Icon::Home, tr("Home"), matches!(self.route, Route::Home(_)) && self.v.pane == Pane::None),
            ("m-tab-search", Icon::Search, tr("Search"), matches!(self.route, Route::Search(_)) && self.v.pane == Pane::None),
            ("m-tab-lib", Icon::Books, tr("Library"), matches!(self.route, Route::Library(_)) && self.v.pane == Pane::None),
            ("m-tab-themes", Icon::Palette, tr("Themes"), matches!(self.route, Route::Themes | Route::Theme(_)) && self.v.pane == Pane::None),
        ];
        Panel::new("mobile-nav", a)
            .padding(0.)
            .corner(24.)
            .material(dense)
            .presence(presence)
            .show(ctx, |ui| {
                let cell_w = a.width() / tabs.len() as f32;
                for (idx, (key, ic, label, active)) in tabs.into_iter().enumerate() {
                    let cell = rect(a.left() + idx as f32 * cell_w, a.top(), cell_w, a.height());
                    let (r, h) = hit(ui, key, cell, label);
                    let lit = ui.ctx.animate_bool(r.id.with("on"), active, Tuning::SNAP).clamp(0., 1.);
                    let col = muted_color().lerp(accent_color(), lit.max(h * 0.5));
                    if lit > 0.02 {
                        ui.painter().fill(cell.shrink2(vec2(6., 6.)), 18., accent_color().fade(0.16 * lit));
                    }
                    ui.painter().icon(vec2(cell.center().x, cell.top() + 22.), 21., ic, col);
                    center_snug(ui, rect(cell.left() + 2., cell.top() + 38., cell.width() - 4., 16.), label, 11.5, Weight::Semibold, col);
                    if r.clicked() {
                        self.v.pane = Pane::None;
                        match idx {
                            0 => self.visit(Route::home()),
                            1 => self.visit(Route::Search(self.v.query.clone())),
                            2 => self.visit(Route::library()),
                            _ => self.visit(Route::Themes),
                        }
                    }
                }
            });
    }

    fn mobile_now_playing(&mut self, ctx: &mut Context, a: Rect) {
        let Some(song) = self.audio.now_playing.clone() else {
            self.v.expanded = false;
            return;
        };
        let dense = Material { dark_range: (0.06, 0.24), ..ctx.theme.thick };
        let liked = self.likes.contains(&song.uri);
        let layer_id = Id::new("mobile-now-playing");
        let layer = ctx.layer(layer_id, Order::Bar);
        ctx.interact(layer_id.with("block"), ctx.screen, Rect::EVERYTHING, layer, Sense::Hover);

        Panel::new("mobile-stage", a).padding(16.).corner(26.).material(dense).show(ctx, |ui| {
            let inner = a.shrink(16.);
            // Header row: collapse chevron + "Now Playing" + Queue
            let head = rect(inner.left(), inner.top(), inner.width(), 38.);
            if icon(ui, "m-collapse", rect(head.left(), head.top(), 38., 38.), Icon::ChevronDown, tr("Collapse"), false) {
                self.v.expanded = false;
                ui.ctx.request_repaint();
            }
            center_snug(ui, head, tr("Now Playing"), 15., Weight::Bold, text_color());
            if icon(ui, "m-np-like", rect(head.right() - 38., head.top(), 38., 38.), if liked { Icon::Heart } else { Icon::HeartOutline }, tr("Like"), liked) {
                self.like(ui.ctx, &song);
            }

            // Artwork sized cleanly to fit any phone height
            let avail_h = (inner.height() - 250.).clamp(120., inner.width().min(320.));
            let cover_sz = avail_h.min(inner.width() - 16.);
            let cover = Rect::from_center_size(vec2(inner.center().x, head.bottom() + 14. + cover_sz * 0.5), Vec2::splat(cover_sz));
            self.now_cover(ui, cover);

            // Title & artist
            let info_y = cover.bottom() + 18.;
            text(ui, rect(inner.left(), info_y, inner.width(), 26.), &song.title, 20., Weight::Bold, text_color());
            text(ui, rect(inner.left(), info_y + 28., inner.width(), 22.), &song.artist_names, 14.5, Weight::Regular, muted_color());

            // Scrubber
            let prog_y = info_y + 60.;
            self.progress(ui, rect(inner.left(), prog_y, inner.width(), 36.));

            // Transport controls (Shuffle, Prev, Play/Pause, Next, Repeat)
            let ctrl_y = prog_y + 56.;
            self.transport(ui, vec2(inner.center().x, ctrl_y), 1.0);

            // Bottom quick action chips: Lyrics, Queue, Devices, Themes
            let foot_y = (inner.bottom() - 40.).max(ctrl_y + 34.);
            let actions = [
                ("m-np-lyrics", Icon::Lyrics, tr("Lyrics")),
                ("m-np-queue", Icon::MusicQueue, tr("Queue")),
                ("m-np-devices", Icon::Connect, tr("Devices")),
                ("m-np-themes", Icon::Palette, tr("Themes")),
            ];
            let cw = inner.width() / actions.len() as f32;
            for (i, (k, ic, lbl)) in actions.into_iter().enumerate() {
                let r = rect(inner.left() + i as f32 * cw, foot_y, cw, 38.);
                if icon(ui, k, r, ic, lbl, false) {
                    self.v.expanded = false;
                    match i {
                        0 => self.flip(Pane::Lyrics),
                        1 => self.flip(Pane::Queue),
                        2 => self.flip(Pane::Connect),
                        _ => {
                            self.v.pane = Pane::None;
                            self.visit(Route::Themes);
                        }
                    }
                }
            }
        });
    }
}
