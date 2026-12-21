use rune::AppSpec;
use rune_adapter::{State, view};

fn main() {
    rune::run(AppSpec::<State>::new("Koushi UI compare: Rune", (1280.0, 800.0), || State::new(840.0, 760.0), view));
}
