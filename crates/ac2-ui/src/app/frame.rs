//! The frame: `eframe::App` for [`App`] (input, the panes, the dialogs, repaint pacing)
//! and the `--smoke` device-list check run from it.

use super::*;

impl eframe::App for App {
    /// The window's geometry goes into the preferences on the way out (the layout already
    /// did, whenever it changed).
    fn on_exit(&mut self) {
        self.close_all_links();
        self.latency.close();
        if self.window.is_some() && self.window != self.state.prefs.window {
            self.state.prefs.window = self.window;
            self.state.prefs_dirty = true;
        }
        // Also a change still waiting for its write.
        if std::mem::take(&mut self.state.prefs_dirty)
            && let Some(path) = &self.prefs_path
            && let Err(e) = self.state.prefs.save(path)
        {
            eprintln!("ac2-ui: {e}");
        }
    }

    /// Runs before [`Self::ui`] in every pass, and alone in a pass eframe makes for a window
    /// it knows is hidden. After a termination signal the window closes: with no
    /// `CancelClose` (the unsaved-changes question is not asked, nobody is there to answer
    /// it) eframe ends the loop on the next pass and the quit runs in [`Self::on_exit`]. A
    /// window that gets no pass at all (a surface the Wayland compositor does not show) is
    /// left to the quit watchdog ([`crate::quit_signal`]).
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if crate::quit_signal::requested() {
            crate::quit_signal::answered();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        // Leaving on a signal: an empty pass is the least left to paint on a surface that
        // may be gone already.
        if crate::quit_signal::requested() {
            return;
        }
        let ctx = ui.ctx().clone();
        self.pacer.frame_started(Instant::now());
        self.passes += 1;
        self.latency.pass_start(self.passes, frame.info().cpu_usage);
        if self.startup.first_ui.is_none() {
            self.startup.first_ui = Some(self.started.elapsed());
        } else if self.startup.first_frame.is_none() {
            self.startup.first_frame = Some(self.started.elapsed());
            if self.bench_startup {
                let t = self.startup;
                println!(
                    "startup: first ui pass {:.1} ms, first frame presented {:.1} ms (target < 300 ms)",
                    t.first_ui.unwrap_or_default().as_secs_f64() * 1e3,
                    t.first_frame.unwrap_or_default().as_secs_f64() * 1e3
                );
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        if self.startup.first_frame.is_some() {
            self.notify_frame(Instant::now());
        }
        if self.smoke {
            self.smoke_step(&ctx);
        }

        let now = Instant::now();
        let dt = self
            .last_tick
            .map_or(0.0, |t| now.duration_since(t).as_secs_f64())
            .min(0.1);
        self.last_tick = Some(now);
        self.dispatch(Msg::Tick {
            now_s: now.duration_since(self.started).as_secs_f64(),
            dt_s: dt,
        });
        self.pump_link();
        self.watch_daemons(&ctx);
        // Ages keep counting between the link's snapshots.
        let now = Instant::now();
        let daemon_health = self
            .state
            .rig
            .mirror
            .as_ref()
            .and_then(|m| m.health.as_ref());
        let remote_host = daemon_health.is_some_and(|h| h.host != self.health.local_host());
        let audio = daemon_health.and_then(|h| h.audio);
        if self.health_measured {
            self.health.frame(now, remote_host);
        }
        self.health
            .daemon_counts(self.state.rig.slot, audio.as_ref(), now);
        let slots: Vec<u32> = self.state.rigs().map(|r| r.slot).collect();
        for slot in slots {
            if let Some(r) = self.state.rig_in_slot_mut(slot)
                && let Some(d) = &r.data
                && d.drained < now
            {
                r.data = Some(Arc::new(d.aged(now)));
            }
        }
        let (clock, clock_wait) = ClockTexts::at(&self.state, now);
        if clock != self.clock {
            self.clock = clock;
            self.state_edited();
        }
        // The dialog owns the keyboard while open (text entry); there is no link to drive.
        if self.connect.is_none() {
            self.input(&ctx);
            // The keys reach the reducer, which keeps each dialog's focus itself; egui's own
            // keyboard focus would only wander: Tab and the arrows move it from widget to
            // widget across the window (an open dialog's buttons to the sidebar's chips)
            // whatever is open, and highlight what no key acts on. egui reads those keys at
            // the start of the pass, before the reducer takes them; here, before any widget
            // is laid out, the move is cancelled and no widget keeps the focus.
            ctx.memory_mut(|m| {
                m.move_focus(egui::FocusDirection::None);
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            });
        }
        // A button up ends a hold on a pane wherever it came up: the pane's own pointer check
        // runs only while the pane is drawn and no window is over the panes, and a hold left
        // behind would keep its level axis still for good.
        if let Some(p) = self.held_pane
            && !ctx.input(|i| i.pointer.any_down())
        {
            self.held_pane = None;
            self.dispatch(Msg::PanePointer {
                pane: p,
                held: false,
            });
        }
        // The window's close button: with unsaved changes on a daemon the app stops and that
        // keeps nothing (the simulated rig), the question comes first.
        if ctx.input(|i| i.viewport().close_requested()) && !self.state.close_requested() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        if self.state.quit {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if std::mem::take(&mut self.state.want_connect_dialog) {
            match &self.connect_setup {
                Some(c) => {
                    let mut d = c.dialog();
                    d.closable = self.state.rigs().any(|r| r.link.is_some());
                    self.connect = Some(d);
                }
                None => self.dispatch(Msg::Conn(
                    self.state.rig.id,
                    Box::new(crate::conn::ConnEvent::Reply {
                        what: "connect dialog".into(),
                        result: Err("not available in this window".into()),
                    }),
                )),
            }
        }
        self.follow_window(&ctx);
        if self.applied_fullscreen != self.state.fullscreen {
            self.applied_fullscreen = self.state.fullscreen;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.state.fullscreen));
        }

        let t = self.theme();
        if self.applied_theme != Some(self.state.theme) {
            theme::apply(&ctx, &t);
            if self.state.rasterizer == ac2_plot::Rasterizer::Software {
                theme::drop_shadows(&ctx);
            }
            self.applied_theme = Some(self.state.theme);
        }
        // Each pass's menu records itself as it is drawn.
        self.context_menu = None;
        view::draw(self, ui, &t);
        self.latency.pass_end(&ctx, self.plots);
        // After the panes, so the export is the scene this pass drew.
        if let Some(req) = self.state.pane_export.take() {
            let result = self.export_pane(frame.wgpu_render_state(), ctx.pixels_per_point(), &req);
            let (what, result) = match result {
                Ok(done) => (done, Ok(())),
                Err(e) => ("export pane".to_string(), Err(e)),
            };
            self.dispatch(Msg::Conn(
                self.state.rig.id,
                Box::new(crate::conn::ConnEvent::Reply { what, result }),
            ));
        }
        // What a browse lists names the rigs held at a typed address, and says where a
        // rig whose link is down answers now.
        let discovery = self.connect_setup.as_ref().is_some_and(|c| c.discovery);
        let mut seen = self
            .follow
            .poll(discovery && self.connect.is_none() && self.state.wants_adverts());
        let choice = self.connect.as_mut().and_then(|d| {
            let choice = d.show(&ctx, &theme::chrome(&t));
            seen.extend(d.adverts());
            choice
        });
        for m in self.state.adverts_seen(&seen) {
            self.follow_rig(&ctx, m);
        }
        if let Some(choice) = choice {
            self.connect_to(&ctx, choice);
        }
        if self.connect.as_ref().is_some_and(|d| d.closed) {
            self.connect = None;
        }

        if let Some(w) = clock_wait {
            // Not early: the texts must have changed by then.
            let dt = ctx.input(|i| i.predicted_dt);
            ctx.request_repaint_after(crate::pace::repaint_delay(w, dt));
        }
        if self.state.rig.link.is_some() {
            ctx.request_repaint_after(SLOW_REFRESH);
        }
        if let Some(wait) = self.save_prefs(Instant::now()) {
            ctx.request_repaint_after(wait);
        }
        let now = Instant::now();
        for t in self.health.warnings_until().into_iter().flatten() {
            if t > now {
                // The xrun count leaves its warning colour, and *overload* the bar, then.
                ctx.request_repaint_after(t - now);
            }
        }
        // A 3D view's axes hold after a touch, then fade (`animating` while they fade):
        // wake for the fade, no sooner. egui keeps the earliest of the requested repaints.
        if let Some(wait) = self.state.axes3d_wait().filter(|w| *w > 0.0) {
            ctx.request_repaint_after(Duration::from_secs_f64(wait));
        }
        // A scrolling spectrograph is drawn where its axis stands at each frame's start, so
        // frames start evenly then, new data too.
        let scrolling = self.state.spectrographs_scrolling(Instant::now());
        self.pacer.set_steady(scrolling);
        if self.state.animating()
            || self.state.bars_easing(Instant::now())
            || self.state.spectrum_gliding(Instant::now())
            || scrolling
            || self.state.levels_following()
            || self.state.walk_bar_easing(Instant::now())
            || self.state.embers_glowing()
            || self.startup.first_frame.is_none()
        {
            self.pacer.request(&ctx);
        } else if self.state.overlay.stream().is_some()
            || self
                .state
                .overlay
                .settings()
                .is_some_and(|s| s.page == crate::settings::Page::Connection)
        {
            // The device preview is renewed, and the server info asked again, from the frame
            // tick, also when no frame arrives to wake the UI.
            ctx.request_repaint_after(Duration::from_millis(500));
        } else if self.state.operation().is_some() {
            // The progress bar and time left move between the daemon's step reports.
            ctx.request_repaint_after(Duration::from_millis(200));
        } else if let Some(next) = self
            .state
            .toasts
            .list
            .iter()
            .map(|t| t.until_s)
            .min_by(f64::total_cmp)
        {
            let wait = (next - self.state.now_s).max(0.0);
            ctx.request_repaint_after(Duration::from_secs_f64(wait));
        }
        // An idle, healthy app still draws often enough to keep the watchdog fed.
        if let Some(idle) = self.notify.max_idle() {
            ctx.request_repaint_after(idle);
        }
    }
}

/// How long `--smoke` waits for the device list: the link's first connect, the daemon's
/// start and a driver that takes seconds to load all fit with room to spare.
const SMOKE_LIMIT: Duration = Duration::from_secs(60);

impl App {
    /// `--smoke`: prints every device of the daemon's list once it arrives and quits, or
    /// gives up after [`SMOKE_LIMIT`]. The last line says which.
    fn smoke_step(&mut self, ctx: &egui::Context) {
        let done = if let Some(e) = self.daemons.smoke_failure.take() {
            println!("smoke: failed: {e}");
            true
        } else if let Some(backends) = &self.state.rig.devices {
            for b in backends {
                for d in &b.devices {
                    println!(
                        "smoke: device {:?} {:?}: {} in, {} out",
                        b.kind,
                        d.id.0,
                        d.input.as_ref().map_or(0, |i| i.max_channels),
                        d.output.as_ref().map_or(0, |o| o.max_channels)
                    );
                }
            }
            println!("smoke: ok");
            true
        } else if self.started.elapsed() > SMOKE_LIMIT {
            println!(
                "smoke: failed: no device list within {} s",
                SMOKE_LIMIT.as_secs()
            );
            true
        } else {
            // The smoke asks for the list itself: which dialog the app opens at start (and
            // whether that dialog lists devices) depends on the daemon's state, not on it.
            if !self.smoke_asked
                && self.state.connected()
                && let Some(c) = &self.state.rig.link
            {
                self.smoke_asked = true;
                c.send(crate::conn::Request::Devices);
            }
            // Nothing else may ask for a frame while the link connects.
            ctx.request_repaint_after(Duration::from_millis(100));
            false
        };
        if done {
            self.smoke = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}
