use std::time::Instant;

pub struct Tracer {
    enabled: bool,
}

impl Tracer {
    pub fn new(debug: bool) -> Self {
        let enabled = debug || std::env::var("SB_DEBUG").is_ok_and(|v| v == "1");
        Self { enabled }
    }
    pub fn event(&self, stage: &str, detail: &str) {
        self.span(stage, detail, || ());
    }
    pub fn span<R>(&self, stage: &str, detail: &str, f: impl FnOnce() -> R) -> R {
        if !self.enabled {
            return f();
        }
        let started = Instant::now();
        let result = f();
        eprintln!(
            "[sb:debug] {stage} {}ms ({detail})",
            started.elapsed().as_millis()
        );
        result
    }
}
