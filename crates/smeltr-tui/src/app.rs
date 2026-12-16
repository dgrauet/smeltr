//! TUI event loop. Consumes Events from an mpsc::Receiver, updates UiState,
//! handles keyboard, redraws periodically.

use crate::flow::{FlowSet, FollowMode};
use crate::flow_view::Palette;
use crate::render::{render_with_hits, FlowOverlay, Panel, RenderCtx, RenderOverlay};
use crate::state::UiState;
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event as CtEvent, KeyCode, KeyEventKind,
    KeyModifiers, MouseButton, MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::{Backend, CrosstermBackend};
use ratatui::Terminal;
use smeltr_core::event::Event as SmeltrEvent;
use smeltr_core::session::MachineInfo;
use std::io::stdout;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

pub struct App {
    pub state: UiState,
    pub focus: Panel,
    pub paused: bool,
    pub mode_label: &'static str,
    pub quit_requested: bool,
    pub show_hot_kernels: bool,
    pub show_models: bool,
    pub status: Option<String>,
    pub filter: Option<String>,
    pub filtering: Option<String>,
    pub scrub: Option<crate::scrub::ScrubState>,
    /// The flow view's models, fed with every event `state` is fed with.
    pub flow: FlowSet,
    /// Whether the flow view replaces the classic panels (`f`).
    pub show_flow: bool,
    /// Whether the flow view was shown before a key left it for the models
    /// view or the filter prompt: where leaving those returns to.
    came_from_flow: bool,
    /// How the user is looking at the flow view (zoom).
    pub flow_view: crate::flow_view::FlowView,
    /// What the last frame drew where, when it drew the flow view.
    pub(crate) flow_hits: Option<crate::flow_view::Hits>,
    /// The tile or scope the step card describes instead of the step.
    pub flow_selected: Option<crate::flow_view::Target>,
    /// Whether the TUI takes mouse events. While it does, the terminal's
    /// own text selection needs a modifier; `m` gives it back.
    pub mouse_captured: bool,
    /// What the terminal was last told: the event loop brings it in line
    /// with `wants_mouse`.
    capture_active: bool,
    /// Time the animation has run, in microseconds.
    animation_us: u64,
    /// Replay: a model of the whole session, so the lanes show what lies
    /// ahead of the scrub position.
    pub flow_whole: Option<FlowSet>,
    /// Live, paused: what the flow view showed when the pause began.
    flow_frozen: Option<FlowSet>,
    follow_mode: FollowMode,
    palette: Palette,
    conn: Option<tokio::sync::watch::Receiver<smeltr_daemon::client::ConnState>>,
}

impl App {
    pub fn new(mode_label: &'static str) -> Self {
        let follow_mode = if mode_label == "replay" {
            FollowMode::Replay
        } else {
            FollowMode::Live
        };
        Self {
            state: UiState::default(),
            focus: Panel::Timeline,
            paused: false,
            mode_label,
            quit_requested: false,
            show_hot_kernels: false,
            show_models: false,
            status: None,
            filter: None,
            filtering: None,
            scrub: None,
            flow: FlowSet::new(follow_mode, None),
            show_flow: true,
            came_from_flow: false,
            flow_view: crate::flow_view::FlowView::default(),
            flow_hits: None,
            flow_selected: None,
            mouse_captured: true,
            capture_active: false,
            animation_us: 0,
            flow_whole: None,
            flow_frozen: None,
            follow_mode,
            palette: Palette::detect(),
            conn: None,
        }
    }

    /// The machine the events come from: this one in live mode, the one
    /// recorded in the session's metadata in replay. Call it before any
    /// event is fed; the flow models start over.
    pub fn set_machine(&mut self, machine: Option<MachineInfo>) {
        self.flow = FlowSet::new(self.follow_mode, machine);
    }

    /// Feeds one event to both models.
    fn ingest(&mut self, ev: &SmeltrEvent) {
        self.state.ingest(ev);
        self.flow.ingest(ev);
    }

    /// An event from the bus. While paused the classic panels drop it, as
    /// they always have. The flow model cannot: it pairs events (alloc and
    /// free, scheduled and completed), and a dropped half would leave it
    /// wrong for the rest of the run. It keeps up, and the view is frozen
    /// on a copy instead.
    fn ingest_live(&mut self, ev: &SmeltrEvent) {
        if !self.paused {
            self.state.ingest(ev);
        }
        self.flow.ingest(ev);
    }

    /// The flow models to draw: frozen while a live TUI is paused.
    pub fn flow_shown(&self) -> &FlowSet {
        self.flow_frozen.as_ref().unwrap_or(&self.flow)
    }

    /// Rebuilds both models from `events`, keeping the machine facts.
    fn rebuild(&mut self, events: &[SmeltrEvent]) {
        self.state = UiState::rebuild(events);
        self.flow = FlowSet::rebuild(self.follow_mode, self.flow.machine().cloned(), events);
    }

    /// Live mode: watch the bus-client connection state; a persistent
    /// banner is rendered while reconnecting (#114 — the TUI used to
    /// freeze silently when the daemon died).
    pub fn set_conn_watch(
        &mut self,
        rx: tokio::sync::watch::Receiver<smeltr_daemon::client::ConnState>,
    ) {
        self.conn = Some(rx);
    }

    /// Installs the replay timeline. If it starts fully played (--speed 0),
    /// fold everything so the UI opens populated instead of blank.
    pub fn set_scrub(&mut self, scrub: crate::scrub::ScrubState) {
        if scrub.at_end() {
            self.rebuild(scrub.events());
        }
        self.flow_whole = Some(FlowSet::rebuild(
            self.follow_mode,
            self.flow.machine().cloned(),
            scrub.events(),
        ));
        self.scrub = Some(scrub);
    }

    /// Persistent connection banner; None when connected or in replay mode.
    fn conn_banner(&self) -> Option<String> {
        match self.conn.as_ref().map(|c| c.borrow().clone())? {
            smeltr_daemon::client::ConnState::Connected => None,
            smeltr_daemon::client::ConnState::Reconnecting { attempt } => Some(format!(
                "daemon disconnected — reconnecting (attempt {attempt})…"
            )),
        }
    }

    /// Gauge state for the replay title; None in live mode.
    fn replay_gauge(&self) -> Option<crate::render::ReplayGauge> {
        self.scrub.as_ref().map(|s| crate::render::ReplayGauge {
            playing: !self.paused,
            at_end: s.at_end(),
            position_ns: s.position_ns(),
            duration_ns: s.duration_ns(),
        })
    }

    fn apply_seek(
        &mut self,
        f: impl FnOnce(&mut crate::scrub::ScrubState) -> crate::scrub::SeekOutcome,
    ) {
        // The scrub state is taken out while both models are fed from it.
        let Some(mut scrub) = self.scrub.take() else {
            return;
        };
        match f(&mut scrub) {
            crate::scrub::SeekOutcome::Forward(r) => {
                for ev in &scrub.events()[r] {
                    self.ingest(ev);
                }
            }
            crate::scrub::SeekOutcome::Rewind(r) => self.rebuild(&scrub.events()[r]),
        }
        self.scrub = Some(scrub);
    }

    /// Runs the TUI until the user quits. Consumes events from `rx`.
    pub async fn run(mut self, mut rx: mpsc::Receiver<SmeltrEvent>) -> std::io::Result<()> {
        enable_raw_mode()?;
        let mut out = stdout();
        execute!(out, EnterAlternateScreen)?;
        let backend = CrosstermBackend::new(out);
        let mut term = Terminal::new(backend)?;
        let result = self.event_loop(&mut term, &mut rx).await;
        disable_raw_mode()?;
        // Whatever the loop returned: a terminal left capturing the mouse
        // stays unusable after the TUI is gone.
        execute!(
            term.backend_mut(),
            DisableMouseCapture,
            LeaveAlternateScreen
        )?;
        let _ = term.show_cursor();
        result
    }

    async fn event_loop(
        &mut self,
        term: &mut Terminal<CrosstermBackend<std::io::Stdout>>,
        rx: &mut mpsc::Receiver<SmeltrEvent>,
    ) -> std::io::Result<()> {
        let frame_period = Duration::from_millis(33);
        let mut last_draw = Instant::now() - frame_period;
        let mut last_tick = Instant::now();
        let mut last_animation = Instant::now();
        loop {
            self.advance_animation(last_animation.elapsed());
            last_animation = Instant::now();
            if self.quit_requested {
                return Ok(());
            }
            if event::poll(Duration::from_millis(10))? {
                match event::read()? {
                    CtEvent::Key(key) if key.kind == KeyEventKind::Press => {
                        self.handle_key(key.code, key.modifiers);
                    }
                    CtEvent::Mouse(mouse) => {
                        self.handle_mouse(mouse.kind, mouse.column, mouse.row);
                    }
                    _ => {}
                }
            }
            if self.wants_mouse() != self.capture_active {
                self.capture_active = self.wants_mouse();
                if self.capture_active {
                    execute!(term.backend_mut(), EnableMouseCapture)?;
                } else {
                    execute!(term.backend_mut(), DisableMouseCapture)?;
                }
            }
            if self.scrub.is_some() {
                let dt = last_tick.elapsed();
                last_tick = Instant::now();
                if !self.paused {
                    self.apply_seek(|s| crate::scrub::SeekOutcome::Forward(s.advance(dt)));
                }
            } else {
                loop {
                    match rx.try_recv() {
                        Ok(ev) => self.ingest_live(&ev),
                        Err(mpsc::error::TryRecvError::Empty) => break,
                        Err(mpsc::error::TryRecvError::Disconnected) => break,
                    }
                }
            }
            if last_draw.elapsed() >= frame_period {
                self.draw_frame(term)?;
                last_draw = Instant::now();
            }
        }
    }

    /// Draws one frame and remembers what the flow view put where.
    fn draw_frame<B: Backend>(&mut self, term: &mut Terminal<B>) -> std::io::Result<()> {
        let mut hits = None;
        {
            {
                let ctx = RenderCtx {
                    focus: self.focus,
                    paused: self.paused,
                    mode_label: self.mode_label,
                    show_hot_kernels: self.show_hot_kernels,
                    show_models: self.show_models,
                };
                let conn_banner = self.conn_banner();
                let overlay = RenderOverlay {
                    status: self.status.as_deref(),
                    filter: self.filter.as_deref(),
                    filtering: self.filtering.as_deref(),
                    replay: self.replay_gauge(),
                    conn_banner: conn_banner.as_deref(),
                    flow: self.show_flow.then_some(FlowOverlay {
                        set: self.flow_shown(),
                        whole: self.flow_whole.as_ref(),
                        palette: &self.palette,
                        view: self.flow_view,
                        selected: self.flow_selected.as_ref(),
                    }),
                };
                term.draw(|f| hits = render_with_hits(f, &self.state, ctx, overlay))
                    .map_err(|e| std::io::Error::other(e.to_string()))?;
            }
        }
        self.flow_hits = hits;
        Ok(())
    }

    /// Selects the next (or previous) thing the flow view drew.
    fn select_next(&mut self, forward: bool) {
        let next = self
            .flow_hits
            .as_ref()
            .and_then(|hits| hits.next(self.flow_selected.as_ref(), forward))
            .cloned();
        if next.is_some() {
            self.flow_selected = next;
        }
    }

    /// Moves the lanes' zoom by `steps` levels (positive is closer), within
    /// what the mode offers.
    fn zoom_by(&mut self, steps: i8) {
        let (min, max) = if self.scrub.is_some() {
            crate::flow_view::REPLAY_ZOOM
        } else {
            crate::flow_view::LIVE_ZOOM
        };
        self.flow_view.zoom = self.flow_view.zoom.saturating_add(steps).clamp(min, max);
    }

    /// Whether the last frame drew the flow view. Asked for is not enough:
    /// on a terminal too small for it the panels are drawn, and the keys
    /// and the mouse are theirs.
    fn flow_drawn(&self) -> bool {
        self.show_flow && self.flow_hits.is_some()
    }

    /// Moves the flow view's animation on by `dt`: one step every 125 ms.
    /// Not while paused, nor once a replay has reached its end — what is
    /// drawn is frozen then, movement included.
    pub fn advance_animation(&mut self, dt: Duration) {
        // Nor while the daemon is gone: no event comes, so nothing is
        // measured, and the model's clock does not move to say so.
        let frozen = self.paused
            || self.conn_banner().is_some()
            || self.scrub.as_ref().is_some_and(|s| s.at_end());
        if frozen {
            return;
        }
        let dt = u64::try_from(dt.as_micros()).unwrap_or(u64::MAX);
        self.animation_us = self.animation_us.saturating_add(dt);
        self.flow_view.phase = (self.animation_us / 125_000) as u32;
    }

    /// Whether the terminal should send mouse events: only the flow view
    /// has anything to click, and `m` turns it off there too.
    pub fn wants_mouse(&self) -> bool {
        self.flow_drawn() && self.mouse_captured
    }

    /// A click selects what the last frame drew under it (or lets go of the
    /// selection); the wheel zooms over the lanes. Only in the flow view.
    pub fn handle_mouse(&mut self, kind: MouseEventKind, column: u16, row: u16) {
        if !self.wants_mouse() {
            return;
        }
        let Some(hits) = self.flow_hits.as_ref() else {
            return;
        };
        let over_lanes = hits.lanes.is_some_and(|r| {
            column >= r.x && column - r.x < r.width && row >= r.y && row - r.y < r.height
        });
        match kind {
            MouseEventKind::Down(MouseButton::Left) => {
                self.flow_selected = hits.at(column, row).cloned();
            }
            MouseEventKind::ScrollUp if over_lanes => self.zoom_by(1),
            MouseEventKind::ScrollDown if over_lanes => self.zoom_by(-1),
            _ => {}
        }
    }

    pub fn handle_key(&mut self, code: KeyCode, mods: KeyModifiers) {
        self.status = None; // any key dismisses the previous status
        if self.filtering.is_some() {
            match code {
                KeyCode::Char(c) => {
                    if let Some(b) = self.filtering.as_mut() {
                        b.push(c);
                    }
                }
                KeyCode::Backspace => {
                    if let Some(b) = self.filtering.as_mut() {
                        b.pop();
                    }
                }
                KeyCode::Enter => {
                    let q = self.filtering.take().unwrap_or_default();
                    self.filter = if q.is_empty() { None } else { Some(q) };
                }
                KeyCode::Esc => {
                    self.filtering = None;
                    self.show_flow = self.came_from_flow;
                }
                _ => {}
            }
            return;
        }
        match code {
            KeyCode::Left | KeyCode::Right if self.scrub.is_some() => {
                let step: i64 = if mods.contains(KeyModifiers::SHIFT) {
                    30
                } else {
                    5
                };
                let delta = if code == KeyCode::Left { -step } else { step };
                self.apply_seek(|s| s.seek_by_secs(delta));
            }
            KeyCode::Home if self.scrub.is_some() => {
                self.apply_seek(|s| s.seek_to_ns(0));
            }
            KeyCode::End if self.scrub.is_some() => {
                self.apply_seek(|s| s.seek_to_ns(u64::MAX));
            }
            // Esc lets go of a selection first; with none it quits.
            KeyCode::Esc if self.flow_drawn() && self.flow_selected.is_some() => {
                self.flow_selected = None;
            }
            KeyCode::Tab if self.flow_drawn() => self.select_next(true),
            KeyCode::BackTab if self.flow_drawn() => self.select_next(false),
            KeyCode::Char('q') | KeyCode::Esc => self.quit_requested = true,
            // The filter prompt lives in the notices panel: leave the flow
            // view so that what is typed can be seen.
            KeyCode::Char('/') => {
                self.filtering = Some(String::new());
                self.came_from_flow = self.show_flow;
                self.show_flow = false;
            }
            KeyCode::Tab => self.focus = self.focus.next(),
            KeyCode::Char(' ') => {
                self.paused = !self.paused;
                let live = self.scrub.is_none();
                self.flow_frozen = (self.paused && live).then(|| self.flow.clone());
            }
            // Clears the classic panels' counters, from the panels only: a
            // model of paired events cannot restart mid-run, so in the flow
            // view the key would wipe figures the user is not looking at.
            KeyCode::Char('r') if !self.flow_drawn() => self.state = UiState::default(),
            // The flow view and the models view both take the whole area
            // under the header: asking for one leaves the other.
            KeyCode::Char('f') => {
                self.show_flow = !self.show_flow;
                self.show_models &= !self.show_flow;
            }
            KeyCode::Char('+') | KeyCode::Char('=') if self.show_flow => self.zoom_by(1),
            KeyCode::Char('-') if self.show_flow => self.zoom_by(-1),
            KeyCode::Char('0') if self.show_flow => self.flow_view.zoom = 0,
            KeyCode::Char('m') => {
                self.mouse_captured = !self.mouse_captured;
                self.status = Some(
                    if self.mouse_captured && !self.flow_drawn() {
                        "mouse on — in the flow view (f)"
                    } else if self.mouse_captured {
                        "mouse on"
                    } else {
                        "mouse off — the terminal selects text again (m: back on)"
                    }
                    .to_string(),
                );
            }
            KeyCode::Char('n') if self.show_flow => {
                // A selection names something of the recording left behind.
                self.flow_selected = None;
                self.flow.cycle();
                if let Some(frozen) = self.flow_frozen.as_mut() {
                    frozen.cycle();
                }
            }
            KeyCode::Char('s') => {
                self.status = Some(match crate::snapshot::write_snapshot(&self.state) {
                    Ok(p) => format!("snapshot \u{2192} {}", p.display()),
                    Err(e) => format!("snapshot failed: {e}"),
                });
            }
            KeyCode::Char('k') | KeyCode::Char('K') => {
                self.show_hot_kernels = !self.show_hot_kernels;
            }
            KeyCode::Char('M') => {
                self.show_models = !self.show_models;
                if self.show_models {
                    self.came_from_flow = self.show_flow;
                    self.show_flow = false;
                } else {
                    self.show_flow = self.came_from_flow;
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smeltr_core::event::{Payload, Source};
    use uuid::Uuid;

    fn mk_mark_event(ts_mono_ns: u64, label: &str) -> SmeltrEvent {
        SmeltrEvent {
            ts_mono_ns,
            ts_wall_ns: ts_mono_ns,
            session_id: Uuid::nil(),
            source: Source::Mark,
            pid: None,
            seq: 1,
            payload: Payload::Mark {
                label: label.into(),
                fields: Default::default(),
            },
        }
    }

    fn replay_app() -> App {
        let mut app = App::new("replay");
        let evs: Vec<SmeltrEvent> = (0..10u64)
            .map(|i| mk_mark_event(i * 1_000_000_000, &format!("m{i}")))
            .collect();
        app.scrub = Some(crate::scrub::ScrubState::new(evs, 1.0));
        app
    }

    use crate::flowkit;

    /// A buffer allocated at 1 s and freed at 6 s, inside a 10 s session.
    fn buffer_events() -> Vec<SmeltrEvent> {
        use flowkit::*;
        vec![
            mark(0, "start"),
            alloc(SEC, 1, 64 * MIB),
            free(6 * SEC, 1),
            mark(10 * SEC, "end"),
        ]
    }

    fn replay_app_with(events: Vec<SmeltrEvent>) -> App {
        let mut app = App::new("replay");
        app.set_scrub(crate::scrub::ScrubState::new(events, 1.0));
        app
    }

    fn followed_buffers(app: &App) -> Option<u64> {
        app.flow.followed().map(|m| m.memory().buffers_bytes)
    }

    #[test]
    fn f_toggles_the_flow_view_and_n_cycles_only_inside_it() {
        let mut app = App::new("live");
        assert!(app.show_flow, "the TUI opens on the flow view");
        app.handle_key(KeyCode::Char('n'), KeyModifiers::NONE); // no recording: no panic
        app.handle_key(KeyCode::Char('f'), KeyModifiers::NONE);
        assert!(!app.show_flow, "f shows the classic panels");
        app.handle_key(KeyCode::Char('f'), KeyModifiers::NONE);
        assert!(app.show_flow);
        assert!(App::new("replay").show_flow);
    }

    #[test]
    fn n_follows_the_next_recording_only_while_the_flow_view_is_shown() {
        use flowkit::*;
        let (a, b) = (Uuid::from_u128(2), Uuid::from_u128(3));
        let mut app = App::new("live");
        app.ingest(&started(1, a, Some(1)));
        app.ingest(&started(2, b, Some(2)));
        assert_eq!(app.flow.followed_id(), Some(b));
        app.handle_key(KeyCode::Char('n'), KeyModifiers::NONE);
        assert_eq!(app.flow.followed_id(), Some(a));
        app.handle_key(KeyCode::Char('f'), KeyModifiers::NONE); // to the panels
        app.handle_key(KeyCode::Char('n'), KeyModifiers::NONE);
        assert_eq!(
            app.flow.followed_id(),
            Some(a),
            "n is inert outside the flow view"
        );
    }

    #[test]
    fn the_flow_view_and_the_models_view_replace_each_other() {
        // Both take the whole area under the header: the last one asked
        // for is the one shown, and leaving it returns to the panels.
        let mut app = App::new("live");
        assert!((app.show_models, app.show_flow) == (false, true));
        app.handle_key(KeyCode::Char('M'), KeyModifiers::NONE);
        assert!((app.show_models, app.show_flow) == (true, false));
        app.handle_key(KeyCode::Char('f'), KeyModifiers::NONE);
        assert!((app.show_models, app.show_flow) == (false, true));
        app.handle_key(KeyCode::Char('f'), KeyModifiers::NONE);
        assert!((app.show_models, app.show_flow) == (false, false));
    }

    #[test]
    fn leaving_the_models_view_returns_to_the_view_it_came_from() {
        let key = |app: &mut App, c| app.handle_key(KeyCode::Char(c), KeyModifiers::NONE);
        let mut app = App::new("live");
        key(&mut app, 'M');
        key(&mut app, 'M');
        assert!((app.show_models, app.show_flow) == (false, true));
        key(&mut app, 'f'); // now on the panels
        key(&mut app, 'M');
        key(&mut app, 'M');
        assert!((app.show_models, app.show_flow) == (false, false));
    }

    #[test]
    fn a_cancelled_filter_returns_to_the_flow_view_and_an_applied_one_stays() {
        // The filter acts on the notices panel: applying it stays there to
        // show its effect, giving up goes back to where the user was.
        let mut app = App::new("live");
        app.handle_key(KeyCode::Char('/'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.show_flow && !app.quit_requested);
        app.handle_key(KeyCode::Char('/'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('x'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        assert!(!app.show_flow);
        assert_eq!(app.filter.as_deref(), Some("x"));
        // From the panels, cancelling stays on the panels.
        app.handle_key(KeyCode::Char('/'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(!app.show_flow);
    }

    #[test]
    fn r_in_the_flow_view_leaves_the_panel_counters_alone() {
        let mut app = App::new("live");
        app.ingest_live(&mk_mark_event(1, "a"));
        draw(&mut app, 130, 34);
        let before = app.state.events_total;
        assert!(before > 0);
        app.handle_key(KeyCode::Char('r'), KeyModifiers::NONE);
        assert_eq!(app.state.events_total, before);
        app.handle_key(KeyCode::Char('f'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('r'), KeyModifiers::NONE);
        assert_eq!(app.state.events_total, 0);
    }

    #[test]
    fn plus_minus_and_zero_zoom_the_flow_view_only() {
        let key = |app: &mut App, c| app.handle_key(KeyCode::Char(c), KeyModifiers::NONE);
        let mut app = App::new("live");
        key(&mut app, '+');
        key(&mut app, '=');
        assert_eq!(app.flow_view.zoom, 2);
        for _ in 0..40 {
            key(&mut app, '+');
        }
        let closest = app.flow_view.zoom;
        key(&mut app, '+');
        assert_eq!(app.flow_view.zoom, closest, "clamped");
        key(&mut app, '0');
        assert_eq!(app.flow_view.zoom, 0);
        for _ in 0..40 {
            key(&mut app, '-');
        }
        assert_eq!(app.flow_view.zoom, -3);
        key(&mut app, '0');
        key(&mut app, 'f'); // panels: the keys do nothing
        key(&mut app, '+');
        assert_eq!(app.flow_view.zoom, 0);
        key(&mut app, '-');
        assert_eq!(app.flow_view.zoom, 0);
    }

    /// Draws one frame, as the event loop does: that is what tells the app
    /// where things are on screen.
    fn draw(app: &mut App, w: u16, h: u16) {
        let mut term = Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        app.draw_frame(&mut term).unwrap();
    }

    fn selection_app() -> App {
        use flowkit::*;
        let mut app = replay_app_with(vec![
            started(0, S, Some(100)),
            alloc(SEC, 1, 512 * MIB),
            devmem(2 * SEC, 512 * MIB, 24 * GIB),
            entered(3 * SEC, 9, None, "denoise"),
            mark(60 * SEC, "end"),
        ]);
        app.handle_key(KeyCode::End, KeyModifiers::NONE);
        draw(&mut app, 130, 34);
        app
    }

    #[test]
    fn tab_walks_the_things_on_screen_and_esc_lets_go_before_quitting() {
        use crate::flow_view::Target;
        let mut app = selection_app();
        assert!(app.flow_selected.is_none());
        app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(
            app.flow_selected,
            Some(Target::Tile {
                id: 1,
                born_ns: flowkit::SEC
            })
        );
        let mut seen = vec![];
        for _ in 0..8 {
            app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
            seen.push(app.flow_selected.clone().unwrap());
        }
        assert!(
            seen.iter().any(|t| matches!(t, Target::Scope { .. })),
            "{seen:?}"
        );
        assert!(
            seen.contains(&Target::Tile {
                id: 1,
                born_ns: flowkit::SEC
            }),
            "wraps: {seen:?}"
        );
        app.flow_selected = None;
        app.handle_key(KeyCode::BackTab, KeyModifiers::SHIFT);
        assert!(matches!(app.flow_selected, Some(Target::Scope { .. })));
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.flow_selected.is_none() && !app.quit_requested);
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.quit_requested);
    }

    #[test]
    fn tab_in_the_panels_still_moves_the_focus() {
        let mut app = selection_app();
        app.handle_key(KeyCode::Char('f'), KeyModifiers::NONE);
        let before = app.focus;
        app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
        assert!(app.focus != before && app.flow_selected.is_none());
    }

    #[test]
    fn the_app_forgets_where_things_were_when_the_flow_view_is_not_drawn() {
        // Positions from a frame that is no longer on screen must not
        // answer a later key or click.
        let mut app = selection_app();
        assert!(app.flow_hits.is_some());
        app.handle_key(KeyCode::Char('f'), KeyModifiers::NONE);
        draw(&mut app, 130, 34);
        assert!(app.flow_hits.is_none());
        app.handle_key(KeyCode::Char('f'), KeyModifiers::NONE);
        draw(&mut app, 50, 10); // too small for the flow view
        assert!(app.flow_hits.is_none());
    }

    fn rect_of(
        app: &App,
        wanted: impl Fn(&crate::flow_view::Target) -> bool,
    ) -> ratatui::layout::Rect {
        let hits = app.flow_hits.as_ref().unwrap();
        hits.targets.iter().find(|(_, t)| wanted(t)).unwrap().0
    }

    const CLICK: MouseEventKind = MouseEventKind::Down(MouseButton::Left);

    #[test]
    fn a_click_selects_what_is_under_it_and_a_click_on_nothing_lets_go() {
        use crate::flow_view::Target;
        let mut app = selection_app();
        let tile = rect_of(&app, |t| matches!(t, Target::Tile { .. }));
        app.handle_mouse(CLICK, tile.x + 1, tile.y + 1);
        assert_eq!(
            app.flow_selected,
            Some(Target::Tile {
                id: 1,
                born_ns: flowkit::SEC
            })
        );
        let scope = rect_of(&app, |t| matches!(t, Target::Scope { .. }));
        app.handle_mouse(CLICK, scope.x, scope.y);
        assert!(matches!(app.flow_selected, Some(Target::Scope { .. })));
        app.handle_mouse(CLICK, 0, 0);
        assert!(app.flow_selected.is_none());
        // Other buttons and plain movement select nothing.
        app.handle_mouse(MouseEventKind::Down(MouseButton::Right), tile.x, tile.y);
        app.handle_mouse(MouseEventKind::Moved, tile.x, tile.y);
        assert!(app.flow_selected.is_none());
    }

    #[test]
    fn the_wheel_zooms_over_the_lanes_and_nowhere_else() {
        let mut app = selection_app();
        let lanes = app.flow_hits.as_ref().unwrap().lanes.unwrap();
        app.handle_mouse(MouseEventKind::ScrollUp, lanes.x + 5, lanes.y + 1);
        app.handle_mouse(MouseEventKind::ScrollUp, lanes.x + 5, lanes.y + 1);
        assert_eq!(app.flow_view.zoom, 2);
        app.handle_mouse(MouseEventKind::ScrollDown, lanes.x + 5, lanes.y + 1);
        assert_eq!(app.flow_view.zoom, 1);
        app.handle_mouse(MouseEventKind::ScrollUp, lanes.x + 5, lanes.y - 1);
        app.handle_mouse(MouseEventKind::ScrollUp, 0, 0);
        assert_eq!(app.flow_view.zoom, 1);
    }

    #[test]
    fn a_position_from_an_earlier_frame_selects_nothing() {
        use crate::flow_view::Target;
        // The terminal shrank: where the tile was is now something else.
        let mut app = selection_app();
        let tile = rect_of(&app, |t| matches!(t, Target::Tile { .. }));
        draw(&mut app, 70, 16); // lanes only: no memory bar
        app.handle_mouse(CLICK, tile.x + 1, tile.y + 1);
        assert!(!matches!(app.flow_selected, Some(Target::Tile { .. })));
        // And in the panels the mouse does nothing at all, even before the
        // next frame is drawn.
        let mut app = selection_app();
        app.handle_key(KeyCode::Char('f'), KeyModifiers::NONE);
        app.handle_mouse(CLICK, tile.x + 1, tile.y + 1);
        app.handle_mouse(MouseEventKind::ScrollUp, tile.x, tile.y + 12);
        assert!(app.flow_selected.is_none());
        assert_eq!(app.flow_view.zoom, 0);
    }

    #[test]
    fn m_gives_the_mouse_back_to_the_terminal_and_takes_it_again() {
        let mut app = selection_app();
        assert!(app.mouse_captured);
        app.handle_key(KeyCode::Char('m'), KeyModifiers::NONE);
        assert!(!app.mouse_captured);
        assert!(!app.wants_mouse());
        assert_eq!(
            app.status.as_deref(),
            Some("mouse off — the terminal selects text again (m: back on)")
        );
        // Released: a click that still reaches us selects nothing.
        let tile = rect_of(&app, |t| matches!(t, crate::flow_view::Target::Tile { .. }));
        app.handle_mouse(CLICK, tile.x, tile.y);
        assert!(app.flow_selected.is_none());
        app.handle_key(KeyCode::Char('m'), KeyModifiers::NONE);
        assert!(app.mouse_captured);
        assert!(app.wants_mouse());
        assert_eq!(app.status.as_deref(), Some("mouse on"));
        // The panels have nothing to click: there the terminal keeps its
        // own text selection.
        app.handle_key(KeyCode::Char('f'), KeyModifiers::NONE);
        assert!(!app.wants_mouse());
    }

    #[test]
    fn the_animation_advances_with_time_and_stops_on_pause() {
        let mut app = App::new("live");
        app.advance_animation(Duration::from_millis(100));
        assert_eq!(app.flow_view.phase, 0);
        app.advance_animation(Duration::from_millis(100));
        assert_eq!(app.flow_view.phase, 1, "one step every 125 ms");
        app.advance_animation(Duration::from_secs(1));
        assert_eq!(app.flow_view.phase, 9);
        // A pause freezes what is drawn, movement included.
        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        app.advance_animation(Duration::from_secs(1));
        assert_eq!(app.flow_view.phase, 9);
        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        app.advance_animation(Duration::from_millis(125));
        assert_eq!(app.flow_view.phase, 10);
        // A replay that reached its end has nothing left to move.
        let mut app = replay_app();
        app.handle_key(KeyCode::End, KeyModifiers::NONE);
        app.advance_animation(Duration::from_secs(1));
        assert_eq!(app.flow_view.phase, 0);
    }

    #[test]
    fn on_a_terminal_too_small_for_the_flow_view_the_panels_keep_their_keys() {
        // The flow view is asked for but the panels are what is drawn:
        // their keys must work, and the mouse stays the terminal's.
        let mut app = selection_app();
        app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
        assert!(app.flow_selected.is_some());
        draw(&mut app, 58, 20);
        assert!(app.show_flow && !app.wants_mouse());
        let focus = app.focus;
        app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
        assert!(app.focus != focus);
        // Esc is not swallowed by a selection nobody can see.
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.quit_requested);
        let mut app = selection_app();
        draw(&mut app, 58, 20);
        assert!(app.state.events_total > 0);
        app.handle_key(KeyCode::Char('r'), KeyModifiers::NONE);
        assert_eq!(app.state.events_total, 0);
    }

    #[test]
    fn following_another_recording_lets_go_of_the_selection() {
        let mut app = selection_app();
        app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
        assert!(app.flow_selected.is_some());
        app.handle_key(KeyCode::Char('n'), KeyModifiers::NONE);
        assert!(app.flow_selected.is_none());
    }

    #[test]
    fn nothing_moves_while_the_daemon_is_gone() {
        let (tx, rx) =
            tokio::sync::watch::channel(smeltr_daemon::client::ConnState::Reconnecting {
                attempt: 1,
            });
        let mut app = App::new("live");
        app.set_conn_watch(rx);
        app.advance_animation(Duration::from_secs(5));
        assert_eq!(
            app.flow_view.phase, 0,
            "no events, no measurement, no movement"
        );
        tx.send(smeltr_daemon::client::ConnState::Connected)
            .unwrap();
        app.advance_animation(Duration::from_secs(1));
        assert_eq!(app.flow_view.phase, 8);
    }

    #[test]
    fn f_typed_into_the_filter_is_text_not_a_toggle() {
        let mut app = App::new("live");
        app.handle_key(KeyCode::Char('/'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('f'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('n'), KeyModifiers::NONE);
        assert!(!app.show_flow);
        assert_eq!(app.filtering.as_deref(), Some("fn"));
    }

    #[test]
    fn seeking_backward_rebuilds_the_flow_model_too() {
        let mut app = replay_app_with(buffer_events());
        app.handle_key(KeyCode::End, KeyModifiers::NONE);
        assert_eq!(followed_buffers(&app), Some(0));
        app.handle_key(KeyCode::Home, KeyModifiers::NONE);
        app.handle_key(KeyCode::Right, KeyModifiers::NONE); // +5 s: allocated, not yet freed
        assert_eq!(followed_buffers(&app), Some(64 << 20));
        app.handle_key(KeyCode::Right, KeyModifiers::NONE); // 10 s: freed
        assert_eq!(followed_buffers(&app), Some(0));
        app.handle_key(KeyCode::Left, KeyModifiers::NONE); // back to 5 s
        assert_eq!(followed_buffers(&app), Some(64 << 20));
    }

    #[test]
    fn a_replay_opened_fully_played_has_its_flow_model_populated() {
        let mut app = App::new("replay");
        app.set_scrub(crate::scrub::ScrubState::new(buffer_events(), 0.0));
        assert_eq!(followed_buffers(&app), Some(0));
        assert_eq!(
            app.flow.followed().unwrap().span_ns(),
            Some((0, 10 * flowkit::SEC))
        );
    }

    #[test]
    fn machine_facts_survive_seeks_and_resets() {
        use flowkit::*;
        let mut app = App::new("replay");
        app.set_machine(Some(machine(32 * GIB)));
        app.set_scrub(crate::scrub::ScrubState::new(buffer_events(), 1.0));
        let scale = |app: &App| app.flow.followed().map(|m| m.memory().scale_bytes);
        app.handle_key(KeyCode::End, KeyModifiers::NONE);
        assert_eq!(scale(&app), Some(32 * GIB));
        app.handle_key(KeyCode::Left, KeyModifiers::NONE); // rewind: rebuilt
        assert_eq!(scale(&app), Some(32 * GIB));
        // `r` clears the classic panels' counters; a model of paired
        // events cannot restart mid-run and is left alone.
        app.handle_key(KeyCode::Char('f'), KeyModifiers::NONE); // to the panels
        app.handle_key(KeyCode::Char('r'), KeyModifiers::NONE);
        assert_eq!(app.state.events_total, 0);
        assert_eq!(scale(&app), Some(32 * GIB));
    }

    #[test]
    fn pausing_live_freezes_what_is_drawn_but_not_the_flow_model() {
        // The flow model pairs events (alloc/free, scheduled/completed):
        // dropping some while paused would leave it wrong for good.
        use flowkit::*;
        let shown = |app: &App| {
            app.flow_shown()
                .followed()
                .map(|m| m.memory().buffers_bytes)
        };
        let mut app = App::new("live");
        app.ingest_live(&alloc(1, 1, 64 * MIB));
        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        app.ingest_live(&free(2, 1));
        app.ingest_live(&alloc(3, 2, 32 * MIB));
        assert_eq!(app.state.events_total, 1, "the classic panels stay frozen");
        assert_eq!(shown(&app), Some(64 * MIB), "and so does the flow view");
        assert_eq!(followed_buffers(&app), Some(32 * MIB), "the model kept up");
        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        assert_eq!(shown(&app), Some(32 * MIB));
    }

    #[test]
    fn slash_leaves_the_flow_view_so_the_filter_prompt_is_visible() {
        let mut app = App::new("live");
        assert!(app.show_flow);
        app.handle_key(KeyCode::Char('/'), KeyModifiers::NONE);
        assert!(!app.show_flow);
        assert_eq!(app.filtering.as_deref(), Some(""));
    }

    #[test]
    fn a_replay_keeps_a_model_of_the_whole_session_for_the_lanes() {
        let mut app = App::new("live");
        assert!(app.flow_whole.is_none());
        app = replay_app_with(buffer_events());
        let whole = app.flow_whole.as_ref().unwrap().followed().unwrap();
        assert_eq!(whole.span_ns(), Some((0, 10 * flowkit::SEC)));
        assert!(app.flow.followed().is_none(), "nothing played yet");
    }

    #[test]
    fn existing_keys_still_work_while_the_flow_view_is_shown() {
        let mut app = App::new("live");
        assert!(app.show_flow);
        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        assert!(app.paused);
        app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE);
        assert!(app.quit_requested);
    }

    #[test]
    fn right_key_seeks_forward_and_ingests() {
        let mut app = replay_app();
        app.handle_key(KeyCode::Right, KeyModifiers::NONE); // +5s → events 0..=5s
        assert_eq!(app.scrub.as_ref().unwrap().position_ns(), 5_000_000_000);
        assert_eq!(app.state.log_feed.len(), 6);
    }

    #[test]
    fn left_key_rewinds_and_rebuilds() {
        let mut app = replay_app();
        app.handle_key(KeyCode::Right, KeyModifiers::NONE);
        app.handle_key(KeyCode::Right, KeyModifiers::NONE); // 10s clamped to 9s duration
        let full = app.state.log_feed.len();
        app.handle_key(KeyCode::Left, KeyModifiers::NONE); // -5s
        assert!(app.state.log_feed.len() < full);
        assert_eq!(app.scrub.as_ref().unwrap().position_ns(), 4_000_000_000);
    }

    #[test]
    fn shift_arrows_seek_thirty_seconds() {
        let mut app = replay_app();
        app.handle_key(KeyCode::Right, KeyModifiers::SHIFT); // +30s → clamped to 9s end
        assert!(app.scrub.as_ref().unwrap().at_end());
        app.handle_key(KeyCode::Left, KeyModifiers::SHIFT); // -30s → clamped to 0
        assert_eq!(app.scrub.as_ref().unwrap().position_ns(), 0);
        assert_eq!(app.state.log_feed.len(), 1); // event at t=0 only
    }

    #[test]
    fn home_end_jump_to_bounds() {
        let mut app = replay_app();
        app.handle_key(KeyCode::End, KeyModifiers::NONE);
        assert!(app.scrub.as_ref().unwrap().at_end());
        assert_eq!(app.state.log_feed.len(), 10);
        app.handle_key(KeyCode::Home, KeyModifiers::NONE);
        assert_eq!(app.scrub.as_ref().unwrap().position_ns(), 0);
    }

    #[test]
    fn gauge_reports_end_state_after_end_key() {
        let mut app = replay_app();
        assert!(!app.replay_gauge().unwrap().at_end);
        app.handle_key(KeyCode::End, KeyModifiers::NONE);
        assert!(app.replay_gauge().unwrap().at_end, "End key must surface ■");
        let live = App::new("live");
        assert!(live.replay_gauge().is_none());
    }

    #[test]
    fn speed_zero_launch_opens_fully_populated() {
        let mut app = App::new("replay");
        let evs: Vec<SmeltrEvent> = (0..5u64)
            .map(|i| mk_mark_event(i * 1_000_000_000, &format!("m{i}")))
            .collect();
        app.set_scrub(crate::scrub::ScrubState::new(evs, 0.0));
        assert_eq!(
            app.state.log_feed.len(),
            5,
            "speed-0 launch must open with all events folded"
        );
    }

    #[test]
    fn seek_back_at_start_does_not_wipe_state() {
        let mut app = replay_app();
        app.handle_key(KeyCode::Home, KeyModifiers::NONE); // rebuilds to t=0 -> 1 entry
        assert_eq!(app.state.log_feed.len(), 1);
        app.handle_key(KeyCode::Left, KeyModifiers::NONE); // clamped no-op at 0
        assert_eq!(
            app.state.log_feed.len(),
            1,
            "clamped seek-back must not wipe the t=0 state"
        );
    }

    #[test]
    fn seek_keys_inert_in_live_mode() {
        let mut app = App::new("live");
        app.handle_key(KeyCode::Right, KeyModifiers::NONE);
        app.handle_key(KeyCode::Home, KeyModifiers::NONE);
        assert!(app.scrub.is_none());
        assert_eq!(app.state.log_feed.len(), 0);
    }

    #[test]
    fn handle_key_tab_cycles_focus() {
        let mut app = App::new("test");
        app.handle_key(KeyCode::Char('f'), KeyModifiers::NONE); // the panels
        let initial = app.focus;
        app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
        assert_ne!(app.focus, initial);
    }

    #[test]
    fn handle_key_q_requests_quit() {
        let mut app = App::new("test");
        app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE);
        assert!(app.quit_requested);
    }

    #[test]
    fn handle_key_esc_requests_quit() {
        let mut app = App::new("test");
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.quit_requested);
    }

    #[test]
    fn handle_key_space_toggles_pause() {
        let mut app = App::new("test");
        assert!(!app.paused);
        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        assert!(app.paused);
        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        assert!(!app.paused);
    }

    #[test]
    fn handle_key_k_toggles_hot_kernels_panel() {
        let mut app = App::new("test");
        assert!(!app.show_hot_kernels);
        app.handle_key(KeyCode::Char('k'), KeyModifiers::NONE);
        assert!(app.show_hot_kernels);
        app.handle_key(KeyCode::Char('K'), KeyModifiers::NONE);
        assert!(!app.show_hot_kernels);
    }

    #[test]
    fn handle_key_uppercase_m_toggles_models_view() {
        let mut app = App::new("test");
        assert!(!app.show_models);
        app.handle_key(KeyCode::Char('M'), KeyModifiers::NONE);
        assert!(app.show_models);
        app.handle_key(KeyCode::Char('M'), KeyModifiers::NONE);
        assert!(!app.show_models);
        // Lowercase 'm' does NOT toggle.
        app.handle_key(KeyCode::Char('m'), KeyModifiers::NONE);
        assert!(!app.show_models);
    }

    #[test]
    #[serial_test::serial]
    fn handle_key_s_writes_snapshot_and_sets_status() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("SMELTR_HOME", home.path());
        let mut app = App::new("test");
        app.handle_key(KeyCode::Char('s'), KeyModifiers::NONE);
        assert!(
            app.status
                .as_deref()
                .unwrap_or("")
                .starts_with("snapshot \u{2192} "),
            "status was {:?}",
            app.status
        );
        let dir = home.path().join("snapshots");
        let count = std::fs::read_dir(&dir).unwrap().count();
        assert_eq!(count, 1, "expected one snapshot file");
        std::env::remove_var("SMELTR_HOME");
    }

    #[test]
    fn handle_key_clears_status_on_next_key() {
        let mut app = App::new("test");
        app.status = Some("stale".into());
        app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
        assert!(app.status.is_none());
    }

    #[test]
    fn slash_enters_filter_input_and_builds_query() {
        let mut app = App::new("test");
        app.handle_key(KeyCode::Char('/'), KeyModifiers::NONE);
        assert_eq!(app.filtering.as_deref(), Some(""));
        app.handle_key(KeyCode::Char('a'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('b'), KeyModifiers::NONE);
        assert_eq!(app.filtering.as_deref(), Some("ab"));
        app.handle_key(KeyCode::Backspace, KeyModifiers::NONE);
        assert_eq!(app.filtering.as_deref(), Some("a"));
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(app.filter.as_deref(), Some("a"));
        assert!(app.filtering.is_none());
    }

    #[test]
    fn empty_enter_clears_filter() {
        let mut app = App::new("test");
        app.filter = Some("old".into());
        app.handle_key(KeyCode::Char('/'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        assert!(app.filter.is_none());
        assert!(app.filtering.is_none());
    }

    #[test]
    fn esc_cancels_input_keeps_prior_filter() {
        let mut app = App::new("test");
        app.filter = Some("keep".into());
        app.handle_key(KeyCode::Char('/'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('x'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.filtering.is_none());
        assert_eq!(app.filter.as_deref(), Some("keep"));
        assert!(!app.quit_requested, "Esc in filter mode must not quit");
    }

    #[test]
    fn esc_in_normal_mode_still_quits() {
        let mut app = App::new("test");
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.quit_requested);
    }

    #[test]
    fn filtering_swallows_other_keys() {
        let mut app = App::new("test");
        app.handle_key(KeyCode::Char('/'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE); // literal, must not quit
        assert!(!app.quit_requested);
        assert_eq!(app.filtering.as_deref(), Some("q"));
    }

    #[test]
    fn handle_key_r_resets_state() {
        let mut app = App::new("test");
        app.state.ingest(&SmeltrEvent {
            ts_mono_ns: 1,
            ts_wall_ns: 1,
            session_id: Uuid::nil(),
            source: Source::Mark,
            pid: None,
            seq: 1,
            payload: Payload::Mark {
                label: "x".into(),
                fields: Default::default(),
            },
        });
        assert_eq!(app.state.events_total, 1);
        app.handle_key(KeyCode::Char('f'), KeyModifiers::NONE); // to the panels
        app.handle_key(KeyCode::Char('r'), KeyModifiers::NONE);
        assert_eq!(app.state.events_total, 0);
    }

    /// #114: while the daemon is down the banner is present (and not
    /// dismissable like `status`); once reconnected it disappears.
    #[test]
    fn conn_banner_reflects_watch_state() {
        let (tx, rx) =
            tokio::sync::watch::channel(smeltr_daemon::client::ConnState::Reconnecting {
                attempt: 3,
            });
        let mut app = App::new("live");
        assert!(app.conn_banner().is_none(), "no watch -> no banner");
        app.set_conn_watch(rx);
        let banner = app.conn_banner().expect("banner while reconnecting");
        assert!(banner.contains("reconnecting"), "{banner}");
        assert!(banner.contains('3'), "{banner}");
        tx.send(smeltr_daemon::client::ConnState::Connected)
            .unwrap();
        assert!(app.conn_banner().is_none(), "connected -> banner cleared");
    }
}
