use rune::AppSpec;
use rune_adapter::{State, poll, view};
use std::sync::OnceLock;
use std::time::Instant;

static START: OnceLock<Instant> = OnceLock::new();

fn init() -> State {
    let mut s = State::new(840.0, 760.0);
    if std::env::args().any(|a| a == "--bench") {
        s.bench = Some(compare_core::bench::Bench::new(
            "rune",
            *START.get().unwrap(),
        ));
    }
    s
}

fn main() {
    START.set(Instant::now()).ok();
    let mut spec = AppSpec::<State>::new("Koushi UI compare: Rune", (1280.0, 800.0), init, view);
    if std::env::args().any(|a| a == "--bench") {
        spec.poll = Some(poll);
    }
    let app = rune::App::new(spec);
    if std::env::args().any(|a| a == "--bench") {
        app.on_frame_drawn(rune_adapter::on_frame_drawn).run();
    } else {
        app.run();
    }
}
