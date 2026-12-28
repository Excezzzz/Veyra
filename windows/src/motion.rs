// Analytic critically damped response. A reversal keeps both position and velocity.
#[derive(Clone, Copy)]
pub struct Slide {
    pub position: f32,
    velocity: f32,
    last: f64,
}
impl Slide {
    fn new(position: f32, now: f64) -> Self {
        Self {
            position,
            velocity: 0.,
            last: now,
        }
    }
    fn advance(&mut self, goal: f32, now: f64, speed: f32) -> bool {
        let dt = (now - self.last).max(0.) as f32 * speed;
        self.last = now;
        if speed == 0. || dt > 0.6 {
            *self = Self::new(goal, now);
            return false;
        }
        let omega = 28.;
        let error = self.position - goal;
        let impulse = (self.velocity + omega * error) * dt;
        let decay = (-omega * dt).exp();
        self.position = goal + (error + impulse) * decay;
        self.velocity = (self.velocity - omega * impulse) * decay;
        if (self.position - goal).abs() < 0.001 && self.velocity.abs() < 0.03 {
            *self = Self::new(goal, now);
            false
        } else {
            true
        }
    }
}
#[cfg(windows)]
pub fn travel(ui: &eframe::egui::Ui, id: &str, goal: f32, speed: f32) -> f32 {
    let key = ui.make_persistent_id(id);
    let now = ui.input(|i| i.time);
    let (mut slide, previous) = ui
        .data(|d| d.get_temp::<(Slide, f32)>(key))
        .unwrap_or((Slide::new(goal, now), goal));
    if previous != goal {
        slide.last = now;
    }
    if slide.advance(goal, now, speed) {
        ui.ctx().request_repaint();
    }
    ui.data_mut(|d| d.insert_temp(key, (slide, goal)));
    slide.position
}
#[cfg(windows)]
pub fn segment(
    ui: &mut eframe::egui::Ui,
    id: &str,
    value: &mut bool,
    labels: [&str; 2],
    speed: f32,
) {
    use eframe::egui;
    let key = ui.make_persistent_id(id);
    let now = ui.input(|i| i.time);
    let mut slide = ui
        .data(|d| d.get_temp::<Slide>(key))
        .unwrap_or_else(|| Slide::new(u8::from(*value) as f32, now));
    let mut tabs = [egui::Rect::NOTHING; 2];
    let mut first = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.;
        for (i, title) in labels.iter().enumerate() {
            let active = *value == (i == 1);
            let text = egui::RichText::new(*title).color(if active {
                ui.visuals().strong_text_color()
            } else {
                ui.visuals().text_color()
            });
            let b = ui.add(egui::Button::new(text).frame(false));
            if b.clicked() && !active {
                *value = i == 1;
                first = true;
            }
            tabs[i] = b.rect;
        }
    });
    if first {
        slide.last = now;
    }
    if slide.advance(u8::from(*value) as f32, now, speed) {
        ui.ctx().request_repaint();
    }
    ui.data_mut(|d| d.insert_temp(key, slide));
    let t = slide.position.clamp(0., 1.);
    let rect = egui::Rect::from_min_max(
        tabs[0].min.lerp(tabs[1].min, t),
        tabs[0].max.lerp(tabs[1].max, t),
    );
    ui.painter().rect_stroke(
        rect,
        6.,
        (1., ui.visuals().text_color()),
        egui::StrokeKind::Inside,
    );
}
