impl Overlay for StatsOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Stats
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => OverlayAction::Close,
            KeyCode::Tab => {
                self.tab = self.tab.next();
                OverlayAction::None
            }
            KeyCode::BackTab => {
                self.tab = self.tab.prev();
                OverlayAction::None
            }
            KeyCode::Char(c @ '1'..='5') => {
                self.tab = Tab::ALL[(c as usize) - ('1' as usize)];
                OverlayAction::None
            }
            KeyCode::Char('h') => {
                self.tab = self.tab.prev();
                OverlayAction::None
            }
            KeyCode::Char('l') => {
                self.tab = self.tab.next();
                OverlayAction::None
            }
            KeyCode::Left if self.tab == Tab::Activity => {
                self.nudge(-1);
                OverlayAction::None
            }
            KeyCode::Right if self.tab == Tab::Activity => {
                self.nudge(1);
                OverlayAction::None
            }
            KeyCode::Up if self.tab == Tab::Activity => {
                self.nudge(-7);
                OverlayAction::None
            }
            KeyCode::Down if self.tab == Tab::Activity => {
                self.nudge(7);
                OverlayAction::None
            }
            KeyCode::Left => {
                self.tab = self.tab.prev();
                OverlayAction::None
            }
            KeyCode::Right => {
                self.tab = self.tab.next();
                OverlayAction::None
            }
            KeyCode::Char('w') => {
                self.cycle_weeks();
                OverlayAction::None
            }
            KeyCode::Char('r') => {
                self.refresh(app);
                OverlayAction::None
            }
            _ => OverlayAction::None,
        }
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        self.draw(frame, area);
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("tab", "switch stats tab"),
            ("←→", "previous / next day (activity)"),
            ("w", "change heatmap range"),
            ("r", "re-read local stats"),
            ("esc", "close stats"),
        ]
    }
}
