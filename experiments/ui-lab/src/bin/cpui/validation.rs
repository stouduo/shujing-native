use super::*;
use cpui::{Context, Offscreen};
use std::time::{Duration, Instant};

struct Scene {
    ctx: Context,
    surface: Offscreen,
    app: Desktop,
}
impl Scene {
    fn new(w: f32, h: f32, scale: f32) -> Self {
        let lab = Lab::open().unwrap();
        let editor = lab.page().draft.clone();
        let mut s = Self {
            ctx: Context::new(theme()),
            surface: Offscreen::new(w, h, scale).unwrap(),
            app: Desktop { lab, editor },
        };
        for _ in 0..3 {
            s.draw();
        }
        s
    }
    fn draw(&mut self) {
        assert!(self.ctx.frame(&mut self.surface, &mut self.app).drawn);
    }
    fn action(&mut self, command: Action) {
        let _ = self.app.lab.act(command, &self.app.editor);
        self.app.editor.clone_from(&self.app.lab.page().draft);
        self.draw();
    }
    fn click(&mut self, x: f32, y: f32) {
        self.ctx.input.pointer = Some((x, y));
        self.draw();
        self.ctx.input.pressed = true;
        self.ctx.input.down = true;
        self.draw();
        self.ctx.input.down = false;
        self.ctx.input.released = true;
        self.draw();
        self.draw();
    }
}

#[test]
fn table_controls_and_long_text() {
    // Events go to the offscreen context only. No OS window or system clipboard.
    let mut s = Scene::new(1360., 860., 1.);
    s.click(75., 179.);
    assert_eq!(s.app.lab.active, 1);
    s.click(1306., 837.);
    assert_eq!(s.app.lab.page().offset, Some(100));
    s.click(1292., 28.);
    assert_eq!(s.app.lab.page().rows.len(), ROW_LIMIT);
    s.click(820., 136.);
    assert_eq!(s.app.lab.page().sort, Some((3, true)));
    s.click(449., 259.);
    assert_eq!(s.app.lab.page().selected, Some(3));
    preview(&s.surface, "orders");
    s.click(1204., 28.);
    assert_eq!(s.app.lab.page().offset, Some(0));
    s.app.editor = concat!(
        "SELECT id, customer AS 客户, region AS 地区, amount AS 金额, status AS 状态, ",
        "replace(hex(zeroblob(64)),'0','华东') AS 长备注 FROM orders_02 LIMIT 100"
    )
    .into();
    s.draw();
    s.click(1311., 87.);
    assert_eq!(s.app.lab.page().columns[1], "客户");
    s.click(398., 199.);
    assert_eq!(s.app.lab.page().selected, Some(1));
    let p = s.app.lab.page();
    assert!(p.preview(1, 5).ends_with('…'));
    assert_eq!(p.value(1, 5).chars().count(), 256);
    let full_value = p.value(1, 5).to_owned();
    let copy = s.app.lab.act(Action::Copy, &s.app.editor).unwrap();
    assert!(copy.ends_with(&full_value));
    preview(&s.surface, "long");
    s.app.editor = "SELECT 不存在的列 FROM orders_02".into();
    s.draw();
    s.click(1311., 87.);
    assert!(s.app.lab.page().error.is_some());
    assert_eq!(s.app.lab.page().rows.len(), 100);
    preview(&s.surface, "error");
}

fn timing(name: &str, n: usize, mut op: impl FnMut(usize)) {
    let mut samples = Vec::<Duration>::new();
    for i in 0..n + 5 {
        let t = Instant::now();
        op(i);
        if i >= 5 {
            samples.push(t.elapsed());
        }
    }
    report(name, samples);
}

fn report(name: &str, mut samples: Vec<Duration>) {
    let n = samples.len();
    samples.sort();
    let pct = |p: usize| samples[(n * p).div_ceil(100) - 1].as_secs_f64() * 1000.;
    eprintln!("{name} n={n} p50_ms={:.3} p95_ms={:.3}", pct(50), pct(95));
}

#[test]
#[ignore = "manual timings on a quiet machine"]
fn offscreen_cost() {
    let mut s = Scene::new(1360., 860., 2.);
    timing("switch_100", 60, |i| s.action(Action::Table((i + 1) % 10)));
    timing("page_100", 60, |i| {
        s.action(if i % 2 == 0 {
            Action::Next
        } else {
            Action::Prev
        })
    });
    timing("query_10000", 30, |_| s.action(Action::Stress));
    assert_eq!(s.app.lab.page().rows.len(), ROW_LIMIT);
    // A fresh result includes deferred decoding. Sorting an already ordered
    // column in reverse can be much cheaper, so measure it separately.
    let mut first_sort = Vec::new();
    for i in 0..35 {
        s.action(Action::Stress);
        let start = Instant::now();
        s.action(Action::Sort(3));
        if i >= 5 {
            first_sort.push(start.elapsed());
        }
        assert_eq!(s.app.lab.page().sort, Some((3, true)));
    }
    report("first_sort_10000_amount", first_sort);
    timing("reverse_10000_amount", 60, |_| s.action(Action::Sort(3)));
    timing("select_10000", 100, |i| s.action(Action::Select(i % 15)));
    s.ctx.input.pointer = Some((572., 336.));
    s.draw();
    timing("scroll_10000", 180, |_| {
        s.ctx.input.scroll = 2. * ROW_H;
        s.draw();
    });
    preview(&s.surface, "scrolled");
}
